//! Регистрация JView как программы для JSON-файлов (без прав администратора, HKCU).
//!
//! Windows 7: JView сразу становится программой по умолчанию.
//! Windows 8/10/11: система не даёт программам назначать себя самим — регистрируемся
//! (JView появляется в «Открыть с помощью» и в «Приложениях по умолчанию»)
//! и открываем нужную страницу настроек, где пользователь выбирает JView.

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Shell::{SHChangeNotify, ShellExecuteW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub const EXTENSIONS: &[&str] = &[".json", ".jsonl", ".ndjson", ".geojson"];
const PROG_ID: &str = "JView.json";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Записать строковое значение (name = "" — значение по умолчанию).
unsafe fn set_str(path: &str, name: &str, value: &str) -> Result<(), u32> {
    unsafe {
        let mut key: HKEY = std::ptr::null_mut();
        let p = wide(path);
        let r = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            p.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        );
        if r != 0 {
            return Err(r);
        }
        let n = wide(name);
        let v = wide(value);
        let r = RegSetValueExW(key, if name.is_empty() { std::ptr::null() } else { n.as_ptr() }, 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32);
        RegCloseKey(key);
        if r == 0 { Ok(()) } else { Err(r) }
    }
}

pub enum Outcome {
    /// Windows 7: JView уже программа по умолчанию.
    Done,
    /// Windows 8+: зарегистрировано, открыты настройки — выбор за пользователем.
    OpenedSettings,
}

/// Зарегистрировать JView для JSON-расширений. `build` — номер сборки Windows.
pub fn register(build: u32, description: &str) -> Result<Outcome, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.display().to_string();
    let open_cmd = format!("\"{exe}\" \"%1\"");
    let icon = format!("\"{exe}\",0");
    let err = |e: u32| format!("ошибка реестра {e}");
    unsafe {
        // ProgID: как открывать и какую иконку показывать
        set_str(&format!(r"Software\Classes\{PROG_ID}"), "", description).map_err(err)?;
        set_str(&format!(r"Software\Classes\{PROG_ID}\DefaultIcon"), "", &icon).map_err(err)?;
        set_str(&format!(r"Software\Classes\{PROG_ID}\shell\open\command"), "", &open_cmd).map_err(err)?;
        // «Открыть с помощью»
        set_str(r"Software\Classes\Applications\JView.exe", "FriendlyAppName", "JView").map_err(err)?;
        set_str(r"Software\Classes\Applications\JView.exe\shell\open\command", "", &open_cmd).map_err(err)?;
        // Сведения для «Приложений по умолчанию»
        set_str(r"Software\JView\Capabilities", "ApplicationName", "JView").map_err(err)?;
        set_str(r"Software\JView\Capabilities", "ApplicationDescription", description).map_err(err)?;
        set_str(r"Software\RegisteredApplications", "JView", r"Software\JView\Capabilities").map_err(err)?;
        for ext in EXTENSIONS {
            set_str(&format!(r"Software\Classes\{ext}\OpenWithProgids"), PROG_ID, "").map_err(err)?;
            set_str(r"Software\Classes\Applications\JView.exe\SupportedTypes", ext, "").map_err(err)?;
            set_str(r"Software\JView\Capabilities\FileAssociations", ext, PROG_ID).map_err(err)?;
        }

        let outcome = if build < 9200 {
            // Windows 7: назначаем напрямую и снимаем прежний выбор пользователя
            for ext in EXTENSIONS {
                set_str(&format!(r"Software\Classes\{ext}"), "", PROG_ID).map_err(err)?;
                let uc = wide(&format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{ext}\UserChoice"));
                RegDeleteKeyW(HKEY_CURRENT_USER, uc.as_ptr());
            }
            Outcome::Done
        } else {
            Outcome::OpenedSettings
        };
        SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null());
        if let Outcome::OpenedSettings = outcome {
            // Windows 11 откроет сразу страницу JView, Windows 10 — общий список
            let uri = wide("ms-settings:defaultapps?registeredAppUser=JView");
            let verb = wide("open");
            ShellExecuteW(std::ptr::null_mut() as HWND, verb.as_ptr(), uri.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
        }
        Ok(outcome)
    }
}
