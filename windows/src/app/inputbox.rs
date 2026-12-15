//! Маленькое окно ввода одной строки (адрес URL и т.п.).

use super::*;

const ID_IN_EDIT: i32 = 400;

thread_local! {
    /// (закрыто, результат)
    static STATE: RefCell<(bool, Option<String>)> = const { RefCell::new((false, None)) };
    static EDIT: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
}

unsafe extern "system" fn input_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COMMAND => {
                let id = (wp & 0xFFFF) as i32;
                if id == IDOK || id == IDCANCEL {
                    let text = if id == IDOK { Some(get_text(EDIT.with(|e| e.get()))) } else { None };
                    STATE.with(|s| *s.borrow_mut() = (true, text));
                    return 0;
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_CLOSE => {
                STATE.with(|s| *s.borrow_mut() = (true, None));
                0
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN => match app() {
                Some(a) if a.dark.get() => {
                    let edit = lp as HWND == EDIT.with(|e| e.get());
                    SetTextColor(wp as HDC, if edit { dark::TEXT } else { dark::PANEL_TEXT });
                    SetBkColor(wp as HDC, if edit { dark::BG } else { dark::PANEL });
                    (if edit { a.br_bg.get() } else { a.br_panel.get() }) as LRESULT
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            },
            WM_ERASEBKGND => match app() {
                Some(a) if a.dark.get() => {
                    let mut rc: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut rc);
                    FillRect(wp as HDC, &rc, a.br_panel.get());
                    1
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            },
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Спросить строку. None — отказались.
pub(super) fn ask(a: &App, title: &str, prompt: &str, initial: &str) -> Option<String> {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide("JViewInput");
        static REGISTERED: std::sync::Once = std::sync::Once::new();
        REGISTERED.call_once(|| {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(input_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
                hIconSm: std::ptr::null_mut(),
            };
            RegisterClassExW(&wc);
        });
        let (w, h) = (a.s(560), a.s(150));
        let mut rc: RECT = std::mem::zeroed();
        GetWindowRect(a.hwnd.get(), &mut rc);
        let x = rc.left + ((rc.right - rc.left) - w) / 2;
        let y = rc.top + ((rc.bottom - rc.top) - h) / 3;
        let t = wide(title);
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            class.as_ptr(),
            t.as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            w,
            h,
            a.hwnd.get(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if a.dark.get() {
            theme::allow_dark(hwnd, true);
            theme::title_bar(hwnd, true);
        }
        let mut cr: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut cr);
        let pad = a.s(10);
        let row = a.s(24);
        let mk = |ex: u32, cls: *const u16, text: &str, style: u32, id: i32, x: i32, y: i32, cw: i32, ch: i32| {
            let t = wide(text);
            let c = CreateWindowExW(ex, cls, t.as_ptr(), WS_CHILD | WS_VISIBLE | style, x, y, cw, ch, hwnd, id as usize as HMENU, hinst, std::ptr::null());
            send(c, WM_SETFONT, a.font.get() as usize, 1);
            c
        };
        let cw = cr.right - pad * 2;
        mk(0, WC_STATICW, prompt, 0, 0, pad, pad, cw, row);
        let edit = mk(WS_EX_CLIENTEDGE, WC_EDITW, initial, WS_TABSTOP | ES_AUTOHSCROLL as u32, ID_IN_EDIT, pad, pad + row, cw, row);
        EDIT.with(|e| e.set(edit));
        let bw = a.s(100);
        let by = cr.bottom - pad - row - a.s(2);
        let ok = mk(0, WC_BUTTONW, "OK", WS_TABSTOP | BS_DEFPUSHBUTTON as u32, IDOK, cr.right - pad - bw * 2 - pad, by, bw, row + a.s(2));
        let cancel = mk(0, WC_BUTTONW, &tr!("Скасувати", "Отмена", "Cancel"), WS_TABSTOP | BS_PUSHBUTTON as u32, IDCANCEL, cr.right - pad - bw, by, bw, row + a.s(2));
        if a.dark.get() {
            let th = if theme::dark_supported() { "DarkMode_Explorer" } else { "Explorer" };
            for b in [ok, cancel, edit] {
                theme::allow_dark(b, true);
                theme::set_theme(b, Some(if b == edit && theme::dark_supported() { "DarkMode_CFD" } else { th }));
            }
        }
        STATE.with(|s| *s.borrow_mut() = (false, None));
        EnableWindow(a.hwnd.get(), 0);
        ShowWindow(hwnd, SW_SHOW);
        SetFocus(edit);
        send(edit, EM_SETSEL, 0, -1);
        let mut msg: MSG = std::mem::zeroed();
        while !STATE.with(|s| s.borrow().0) {
            if GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) <= 0 {
                PostQuitMessage(0);
                break;
            }
            if IsDialogMessageW(hwnd, &msg) != 0 {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        EnableWindow(a.hwnd.get(), 1);
        DestroyWindow(hwnd);
        SetActiveWindow(a.hwnd.get());
        STATE.with(|s| s.borrow_mut().1.take()).map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
    }
}
