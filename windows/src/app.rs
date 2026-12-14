//! Окно JView на чистом Win32 (работает на Windows 7–11).
#![allow(clippy::missing_safety_doc)]

use crate::outline::{self, Node};
use jview_core::encoding::COMMON_LABELS;
use jview_core::{format, search, Document, HitPlace, OpenOptions, Phase, Scope, SearchEnd, SearchOptions, ValueKind};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// ---------- идентификаторы ----------
const ID_TREE: i32 = 100;
const ID_VALUE: i32 = 101;
const ID_STATUS: i32 = 102;
const ID_SEARCH: i32 = 103;
const ID_CASE: i32 = 104;
const ID_WORD: i32 = 105;
const ID_REGEX: i32 = 106;
const ID_SCOPE: i32 = 107;
const ID_FIND: i32 = 108;
const ID_STOP: i32 = 109;
const ID_RESULTS: i32 = 110;

const CMD_OPEN: u16 = 1001;
const CMD_REOPEN: u16 = 1002;
const CMD_EXIT: u16 = 1003;
const CMD_COPY_VALUE: u16 = 1010;
const CMD_COPY_PATH: u16 = 1011;
const CMD_COPY_KEY: u16 = 1012;
const CMD_GOTO_ERROR: u16 = 1013;
const CMD_FIND: u16 = 1020;
const CMD_NEXT: u16 = 1021;
const CMD_PREV: u16 = 1022;
const CMD_WRAP: u16 = 1023;
const CMD_ABOUT: u16 = 1030;
const CMD_ENC_AUTO: u16 = 1100;
const CMD_ENC_BASE: u16 = 1101;
const CMD_RECENT_BASE: u16 = 1200;
const MAX_RECENT: usize = 10;

const WM_OPEN_PROGRESS: u32 = WM_APP + 1;
const WM_OPEN_DONE: u32 = WM_APP + 2;
const WM_SEARCH_UPDATE: u32 = WM_APP + 3;
const WM_SEARCH_DONE: u32 = WM_APP + 4;

const SPLITTER: i32 = 5;
const VALUE_MAX_BYTES: usize = 2 << 20;
const MAX_HITS: usize = 1_000_000;

// ---------- утилиты ----------
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

fn crlf(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 16);
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\r\n"),
            '\r' => {}
            '\0' => out.push('␀'),
            c => out.push(c),
        }
    }
    out
}

fn human_size(n: u64) -> String {
    let f = n as f64;
    if f >= 1073741824.0 {
        format!("{:.2} ГБ", f / 1073741824.0)
    } else if f >= 1048576.0 {
        format!("{:.1} МБ", f / 1048576.0)
    } else if f >= 1024.0 {
        format!("{:.1} КБ", f / 1024.0)
    } else {
        format!("{n} Б")
    }
}

fn loword(l: isize) -> i32 {
    (l & 0xFFFF) as i16 as i32
}
fn hiword(l: isize) -> i32 {
    ((l >> 16) & 0xFFFF) as i16 as i32
}

unsafe fn send(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    unsafe { SendMessageW(h, msg, w, l) }
}

unsafe fn set_text(h: HWND, s: &str) {
    let w = wide(s);
    unsafe { SetWindowTextW(h, w.as_ptr()) };
}

unsafe fn get_text(h: HWND) -> String {
    unsafe {
        let n = GetWindowTextLengthW(h);
        let mut buf = vec![0u16; n as usize + 1];
        GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
        from_wide(&buf)
    }
}

unsafe fn checked(h: HWND) -> bool {
    unsafe { send(h, BM_GETCHECK, 0, 0) == BST_CHECKED as isize }
}

// ---------- состояние ----------
struct OpenJob {
    path: PathBuf,
    result: Option<Result<Document, String>>,
}

struct App {
    hwnd: Cell<HWND>,
    tree: Cell<HWND>,
    value: Cell<HWND>,
    status: Cell<HWND>,
    search: Cell<HWND>,
    chk_case: Cell<HWND>,
    chk_word: Cell<HWND>,
    chk_regex: Cell<HWND>,
    scope: Cell<HWND>,
    btn_find: Cell<HWND>,
    btn_stop: Cell<HWND>,
    results: Cell<HWND>,
    font: Cell<HFONT>,
    mono: Cell<HFONT>,
    dpi: Cell<i32>,
    menu_recent: Cell<HMENU>,
    menu_enc: Cell<HMENU>,
    menu_view: Cell<HMENU>,
    wrap: Cell<bool>,

    doc: RefCell<Option<Arc<Document>>>,
    nodes: RefCell<Vec<Node>>,
    path: RefCell<Option<PathBuf>>,
    enc_override: RefCell<Option<String>>,
    opening: Cell<bool>,
    open_job: Arc<Mutex<OpenJob>>,
    recent: RefCell<Vec<PathBuf>>,

    split_x: Cell<i32>,
    results_h: Cell<i32>,
    drag: Cell<u8>,
    show_results: Cell<bool>,

    hits: Arc<Mutex<Vec<search::Hit>>>,
    hit_cache: RefCell<HashMap<usize, (Vec<u16>, Vec<u16>)>>,
    search_cancel: RefCell<Option<Arc<AtomicBool>>>,
    search_gen: Cell<usize>,
    search_progress: Arc<Mutex<(u64, u64)>>,
    search_end: Arc<Mutex<Option<SearchEnd>>>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn app() -> Option<Rc<App>> {
    APP.with(|a| a.borrow().clone())
}

impl App {
    fn s(&self, px: i32) -> i32 {
        px * self.dpi.get() / 96
    }

    fn doc(&self) -> Option<Arc<Document>> {
        self.doc.borrow().clone()
    }

    fn set_status(&self, part: usize, text: &str) {
        let w = wide(text);
        unsafe { send(self.status.get(), SB_SETTEXTW, part, w.as_ptr() as isize) };
    }
}

// ---------- запуск ----------
pub fn run() {
    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TREEVIEW_CLASSES | ICC_LISTVIEW_CLASSES | ICC_BAR_CLASSES | ICC_STANDARD_CLASSES,
        };
        InitCommonControlsEx(&icc);

        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide("JViewMain");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: LoadIconW(std::ptr::null_mut(), IDI_APPLICATION),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        RegisterClassExW(&wc);

        let hdc = GetDC(std::ptr::null_mut());
        let dpi = GetDeviceCaps(hdc, LOGPIXELSY as i32);
        ReleaseDC(std::ptr::null_mut(), hdc);

