//! Тёмная/светлая тема для Win32.
//!
//! Windows 10 1903+ умеет тёмные системные элементы (полосы прокрутки, кнопки,
//! всплывающие меню) через недокументированные функции uxtheme — их вызываем
//! только там. На Windows 7 перекрашиваем то, что можно перекрасить вручную.
#![allow(clippy::missing_safety_doc)]

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows_sys::Win32::UI::Controls::{SetWindowTheme, DRAWITEMSTRUCT, ODS_DISABLED, ODS_GRAYED, ODS_HOTLIGHT, ODS_NOACCEL, ODS_SELECTED};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

/// Цвета тёмной темы.
pub mod dark {
    use super::rgb;
    /// Фон дерева, списка, полей ввода.
    pub const BG: u32 = rgb(30, 30, 30);
    pub const TEXT: u32 = rgb(220, 220, 220);
    /// Фон окна, панели поиска, строки состояния, полосы меню.
    pub const PANEL: u32 = rgb(43, 43, 43);
    pub const PANEL_TEXT: u32 = rgb(215, 215, 215);
    /// Подсвеченный пункт меню.
    pub const HOT: u32 = rgb(65, 65, 65);
    pub const GRAYED: u32 = rgb(130, 130, 130);
    pub const LINE: u32 = rgb(85, 85, 85);
    /// Заполнение полоски прогресса.
    pub const ACCENT: u32 = rgb(56, 132, 214);
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[repr(C)]
struct OsVersionInfoW {
    size: u32,
    major: u32,
    minor: u32,
    build: u32,
    platform: u32,
    csd: [u16; 128],
}

/// Номер сборки Windows (7601 — Windows 7, 19045 — Windows 10 22H2, 22000+ — Windows 11).
pub fn windows_build() -> u32 {
    unsafe {
        let ntdll = LoadLibraryW(wide("ntdll.dll").as_ptr());
        if ntdll.is_null() {
            return 0;
        }
        let Some(f) = GetProcAddress(ntdll, c"RtlGetVersion".as_ptr() as *const u8) else { return 0 };
        let f: unsafe extern "system" fn(*mut OsVersionInfoW) -> i32 = std::mem::transmute(f);
        let mut v: OsVersionInfoW = std::mem::zeroed();
        v.size = std::mem::size_of::<OsVersionInfoW>() as u32;
        if f(&mut v) == 0 { v.build } else { 0 }
    }
}

/// Системные тёмные элементы доступны (Windows 10 1903+).
pub fn dark_supported() -> bool {
    windows_build() >= 18362
}

/// В настройках Windows выбрана тёмная тема для приложений.
pub fn system_prefers_dark() -> bool {
    unsafe {
        let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        let val = wide("AppsUseLightTheme");
        let mut data: u32 = 1;
        let mut size = 4u32;
        let r = RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            val.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut data as *mut u32 as *mut core::ffi::c_void,
            &mut size,
        );
        r == 0 && data == 0
    }
}

unsafe fn uxtheme_ordinal(n: usize) -> Option<unsafe extern "system" fn() -> isize> {
    unsafe {
        let ux = LoadLibraryW(wide("uxtheme.dll").as_ptr());
        if ux.is_null() {
            return None;
        }
        GetProcAddress(ux, n as *const u8)
    }
}

/// Тёмные всплывающие меню и системные элементы для всего приложения (только Windows 10 1903+).
pub unsafe fn set_app_dark(dark: bool) {
    unsafe {
        if !dark_supported() {
            return;
        }
        // 135: SetPreferredAppMode(2 = ForceDark, 3 = ForceLight)
        if let Some(f) = uxtheme_ordinal(135) {
            let f: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            f(if dark { 2 } else { 3 });
        }
        // 104: RefreshImmersiveColorPolicyState, 136: FlushMenuThemes
        for n in [104usize, 136] {
            if let Some(f) = uxtheme_ordinal(n) {
                let f: unsafe extern "system" fn() = std::mem::transmute(f);
                f();
            }
        }
    }
}

/// Разрешить окну тёмный режим (133: AllowDarkModeForWindow) — только Windows 10 1903+.
pub unsafe fn allow_dark(h: HWND, dark: bool) {
    unsafe {
        if !dark_supported() {
            return;
        }
        if let Some(f) = uxtheme_ordinal(133) {
            let f: unsafe extern "system" fn(HWND, i32) -> i32 = std::mem::transmute(f);
            f(h, dark as i32);
        }
    }
}

