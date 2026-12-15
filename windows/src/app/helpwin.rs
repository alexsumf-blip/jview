//! Окно «Справка» (F1): все функции и клавиши на языке интерфейса.

use super::*;

thread_local! {
    /// (окно, поле с текстом)
    static HW: Cell<(HWND, HWND)> = const { Cell::new((std::ptr::null_mut(), std::ptr::null_mut())) };
}

/// Текст справки: строки «# Заголовок» становятся отдельными заголовками.
pub(super) fn help_text(lang: Lang) -> String {
    let src = match lang {
        Lang::Uk => include_str!("../../help/uk.txt"),
        Lang::Ru => include_str!("../../help/ru.txt"),
        Lang::En => include_str!("../../help/en.txt"),
    };
    let ver = jview_core::version();
    let mut out = String::new();
    for (i, line) in src.lines().enumerate() {
        if let Some(h) = line.strip_prefix("# ") {
            if i > 0 {
                out.push_str("\r\n");
            }
            let h = if i == 0 { format!("{h} {ver}") } else { h.to_uppercase() };
            out.push_str(&format!("{h}\r\n"));
        } else {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    out.push_str("\r\nhttps://github.com/alexsumf-blip/jview\r\n");
    out
}

/// Показать справку (если окно уже открыто — вывести его вперёд).
pub(super) unsafe fn show_help(a: &App) {
    unsafe { show_text(a, &tr!("Довідка JView", "Справка JView", "JView help"), &help_text(i18n::lang()), false) }
}

/// Окно с текстом (справка, место ошибки, список исправлений): одно на всех;
/// если уже открыто — текст заменяется. `mono` — моноширинный шрифт.
pub(super) unsafe fn show_text(a: &App, title: &str, body: &str, mono: bool) {
    unsafe {
        let (old, old_edit) = HW.with(|h| h.get());
        let font = if mono { a.mono.get() } else { a.font.get() };
        if !old.is_null() && IsWindow(old) != 0 {
            set_text(old, title);
            send(old_edit, WM_SETFONT, font as usize, 1);
            set_text(old_edit, &body.replace("\r\n", "\n").replace('\n', "\r\n"));
            ShowWindow(old, SW_RESTORE);
            SetForegroundWindow(old);
            return;
        }
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide("JViewHelp");
        static REGISTERED: std::sync::Once = std::sync::Once::new();
        REGISTERED.call_once(|| {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(help_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: app_icon(hinst, SM_CXICON, SM_CYICON),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: GetSysColorBrush(COLOR_WINDOW),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
                hIconSm: app_icon(hinst, SM_CXSMICON, SM_CYSMICON),
            };
            RegisterClassExW(&wc);
        });
        let caption = wide(title);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            caption.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            a.s(760),
            a.s(680),
            a.hwnd.get(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        let text = wide(&body.replace("\r\n", "\n").replace('\n', "\r\n"));
        let edit = CreateWindowExW(
            0,
            WC_EDITW,
            text.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_TABSTOP | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32,
            0,
            0,
            10,
            10,
            hwnd,
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        send(edit, WM_SETFONT, font as usize, 1);
        let m = a.s(10) as usize;
        send(edit, EM_SETMARGINS, (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize, ((m << 16) | m) as isize);
        if a.dark.get() {
            theme::allow_dark(hwnd, true);
            theme::title_bar(hwnd, true);
            if theme::dark_supported() {
                theme::set_theme(edit, Some("DarkMode_Explorer"));
            }
        }
        HW.with(|h| h.set((hwnd, edit)));
        layout_help(hwnd);
        ShowWindow(hwnd, SW_SHOW);
        SetFocus(edit);
        send(edit, EM_SETSEL, 0, 0);
    }
}

unsafe fn layout_help(hwnd: HWND) {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let (_, edit) = HW.with(|h| h.get());
        if !edit.is_null() {
            MoveWindow(edit, 0, 0, rc.right, rc.bottom, 1);
        }
    }
}

/// Клавиши в окне справки: Esc — закрыть, Ctrl+A — выделить всё, Ctrl+C — копировать.
/// true — сообщение обработано.
pub(super) unsafe fn help_key(msg: &MSG) -> bool {
    unsafe {
        let (hwnd, edit) = HW.with(|h| h.get());
        if edit.is_null() || msg.hwnd != edit || msg.message != WM_KEYDOWN {
            return false;
        }
        let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
        match msg.wParam as u16 {
            VK_ESCAPE => {
                DestroyWindow(hwnd);
                true
            }
            k if ctrl && k == b'A' as u16 => {
                send(edit, EM_SETSEL, 0, -1);
                true
            }
            k if ctrl && k == b'C' as u16 => {
                send(edit, WM_COPY, 0, 0);
                true
            }
            _ => false,
        }
    }
}

unsafe extern "system" fn help_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let Some(a) = app() else { return DefWindowProcW(hwnd, msg, wp, lp) };
        match msg {
            WM_SIZE => {
                layout_help(hwnd);
                0
            }
            // поле только для чтения присылает WM_CTLCOLORSTATIC
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT if a.dark.get() => {
                SetTextColor(wp as HDC, dark::TEXT);
                SetBkColor(wp as HDC, dark::BG);
                a.br_bg.get() as LRESULT
            }
            WM_CTLCOLORSTATIC => {
                SetTextColor(wp as HDC, GetSysColor(COLOR_WINDOWTEXT));
                SetBkColor(wp as HDC, GetSysColor(COLOR_WINDOW));
                GetSysColorBrush(COLOR_WINDOW) as LRESULT
            }
            WM_DESTROY => {
                HW.with(|h| {
                    if h.get().0 == hwnd {
                        h.set((std::ptr::null_mut(), std::ptr::null_mut()));
                    }
                });
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