        let a = Rc::new(App {
            hwnd: Cell::new(std::ptr::null_mut()),
            tree: Cell::new(std::ptr::null_mut()),
            value: Cell::new(std::ptr::null_mut()),
            status: Cell::new(std::ptr::null_mut()),
            search: Cell::new(std::ptr::null_mut()),
            chk_case: Cell::new(std::ptr::null_mut()),
            chk_word: Cell::new(std::ptr::null_mut()),
            chk_regex: Cell::new(std::ptr::null_mut()),
            scope: Cell::new(std::ptr::null_mut()),
            btn_find: Cell::new(std::ptr::null_mut()),
            btn_stop: Cell::new(std::ptr::null_mut()),
            results: Cell::new(std::ptr::null_mut()),
            font: Cell::new(std::ptr::null_mut()),
            mono: Cell::new(std::ptr::null_mut()),
            dpi: Cell::new(if dpi > 0 { dpi } else { 96 }),
            menu_recent: Cell::new(std::ptr::null_mut()),
            menu_enc: Cell::new(std::ptr::null_mut()),
            menu_view: Cell::new(std::ptr::null_mut()),
            wrap: Cell::new(false),
            doc: RefCell::new(None),
            nodes: RefCell::new(Vec::new()),
            path: RefCell::new(None),
            enc_override: RefCell::new(None),
            opening: Cell::new(false),
            open_job: Arc::new(Mutex::new(OpenJob { path: PathBuf::new(), result: None })),
            recent: RefCell::new(load_recent()),
            split_x: Cell::new(0),
            results_h: Cell::new(0),
            drag: Cell::new(0),
            show_results: Cell::new(false),
            hits: Arc::new(Mutex::new(Vec::new())),
            hit_cache: RefCell::new(HashMap::new()),
            search_cancel: RefCell::new(None),
            search_gen: Cell::new(0),
            search_progress: Arc::new(Mutex::new((0, 0))),
            search_end: Arc::new(Mutex::new(None)),
        });
        a.split_x.set(a.s(420));
        a.results_h.set(a.s(200));
        APP.with(|x| *x.borrow_mut() = Some(a.clone()));

        let title = wide("JView");
        let hwnd = CreateWindowExW(
            WS_EX_ACCEPTFILES,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            a.s(1100),
            a.s(720),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        a.hwnd.set(hwnd);
        create_children(&a, hinst);
        build_menu(&a);
        layout(&a);
        ShowWindow(hwnd, SW_SHOWDEFAULT);
        UpdateWindow(hwnd);

        if let Some(p) = std::env::args_os().nth(1) {
            open_path(&a, PathBuf::from(p));
        } else {
            a.set_status(0, "Откройте файл: Ctrl+O или перетащите его в окно");
        }

        let accels = [
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'O' as u16, cmd: CMD_OPEN },
            ACCEL { fVirt: FVIRTKEY, key: VK_F5, cmd: CMD_REOPEN },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'F' as u16, cmd: CMD_FIND },
            ACCEL { fVirt: FVIRTKEY, key: VK_F3, cmd: CMD_NEXT },
            ACCEL { fVirt: FVIRTKEY | FSHIFT, key: VK_F3, cmd: CMD_PREV },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'C' as u16, cmd: CMD_COPY_VALUE },
            ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'C' as u16, cmd: CMD_COPY_PATH },
        ];
        let haccel = CreateAcceleratorTableW(accels.as_ptr(), accels.len() as i32);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.message == WM_KEYDOWN && msg.hwnd == a.search.get() {
                if msg.wParam == VK_RETURN as usize {
                    start_search(&a);
                    continue;
                }
                if msg.wParam == VK_ESCAPE as usize {
                    stop_search(&a);
                    SetFocus(a.tree.get());
                    continue;
                }
            }
            if msg.message == WM_KEYDOWN && msg.hwnd == a.results.get() && msg.wParam == VK_RETURN as usize {
                SetFocus(a.tree.get());
                continue;
            }
            if TranslateAcceleratorW(hwnd, haccel, &msg) != 0 {
                continue;
            }
            if IsDialogMessageW(hwnd, &msg) != 0 {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe fn ui_font(dpi: i32) -> (HFONT, HFONT) {
    unsafe {
        let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
        ncm.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
        let font = if SystemParametersInfoW(SPI_GETNONCLIENTMETRICS, ncm.cbSize, &mut ncm as *mut _ as *mut _, 0) != 0 {
            CreateFontIndirectW(&ncm.lfMessageFont)
        } else {
            GetStockObject(DEFAULT_GUI_FONT) as HFONT
        };
        let mut lf: LOGFONTW = std::mem::zeroed();
        lf.lfHeight = -(10 * dpi / 72);
        lf.lfWeight = 400;
        lf.lfCharSet = DEFAULT_CHARSET;
        lf.lfQuality = CLEARTYPE_QUALITY;
        lf.lfPitchAndFamily = (FIXED_PITCH as u8) | (FF_MODERN as u8);
        for (i, c) in "Consolas".encode_utf16().enumerate() {
            lf.lfFaceName[i] = c;
        }
        (font, CreateFontIndirectW(&lf))
    }
}

unsafe fn child(a: &App, hinst: HINSTANCE, ex: u32, class: *const u16, text: &str, style: u32, id: i32) -> HWND {
    unsafe {
        let t = wide(text);
        let h = CreateWindowExW(
            ex,
            class,
            t.as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            0,
            0,
            10,
            10,
            a.hwnd.get(),
            id as usize as HMENU,
            hinst,
            std::ptr::null(),
        );
        send(h, WM_SETFONT, a.font.get() as usize, 1);
        h
    }
}

unsafe fn create_value_edit(a: &App) {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let old = a.value.get();
        let mut style = WS_VSCROLL | WS_TABSTOP | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | ES_NOHIDESEL) as u32;
        if !a.wrap.get() {
            style |= WS_HSCROLL | ES_AUTOHSCROLL as u32;
        }
        let text = if old.is_null() { String::new() } else { get_text(old) };
        let h = child(a, hinst, WS_EX_CLIENTEDGE, WC_EDITW, "", style, ID_VALUE);
        send(h, WM_SETFONT, a.mono.get() as usize, 1);
        send(h, EM_SETLIMITTEXT, 64 << 20, 0);
        if !old.is_null() {
            DestroyWindow(old);
        }
        a.value.set(h);
        set_text(h, &text);
    }
}

