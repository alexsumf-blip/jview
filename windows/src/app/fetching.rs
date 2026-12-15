//! Файл → «Открыть по адресу (URL)…» и «Вставить из буфера обмена».
//!
//! Загрузка идёт в фоне во временную папку (%TEMP%\JView\downloads), потом
//! файл открывается в новой вкладке как обычный. Текст из буфера обмена
//! сохраняется во временный файл (тип — по содержимому: JSON, XML, YAML, HTML);
//! если в буфере адрес — он скачивается.

use super::*;

pub(super) type Job = Arc<Mutex<Option<Result<Option<PathBuf>, String>>>>;

fn temp_dir(sub: &str) -> PathBuf {
    std::env::temp_dir().join("JView").join(sub)
}

/// Текст из буфера обмена Windows.
pub(super) unsafe fn clipboard_text(a: &App) -> Option<String> {
    unsafe {
        if OpenClipboard(a.hwnd.get()) == 0 {
            return None;
        }
        let h = GetClipboardData(CF_UNICODETEXT as u32);
        let mut out = None;
        if !h.is_null() {
            let p = GlobalLock(h) as *const u16;
            if !p.is_null() {
                let mut n = 0usize;
                while *p.add(n) != 0 {
                    n += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        out
    }
}

/// Спросить адрес и скачать.
pub(super) fn ask_url(a: &Rc<App>) {
    let initial = unsafe { clipboard_text(a) }.filter(|t| jview_core::fetch::is_url(t)).map(|t| t.trim().to_string()).unwrap_or_else(|| "https://".into());
    let Some(url) = inputbox::ask(
        a,
        &tr!("Відкрити за адресою", "Открыть по адресу", "Open URL"),
        &tr!(
            "Адреса файлу JSON, XML, YAML… або сторінки сайту (http:// чи https://):",
            "Адрес файла JSON, XML, YAML… или страницы сайта (http:// или https://):",
            "Address of a JSON, XML, YAML… file or a web page (http:// or https://):"
        ),
        &initial,
    ) else {
        return;
    };
    open_url(a, url);
}

pub(super) fn open_url(a: &Rc<App>, url: String) {
    if !jview_core::fetch::is_url(&url) {
        message(a, &tr!("Адреса має починатися з http:// або https://", "Адрес должен начинаться с http:// или https://", "The address must start with http:// or https://"), MB_ICONWARNING);
        return;
    }
    if a.downloading.get() {
        message(a, &tr!("Зачекайте: попереднє завантаження ще триває.", "Подождите: предыдущая загрузка ещё идёт.", "Please wait: the previous download is still running."), MB_ICONINFORMATION);
        return;
    }
    a.downloading.set(true);
    a.download_cancel.store(false, Ordering::Relaxed);
    a.set_progress(0, &tr!("Завантаження {url}…", "Загрузка {url}…", "Downloading {url}…"), 0);
    let job = a.download_job.clone();
    let cancel = a.download_cancel.clone();
    let hwnd = a.hwnd.get() as isize;
    std::thread::spawn(move || {
        let mut last = 0u64;
        let r = crate::net::download(&url, &temp_dir("downloads"), &mut |d, t| {
            if d >= last + (256 << 10) || d < last {
                last = d;
                unsafe { PostMessageW(hwnd as HWND, WM_DOWNLOAD_PROGRESS, (d >> 10) as usize, (t >> 10) as isize) };
            }
            !cancel.load(Ordering::Relaxed)
        });
        *job.lock().unwrap() = Some(r);
        unsafe { PostMessageW(hwnd as HWND, WM_DOWNLOAD_DONE, 0, 0) };
    });
}

pub(super) fn on_progress(a: &App, kb: usize, total_kb: isize) {
    let got = human_size((kb as u64) << 10);
    if total_kb > 0 {
        let pm = (kb as u64 * 1000 / total_kb as u64).min(1000) as usize;
        let all = human_size((total_kb as u64) << 10);
        a.set_progress(0, &tr!("Завантаження… {got} з {all}", "Загрузка… {got} из {all}", "Downloading… {got} of {all}"), pm);
    } else {
        a.set_status(0, &tr!("Завантаження… {got}", "Загрузка… {got}", "Downloading… {got}"));
    }
}

pub(super) fn on_done(a: &Rc<App>) {
    a.downloading.set(false);
    let Some(r) = a.download_job.lock().unwrap().take() else { return };
    match r {
        Ok(Some(path)) => tabs::open_in_tab(a, path),
        Ok(None) => a.set_status(0, &tr!("Завантаження скасовано", "Загрузка отменена", "Download cancelled")),
        Err(e) => {
            a.set_status(0, &tr!("Не вдалося завантажити: {e}", "Не удалось загрузить: {e}", "Could not download: {e}"));
            message(a, &tr!("Не вдалося завантажити файл:\n\n{e}", "Не удалось загрузить файл:\n\n{e}", "Could not download the file:\n\n{e}"), MB_ICONERROR);
        }
    }
}

/// Вставить из буфера обмена: адрес — скачать, текст — открыть как файл.
pub(super) fn paste(a: &Rc<App>) {
    let Some(text) = (unsafe { clipboard_text(a) }).filter(|t| !t.trim().is_empty()) else {
        message(a, &tr!("У буфері обміну немає тексту.", "В буфере обмена нет текста.", "There is no text in the clipboard."), MB_ICONINFORMATION);
        return;
    };
    if jview_core::fetch::is_url(&text) {
        open_url(a, text.trim().to_string());
        return;
    }
    let dir = temp_dir("clipboard");
    let _ = std::fs::create_dir_all(&dir);
    let ext = jview_core::fetch::ext_for_content(text.as_bytes());
    let n = (1..1000).find(|i| !dir.join(format!("clipboard-{i}{ext}")).exists()).unwrap_or(0);
    let path = dir.join(format!("clipboard-{n}{ext}"));
    match std::fs::write(&path, text.as_bytes()) {
        Ok(()) => tabs::open_in_tab(a, path),
        Err(e) => message(a, &tr!("Не вдалося зберегти текст:\n{e}", "Не удалось сохранить текст:\n{e}", "Could not save the text:\n{e}"), MB_ICONERROR),
    }
}
