//! Загрузка по адресу (URL) средствами Windows (WinINet): учитывает
//! настройки прокси системы, работает и на Windows 7.

use std::io::Write;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Networking::WinInet::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { InternetCloseHandle(self.0) };
        }
    }
}

fn last_error() -> String {
    let code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
    match code {
        12007 => jview_core::tr!("сервер не знайдено (немає інтернету?)", "сервер не найден (нет интернета?)", "server not found (no internet?)"),
        12002 => jview_core::tr!("сервер не відповідає (час очікування вийшов)", "сервер не отвечает (истекло время ожидания)", "the server does not respond (timed out)"),
        12029 | 12030 => jview_core::tr!("не вдалося з'єднатися з сервером", "не удалось соединиться с сервером", "could not connect to the server"),
        12157 | 12175 => jview_core::tr!("помилка захищеного з'єднання (TLS)", "ошибка защищённого соединения (TLS)", "secure connection (TLS) error"),
        12006 => jview_core::tr!("неправильна адреса", "неправильный адрес", "invalid address"),
        c => jview_core::tr!("помилка мережі {c}", "ошибка сети {c}", "network error {c}"),
    }
}

/// Ответ сервера: код, тип содержимого, длина.
struct Response {
    h: Handle,
    _session: Handle,
    content_type: Option<String>,
    length: u64,
}

fn query(h: &Handle, what: u32) -> Option<String> {
    let mut buf = vec![0u16; 512];
    let mut len = (buf.len() * 2) as u32;
    let ok = unsafe { HttpQueryInfoW(h.0, what, buf.as_mut_ptr() as *mut _, &mut len, std::ptr::null_mut()) };
    if ok == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..(len as usize / 2)]))
}

fn open(url: &str) -> Result<Response, String> {
    let agent = wide(&format!("JView/{}", jview_core::version()));
    let session = Handle(unsafe { InternetOpenW(agent.as_ptr(), INTERNET_OPEN_TYPE_PRECONFIG, std::ptr::null(), std::ptr::null(), 0) });
    if session.0.is_null() {
        return Err(last_error());
    }
    unsafe {
        // Windows 7: включить TLS 1.1 и 1.2 (по умолчанию там только старые версии)
        let protos: u32 = 0x80 | 0x200 | 0x800 | 0x2000; // TLS 1.0, 1.1, 1.2, 1.3
        InternetSetOptionW(session.0, 151 /* INTERNET_OPTION_SECURE_PROTOCOLS */, &protos as *const u32 as *const _, 4);
        let timeout: u32 = 30_000;
        InternetSetOptionW(session.0, INTERNET_OPTION_RECEIVE_TIMEOUT, &timeout as *const u32 as *const _, 4);
    }
    let u = wide(url.trim());
    let h = Handle(unsafe {
        InternetOpenUrlW(session.0, u.as_ptr(), std::ptr::null(), 0, INTERNET_FLAG_RELOAD | INTERNET_FLAG_NO_CACHE_WRITE | INTERNET_FLAG_NO_UI, 0)
    });
    if h.0.is_null() {
        return Err(last_error());
    }
    if let Some(code) = query(&h, HTTP_QUERY_STATUS_CODE).and_then(|s| s.trim().parse::<u32>().ok()) {
        if code >= 400 {
            return Err(jview_core::tr!("сервер відповів: помилка {code}", "сервер ответил: ошибка {code}", "the server replied: error {code}"));
        }
    }
    let content_type = query(&h, HTTP_QUERY_CONTENT_TYPE);
    let length = query(&h, HTTP_QUERY_CONTENT_LENGTH).and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    Ok(Response { h, _session: session, content_type, length })
}

fn read(r: &Response, buf: &mut [u8]) -> Result<usize, String> {
    let mut n = 0u32;
    if unsafe { InternetReadFile(r.h.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut n) } == 0 {
        return Err(last_error());
    }
    Ok(n as usize)
}

/// Скачать в папку `dir`. Имя файла — по адресу и типу содержимого.
/// `progress(скачано, всего)` (всего = 0, если сервер не сказал размер) → false = отмена.
/// Ok(None) — отменено.
pub fn download(url: &str, dir: &Path, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<Option<PathBuf>, String> {
    let r = open(url)?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let part = dir.join(format!("download-{}.part", std::process::id()));
    let mut f = std::io::BufWriter::new(std::fs::File::create(&part).map_err(|e| e.to_string())?);
    let mut buf = vec![0u8; 256 << 10];
    let mut head: Vec<u8> = Vec::new();
    let mut done = 0u64;
    loop {
        let n = match read(&r, &mut buf) {
            Ok(n) => n,
            Err(e) => {
                drop(f);
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
        };
        if n == 0 {
            break;
        }
        if head.len() < 4096 {
            head.extend_from_slice(&buf[..n.min(4096 - head.len())]);
        }
        f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done += n as u64;
        if !progress(done, r.length) {
            drop(f);
            let _ = std::fs::remove_file(&part);
            return Ok(None);
        }
    }
    f.flush().map_err(|e| e.to_string())?;
    drop(f);
    let name = jview_core::fetch::file_name_for_url(url, r.content_type.as_deref(), &head);
    // не затирать уже открытый файл с тем же именем
    let mut out = dir.join(&name);
    let mut k = 2;
    while out.exists() && std::fs::remove_file(&out).is_err() {
        let p = Path::new(&name);
        let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let ext = p.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
        out = dir.join(format!("{stem} ({k}){ext}"));
        k += 1;
    }
    std::fs::rename(&part, &out).map_err(|e| e.to_string())?;
    Ok(Some(out))
}

/// Небольшой текстовый ответ (до `max` байт), например сведения о новой версии.
#[allow(dead_code)]
pub fn get_text(url: &str, max: usize) -> Result<String, String> {
    let r = open(url)?;
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = read(&r, &mut buf)?;
        if n == 0 || out.len() >= max {
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    out.truncate(max);
    Ok(String::from_utf8_lossy(&out).into_owned())
}