unsafe fn create_children(a: &App, hinst: HINSTANCE) {
    unsafe {
        let (font, mono) = ui_font(a.dpi.get());
        a.font.set(font);
        a.mono.set(mono);
        send(a.hwnd.get(), WM_SETFONT, font as usize, 0);

        let tree = child(
            a,
            hinst,
            WS_EX_CLIENTEDGE,
            WC_TREEVIEWW,
            "",
            WS_TABSTOP | TVS_HASBUTTONS | TVS_HASLINES | TVS_LINESATROOT | TVS_SHOWSELALWAYS,
            ID_TREE,
        );
        send(tree, TVM_SETEXTENDEDSTYLE, TVS_EX_DOUBLEBUFFER as usize, TVS_EX_DOUBLEBUFFER as isize);
        a.tree.set(tree);

        create_value_edit(a);

        let search = child(a, hinst, WS_EX_CLIENTEDGE, WC_EDITW, "", WS_TABSTOP | ES_AUTOHSCROLL as u32, ID_SEARCH);
        let cue = wide("Поиск (Enter)…");
        send(search, EM_SETCUEBANNER, 1, cue.as_ptr() as isize);
        a.search.set(search);
        let cb = WS_TABSTOP | BS_AUTOCHECKBOX as u32;
        a.chk_case.set(child(a, hinst, 0, WC_BUTTONW, "Регистр", cb, ID_CASE));
        a.chk_word.set(child(a, hinst, 0, WC_BUTTONW, "Слово", cb, ID_WORD));
        a.chk_regex.set(child(a, hinst, 0, WC_BUTTONW, "Regex", cb, ID_REGEX));
        let scope = child(a, hinst, 0, WC_COMBOBOXW, "", WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32, ID_SCOPE);
        for s in ["Везде", "Ключи", "Значения"] {
            let w = wide(s);
            send(scope, CB_ADDSTRING, 0, w.as_ptr() as isize);
        }
        send(scope, CB_SETCURSEL, 0, 0);
        a.scope.set(scope);
        a.btn_find.set(child(a, hinst, 0, WC_BUTTONW, "Найти", WS_TABSTOP | BS_PUSHBUTTON as u32, ID_FIND));
        let stop = child(a, hinst, 0, WC_BUTTONW, "Стоп", WS_TABSTOP | BS_PUSHBUTTON as u32, ID_STOP);
        EnableWindow(stop, 0);
        a.btn_stop.set(stop);

        let res = child(
            a,
            hinst,
            WS_EX_CLIENTEDGE,
            WC_LISTVIEWW,
            "",
            WS_TABSTOP | LVS_REPORT | LVS_OWNERDATA | LVS_SINGLESEL | LVS_SHOWSELALWAYS,
            ID_RESULTS,
        );
        send(
            res,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as usize,
            (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize,
        );
        for (i, (name, w)) in [("Путь", 420), ("Значение", 500)].iter().enumerate() {
            let mut t = wide(name);
            let mut col: LVCOLUMNW = std::mem::zeroed();
            col.mask = LVCF_TEXT | LVCF_WIDTH;
            col.cx = a.s(*w);
            col.pszText = t.as_mut_ptr();
            send(res, LVM_INSERTCOLUMNW, i, &col as *const _ as isize);
        }
        ShowWindow(res, SW_HIDE);
        a.results.set(res);

        let status = child(a, hinst, 0, STATUSCLASSNAMEW, "", SBARS_SIZEGRIP, ID_STATUS);
        a.status.set(status);
    }
}

unsafe fn build_menu(a: &App) {
    unsafe {
        let add = |m: HMENU, id: u16, text: &str| {
            let w = wide(text);
            AppendMenuW(m, MF_STRING, id as usize, w.as_ptr());
        };
        let sep = |m: HMENU| {
            AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        };
        let popup = |bar: HMENU, sub: HMENU, text: &str| {
            let w = wide(text);
            AppendMenuW(bar, MF_POPUP, sub as usize, w.as_ptr());
        };

        let bar = CreateMenu();
        let file = CreatePopupMenu();
        add(file, CMD_OPEN, "&Открыть…\tCtrl+O");
        add(file, CMD_REOPEN, "Открыть &заново\tF5");
        let recent = CreatePopupMenu();
        popup(file, recent, "&Недавние файлы");
        a.menu_recent.set(recent);
        let enc = CreatePopupMenu();
        add(enc, CMD_ENC_AUTO, "Автоопределение");
        sep(enc);
        for (i, l) in COMMON_LABELS.iter().enumerate() {
            add(enc, CMD_ENC_BASE + i as u16, l);
        }
        popup(file, enc, "&Кодировка");
        a.menu_enc.set(enc);
        sep(file);
        add(file, CMD_EXIT, "&Выход");
        popup(bar, file, "&Файл");

        let edit = CreatePopupMenu();
        add(edit, CMD_COPY_VALUE, "Копировать &значение\tCtrl+C");
        add(edit, CMD_COPY_PATH, "Копировать &путь\tCtrl+Shift+C");
        add(edit, CMD_COPY_KEY, "Копировать &ключ");
        sep(edit);
        add(edit, CMD_FIND, "&Найти\tCtrl+F");
        add(edit, CMD_NEXT, "Следующее совпадение\tF3");
        add(edit, CMD_PREV, "Предыдущее совпадение\tShift+F3");
        sep(edit);
        add(edit, CMD_GOTO_ERROR, "Перейти к &ошибке в файле");
        popup(bar, edit, "&Правка");

        let view = CreatePopupMenu();
        add(view, CMD_WRAP, "&Перенос строк в значении");
        popup(bar, view, "&Вид");
        a.menu_view.set(view);

        let help = CreatePopupMenu();
        add(help, CMD_ABOUT, "&О программе");
        popup(bar, help, "&Справка");

        SetMenu(a.hwnd.get(), bar);
        rebuild_recent_menu(a);
        update_enc_menu(a);
    }
}

unsafe fn rebuild_recent_menu(a: &App) {
    unsafe {
        let m = a.menu_recent.get();
        while GetMenuItemCount(m) > 0 {
            DeleteMenu(m, 0, MF_BYPOSITION);
        }
        let recent = a.recent.borrow();
        if recent.is_empty() {
            let w = wide("(пусто)");
            AppendMenuW(m, MF_STRING | MF_GRAYED, 0, w.as_ptr());
        }
        for (i, p) in recent.iter().enumerate() {
            let w = wide(&format!("&{} {}", (i + 1) % 10, p.display()));
            AppendMenuW(m, MF_STRING, (CMD_RECENT_BASE + i as u16) as usize, w.as_ptr());
        }
    }
}

unsafe fn update_enc_menu(a: &App) {
    unsafe {
        let m = a.menu_enc.get();
        let cur = a.enc_override.borrow().clone();
        CheckMenuItem(m, CMD_ENC_AUTO as u32, MF_BYCOMMAND | if cur.is_none() { MF_CHECKED } else { MF_UNCHECKED });
        for (i, l) in COMMON_LABELS.iter().enumerate() {
            let on = cur.as_deref() == Some(*l);
            CheckMenuItem(m, (CMD_ENC_BASE + i as u16) as u32, MF_BYCOMMAND | if on { MF_CHECKED } else { MF_UNCHECKED });
        }
        CheckMenuItem(a.menu_view.get(), CMD_WRAP as u32, MF_BYCOMMAND | if a.wrap.get() { MF_CHECKED } else { MF_UNCHECKED });
    }
}

// ---------- недавние файлы ----------
fn recent_file() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("JView").join("recent.txt"))
}

