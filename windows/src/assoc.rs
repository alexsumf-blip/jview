//! JView как программа для файлов (без прав администратора, только HKCU).
//!
//! Расширения включаются по одному (меню «Файл → Программа по умолчанию»).
//! Windows 7: включённое расширение сразу открывается в JView.
//! Windows 8/10/11: система не даёт программам назначать себя самим —
//! JView регистрируется (появляется в «Открыть с помощью» и в «Приложениях
//! по умолчанию»), а окончательный выбор пользователь делает в настройках Windows.

use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Shell::{SHChangeNotify, ShellExecuteW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Расширения, которые можно назначить JView.
pub const EXTENSIONS: &[&str] = &[".json", ".jsonl", ".ndjson", ".geojson", ".xml"];
/// Расширения JSON (для `JView.exe --register`).
pub const JSON_EXTENSIONS: &[&str] = &[".json", ".jsonl", ".ndjson", ".geojson"];

const CAPS: &str = r"Software\JView\Capabilities";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn prog_id(ext: &str) -> &'static str {
    if ext == ".xml" { "JView.xml" } else { "JView.json" }
}

/// Записать строковое значение (name = "" — значение по умолчанию).
fn set_str(path: &str, name: &str, value: &str) -> Result<(), String> {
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
            return Err(format!("registry error {r} ({path})"));
        }
        let n = wide(name);
        let v = wide(value);
        let r = RegSetValueExW(key, if name.is_empty() { std::ptr::null() } else { n.as_ptr() }, 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32);
        RegCloseKey(key);
        if r == 0 { Ok(()) } else { Err(format!("registry error {r} ({path})")) }
    }
}

fn get_str(path: &str, name: &str) -> Option<String> {
    unsafe {
        let p = wide(path);
        let n = wide(name);
        let mut buf = [0u16; 512];
        let mut size = (buf.len() * 2) as u32;
        let r = RegGetValueW(
            HKEY_CURRENT_USER,
            p.as_ptr(),
            if name.is_empty() { std::ptr::null() } else { n.as_ptr() },
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut core::ffi::c_void,
            &mut size,
        );
        if r != 0 {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

fn delete_value(path: &str, name: &str) {
    unsafe {
        let p = wide(path);
        let n = wide(name);
        RegDeleteKeyValueW(HKEY_CURRENT_USER, p.as_ptr(), if name.is_empty() { std::ptr::null() } else { n.as_ptr() });
    }
}

fn notify() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null()) };
}

/// Включено ли расширение для JView.
pub fn is_registered(ext: &str) -> bool {
    get_str(&format!(r"{CAPS}\FileAssociations"), ext).is_some()
}

/// Общая регистрация программы (идентификаторы типов, «Открыть с помощью», сведения для настроек).
fn register_app(desc_json: &str, desc_xml: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?.display().to_string();
    let open_cmd = format!("\"{exe}\" \"%1\"");
    let icon = format!("\"{exe}\",0");
    for (id, desc) in [("JView.json", desc_json), ("JView.xml", desc_xml)] {
        set_str(&format!(r"Software\Classes\{id}"), "", desc)?;
        set_str(&format!(r"Software\Classes\{id}\DefaultIcon"), "", &icon)?;
        set_str(&format!(r"Software\Classes\{id}\shell\open\command"), "", &open_cmd)?;
    }
    set_str(r"Software\Classes\Applications\JView.exe", "FriendlyAppName", "JView")?;
    set_str(r"Software\Classes\Applications\JView.exe\shell\open\command", "", &open_cmd)?;
    set_str(CAPS, "ApplicationName", "JView")?;
    set_str(CAPS, "ApplicationDescription", desc_json)?;
    set_str(r"Software\RegisteredApplications", "JView", CAPS)?;
    Ok(())
}