/// Тёмный заголовок окна (Windows 10 2004+ — атрибут 20, более ранние 10 — 19).
pub unsafe fn title_bar(h: HWND, dark: bool) {
    unsafe {
        let v: i32 = dark as i32;
        let p = &v as *const i32 as *const core::ffi::c_void;
        if DwmSetWindowAttribute(h, 20, p, 4) != 0 {
            DwmSetWindowAttribute(h, 19, p, 4);
        }
    }
}

/// SetWindowTheme: None — тема по умолчанию; Some("") — без темы (классический вид).
pub unsafe fn set_theme(h: HWND, app: Option<&str>) {
    unsafe {
        match app {
            None => {
                SetWindowTheme(h, std::ptr::null(), std::ptr::null());
            }
            Some(name) => {
                let w = wide(name);
                let empty = wide("");
                SetWindowTheme(h, w.as_ptr(), if name.is_empty() { empty.as_ptr() } else { std::ptr::null() });
            }
        }
    }
}

// ---------- полоса меню (недокументированные сообщения UAH) ----------
pub const WM_UAHDRAWMENU: u32 = 0x0091;
pub const WM_UAHDRAWMENUITEM: u32 = 0x0092;

#[repr(C)]
struct UahMenu {
    hmenu: HMENU,
    hdc: HDC,
    flags: u32,
}

#[repr(C)]
struct UahMenuItem {
    position: i32,
    metrics: [u32; 8],
    popup_metrics: [u32; 5],
}

#[repr(C)]
struct UahDrawMenuItem {
    dis: DRAWITEMSTRUCT,
    um: UahMenu,
    umi: UahMenuItem,
}

/// Прямоугольник полосы меню в координатах окна.
unsafe fn menubar_rect(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mut mbi: MENUBARINFO = std::mem::zeroed();
        mbi.cbSize = std::mem::size_of::<MENUBARINFO>() as u32;
        if GetMenuBarInfo(hwnd, OBJID_MENU, 0, &mut mbi) == 0 {
            return None;
        }
        let mut wr: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut wr);
        let mut r = mbi.rcBar;
        OffsetRect(&mut r, -wr.left, -wr.top);
        Some(r)
    }
}

pub unsafe fn draw_menubar(hwnd: HWND, lp: LPARAM, panel: HBRUSH) {
    unsafe {
        let um = &*(lp as *const UahMenu);
        if let Some(r) = menubar_rect(hwnd) {
            FillRect(um.hdc, &r, panel);
        }
    }
}

pub unsafe fn draw_menuitem(lp: LPARAM, panel: HBRUSH, hot: HBRUSH) {
    unsafe {
        let d = &*(lp as *const UahDrawMenuItem);
        let mut buf = [0u16; 256];
        let mut mii: MENUITEMINFOW = std::mem::zeroed();
        mii.cbSize = std::mem::size_of::<MENUITEMINFOW>() as u32;
        mii.fMask = MIIM_STRING;
        mii.dwTypeData = buf.as_mut_ptr();
        mii.cch = (buf.len() - 1) as u32;
        GetMenuItemInfoW(d.um.hmenu, d.umi.position as u32, 1, &mut mii);
        let st = d.dis.itemState;
        let mut rc = d.dis.rcItem;
        FillRect(d.dis.hDC, &rc, if st & (ODS_HOTLIGHT | ODS_SELECTED) != 0 { hot } else { panel });
        SetBkMode(d.dis.hDC, TRANSPARENT as i32);
        SetTextColor(d.dis.hDC, if st & (ODS_GRAYED | ODS_DISABLED) != 0 { dark::GRAYED } else { dark::PANEL_TEXT });
        let mut fmt = DT_CENTER | DT_SINGLELINE | DT_VCENTER;
        if st & ODS_NOACCEL != 0 {
            fmt |= DT_HIDEPREFIX;
        }
        DrawTextW(d.dis.hDC, buf.as_ptr(), mii.cch as i32, &mut rc, fmt);
    }
}

/// Светлая линия под полосой меню, которую Windows рисует всегда, — закрашиваем.
pub unsafe fn cover_menubar_line(hwnd: HWND, panel: HBRUSH) {
    unsafe {
        let Some(r) = menubar_rect(hwnd) else { return };
        let line = RECT { left: r.left, top: r.bottom, right: r.right, bottom: r.bottom + 1 };
        let dc = GetWindowDC(hwnd);
        FillRect(dc, &line, panel);
        ReleaseDC(hwnd, dc);
    }
}