fn load_recent() -> Vec<PathBuf> {
    recent_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).map(PathBuf::from).take(MAX_RECENT).collect())
        .unwrap_or_default()
}

fn remember_recent(a: &App, p: &Path) {
    {
        let mut r = a.recent.borrow_mut();
        r.retain(|x| x != p);
        r.insert(0, p.to_path_buf());
        r.truncate(MAX_RECENT);
        if let Some(f) = recent_file() {
            let _ = std::fs::create_dir_all(f.parent().unwrap());
            let text: Vec<String> = r.iter().map(|x| x.display().to_string()).collect();
            let _ = std::fs::write(f, text.join("\n"));
        }
    }
    unsafe { rebuild_recent_menu(a) };
}

// ---------- раскладка ----------
unsafe fn layout(a: &App) {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(a.hwnd.get(), &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        if w <= 0 || h <= 0 {
            return;
        }
        send(a.status.get(), WM_SIZE, 0, 0);
        let mut sr: RECT = std::mem::zeroed();
        GetWindowRect(a.status.get(), &mut sr);
        let status_h = sr.bottom - sr.top;
        let parts = [w - a.s(720), w - a.s(470), w - a.s(240), w - a.s(130), -1];
        send(a.status.get(), SB_SETPARTS, parts.len(), parts.as_ptr() as isize);

        let pad = a.s(4);
        let row = a.s(26);
        let top = row + pad * 2;
        // строка поиска
        let mut x = pad;
        let fixed = a.s(80) * 3 + a.s(110) + a.s(80) * 2 + pad * 6;
        let edit_w = (w - fixed - pad).max(a.s(120));
        MoveWindow(a.search.get(), x, pad, edit_w, row, 1);
        x += edit_w + pad;
        for h_ in [a.chk_case.get(), a.chk_word.get(), a.chk_regex.get()] {
            MoveWindow(h_, x, pad, a.s(80), row, 1);
            x += a.s(80) + pad;
        }
        MoveWindow(a.scope.get(), x, pad, a.s(110), a.s(200), 1);
        x += a.s(110) + pad;
        MoveWindow(a.btn_find.get(), x, pad, a.s(80), row, 1);
        x += a.s(80) + pad;
        MoveWindow(a.btn_stop.get(), x, pad, a.s(80), row, 1);

        let bottom = h - status_h;
        let mut main_bottom = bottom;
        if a.show_results.get() {
            let rh = a.results_h.get().clamp(a.s(60), (bottom - top - a.s(100)).max(a.s(60)));
            a.results_h.set(rh);
            main_bottom = bottom - rh - SPLITTER;
            MoveWindow(a.results.get(), 0, bottom - rh, w, rh, 1);
            ShowWindow(a.results.get(), SW_SHOW);
        } else {
            ShowWindow(a.results.get(), SW_HIDE);
        }
        let sx = a.split_x.get().clamp(a.s(100), (w - a.s(100)).max(a.s(100)));
        a.split_x.set(sx);
        MoveWindow(a.tree.get(), 0, top, sx, main_bottom - top, 1);
        MoveWindow(a.value.get(), sx + SPLITTER, top, w - sx - SPLITTER, main_bottom - top, 1);
    }
}

/// 1 — вертикальный разделитель, 2 — горизонтальный, 0 — нет.
unsafe fn splitter_at(a: &App, x: i32, y: i32) -> u8 {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetWindowRect(a.tree.get(), &mut rc);
        let mut pt = POINT { x: rc.left, y: rc.top };
        ScreenToClient(a.hwnd.get(), &mut pt);
        let top = pt.y;
        let bottom = top + (rc.bottom - rc.top);
        let sx = a.split_x.get();
        if x >= sx && x < sx + SPLITTER && y >= top && y < bottom {
            return 1;
        }
        if a.show_results.get() && y >= bottom && y < bottom + SPLITTER {
            return 2;
        }
        0
    }
}

// ---------- открытие файла ----------
fn open_path(a: &Rc<App>, path: PathBuf) {
    if a.opening.get() {
        return;
    }
    a.opening.set(true);
    stop_search(a);
    clear_document(a);
    *a.path.borrow_mut() = Some(path.clone());
    a.set_status(0, &format!("Открытие {}…", path.display()));
    let enc = a.enc_override.borrow().clone();
    let job = a.open_job.clone();
    job.lock().unwrap().path = path.clone();
    let hwnd = a.hwnd.get() as isize;
    std::thread::spawn(move || {
        let mut last = (Phase::Detecting, u64::MAX);
        let r = Document::open(&path, &OpenOptions { encoding: enc, temp_dir: None }, &mut |ph, d, t| {
            let pm = if t > 0 { d * 1000 / t } else { 0 };
            if (ph, pm / 5) != (last.0, last.1 / 5) {
                last = (ph, pm);
                let code = match ph {
                    Phase::Detecting => 0,
                    Phase::Decoding => 1,
                    Phase::Indexing => 2,
                };
                unsafe { PostMessageW(hwnd as HWND, WM_OPEN_PROGRESS, code, pm as isize) };
            }
            true
        });
        job.lock().unwrap().result = Some(r.map_err(|e| e.to_string()));
        unsafe { PostMessageW(hwnd as HWND, WM_OPEN_DONE, 0, 0) };
    });
}