/// Включить JView для расширения. `build` — номер сборки Windows.
pub fn register(ext: &str, build: u32, desc_json: &str, desc_xml: &str) -> Result<(), String> {
    register_app(desc_json, desc_xml)?;
    let id = prog_id(ext);
    set_str(&format!(r"Software\Classes\{ext}\OpenWithProgids"), id, "")?;
    set_str(r"Software\Classes\Applications\JView.exe\SupportedTypes", ext, "")?;
    set_str(&format!(r"{CAPS}\FileAssociations"), ext, id)?;
    if build < 9200 {
        // Windows 7: назначаем напрямую и снимаем прежний выбор пользователя
        set_str(&format!(r"Software\Classes\{ext}"), "", id)?;
        unsafe {
            let uc = wide(&format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{ext}\UserChoice"));
            RegDeleteKeyW(HKEY_CURRENT_USER, uc.as_ptr());
        }
    }
    notify();
    Ok(())
}

/// Выключить JView для расширения.
pub fn unregister(ext: &str) {
    let id = prog_id(ext);
    delete_value(&format!(r"Software\Classes\{ext}\OpenWithProgids"), id);
    delete_value(r"Software\Classes\Applications\JView.exe\SupportedTypes", ext);
    delete_value(&format!(r"{CAPS}\FileAssociations"), ext);
    if get_str(&format!(r"Software\Classes\{ext}"), "").as_deref() == Some(id) {
        delete_value(&format!(r"Software\Classes\{ext}"), "");
    }
    notify();
}

const MENU_KEY: &str = r"Software\Classes\*\shell\JView";

/// Есть ли пункт «Открыть в JView» в контекстном меню Проводника.
pub fn has_context_menu() -> bool {
    get_str(&format!(r"{MENU_KEY}\command"), "").is_some()
}

/// Добавить пункт «Открыть в JView» в контекстное меню всех файлов.
/// В Windows 11 он находится в «Показать дополнительные параметры» (Shift+F10).
pub fn add_context_menu(title: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?.display().to_string();
    set_str(MENU_KEY, "", title)?;
    set_str(MENU_KEY, "MUIVerb", title)?;
    set_str(MENU_KEY, "Icon", &format!("\"{exe}\",0"))?;
    set_str(&format!(r"{MENU_KEY}\command"), "", &format!("\"{exe}\" \"%1\""))?;
    notify();
    Ok(())
}

/// Убрать пункт из контекстного меню.
pub fn remove_context_menu() {
    delete_tree(MENU_KEY);
    notify();
}

fn delete_tree(path: &str) {
    unsafe {
        let p = wide(path);
        RegDeleteTreeW(HKEY_CURRENT_USER, p.as_ptr());
        RegDeleteKeyW(HKEY_CURRENT_USER, p.as_ptr());
    }
}

/// Путь к программе, записанный в реестре (чтобы заметить, что JView.exe перенесли).
fn registered_command() -> Option<String> {
    get_str(r"Software\Classes\JView.json\shell\open\command", "")
        .or_else(|| get_str(&format!(r"{MENU_KEY}\command"), ""))
}

/// Если JView.exe перенесли в другую папку, обновить пути в реестре.
/// Ничего не делает, если JView ни для чего не зарегистрирован.
pub fn refresh(desc_json: &str, desc_xml: &str, menu_title: &str) {
    let Some(cmd) = registered_command() else { return };
    let Ok(exe) = std::env::current_exe() else { return };
    if cmd == format!("\"{}\" \"%1\"", exe.display()) {
        return;
    }
    if EXTENSIONS.iter().any(|e| is_registered(e)) {
        let _ = register_app(desc_json, desc_xml);
    }
    if has_context_menu() {
        let _ = add_context_menu(menu_title);
    }
    notify();
}

/// Убрать все следы JView из реестра (для удаления программы).
pub fn unregister_all() {
    for ext in EXTENSIONS {
        unregister(ext);
    }
    delete_tree(MENU_KEY);
    delete_tree(r"Software\Classes\JView.json");
    delete_tree(r"Software\Classes\JView.xml");
    delete_tree(r"Software\Classes\Applications\JView.exe");
    delete_tree(r"Software\JView\Capabilities");
    delete_value(r"Software\RegisteredApplications", "JView");
    notify();
}

/// Открыть «Приложения по умолчанию» (Windows 11 — сразу страницу JView).
pub fn open_settings() {
    unsafe {
        let uri = wide("ms-settings:defaultapps?registeredAppUser=JView");
        let verb = wide("open");
        ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), uri.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
    }
}