fn clear_document(a: &App) {
    *a.doc.borrow_mut() = None;
    unsafe {
        send(a.tree.get(), TVM_DELETEITEM, 0, TVI_ROOT);
        set_text(a.value.get(), "");
    }
    a.nodes.borrow_mut().clear();
    a.hits.lock().unwrap().clear();
    a.hit_cache.borrow_mut().clear();
    unsafe { send(a.results.get(), LVM_SETITEMCOUNT, 0, 0) };
    a.show_results.set(false);
    unsafe { layout(a) };
    for i in 0..5 {
        a.set_status(i, "");
    }
}

fn on_open_done(a: &Rc<App>) {
    a.opening.set(false);
    let (path, res) = {
        let mut j = a.open_job.lock().unwrap();
        (j.path.clone(), j.result.take())
    };
    match res {
        Some(Ok(doc)) => {
            let doc = Arc::new(doc);
            *a.doc.borrow_mut() = Some(doc.clone());
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            unsafe { set_text(a.hwnd.get(), &format!("{name} — JView")) };
            remember_recent(a, &path);
            let v = doc.view();
            let top = outline::top_level(&v);
            let single = top.len() == 1;
            unsafe {
                insert_nodes(a, TVI_ROOT, top);
                if single {
                    let first = send(a.tree.get(), TVM_GETNEXTITEM, TVGN_ROOT as usize, 0);
                    if first != 0 {
                        send(a.tree.get(), TVM_EXPAND, TVE_EXPAND as usize, first);
                        send(a.tree.get(), TVM_SELECTITEM, TVGN_CARET as usize, first);
                    }
                }
                SetFocus(a.tree.get());
            }
            a.set_status(3, &doc.encoding.encoding.name());
            let mut info = human_size(doc.file_size);
            if doc.is_multi_root() {
                info = format!("{info}, {} строк", doc.index.root.child_count);
            }
            a.set_status(4, &info);
            if let Some(e) = &doc.index.error {
                a.set_status(0, &format!("Ошибка в позиции {}: {} (показано до неё)", e.offset, e.message));
            } else {
                a.set_status(0, &format!("Открыт: {}", path.display()));
            }
        }
        Some(Err(e)) => {
            a.set_status(0, &format!("Не удалось открыть: {e}"));
            message(a, &format!("Не удалось открыть файл:\n{}\n\n{e}", path.display()), MB_ICONERROR);
        }
        None => {}
    }
}

fn message(a: &App, text: &str, icon: u32) {
    let t = wide(text);
    let c = wide("JView");
    unsafe { MessageBoxW(a.hwnd.get(), t.as_ptr(), c.as_ptr(), MB_OK | icon) };
}

unsafe fn choose_file(a: &App) -> Option<PathBuf> {
    unsafe {
        let mut buf = vec![0u16; 32768];
        let filter: Vec<u16> = "JSON / NDJSON (*.json;*.jsonl;*.ndjson;*.geojson)\0*.json;*.jsonl;*.ndjson;*.geojson\0Все файлы (*.*)\0*.*\0\0"
            .encode_utf16()
            .collect();
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = a.hwnd.get();
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as u32;
        ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_EXPLORER;
        if GetOpenFileNameW(&mut ofn) != 0 { Some(PathBuf::from(from_wide(&buf))) } else { None }
    }
}

// ---------- дерево ----------
unsafe fn insert_nodes(a: &App, parent: isize, nodes: Vec<Node>) {
    unsafe {
        let Some(doc) = a.doc() else { return };
        let v = doc.view();
        let tree = a.tree.get();
        send(tree, WM_SETREDRAW, 0, 0);
        for n in nodes {
            let mut text = wide(&outline::label(&v, &n));
            let kids = outline::has_children(&v, &n);
            let idx = {
                let mut ns = a.nodes.borrow_mut();
                ns.push(n);
                ns.len() - 1
            };
            let mut tvis: TVINSERTSTRUCTW = std::mem::zeroed();
            tvis.hParent = parent;
            tvis.hInsertAfter = TVI_LAST;
            tvis.Anonymous.item.mask = TVIF_TEXT | TVIF_PARAM | TVIF_CHILDREN;
            tvis.Anonymous.item.pszText = text.as_mut_ptr();
            tvis.Anonymous.item.lParam = idx as isize;
            tvis.Anonymous.item.cChildren = kids as i32;
            send(tree, TVM_INSERTITEMW, 0, &tvis as *const _ as isize);
        }
        send(tree, WM_SETREDRAW, 1, 0);
        InvalidateRect(tree, std::ptr::null(), 1);
    }
}

unsafe fn item_param(a: &App, item: isize) -> Option<usize> {
    unsafe {
        let mut it: TVITEMW = std::mem::zeroed();
        it.mask = TVIF_PARAM | TVIF_HANDLE;
        it.hItem = item;
        if send(a.tree.get(), TVM_GETITEMW, 0, &mut it as *mut _ as isize) == 0 {
            return None;
        }
        Some(it.lParam as usize)
    }
}

unsafe fn selected_node(a: &App) -> Option<Node> {
    unsafe {
        let item = send(a.tree.get(), TVM_GETNEXTITEM, TVGN_CARET as usize, 0);
        if item == 0 {
            return None;
        }
        let idx = item_param(a, item)?;
        a.nodes.borrow().get(idx).cloned()
    }
}

unsafe fn on_expanding(a: &App, nm: &NMTREEVIEWW) {
    unsafe {
        if nm.action != TVE_EXPAND {
            return;
        }
        let item = nm.itemNew.hItem;
        if send(a.tree.get(), TVM_GETNEXTITEM, TVGN_CHILD as usize, item) != 0 {
            return; // дети уже вставлены
        }
        let Some(doc) = a.doc() else { return };
        let node = match a.nodes.borrow().get(nm.itemNew.lParam as usize) {
            Some(n) => n.clone(),
            None => return,
        };
        let kids = outline::expand(&doc.view(), &node);
        insert_nodes(a, item, kids);
    }
}

fn node_value_text(doc: &Document, n: &Node) -> String {
    let v = doc.view();
    match n {
        Node::Group { from, to, .. } => format!("Элементы с {} по {} ({} шт.)", from, to - 1, to - from),
        Node::Value { child, .. } => match child.kind {
            ValueKind::String => {
                let (s, cut) = v.string_value(child.value, 8_000_000);
                if cut { format!("{s}\n…(обрезано)") } else { s }
            }
            ValueKind::Object | ValueKind::Array => {
                let raw = v.raw(child.value);
                let mut out = Vec::new();
                let cut = format::pretty(raw, "  ", VALUE_MAX_BYTES, &mut out);
                let mut s = String::from_utf8_lossy(&out).into_owned();
                if cut {
                    s.push_str(&format!("\n\n…(показано {} из {}; выберите вложенный узел)", human_size(out.len() as u64), human_size(raw.len() as u64)));
                }
                s
            }
            _ => String::from_utf8_lossy(v.raw(child.value)).into_owned(),
        },
    }
}

fn describe(doc: &Document, n: &Node) -> String {
    let v = doc.view();
    match n {
        Node::Group { from, to, .. } => format!("диапазон, {} эл.", to - from),
        Node::Value { child, .. } => {
            let size = human_size(child.value.len());
            match child.kind {
                ValueKind::Object => format!("объект, {} полей, {size}", v.container(child.value.start).child_count),
                ValueKind::Array => format!("массив, {} эл., {size}", v.container(child.value.start).child_count),
                ValueKind::String => format!("строка, {size}"),
                ValueKind::Number => "число".into(),
                ValueKind::Bool => "логическое".into(),
                ValueKind::Null => "null".into(),
                ValueKind::Invalid => "ошибка".into(),
            }
        }
    }
}

fn node_path(doc: &Document, n: &Node) -> String {
    let v = doc.view();
    match n {
        Node::Value { child, .. } => {
            let loc = v.locate(child.value.start);
            v.path_string(&loc.path)
        }
        Node::Group { container, from, to } => {
            let base = if container.kind == jview_core::CKind::Document {
                "$".to_string()
            } else {
                v.path_string(&v.locate(container.start).path)
            };
            format!("{base}[{from}…{}]", to - 1)
        }
    }
}

unsafe fn on_selchanged(a: &App) {
    unsafe {
        let Some(doc) = a.doc() else { return };
        let Some(n) = selected_node(a) else { return };
        let text = crlf(&node_value_text(&doc, &n));
        set_text(a.value.get(), &text);
        a.set_status(0, &node_path(&doc, &n));
        a.set_status(1, &describe(&doc, &n));
    }
}

/// N-й ребёнок элемента дерева (раскрывая родителя при необходимости).
unsafe fn nth_child(a: &App, parent: isize, n: usize) -> Option<isize> {
    unsafe {
        let tree = a.tree.get();
        if parent != TVI_ROOT {
            send(tree, TVM_EXPAND, TVE_EXPAND as usize, parent);
        }
        let mut it = send(tree, TVM_GETNEXTITEM, if parent == TVI_ROOT { TVGN_ROOT } else { TVGN_CHILD } as usize, if parent == TVI_ROOT { 0 } else { parent });
        for _ in 0..n {
            if it == 0 {
                return None;
            }
            it = send(tree, TVM_GETNEXTITEM, TVGN_NEXT as usize, it);
        }
        if it == 0 { None } else { Some(it) }
    }
}

/// Раскрыть дерево до узла, содержащего смещение `off`, и выделить его.
unsafe fn reveal(a: &App, off: u64) {
    unsafe {
        let Some(doc) = a.doc() else { return };
        let v = doc.view();
        let loc = v.locate(off);
        let mut parent = TVI_ROOT;
        let mut count = v.root().child_count;
        for step in &loc.path {
            for p in outline::positions_for_index(count, step.index) {
                match nth_child(a, parent, p) {
                    Some(it) => parent = it,
                    None => return,
                }
            }
            if outline::is_container(step.kind) {
                count = v.container(step.value.start).child_count;
            }
        }
        if parent != TVI_ROOT {
            send(a.tree.get(), TVM_SELECTITEM, TVGN_CARET as usize, parent);
            send(a.tree.get(), TVM_ENSUREVISIBLE, 0, parent);
        }
    }
}

// ---------- буфер обмена ----------
unsafe fn set_clipboard(a: &App, text: &str) {
    unsafe {
        let w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        if OpenClipboard(a.hwnd.get()) == 0 {
            return;
        }
        EmptyClipboard();
        let h = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
        if !h.is_null() {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                GlobalUnlock(h);
                SetClipboardData(CF_UNICODETEXT as u32, h);
            }
        }
        CloseClipboard();
    }
}

unsafe fn copy_cmd(a: &App, what: u16) {
    unsafe {
        let focus = GetFocus();
        if what == CMD_COPY_VALUE && (focus == a.search.get() || focus == a.value.get()) {
            send(focus, WM_COPY, 0, 0);
            return;
        }
        let Some(doc) = a.doc() else { return };
        let Some(n) = selected_node(a) else { return };
        let v = doc.view();
        let text = match (what, &n) {
            (CMD_COPY_PATH, _) => node_path(&doc, &n),
            (CMD_COPY_KEY, Node::Value { child, .. }) => v.key_text(child).unwrap_or_else(|| child.index.to_string()),
            (_, Node::Value { child, .. }) => match child.kind {
                ValueKind::String => v.string_value(child.value, usize::MAX).0,
                _ => {
                    let raw = v.raw(child.value);
                    if raw.len() > (256 << 20) {
                        message(a, "Значение больше 256 МБ — слишком велико для буфера обмена.", MB_ICONWARNING);
                        return;
                    }
                    String::from_utf8_lossy(raw).into_owned()
                }
            },
            _ => return,
        };
        set_clipboard(a, &text);
        a.set_status(1, "Скопировано");
    }
}

unsafe fn tree_context_menu(a: &App) {
    unsafe {
        let mut pt: POINT = std::mem::zeroed();
        GetCursorPos(&mut pt);
        let mut cpt = pt;
        ScreenToClient(a.tree.get(), &mut cpt);
        let mut ht: TVHITTESTINFO = std::mem::zeroed();
        ht.pt = cpt;
        let item = send(a.tree.get(), TVM_HITTEST, 0, &mut ht as *mut _ as isize);
        if item != 0 {
            send(a.tree.get(), TVM_SELECTITEM, TVGN_CARET as usize, item);
        }
        let m = CreatePopupMenu();
        for (id, t) in [(CMD_COPY_VALUE, "Копировать значение"), (CMD_COPY_PATH, "Копировать путь"), (CMD_COPY_KEY, "Копировать ключ")] {
            let w = wide(t);
            AppendMenuW(m, MF_STRING, id as usize, w.as_ptr());
        }
        TrackPopupMenu(m, TPM_RIGHTBUTTON, pt.x, pt.y, 0, a.hwnd.get(), std::ptr::null());
        DestroyMenu(m);
    }
}

// ---------- поиск ----------
fn stop_search(a: &App) {
    if let Some(c) = a.search_cancel.borrow_mut().take() {
        c.store(true, Ordering::Relaxed);
    }
    unsafe { EnableWindow(a.btn_stop.get(), 0) };
}

fn start_search(a: &Rc<App>) {
    let Some(doc) = a.doc() else { return };
    let pattern = unsafe { get_text(a.search.get()) };
    if pattern.is_empty() {
        return;
    }
    let scope = match unsafe { send(a.scope.get(), CB_GETCURSEL, 0, 0) } {
        1 => Scope::Keys,
        2 => Scope::Values,
        _ => Scope::All,
    };
    let opts = unsafe {
        SearchOptions {
            pattern,
            regex: checked(a.chk_regex.get()),
            case_sensitive: checked(a.chk_case.get()),
            whole_word: checked(a.chk_word.get()),
            scope,
            max_results: MAX_HITS,
        }
    };
    if let Err(e) = search::build_regex(&opts) {
        message(a, &format!("Ошибка в запросе:\n{e}"), MB_ICONWARNING);
        return;
    }
    stop_search(a);
    a.hits.lock().unwrap().clear();
    a.hit_cache.borrow_mut().clear();
    *a.search_end.lock().unwrap() = None;
    unsafe { send(a.results.get(), LVM_SETITEMCOUNT, 0, 0) };
    a.show_results.set(true);
    unsafe {
        layout(a);
        EnableWindow(a.btn_stop.get(), 1);
    }
    let gen_ = a.search_gen.get() + 1;
    a.search_gen.set(gen_);
    let cancel = Arc::new(AtomicBool::new(false));
    *a.search_cancel.borrow_mut() = Some(cancel.clone());
    let hits = a.hits.clone();
    let progress = a.search_progress.clone();
    let end_slot = a.search_end.clone();
    let hwnd = a.hwnd.get() as isize;
    a.set_status(2, "Поиск…");
    std::thread::spawn(move || {
        let v = doc.view();
        let mut first = true;
        let end = search::search(
            &v,
            &opts,
            0,
            &mut |d, t| {
                *progress.lock().unwrap() = (d, t);
                unsafe { PostMessageW(hwnd as HWND, WM_SEARCH_UPDATE, gen_, 0) };
                !cancel.load(Ordering::Relaxed)
            },
            &mut |h| {
                hits.lock().unwrap().push(h);
                if first {
                    first = false;
                    unsafe { PostMessageW(hwnd as HWND, WM_SEARCH_UPDATE, gen_, 0) };
                }
            },
        );
        *end_slot.lock().unwrap() = Some(end.unwrap_or(SearchEnd::Cancelled));
        unsafe { PostMessageW(hwnd as HWND, WM_SEARCH_DONE, gen_, 0) };
    });
}

fn on_search_update(a: &App, done: bool) {
    let n = a.hits.lock().unwrap().len();
    unsafe { send(a.results.get(), LVM_SETITEMCOUNT, n, (LVSICF_NOINVALIDATEALL | LVSICF_NOSCROLL) as isize) };
    let (d, t) = *a.search_progress.lock().unwrap();
    if done {
        unsafe { EnableWindow(a.btn_stop.get(), 0) };
        *a.search_cancel.borrow_mut() = None;
        let end = *a.search_end.lock().unwrap();
        let tail = match end {
            Some(SearchEnd::Limit(_)) => format!(" (показаны первые {MAX_HITS})"),
            Some(SearchEnd::Cancelled) => " (остановлено)".into(),
            _ => String::new(),
        };
        a.set_status(2, &format!("Найдено: {n}{tail}"));
        if n > 0 && unsafe { send(a.results.get(), LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize) } < 0 {
            select_result(a, 0);
        }
    } else {
        let pct = if t > 0 { d * 100 / t } else { 0 };
        a.set_status(2, &format!("Поиск… {pct}%, найдено {n}"));
    }
}

fn hit_texts(a: &App, i: usize) -> Option<(*mut u16, *mut u16)> {
    let doc = a.doc()?;
    let mut cache = a.hit_cache.borrow_mut();
    if !cache.contains_key(&i) {
        let hit = a.hits.lock().unwrap().get(i).cloned()?;
        let v = doc.view();
        let loc = hit.location.clone().unwrap_or_else(|| v.locate(hit.offset));
        let path = v.path_string(&loc.path);
        let preview = match (loc.place, loc.path.last()) {
            (HitPlace::Key, Some(ch)) => format!("{}: {}", v.key_text(ch).unwrap_or_default(), v.preview(ch, 150)),
            (_, Some(ch)) => v.preview(ch, 150),
            _ => String::new(),
        };
        if cache.len() > 20_000 {
            cache.clear();
        }
        cache.insert(i, (wide(&path), wide(&preview.replace(['\r', '\n'], " "))));
    }
    let e = cache.get_mut(&i)?;
    Some((e.0.as_mut_ptr(), e.1.as_mut_ptr()))
}

fn select_result(a: &App, i: usize) {
    unsafe {
        let mut it: LVITEMW = std::mem::zeroed();
        it.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
        send(a.results.get(), LVM_SETITEMSTATE, usize::MAX, &it as *const _ as isize);
        it.state = LVIS_SELECTED | LVIS_FOCUSED;
        send(a.results.get(), LVM_SETITEMSTATE, i, &it as *const _ as isize);
        send(a.results.get(), LVM_ENSUREVISIBLE, i, 0);
    }
}

fn step_result(a: &App, delta: isize) {
    let n = a.hits.lock().unwrap().len() as isize;
    if n == 0 {
        return;
    }
    let cur = unsafe { send(a.results.get(), LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize) };
    let next = if cur < 0 { 0 } else { (cur + delta).rem_euclid(n) };
    select_result(a, next as usize);
}

// ---------- оконная процедура ----------
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let Some(a) = app() else { return DefWindowProcW(hwnd, msg, wp, lp) };
        if a.hwnd.get().is_null() || hwnd != a.hwnd.get() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        match msg {
            WM_SIZE => {
                layout(&a);
                0
            }
            WM_SETCURSOR => {
                if loword(lp) as u32 == HTCLIENT {
                    let mut pt: POINT = std::mem::zeroed();
                    GetCursorPos(&mut pt);
                    ScreenToClient(hwnd, &mut pt);
                    match splitter_at(&a, pt.x, pt.y) {
                        1 => {
                            SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_SIZEWE));
                            return 1;
                        }
                        2 => {
                            SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_SIZENS));
                            return 1;
                        }
                        _ => {}
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_LBUTTONDOWN => {
                let d = splitter_at(&a, loword(lp), hiword(lp));
                if d != 0 {
                    a.drag.set(d);
                    SetCapture(hwnd);
                }
                0
            }
            WM_MOUSEMOVE => {
                match a.drag.get() {
                    1 => {
                        a.split_x.set(loword(lp));
                        layout(&a);
                    }
                    2 => {
                        let mut rc: RECT = std::mem::zeroed();
                        GetClientRect(hwnd, &mut rc);
                        let mut sr: RECT = std::mem::zeroed();
                        GetWindowRect(a.status.get(), &mut sr);
                        a.results_h.set(rc.bottom - (sr.bottom - sr.top) - hiword(lp));
                        layout(&a);
                    }
                    _ => {}
                }
                0
            }
            WM_LBUTTONUP => {
                if a.drag.get() != 0 {
                    a.drag.set(0);
                    ReleaseCapture();
                }
                0
            }
            WM_DROPFILES => {
                let hdrop = wp as HDROP;
                let mut buf = vec![0u16; 32768];
                if DragQueryFileW(hdrop, 0, buf.as_mut_ptr(), buf.len() as u32) > 0 {
                    open_path(&a, PathBuf::from(from_wide(&buf)));
                }
                DragFinish(hdrop);
                0
            }
            WM_COMMAND => {
                let id = (wp & 0xFFFF) as u16;
                let notify = ((wp >> 16) & 0xFFFF) as u32;
                match id {
                    CMD_OPEN => {
                        if let Some(p) = choose_file(&a) {
                            open_path(&a, p);
                        }
                    }
                    CMD_REOPEN => {
                        let p = a.path.borrow().clone();
                        if let Some(p) = p {
                            open_path(&a, p);
                        }
                    }
                    CMD_EXIT => {
                        DestroyWindow(hwnd);
                    }
                    CMD_COPY_VALUE | CMD_COPY_PATH | CMD_COPY_KEY => copy_cmd(&a, id),
                    CMD_FIND => {
                        SetFocus(a.search.get());
                        send(a.search.get(), EM_SETSEL, 0, -1);
                    }
                    CMD_NEXT => step_result(&a, 1),
                    CMD_PREV => step_result(&a, -1),
                    CMD_GOTO_ERROR => {
                        let off = a.doc().and_then(|d| d.index.error.as_ref().map(|e| e.offset));
                        match off {
                            Some(o) => {
                                reveal(&a, o.saturating_sub(1));
                                SetFocus(a.tree.get());
                            }
                            None => message(&a, "В файле нет ошибок.", MB_ICONINFORMATION),
                        }
                    }
                    CMD_WRAP => {
                        a.wrap.set(!a.wrap.get());
                        create_value_edit(&a);
                        layout(&a);
                        update_enc_menu(&a);
                    }
                    CMD_ABOUT => message(
                        &a,
                        "JView — просмотрщик огромных JSON-файлов.\n\nДерево, поиск, кодировки, файлы в несколько гигабайт.\nCtrl+O — открыть, Ctrl+F — поиск, F3 — следующее совпадение.",
                        MB_ICONINFORMATION,
                    ),
                    CMD_ENC_AUTO => {
                        *a.enc_override.borrow_mut() = None;
                        update_enc_menu(&a);
                        let p = a.path.borrow().clone();
                        if let Some(p) = p {
                            open_path(&a, p);
                        }
                    }
                    _ if (CMD_ENC_BASE..CMD_ENC_BASE + COMMON_LABELS.len() as u16).contains(&id) => {
                        *a.enc_override.borrow_mut() = Some(COMMON_LABELS[(id - CMD_ENC_BASE) as usize].to_string());
                        update_enc_menu(&a);
                        let p = a.path.borrow().clone();
                        if let Some(p) = p {
                            open_path(&a, p);
                        }
                    }
                    _ if (CMD_RECENT_BASE..CMD_RECENT_BASE + MAX_RECENT as u16).contains(&id) => {
                        let p = a.recent.borrow().get((id - CMD_RECENT_BASE) as usize).cloned();
                        if let Some(p) = p {
                            open_path(&a, p);
                        }
                    }
                    x if x == ID_FIND as u16 && notify == BN_CLICKED => start_search(&a),
                    x if x == ID_STOP as u16 && notify == BN_CLICKED => stop_search(&a),
                    _ => return DefWindowProcW(hwnd, msg, wp, lp),
                }
                0
            }
            WM_NOTIFY => {
                let hdr = &*(lp as *const NMHDR);
                if hdr.hwndFrom == a.tree.get() {
                    match hdr.code {
                        TVN_ITEMEXPANDINGW => on_expanding(&a, &*(lp as *const NMTREEVIEWW)),
                        TVN_SELCHANGEDW => on_selchanged(&a),
                        NM_RCLICK => {
                            tree_context_menu(&a);
                            return 1;
                        }
                        _ => {}
                    }
                } else if hdr.hwndFrom == a.results.get() {
                    match hdr.code {
                        LVN_GETDISPINFOW => {
                            let di = &mut *(lp as *mut NMLVDISPINFOW);
                            if di.item.mask & LVIF_TEXT != 0 {
                                if let Some((p, v)) = hit_texts(&a, di.item.iItem as usize) {
                                    di.item.pszText = if di.item.iSubItem == 0 { p } else { v };
                                }
                            }
                        }
                        LVN_ITEMCHANGED => {
                            let nm = &*(lp as *const NMLISTVIEW);
                            if nm.iItem >= 0 && nm.uChanged & LVIF_STATE != 0 && nm.uNewState & LVIS_SELECTED != 0 && nm.uOldState & LVIS_SELECTED == 0 {
                                let off = a.hits.lock().unwrap().get(nm.iItem as usize).map(|h| h.offset);
                                if let Some(o) = off {
                                    reveal(&a, o);
                                }
                            }
                        }
                        LVN_ITEMACTIVATE | NM_DBLCLK => {
                            SetFocus(a.tree.get());
                        }
                        _ => {}
                    }
                }
                0
            }
            WM_OPEN_PROGRESS => {
                let phase = ["Проверка кодировки", "Перекодирование", "Индексация"][wp.min(2)];
                a.set_status(0, &format!("{phase}… {}%", lp / 10));
                0
            }
            WM_OPEN_DONE => {
                on_open_done(&a);
                0
            }
            WM_SEARCH_UPDATE | WM_SEARCH_DONE => {
                if wp == a.search_gen.get() {
                    on_search_update(&a, msg == WM_SEARCH_DONE);
                }
                0
            }
            WM_DESTROY => {
                stop_search(&a);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
