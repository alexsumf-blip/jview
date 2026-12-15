//! Окно JView на чистом Win32 (работает на Windows 7–11).
#![allow(clippy::missing_safety_doc)]

use crate::theme::{self, dark};

mod tablewin;
mod tabs;
mod editing;
mod helpwin;
mod replacing;
mod inputbox;
mod fetching;
mod updates;
use jview_core::i18n::{self, Lang};
use jview_core::outline::{self, human_size, Node};
use jview_core::tr;
use jview_core::encoding::COMMON_LABELS;
use jview_core::diff::{self, Diff, DiffKind, DiffResult};
use jview_core::validate;
use jview_core::export::{self, ExportMode};
use jview_core::nav::{self, Bookmarks, History};
use jview_core::{search, Document, HitPlace, OpenError, OpenOptions, Phase, Scope, SearchEnd, SearchOptions};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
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
const ID_START: i32 = 111;
const ID_REPLACE: i32 = 112;
const ID_REPLACE_ALL: i32 = 113;

const CMD_OPEN: u16 = 1001;
const CMD_REOPEN: u16 = 1002;
const CMD_EXIT: u16 = 1003;
const CMD_OPEN_URL: u16 = 1004;
const CMD_PASTE: u16 = 1005;
const CMD_ASSOC_BASE: u16 = 1400;
const CMD_ASSOC_SETTINGS: u16 = 1420;
const CMD_ASSOC_ALL: u16 = 1421;
const CMD_ASSOC_MENU: u16 = 1422;
const CMD_ASSOC_REMOVE: u16 = 1423;
const CMD_COPY_VALUE: u16 = 1010;
const CMD_COPY_PATH: u16 = 1011;
const CMD_COPY_KEY: u16 = 1012;
const CMD_GOTO_ERROR: u16 = 1013;
const CMD_PROBLEMS: u16 = 1016;
const CMD_FIND: u16 = 1020;
const CMD_REPLACE: u16 = 1025;
const CMD_NEXT: u16 = 1021;
const CMD_PREV: u16 = 1022;
const CMD_WRAP: u16 = 1023;
const CMD_DECODE_UNICODE: u16 = 1024;
const CMD_ABOUT: u16 = 1030;
const CMD_HELP: u16 = 1035;
const CMD_UPDATES: u16 = 1036;
const CMD_UPDATES_AUTO: u16 = 1037;
const CMD_DIFF: u16 = 1031;
const CMD_VALIDATE: u16 = 1090;
const CMD_REVALIDATE: u16 = 1091;
const CMD_MAKE_SCHEMA: u16 = 1092;
const CMD_WATCH: u16 = 1080;
const CMD_SAVE_DOC: u16 = 1040;
const CMD_SAVE_NODE: u16 = 1041;
const CMD_STATS: u16 = 1050;
const CMD_BM_TOGGLE: u16 = 1060;
const CMD_BACK: u16 = 1061;
const CMD_FORWARD: u16 = 1062;
const CMD_BM_CLEAR: u16 = 1063;
const CMD_BM_BASE: u16 = 1500;
const CMD_TABLE: u16 = 1070;
const CMD_TAB_NEW: u16 = 1600;
const CMD_TAB_CLOSE: u16 = 1601;
const CMD_TAB_NEXT: u16 = 1602;
const CMD_TAB_PREV: u16 = 1603;
const CMD_EDIT_MODE: u16 = 1700;
const CMD_EDIT_VALUE: u16 = 1701;
const CMD_EDIT_RENAME: u16 = 1702;
const CMD_EDIT_DELETE: u16 = 1703;
const CMD_EDIT_UNDO: u16 = 1704;
/// Свернуть всё (уровень 0) и развернуть до уровня 1…9.
const CMD_LEVEL_BASE: u16 = 1710;
const LEVEL_MAX: u16 = 9;
/// Сколько узлов дерева можно добавить при «развернуть до уровня».
const LEVEL_NODE_LIMIT: usize = 50_000;
const CMD_ENC_AUTO: u16 = 1100;
const CMD_ENC_BASE: u16 = 1101;
const CMD_RECENT_BASE: u16 = 1200;
const CMD_LANG_AUTO: u16 = 1300;
const CMD_LANG_BASE: u16 = 1301;
const CMD_THEME_AUTO: u16 = 1310;
const CMD_THEME_LIGHT: u16 = 1311;
const CMD_THEME_DARK: u16 = 1312;
const MAX_RECENT: usize = 10;

const WM_OPEN_PROGRESS: u32 = WM_APP + 1;
const WM_OPEN_DONE: u32 = WM_APP + 2;
const WM_SEARCH_UPDATE: u32 = WM_APP + 3;
const WM_SEARCH_DONE: u32 = WM_APP + 4;
const WM_DIFF_PROGRESS: u32 = WM_APP + 11;
const WM_DIFF_DONE: u32 = WM_APP + 12;
const WM_VALIDATE_PROGRESS: u32 = WM_APP + 13;
const WM_VALIDATE_DONE: u32 = WM_APP + 14;
const WM_SCHEMA_PROGRESS: u32 = WM_APP + 15;
const WM_SCHEMA_DONE: u32 = WM_APP + 16;
const TIMER_WATCH: usize = 1;
const WM_SAVE_PROGRESS: u32 = WM_APP + 5;
const WM_SAVE_DONE: u32 = WM_APP + 6;
const WM_STATS_PROGRESS: u32 = WM_APP + 7;
const WM_STATS_DONE: u32 = WM_APP + 8;
const WM_EDIT_PROGRESS: u32 = WM_APP + 17;
const WM_EDIT_DONE: u32 = WM_APP + 18;
const WM_REPLACE_PROGRESS: u32 = WM_APP + 19;
const WM_REPLACE_DONE: u32 = WM_APP + 20;
const WM_DOWNLOAD_PROGRESS: u32 = WM_APP + 23;
const WM_DOWNLOAD_DONE: u32 = WM_APP + 24;
const WM_UPDATE_DONE: u32 = WM_APP + 25;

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
    result: Option<Result<Document, OpenError>>,
}

#[derive(Clone, Copy, PartialEq)]
enum AfterOpen {
    Nothing,
    Restore(u64),
    End,
}

/// Результат сравнения: показывается в нижнем списке вместо результатов поиска.
struct DiffView {
    right: Arc<Document>,
    right_name: String,
    diffs: Vec<Diff>,
}

type DiffJob = Arc<Mutex<Option<Result<(Document, DiffResult), String>>>>;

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
    /// Строка замены (Ctrl+H): поле «Заменить на» и кнопка «Заменить всё».
    replace_edit: Cell<HWND>,
    btn_replace: Cell<HWND>,
    show_replace: Cell<bool>,
    replace_job: replacing::Job,
    /// Загрузка по адресу (URL).
    downloading: Cell<bool>,
    download_cancel: Arc<AtomicBool>,
    download_job: fetching::Job,
    /// Проверка обновлений.
    update_running: Cell<bool>,
    update_job: updates::Job,
    font: Cell<HFONT>,
    mono: Cell<HFONT>,
    dpi: Cell<i32>,
    menu_recent: Cell<HMENU>,
    menu_enc: Cell<HMENU>,
    menu_view: Cell<HMENU>,
    menu_help: Cell<HMENU>,
    menu_lang: Cell<HMENU>,
    menu_assoc: Cell<HMENU>,
    menu_theme: Cell<HMENU>,
    wrap: Cell<bool>,
    /// Следить за файлом: при изменении открывать заново и переходить к концу (tail -f).
    watch: Cell<bool>,
    /// Что сделать после открытия: восстановить выделение или перейти к концу.
    after_open: Cell<AfterOpen>,
    /// Уже сказали в строке состояния, что файл изменился.
    change_noted: Cell<bool>,
    /// Когда закончилось последнее открытие и сколько оно длилось (чтобы большой
    /// постоянно растущий файл не переоткрывался без остановки).
    open_started: Cell<Option<std::time::Instant>>,
    reload_after: Cell<Option<std::time::Instant>>,

    doc: RefCell<Option<Arc<Document>>>,
    nodes: RefCell<Vec<Node>>,
    path: RefCell<Option<PathBuf>>,
    enc_override: RefCell<Option<String>>,
    /// Какой файл открыть из ZIP (выбран пользователем).
    zip_entry: RefCell<Option<String>>,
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

    settings: RefCell<Settings>,
    dark: Cell<bool>,
    br_bg: Cell<HBRUSH>,
    br_panel: Cell<HBRUSH>,
    br_hot: Cell<HBRUSH>,
    status_texts: RefCell<Vec<String>>,
    /// Полоска прогресса в части строки состояния (в тысячных), рядом с процентами.
    status_progress: RefCell<Vec<Option<u32>>>,

    diff: RefCell<Option<DiffView>>,
    diff_job: DiffJob,
    /// Проверка по схеме: найденные проблемы (показываются в нижнем списке).
    problems: RefCell<Option<Vec<validate::Problem>>>,
    /// Создание схемы: результат фоновой работы (путь сохранённой схемы).
    schema_job: Arc<Mutex<Option<Result<PathBuf, String>>>>,
    validate_job: Arc<Mutex<Option<Result<validate::Report, String>>>>,
    schema_path: RefCell<Option<PathBuf>>,
    diff_cancel: RefCell<Option<Arc<AtomicBool>>>,
    diff_path: RefCell<PathBuf>,
    /// Идёт сохранение в файл; результат фоновой записи.
    saving: Cell<bool>,
    save_result: Arc<Mutex<Option<(PathBuf, Result<bool, String>)>>>,
    /// Статистика: идёт подсчёт; результат (для какого документа, текст отчёта).
    stats_running: Cell<bool>,
    stats_result: Arc<Mutex<Option<(usize, Option<String>)>>>,
    /// История переходов по узлам и закладки (все файлы).
    history: RefCell<History>,
    bookmarks: RefCell<Bookmarks>,
    menu_marks: Cell<HMENU>,
    /// Вкладки: состояние текущей живёт в полях выше, остальных — в `Tab`.
    tabs: RefCell<Vec<tabs::Tab>>,
    cur_tab: Cell<usize>,
    tabbar: Cell<HWND>,
    /// Стартовый экран: список недавних файлов (виден, когда вкладка пустая).
    start: Cell<HWND>,
    /// Файлы, которые ждут открытия (перетащили несколько сразу).
    pending_open: RefCell<std::collections::VecDeque<PathBuf>>,
    /// Режим редактирования (по умолчанию выключен) и что правится сейчас.
    editing: Cell<bool>,
    edit_session: RefCell<editing::Session>,
    edit_job: editing::Job,
    /// Отмена правок: (файл, обратная правка).
    undo: RefCell<Vec<(PathBuf, jview_core::edit::Patch)>>,
    menu_edit: Cell<HMENU>,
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
        self.set_status_ex(part, text, None);
    }

    /// Текст с процентами и полоской прогресса рядом (`permille` — 0…1000).
    fn set_progress(&self, part: usize, text: &str, permille: usize) {
        self.set_status_ex(part, text, Some(permille.min(1000) as u32));
    }

    fn set_status_ex(&self, part: usize, text: &str, permille: Option<u32>) {
        if let Some(t) = self.status_texts.borrow_mut().get_mut(part) {
            *t = text.to_string();
        }
        if let Some(p) = self.status_progress.borrow_mut().get_mut(part) {
            *p = permille;
        }
        unsafe { send(self.status.get(), SB_SETTEXTW, part | SBT_OWNERDRAW as usize, part as isize) };
    }
}

// ---------- запуск ----------
/// При аварии: причина — в %APPDATA%\JView\crash.txt и в окне сообщения.
fn install_crash_report() {
    std::panic::set_hook(Box::new(|info| {
        let text = format!("JView {}\n{info}\n\n{}", jview_core::version(), std::backtrace::Backtrace::force_capture());
        if let Some(d) = std::env::var_os("APPDATA") {
            let dir = PathBuf::from(d).join("JView");
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("crash.txt"), &text);
        }
        if std::env::var_os("JVIEW_NO_CRASH_DIALOG").is_none() {
            let t = wide(&format!("{info}\n\n%APPDATA%\\JView\\crash.txt"));
            let c = wide("JView");
            unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), MB_OK | MB_ICONERROR) };
        }
    }));
}

/// Аварии уровня системы (обращение по неверному адресу и т.п.) — тоже в crash.txt.
unsafe extern "system" fn crash_veh(info: *mut windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    use std::sync::atomic::AtomicBool;
    static ONCE: AtomicBool = AtomicBool::new(false);
    unsafe {
        let rec = &*(*info).ExceptionRecord;
        let code = rec.ExceptionCode as u32;
        let fatal = matches!(code, 0xC0000005 | 0xC000001D | 0xC0000094 | 0xC00000FD | 0xC0000096);
        if fatal && !ONCE.swap(true, Ordering::SeqCst) {
            let base = GetModuleHandleW(std::ptr::null()) as usize;
            let addr = rec.ExceptionAddress as usize;
            let text = format!(
                "JView {}\nexception 0x{code:08X} at 0x{addr:X} (JView.exe+0x{:X}), data 0x{:X}\n\n{}",
                jview_core::version(),
                addr.wrapping_sub(base),
                rec.ExceptionInformation[1],
                std::backtrace::Backtrace::force_capture()
            );
            if let Some(d) = std::env::var_os("APPDATA") {
                let dir = PathBuf::from(d).join("JView");
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(dir.join("crash.txt"), text);
            }
        }
    }
    0 // продолжить обычную обработку
}

pub fn run() {
    install_crash_report();
    // JView.exe --register — зарегистрировать для JSON-файлов без окна (для установки)
    if std::env::args().nth(1).as_deref() == Some("--register") {
        i18n::set_lang(effective_lang(&load_settings()));
        // JView.exe --register [.json .xml ...] — по умолчанию все расширения JSON
        let (dj, dx) = assoc_descriptions();
        let args: Vec<String> = std::env::args().skip(2).collect();
        let exts: Vec<&str> = if args.is_empty() { crate::assoc::JSON_EXTENSIONS.to_vec() } else { args.iter().map(|s| s.as_str()).collect() };
        let ok = exts.iter().all(|e| crate::assoc::register(e, theme::windows_build(), &dj, &dx).is_ok());
        std::process::exit(if ok { 0 } else { 1 });
    }
    // JView.exe --context-menu — добавить «Открыть в JView» в меню Проводника; --unregister — убрать всё
    match std::env::args().nth(1).as_deref() {
        Some("--context-menu") => {
            i18n::set_lang(effective_lang(&load_settings()));
            std::process::exit(if crate::assoc::add_context_menu(&context_menu_title()).is_ok() { 0 } else { 1 });
        }
        Some("--unregister") => {
            crate::assoc::unregister_all();
            std::process::exit(0);
        }
        _ => {}
    }
    unsafe { windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler(1, Some(crash_veh)) };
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
            hIcon: app_icon(hinst, SM_CXICON, SM_CYICON),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: app_icon(hinst, SM_CXSMICON, SM_CYSMICON),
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
            replace_edit: Cell::new(std::ptr::null_mut()),
            btn_replace: Cell::new(std::ptr::null_mut()),
            show_replace: Cell::new(false),
            replace_job: Arc::new(Mutex::new(None)),
            downloading: Cell::new(false),
            download_cancel: Arc::new(AtomicBool::new(false)),
            download_job: Arc::new(Mutex::new(None)),
            update_running: Cell::new(false),
            update_job: Arc::new(Mutex::new(None)),
            font: Cell::new(std::ptr::null_mut()),
            mono: Cell::new(std::ptr::null_mut()),
            dpi: Cell::new(if dpi > 0 { dpi } else { 96 }),
            menu_recent: Cell::new(std::ptr::null_mut()),
            menu_enc: Cell::new(std::ptr::null_mut()),
            menu_view: Cell::new(std::ptr::null_mut()),
            menu_help: Cell::new(std::ptr::null_mut()),
            menu_lang: Cell::new(std::ptr::null_mut()),
            menu_assoc: Cell::new(std::ptr::null_mut()),
            menu_theme: Cell::new(std::ptr::null_mut()),
            wrap: Cell::new(false),
            watch: Cell::new(false),
            after_open: Cell::new(AfterOpen::Nothing),
            change_noted: Cell::new(false),
            open_started: Cell::new(None),
            reload_after: Cell::new(None),
            doc: RefCell::new(None),
            nodes: RefCell::new(Vec::new()),
            path: RefCell::new(None),
            enc_override: RefCell::new(None),
            zip_entry: RefCell::new(None),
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
            diff: RefCell::new(None),
            diff_job: Arc::new(Mutex::new(None)),
            problems: RefCell::new(None),
            schema_job: Arc::new(Mutex::new(None)),
            validate_job: Arc::new(Mutex::new(None)),
            schema_path: RefCell::new(None),
            diff_cancel: RefCell::new(None),
            diff_path: RefCell::new(PathBuf::new()),
            settings: RefCell::new(load_settings()),
            dark: Cell::new(false),
            br_bg: Cell::new(std::ptr::null_mut()),
            br_panel: Cell::new(std::ptr::null_mut()),
            br_hot: Cell::new(std::ptr::null_mut()),
            status_texts: RefCell::new(vec![String::new(); 5]),
            status_progress: RefCell::new(vec![None; 5]),
            saving: Cell::new(false),
            save_result: Arc::new(Mutex::new(None)),
            stats_running: Cell::new(false),
            stats_result: Arc::new(Mutex::new(None)),
            history: RefCell::new(History::new()),
            bookmarks: RefCell::new(load_bookmarks()),
            menu_marks: Cell::new(std::ptr::null_mut()),
            tabs: RefCell::new(tabs::initial()),
            cur_tab: Cell::new(0),
            tabbar: Cell::new(std::ptr::null_mut()),
            start: Cell::new(std::ptr::null_mut()),
            pending_open: RefCell::new(std::collections::VecDeque::new()),
            editing: Cell::new(false),
            edit_session: RefCell::new(Default::default()),
            edit_job: Arc::new(Mutex::new(None)),
            undo: RefCell::new(Vec::new()),
            menu_edit: Cell::new(std::ptr::null_mut()),
        });
        i18n::set_lang(effective_lang(&a.settings.borrow()));
        {
            // JView.exe перенесли в другую папку — обновить пути в реестре
            let (dj, dx) = assoc_descriptions();
            crate::assoc::refresh(&dj, &dx, &context_menu_title());
        }
        a.split_x.set(a.s(420));
        a.results_h.set(a.s(200));
        APP.with(|x| *x.borrow_mut() = Some(a.clone()));

        let title = wide(&format!("JView {}", jview_core::version()));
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
        SetTimer(hwnd, TIMER_WATCH, 1000, None);
        apply_theme(&a);
        layout(&a);
        ShowWindow(hwnd, SW_SHOWDEFAULT);
        UpdateWindow(hwnd);

        a.set_status(0, &open_hint());
        // JView.exe a.json b.xml — каждый файл в своей вкладке
        for p in std::env::args_os().skip(1) {
            tabs::open_in_tab(&a, PathBuf::from(p));
        }
        if a.doc().is_none() && !a.opening.get() {
            SetFocus(a.start.get());
        }
        updates::startup(&a);

        let accels = [
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'O' as u16, cmd: CMD_OPEN },
            ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'O' as u16, cmd: CMD_OPEN_URL },
            ACCEL { fVirt: FVIRTKEY, key: VK_F1, cmd: CMD_HELP },
            ACCEL { fVirt: FVIRTKEY, key: VK_F5, cmd: CMD_REOPEN },
            ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'D' as u16, cmd: CMD_DIFF },
            ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'V' as u16, cmd: CMD_VALIDATE },
            ACCEL { fVirt: FVIRTKEY, key: VK_F7, cmd: CMD_REVALIDATE },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'L' as u16, cmd: CMD_WATCH },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'F' as u16, cmd: CMD_FIND },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'H' as u16, cmd: CMD_REPLACE },
            ACCEL { fVirt: FVIRTKEY, key: VK_F3, cmd: CMD_NEXT },
            ACCEL { fVirt: FVIRTKEY | FSHIFT, key: VK_F3, cmd: CMD_PREV },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'C' as u16, cmd: CMD_COPY_VALUE },
            ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'C' as u16, cmd: CMD_COPY_PATH },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'S' as u16, cmd: CMD_SAVE_DOC },
            ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: b'S' as u16, cmd: CMD_SAVE_NODE },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'I' as u16, cmd: CMD_STATS },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'D' as u16, cmd: CMD_BM_TOGGLE },
            ACCEL { fVirt: FVIRTKEY | FALT, key: VK_LEFT, cmd: CMD_BACK },
            ACCEL { fVirt: FVIRTKEY | FALT, key: VK_RIGHT, cmd: CMD_FORWARD },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'T' as u16, cmd: CMD_TABLE },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'N' as u16, cmd: CMD_TAB_NEW },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'0' as u16, cmd: CMD_LEVEL_BASE },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'1' as u16, cmd: CMD_LEVEL_BASE + 1 },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'2' as u16, cmd: CMD_LEVEL_BASE + 2 },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'3' as u16, cmd: CMD_LEVEL_BASE + 3 },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'4' as u16, cmd: CMD_LEVEL_BASE + 4 },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'5' as u16, cmd: CMD_LEVEL_BASE + 5 },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'6' as u16, cmd: CMD_LEVEL_BASE + 6 },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'7' as u16, cmd: CMD_LEVEL_BASE + 7 },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'8' as u16, cmd: CMD_LEVEL_BASE + 8 },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'9' as u16, cmd: CMD_LEVEL_BASE + 9 },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'E' as u16, cmd: CMD_EDIT_MODE },
            ACCEL { fVirt: FVIRTKEY, key: VK_F2, cmd: CMD_EDIT_VALUE },
            ACCEL { fVirt: FVIRTKEY | FSHIFT, key: VK_F2, cmd: CMD_EDIT_RENAME },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: b'W' as u16, cmd: CMD_TAB_CLOSE },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: VK_F4, cmd: CMD_TAB_CLOSE },
            ACCEL { fVirt: FVIRTKEY, key: VK_F4, cmd: CMD_GOTO_ERROR },
            ACCEL { fVirt: FVIRTKEY, key: VK_F8, cmd: CMD_PROBLEMS },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: VK_TAB, cmd: CMD_TAB_NEXT },
            ACCEL { fVirt: FVIRTKEY | FCONTROL | FSHIFT, key: VK_TAB, cmd: CMD_TAB_PREV },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: VK_NEXT, cmd: CMD_TAB_NEXT },
            ACCEL { fVirt: FVIRTKEY | FCONTROL, key: VK_PRIOR, cmd: CMD_TAB_PREV },
        ];
        let haccel = CreateAcceleratorTableW(accels.as_ptr(), accels.len() as i32);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.message == WM_KEYDOWN && msg.hwnd == a.replace_edit.get() {
                if msg.wParam == VK_RETURN as usize {
                    replacing::start(&a);
                    continue;
                }
                if msg.wParam == VK_ESCAPE as usize {
                    replacing::toggle(&a);
                    continue;
                }
            }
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
            // правка в панели значения: Ctrl+Enter — записать, Esc — вернуть
            if msg.message == WM_KEYDOWN && msg.hwnd == a.value.get() && a.editing.get() {
                let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
                if msg.wParam == VK_RETURN as usize && ctrl {
                    editing::apply(&a);
                    continue;
                }
                if msg.wParam == VK_ESCAPE as usize {
                    editing::revert(&a);
                    SetFocus(a.tree.get());
                    continue;
                }
                if msg.wParam == b'A' as usize && ctrl {
                    send(a.value.get(), EM_SETSEL, 0, -1);
                    continue;
                }
            }
            // в дереве при правке: Delete — удалить узел, Ctrl+Z — отменить правку
            if msg.message == WM_KEYDOWN && msg.hwnd == a.tree.get() && a.editing.get() {
                if msg.wParam == VK_DELETE as usize {
                    editing::delete(&a);
                    continue;
                }
                if msg.wParam == b'Z' as usize && GetKeyState(VK_CONTROL as i32) < 0 {
                    editing::undo(&a);
                    continue;
                }
            }
            // Ctrl+V в дереве или на стартовом экране — открыть текст / адрес из буфера обмена
            if msg.message == WM_KEYDOWN
                && msg.wParam == b'V' as usize
                && (msg.hwnd == a.tree.get() || msg.hwnd == a.start.get())
                && GetKeyState(VK_CONTROL as i32) < 0
                && GetKeyState(VK_SHIFT as i32) >= 0
            {
                fetching::paste(&a);
                continue;
            }
            if msg.message == WM_KEYDOWN && msg.hwnd == a.start.get() {
                if msg.wParam == VK_RETURN as usize {
                    let i = send(a.start.get(), LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
                    tabs::start_activate(&a, i as i32);
                    continue;
                }
                if msg.wParam == VK_DELETE as usize {
                    tabs::start_delete(&a);
                    continue;
                }
            }
            if msg.message == WM_KEYDOWN && msg.hwnd == a.results.get() && msg.wParam == VK_RETURN as usize {
                SetFocus(a.tree.get());
                continue;
            }
            if helpwin::help_key(&msg) {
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

/// Иконка из ресурсов exe (ресурс №1) нужного размера.
unsafe fn app_icon(hinst: HINSTANCE, cx: SYSTEM_METRICS_INDEX, cy: SYSTEM_METRICS_INDEX) -> HICON {
    unsafe {
        let h = LoadImageW(hinst, 1 as *const u16, IMAGE_ICON, GetSystemMetrics(cx), GetSystemMetrics(cy), LR_DEFAULTCOLOR);
        if h.is_null() { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) } else { h as HICON }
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
        a.search.set(search);
        let cb = WS_TABSTOP | BS_AUTOCHECKBOX as u32;
        a.chk_case.set(child(a, hinst, 0, WC_BUTTONW, "", cb, ID_CASE));
        a.chk_word.set(child(a, hinst, 0, WC_BUTTONW, "", cb, ID_WORD));
        a.chk_regex.set(child(a, hinst, 0, WC_BUTTONW, "Regex", cb, ID_REGEX));
        let scope = child(a, hinst, 0, WC_COMBOBOXW, "", WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32, ID_SCOPE);
        a.scope.set(scope);
        a.btn_find.set(child(a, hinst, 0, WC_BUTTONW, "", WS_TABSTOP | BS_PUSHBUTTON as u32, ID_FIND));
        let stop = child(a, hinst, 0, WC_BUTTONW, "", WS_TABSTOP | BS_PUSHBUTTON as u32, ID_STOP);
        EnableWindow(stop, 0);
        a.btn_stop.set(stop);
        let rep = child(a, hinst, WS_EX_CLIENTEDGE, WC_EDITW, "", WS_TABSTOP | ES_AUTOHSCROLL as u32, ID_REPLACE);
        ShowWindow(rep, SW_HIDE);
        a.replace_edit.set(rep);
        let brep = child(a, hinst, 0, WC_BUTTONW, "", WS_TABSTOP | BS_PUSHBUTTON as u32, ID_REPLACE_ALL);
        ShowWindow(brep, SW_HIDE);
        a.btn_replace.set(brep);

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
        for (i, w) in [420, 500].iter().enumerate() {
            let mut t = wide("");
            let mut col: LVCOLUMNW = std::mem::zeroed();
            col.mask = LVCF_TEXT | LVCF_WIDTH;
            col.cx = a.s(*w);
            col.pszText = t.as_mut_ptr();
            send(res, LVM_INSERTCOLUMNW, i, &col as *const _ as isize);
        }
        ShowWindow(res, SW_HIDE);
        a.results.set(res);

        a.tabbar.set(tabs::create_bar(a, hinst));
        a.start.set(tabs::create_start(a, hinst));

        let status = child(a, hinst, 0, STATUSCLASSNAMEW, "", SBARS_SIZEGRIP, ID_STATUS);
        a.status.set(status);
        relabel(a);
    }
}

/// Подписи элементов на текущем языке.
unsafe fn relabel(a: &App) {
    unsafe {
        let cue = wide(&tr!("Пошук (Enter)…", "Поиск (Enter)…", "Search (Enter)…"));
        send(a.search.get(), EM_SETCUEBANNER, 1, cue.as_ptr() as isize);
        set_text(a.chk_case.get(), &tr!("Регістр", "Регистр", "Match case"));
        set_text(a.chk_word.get(), &tr!("Слово", "Слово", "Whole word"));
        set_text(a.chk_regex.get(), "Regex");
        set_text(a.btn_find.get(), &tr!("Знайти", "Найти", "Find"));
        set_text(a.btn_stop.get(), &tr!("Стоп", "Стоп", "Stop"));
        set_text(a.btn_replace.get(), &tr!("Замінити все", "Заменить всё", "Replace all"));
        let cue = wide(&tr!(
            "Замінити на (у Regex: $1, $2 — групи; Enter — замінити все)…",
            "Заменить на (в Regex: $1, $2 — группы; Enter — заменить всё)…",
            "Replace with (Regex: $1, $2 are groups; Enter replaces all)…"
        ));
        send(a.replace_edit.get(), EM_SETCUEBANNER, 1, cue.as_ptr() as isize);
        let scope = a.scope.get();
        let sel = send(scope, CB_GETCURSEL, 0, 0).max(0);
        send(scope, CB_RESETCONTENT, 0, 0);
        for s in [
            tr!("Скрізь", "Везде", "Everywhere"),
            tr!("Ключі", "Ключи", "Keys"),
            tr!("Значення", "Значения", "Values"),
            tr!("Запит JSONPath / XPath", "Запрос JSONPath / XPath", "JSONPath / XPath query"),
        ] {
            let w = wide(&s);
            send(scope, CB_ADDSTRING, 0, w.as_ptr() as isize);
        }
        send(scope, CB_SETCURSEL, sel as usize, 0);
        send(scope, CB_SETDROPPEDWIDTH, a.s(230) as usize, 0);
        update_search_cue(a);
        for (i, name) in [tr!("Шлях", "Путь", "Path"), tr!("Значення", "Значение", "Value")].iter().enumerate() {
            let mut t = wide(name);
            let mut col: LVCOLUMNW = std::mem::zeroed();
            col.mask = LVCF_TEXT;
            col.pszText = t.as_mut_ptr();
            send(a.results.get(), LVM_SETCOLUMNW, i, &col as *const _ as isize);
        }
        a.hit_cache.borrow_mut().clear();
        InvalidateRect(a.results.get(), std::ptr::null(), 1);
        tabs::fill_start(a);
        InvalidateRect(a.tabbar.get(), std::ptr::null(), 1);
    }
}

// ---------- программа по умолчанию ----------
fn assoc_descriptions() -> (String, String) {
    (tr!("Файл JSON (JView)", "Файл JSON (JView)", "JSON file (JView)"), tr!("Файл XML (JView)", "Файл XML (JView)", "XML file (JView)"))
}

/// Включить/выключить JView для расширения.
fn toggle_assoc(a: &App, ext: &str) {
    if crate::assoc::is_registered(ext) {
        crate::assoc::unregister(ext);
        unsafe { update_enc_menu(a) };
        return;
    }
    let (dj, dx) = assoc_descriptions();
    let build = theme::windows_build();
    report_assoc(a, ext, build, crate::assoc::register(ext, build, &dj, &dx));
    unsafe { update_enc_menu(a) };
}

/// Включить все расширения сразу (если все уже включены — выключить).
fn assoc_all(a: &App) {
    let exts = crate::assoc::EXTENSIONS;
    if exts.iter().all(|e| crate::assoc::is_registered(e)) {
        for e in exts {
            crate::assoc::unregister(e);
        }
        unsafe { update_enc_menu(a) };
        return;
    }
    let (dj, dx) = assoc_descriptions();
    let build = theme::windows_build();
    let r = exts.iter().try_for_each(|e| crate::assoc::register(e, build, &dj, &dx));
    report_assoc(a, &exts.join(" "), build, r);
    unsafe { update_enc_menu(a) };
}

fn context_menu_title() -> String {
    tr!("Відкрити в JView", "Открыть в JView", "Open in JView")
}

/// Пункт «Открыть в JView» в контекстном меню Проводника (для любых файлов).
fn toggle_context_menu(a: &App) {
    if crate::assoc::has_context_menu() {
        crate::assoc::remove_context_menu();
    } else {
        match crate::assoc::add_context_menu(&context_menu_title()) {
            Ok(()) => message(
                a,
                &if theme::windows_build() >= 22000 {
                    tr!(
                        "Готово: клацніть правою кнопкою на будь-якому файлі → «Показати додаткові параметри» → «Відкрити в JView».",
                        "Готово: щёлкните правой кнопкой по любому файлу → «Показать дополнительные параметры» → «Открыть в JView».",
                        "Done: right-click any file → “Show more options” → “Open in JView”."
                    )
                } else {
                    tr!(
                        "Готово: клацніть правою кнопкою на будь-якому файлі → «Відкрити в JView».",
                        "Готово: щёлкните правой кнопкой по любому файлу → «Открыть в JView».",
                        "Done: right-click any file → “Open in JView”."
                    )
                },
                MB_ICONINFORMATION,
            ),
            Err(e) => message(a, &tr!("Не вдалося додати пункт: {e}", "Не удалось добавить пункт: {e}", "Could not add the menu item: {e}"), MB_ICONERROR),
        }
    }
    unsafe { update_enc_menu(a) };
}

/// Убрать все регистрации JView (типы файлов, «Открыть с помощью», контекстное меню).
fn remove_from_windows(a: &App) {
    let t = wide(&tr!(
        "Прибрати JView з «Відкрити за допомогою», програм за замовчуванням і контекстного меню Провідника?\n\nСам JView.exe і його налаштування залишаться. Так варто зробити перед видаленням програми.",
        "Убрать JView из «Открыть с помощью», приложений по умолчанию и контекстного меню Проводника?\n\nСам JView.exe и его настройки останутся. Так стоит сделать перед удалением программы.",
        "Remove JView from “Open with”, default apps and the Explorer context menu?\n\nJView.exe and its settings stay. Do this before deleting the program."
    ));
    let c = wide("JView");
    if unsafe { MessageBoxW(a.hwnd.get(), t.as_ptr(), c.as_ptr(), MB_YESNO | MB_ICONQUESTION) } == IDYES {
        crate::assoc::unregister_all();
        unsafe { update_enc_menu(a) };
    }
}

/// Сообщить о результате регистрации расширения (или нескольких через пробел).
fn report_assoc(a: &App, ext: &str, build: u32, r: Result<(), String>) {
    match r {
        Ok(()) if build < 9200 => message(
            a,
            &tr!(
                "Готово: файли {ext} тепер відкриваються в JView.\n\nЯкщо перенесете JView.exe в іншу папку — увімкніть ще раз.",
                "Готово: файлы {ext} теперь открываются в JView.\n\nЕсли перенесёте JView.exe в другую папку — включите ещё раз.",
                "Done: {ext} files now open in JView.\n\nIf you move JView.exe to another folder, turn this on again."
            ),
            MB_ICONINFORMATION,
        ),
        Ok(()) => {
            let t = wide(&tr!(
                "JView зареєстровано для {ext} і з’явився в «Відкрити за допомогою».\n\nЗробити JView програмою за замовчуванням Windows дозволяє тільки вам: у «Програмах за замовчуванням» виберіть JView для {ext}.\n\nВідкрити ці налаштування зараз? (Їх можна відкрити й пізніше: Файл → Програма за замовчуванням.)",
                "JView зарегистрирован для {ext} и появился в «Открыть с помощью».\n\nСделать JView программой по умолчанию Windows разрешает только вам: в «Приложениях по умолчанию» выберите JView для {ext}.\n\nОткрыть эти настройки сейчас? (Их можно открыть и позже: Файл → Программа по умолчанию.)",
                "JView is registered for {ext} and appears in “Open with”.\n\nOnly you can make JView the default app in Windows: in “Default apps”, choose JView for {ext}.\n\nOpen these settings now? (You can also do it later: File → Default app for.)"
            ));
            let c = wide("JView");
            if unsafe { MessageBoxW(a.hwnd.get(), t.as_ptr(), c.as_ptr(), MB_YESNO | MB_ICONQUESTION) } == IDYES {
                crate::assoc::open_settings();
            }
        }
        Err(e) => message(a, &tr!("Не вдалося зареєструвати JView: {e}", "Не удалось зарегистрировать JView: {e}", "Could not register JView: {e}"), MB_ICONERROR),
    }
}

// ---------- настройки: язык и тема ----------
#[derive(Clone, Copy, PartialEq, Eq)]
enum ThemeChoice {
    Auto,
    Light,
    Dark,
}

struct Settings {
    /// None — как в системе.
    lang: Option<Lang>,
    theme: ThemeChoice,
    /// Раскодировать \uXXXX в просмотре объектов и массивов.
    decode_unicode: bool,
    /// Проверять обновления при запуске (раз в день).
    check_updates: bool,
    /// День последней проверки (дни от 1970-01-01).
    update_day: u64,
    /// О какой новой версии уже сообщали при запуске.
    update_seen: String,
}

fn settings_file() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("JView").join("settings.txt"))
}

fn load_settings() -> Settings {
    let mut st = Settings { lang: None, theme: ThemeChoice::Auto, decode_unicode: true, check_updates: true, update_day: 0, update_seen: String::new() };
    if let Some(text) = settings_file().and_then(|f| std::fs::read_to_string(f).ok()) {
        for line in text.lines() {
            match line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
                Some(("lang", v)) => st.lang = Lang::from_code(v),
                Some(("theme", "light")) => st.theme = ThemeChoice::Light,
                Some(("theme", "dark")) => st.theme = ThemeChoice::Dark,
                Some(("decode_unicode", v)) => st.decode_unicode = v != "0",
                Some(("check_updates", v)) => st.check_updates = v != "0",
                Some(("update_day", v)) => st.update_day = v.parse().unwrap_or(0),
                Some(("update_seen", v)) => st.update_seen = v.to_string(),
                _ => {}
            }
        }
    }
    st
}

fn save_settings(st: &Settings) {
    if let Some(f) = settings_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let theme = match st.theme {
            ThemeChoice::Auto => "auto",
            ThemeChoice::Light => "light",
            ThemeChoice::Dark => "dark",
        };
        let lang = st.lang.map_or("auto", |l| l.code());
        let du = if st.decode_unicode { 1 } else { 0 };
        let cu = if st.check_updates { 1 } else { 0 };
        let _ = std::fs::write(
            f,
            format!("lang={lang}\ntheme={theme}\ndecode_unicode={du}\ncheck_updates={cu}\nupdate_day={}\nupdate_seen={}\n", st.update_day, st.update_seen),
        );
    }
}

/// Язык интерфейса Windows → наш (украинский, русский, иначе английский).
fn system_lang() -> Lang {
    match unsafe { GetUserDefaultUILanguage() } & 0x3ff {
        0x22 => Lang::Uk,
        0x19 | 0x23 => Lang::Ru,
        _ => Lang::En,
    }
}

fn effective_lang(st: &Settings) -> Lang {
    st.lang.unwrap_or_else(system_lang)
}

fn set_language(a: &Rc<App>, l: Option<Lang>) {
    a.settings.borrow_mut().lang = l;
    save_settings(&a.settings.borrow());
    i18n::set_lang(effective_lang(&a.settings.borrow()));
    unsafe {
        build_menu(a);
        relabel(a);
        if a.dark.get() {
            DrawMenuBar(a.hwnd.get());
        }
    }
    refresh_status(a);
}

fn set_theme_choice(a: &App, t: ThemeChoice) {
    a.settings.borrow_mut().theme = t;
    save_settings(&a.settings.borrow());
    unsafe { apply_theme(a) };
}

/// Применить тему ко всем элементам окна.
unsafe fn apply_theme(a: &App) {
    unsafe {
        let is_dark = match a.settings.borrow().theme {
            ThemeChoice::Dark => true,
            ThemeChoice::Light => false,
            ThemeChoice::Auto => theme::system_prefers_dark(),
        };
        a.dark.set(is_dark);
        for b in [a.br_bg.get(), a.br_panel.get(), a.br_hot.get()] {
            if !b.is_null() {
                DeleteObject(b as HGDIOBJ);
            }
        }
        let (bg, panel, hot) = if is_dark {
            (dark::BG, dark::PANEL, dark::HOT)
        } else {
            (GetSysColor(COLOR_WINDOW), GetSysColor(COLOR_BTNFACE), GetSysColor(COLOR_HIGHLIGHT))
        };
        a.br_bg.set(CreateSolidBrush(bg));
        a.br_panel.set(CreateSolidBrush(panel));
        a.br_hot.set(CreateSolidBrush(hot));

        let hwnd = a.hwnd.get();
        let sys_dark = is_dark && theme::dark_supported();
        theme::set_app_dark(is_dark);
        theme::allow_dark(hwnd, is_dark);
        theme::title_bar(hwnd, is_dark);

        // системные темы элементов (тёмные — только Windows 10 1903+)
        for h in [a.tree.get(), a.results.get(), a.start.get(), a.value.get(), a.btn_find.get(), a.btn_stop.get(), a.btn_replace.get()] {
            theme::allow_dark(h, is_dark);
            theme::set_theme(h, Some(if sys_dark { "DarkMode_Explorer" } else { "Explorer" }));
        }
        for h in [a.search.get(), a.scope.get(), a.replace_edit.get()] {
            theme::allow_dark(h, is_dark);
            if sys_dark {
                theme::set_theme(h, Some("DarkMode_CFD"));
            } else {
                theme::set_theme(h, None);
            }
        }
        for list in [a.results.get(), a.start.get()] {
            let header = send(list, LVM_GETHEADER, 0, 0) as HWND;
            if !header.is_null() {
                theme::allow_dark(header, is_dark);
                if sys_dark {
                    theme::set_theme(header, Some("DarkMode_ItemsView"));
                } else {
                    theme::set_theme(header, None);
                }
            }
        }
        // флажки и строка состояния: в тёмной теме — без системной темы, чтобы цвета применились
        for h in [a.chk_case.get(), a.chk_word.get(), a.chk_regex.get(), a.status.get()] {
            theme::set_theme(h, if is_dark { Some("") } else { None });
        }
        send(a.status.get(), SB_SETBKCOLOR, 0, if is_dark { dark::PANEL as isize } else { CLR_DEFAULT as isize });

        // цвета дерева и списка
        let tree = a.tree.get();
        send(tree, TVM_SETBKCOLOR, 0, if is_dark { dark::BG as isize } else { -1 });
        send(tree, TVM_SETTEXTCOLOR, 0, if is_dark { dark::TEXT as isize } else { -1 });
        send(tree, TVM_SETLINECOLOR, 0, if is_dark { dark::LINE as isize } else { CLR_DEFAULT as isize });
        let res = a.results.get();
        let (lbg, ltext) = if is_dark { (dark::BG, dark::TEXT) } else { (GetSysColor(COLOR_WINDOW), GetSysColor(COLOR_WINDOWTEXT)) };
        send(res, LVM_SETBKCOLOR, 0, lbg as isize);
        send(res, LVM_SETTEXTBKCOLOR, 0, lbg as isize);
        send(res, LVM_SETTEXTCOLOR, 0, ltext as isize);
        for l in [a.start.get()] {
            send(l, LVM_SETBKCOLOR, 0, lbg as isize);
            send(l, LVM_SETTEXTBKCOLOR, 0, lbg as isize);
            send(l, LVM_SETTEXTCOLOR, 0, ltext as isize);
        }
        InvalidateRect(a.tabbar.get(), std::ptr::null(), 1);

        update_enc_menu(a);
        SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
        RedrawWindow(hwnd, std::ptr::null(), std::ptr::null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN);
        DrawMenuBar(hwnd);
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
        add(file, CMD_OPEN, &tr!("&Відкрити…\tCtrl+O", "&Открыть…\tCtrl+O", "&Open…\tCtrl+O"));
        add(file, CMD_OPEN_URL, &tr!("Відкрити за &адресою (URL)…\tCtrl+Shift+O", "Открыть по &адресу (URL)…\tCtrl+Shift+O", "Open &URL…\tCtrl+Shift+O"));
        add(file, CMD_PASTE, &tr!("Вст&авити з буфера обміну\tCtrl+V у дереві", "Вст&авить из буфера обмена\tCtrl+V в дереве", "&Paste from clipboard\tCtrl+V in the tree"));
        add(file, CMD_TAB_NEW, &tr!("&Нова вкладка\tCtrl+N", "&Новая вкладка\tCtrl+N", "&New tab\tCtrl+N"));
        add(file, CMD_TAB_CLOSE, &tr!("&Закрити вкладку\tCtrl+W", "&Закрыть вкладку\tCtrl+W", "&Close tab\tCtrl+W"));
        add(file, CMD_REOPEN, &tr!("Відкрити &знову\tF5", "Открыть &заново\tF5", "&Reopen\tF5"));
        add(file, CMD_DIFF, &tr!("&Порівняти з іншим файлом…\tCtrl+Shift+D", "&Сравнить с другим файлом…\tCtrl+Shift+D", "&Compare with another file…\tCtrl+Shift+D"));
        add(file, CMD_VALIDATE, &tr!("Перевірити за с&хемою…\tCtrl+Shift+V", "Проверить по с&хеме…\tCtrl+Shift+V", "&Validate against schema…\tCtrl+Shift+V"));
        add(file, CMD_REVALIDATE, &tr!("Перевірити ще раз за тією ж схемою\tF7", "Проверить ещё раз по той же схеме\tF7", "Validate again with the same schema\tF7"));
        add(file, CMD_MAKE_SCHEMA, &tr!("Створити с&хему за файлом…", "Создать с&хему по файлу…", "&Generate schema from file…"));
        let recent = CreatePopupMenu();
        popup(file, recent, &tr!("&Нещодавні файли", "&Недавние файлы", "Recent &files"));
        a.menu_recent.set(recent);
        let enc = CreatePopupMenu();
        add(enc, CMD_ENC_AUTO, &tr!("Автовизначення", "Автоопределение", "Auto-detect"));
        sep(enc);
        for (i, l) in COMMON_LABELS.iter().enumerate() {
            add(enc, CMD_ENC_BASE + i as u16, l);
        }
        popup(file, enc, &tr!("&Кодування", "&Кодировка", "&Encoding"));
        a.menu_enc.set(enc);
        sep(file);
        add(file, CMD_SAVE_DOC, &tr!(
                "&Зберегти як (форматування, стиснення, YAML, XML, JSON)…\tCtrl+S",
                "&Сохранить как (форматирование, сжатие, YAML, XML, JSON)…\tCtrl+S",
                "&Save as (pretty, minified, YAML, XML, JSON)…\tCtrl+S"
            ));
        add(file, CMD_SAVE_NODE, &tr!("Зберегти &вибраний вузол…\tCtrl+Shift+S", "Сохранить &выбранный узел…\tCtrl+Shift+S", "Save selected &node…\tCtrl+Shift+S"));
        sep(file);
        let assoc = CreatePopupMenu();
        for (i, ext) in crate::assoc::EXTENSIONS.iter().enumerate() {
            add(assoc, CMD_ASSOC_BASE + i as u16, ext);
        }
        add(assoc, CMD_ASSOC_ALL, &tr!("&Усі ці розширення", "&Все эти расширения", "&All of these extensions"));
        sep(assoc);
        add(assoc, CMD_ASSOC_MENU, &tr!("Пункт «Відкрити в JView» у &Провіднику", "Пункт «Открыть в JView» в &Проводнике", "“Open in JView” in &Explorer context menu"));
        add(assoc, CMD_ASSOC_REMOVE, &tr!("&Прибрати JView з Windows…", "&Убрать JView из Windows…", "&Remove JView from Windows…"));
        if theme::windows_build() >= 9200 {
            sep(assoc);
            add(
                assoc,
                CMD_ASSOC_SETTINGS,
                &tr!("Відкрити «Програми за замовчуванням» Windows…", "Открыть «Приложения по умолчанию» Windows…", "Open Windows “Default apps”…"),
            );
        }
        popup(file, assoc, &tr!("&Програма за замовчуванням", "&Программа по умолчанию", "&Default app for"));
        a.menu_assoc.set(assoc);
        sep(file);
        add(file, CMD_EXIT, &tr!("Ви&хід", "&Выход", "E&xit"));
        popup(bar, file, &tr!("&Файл", "&Файл", "&File"));

        let edit = CreatePopupMenu();
        add(edit, CMD_COPY_VALUE, &tr!("Копіювати &значення\tCtrl+C", "Копировать &значение\tCtrl+C", "Copy &value\tCtrl+C"));
        add(edit, CMD_COPY_PATH, &tr!("Копіювати &шлях\tCtrl+Shift+C", "Копировать &путь\tCtrl+Shift+C", "Copy &path\tCtrl+Shift+C"));
        add(edit, CMD_COPY_KEY, &tr!("Копіювати &ключ", "Копировать &ключ", "Copy &key"));
        sep(edit);
        add(edit, CMD_FIND, &tr!("З&найти\tCtrl+F", "&Найти\tCtrl+F", "&Find\tCtrl+F"));
        add(edit, CMD_NEXT, &tr!("Наступний збіг\tF3", "Следующее совпадение\tF3", "Next match\tF3"));
        add(edit, CMD_REPLACE, &tr!("За&мінити…\tCtrl+H", "За&менить…\tCtrl+H", "&Replace…\tCtrl+H"));
        add(edit, CMD_PREV, &tr!("Попередній збіг\tShift+F3", "Предыдущее совпадение\tShift+F3", "Previous match\tShift+F3"));
        sep(edit);
        add(edit, CMD_GOTO_ERROR, &tr!("Перейти до &помилки у файлі\tF4", "Перейти к &ошибке в файле\tF4", "Go to &error in file\tF4"));
        add(edit, CMD_PROBLEMS, &tr!("Помилки у файлі: де і що &виправлено…\tF8", "Ошибки в файле: где и что &исправлено…\tF8", "Errors in the file: where and what was &fixed…\tF8"));
        sep(edit);
        add(edit, CMD_EDIT_MODE, &tr!("Режим р&едагування\tCtrl+E", "Режим р&едактирования\tCtrl+E", "Editing &mode\tCtrl+E"));
        add(edit, CMD_EDIT_VALUE, &tr!("Змінити з&начення\tF2", "Изменить з&начение\tF2", "Edit &value\tF2"));
        add(edit, CMD_EDIT_RENAME, &tr!("Перей&менувати\tShift+F2", "Переи&меновать\tShift+F2", "Re&name\tShift+F2"));
        add(edit, CMD_EDIT_DELETE, &tr!("Ви&далити вузол\tDelete", "У&далить узел\tDelete", "&Delete node\tDelete"));
        add(edit, CMD_EDIT_UNDO, &tr!("С&касувати правку\tCtrl+Z", "&Отменить правку\tCtrl+Z", "&Undo edit\tCtrl+Z"));
        a.menu_edit.set(edit);
        popup(bar, edit, &tr!("&Редагування", "&Правка", "&Edit"));

        let view = CreatePopupMenu();
        add(view, CMD_WRAP, &tr!("&Перенесення рядків у значенні", "&Перенос строк в значении", "&Wrap lines in value"));
        add(view, CMD_WATCH, &tr!("&Стежити за файлом (як tail -f)\tCtrl+L", "&Следить за файлом (как tail -f)\tCtrl+L", "&Follow file changes (like tail -f)\tCtrl+L"));
        let levels = CreatePopupMenu();
        add(levels, CMD_LEVEL_BASE, &tr!("&Згорнути все\tCtrl+0", "&Свернуть всё\tCtrl+0", "&Collapse all\tCtrl+0"));
        sep(levels);
        for n in 1..=LEVEL_MAX {
            add(levels, CMD_LEVEL_BASE + n, &tr!("Розгорнути до рівня &{n}\tCtrl+{n}", "Развернуть до уровня &{n}\tCtrl+{n}", "Expand to level &{n}\tCtrl+{n}"));
        }
        popup(view, levels, &tr!("Згорнути / &розгорнути до рівня", "Свернуть / &развернуть до уровня", "Collapse / &expand to level"));
        add(view, CMD_DECODE_UNICODE, &tr!("&Розкодовувати \\uXXXX у значенні", "&Раскодировать \\uXXXX в значении", "&Decode \\uXXXX in value"));
        sep(view);
        add(view, CMD_STATS, &tr!("&Статистика файлу\tCtrl+I", "&Статистика файла\tCtrl+I", "File &statistics\tCtrl+I"));
        sep(view);
        add(view, CMD_TABLE, &tr!("&Таблиця (і експорт у CSV)…\tCtrl+T", "&Таблица (и экспорт в CSV)…\tCtrl+T", "&Table (and CSV export)…\tCtrl+T"));
        sep(view);
        let lang = CreatePopupMenu();
        add(lang, CMD_LANG_AUTO, &tr!("Як у системі", "Как в системе", "System default"));
        sep(lang);
        for (i, l) in Lang::ALL.iter().enumerate() {
            add(lang, CMD_LANG_BASE + i as u16, l.native_name());
        }
        popup(view, lang, &tr!("&Мова (Language)", "&Язык (Language)", "&Language"));
        let th = CreatePopupMenu();
        add(th, CMD_THEME_AUTO, &tr!("Як у системі", "Как в системе", "System default"));
        add(th, CMD_THEME_LIGHT, &tr!("Світла", "Светлая", "Light"));
        add(th, CMD_THEME_DARK, &tr!("Темна", "Тёмная", "Dark"));
        popup(view, th, &tr!("&Тема", "&Тема", "&Theme"));
        popup(bar, view, &tr!("&Вигляд", "&Вид", "&View"));
        a.menu_view.set(view);
        a.menu_lang.set(lang);
        a.menu_theme.set(th);

        let marks = CreatePopupMenu();
        popup(bar, marks, &tr!("&Закладки", "&Закладки", "&Bookmarks"));
        a.menu_marks.set(marks);

        let help = CreatePopupMenu();
        a.menu_help.set(help);
        add(help, CMD_HELP, &tr!("&Довідка: функції та клавіші\tF1", "&Справка: функции и клавиши\tF1", "&Help: features and keys\tF1"));
        add(help, CMD_UPDATES, &tr!("Перевірити &оновлення…", "Проверить &обновления…", "Check for &updates…"));
        add(help, CMD_UPDATES_AUTO, &tr!("Перевіряти оновлення під час &запуску", "Проверять обновления при &запуске", "Check for updates at &startup"));
        add(help, CMD_ABOUT, &tr!("&Про програму", "&О программе", "&About"));
        popup(bar, help, &tr!("&Довідка", "&Справка", "&Help"));

        let old = GetMenu(a.hwnd.get());
        SetMenu(a.hwnd.get(), bar);
        if !old.is_null() {
            DestroyMenu(old);
        }
        rebuild_recent_menu(a);
        rebuild_marks_menu(a);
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
            let w = wide(&tr!("(порожньо)", "(пусто)", "(empty)"));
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
        CheckMenuItem(a.menu_view.get(), CMD_WATCH as u32, MF_BYCOMMAND | if a.watch.get() { MF_CHECKED } else { MF_UNCHECKED });
        let ck = |on: bool| MF_BYCOMMAND | if on { MF_CHECKED } else { MF_UNCHECKED };
        for (i, ext) in crate::assoc::EXTENSIONS.iter().enumerate() {
            CheckMenuItem(a.menu_assoc.get(), (CMD_ASSOC_BASE + i as u16) as u32, ck(crate::assoc::is_registered(ext)));
        }
        CheckMenuItem(a.menu_assoc.get(), CMD_ASSOC_ALL as u32, ck(crate::assoc::EXTENSIONS.iter().all(|e| crate::assoc::is_registered(e))));
        CheckMenuItem(a.menu_assoc.get(), CMD_ASSOC_MENU as u32, ck(crate::assoc::has_context_menu()));
        let st = a.settings.borrow();
        CheckMenuItem(a.menu_view.get(), CMD_DECODE_UNICODE as u32, ck(st.decode_unicode));
        CheckMenuItem(a.menu_help.get(), CMD_UPDATES_AUTO as u32, ck(st.check_updates));
        CheckMenuItem(a.menu_edit.get(), CMD_EDIT_MODE as u32, ck(a.editing.get()));
        CheckMenuItem(a.menu_lang.get(), CMD_LANG_AUTO as u32, ck(st.lang.is_none()));
        for (i, l) in Lang::ALL.iter().enumerate() {
            CheckMenuItem(a.menu_lang.get(), (CMD_LANG_BASE + i as u16) as u32, ck(st.lang == Some(*l)));
        }
        CheckMenuItem(a.menu_theme.get(), CMD_THEME_AUTO as u32, ck(st.theme == ThemeChoice::Auto));
        CheckMenuItem(a.menu_theme.get(), CMD_THEME_LIGHT as u32, ck(st.theme == ThemeChoice::Light));
        CheckMenuItem(a.menu_theme.get(), CMD_THEME_DARK as u32, ck(st.theme == ThemeChoice::Dark));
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
    }
    save_recent(a);
}

/// Убрать файл из недавних.
fn forget_recent(a: &App, p: &Path) {
    a.recent.borrow_mut().retain(|x| x != p);
    save_recent(a);
}

fn save_recent(a: &App) {
    if let Some(f) = recent_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let text: Vec<String> = a.recent.borrow().iter().map(|x| x.display().to_string()).collect();
        let _ = std::fs::write(f, text.join("\n"));
    }
    unsafe { rebuild_recent_menu(a) };
    tabs::fill_start(a);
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
        let mut top = row + pad * 2;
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
        // строка замены (Ctrl+H) — под строкой поиска
        let show_rep = a.show_replace.get();
        if show_rep {
            let y = pad * 2 + row;
            MoveWindow(a.replace_edit.get(), pad, y, edit_w, row, 1);
            MoveWindow(a.btn_replace.get(), pad * 2 + edit_w, y, a.s(140), row, 1);
            top += row + pad;
        }
        for h_ in [a.replace_edit.get(), a.btn_replace.get()] {
            ShowWindow(h_, if show_rep { SW_SHOW } else { SW_HIDE });
        }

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
        if tabs::bar_visible(a) {
            let th = tabs::bar_height(a);
            MoveWindow(a.tabbar.get(), 0, top, w, th, 1);
            ShowWindow(a.tabbar.get(), SW_SHOW);
            top += th;
        } else {
            ShowWindow(a.tabbar.get(), SW_HIDE);
        }
        let sx = a.split_x.get().clamp(a.s(100), (w - a.s(100)).max(a.s(100)));
        a.split_x.set(sx);
        MoveWindow(a.tree.get(), 0, top, sx, main_bottom - top, 1);
        MoveWindow(a.value.get(), sx + SPLITTER, top, w - sx - SPLITTER, main_bottom - top, 1);
        MoveWindow(a.start.get(), 0, top, w, main_bottom - top, 1);
        let start = tabs::start_visible(a);
        ShowWindow(a.start.get(), if start { SW_SHOW } else { SW_HIDE });
        ShowWindow(a.tree.get(), if start { SW_HIDE } else { SW_SHOW });
        ShowWindow(a.value.get(), if start { SW_HIDE } else { SW_SHOW });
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
    a.open_started.set(Some(std::time::Instant::now()));
    a.change_noted.set(false);
    stop_search(a);
    clear_document(a);
    if a.path.borrow().as_ref() != Some(&path) {
        *a.zip_entry.borrow_mut() = None;
    }
    *a.path.borrow_mut() = Some(path.clone());
    let shown = path.display();
    a.set_status(0, &tr!("Відкриття {shown}…", "Открытие {shown}…", "Opening {shown}…"));
    let enc = a.enc_override.borrow().clone();
    let zip_entry = a.zip_entry.borrow().clone();
    let job = a.open_job.clone();
    job.lock().unwrap().path = path.clone();
    let hwnd = a.hwnd.get() as isize;
    std::thread::spawn(move || {
        let mut last = (Phase::Detecting, u64::MAX);
        let r = Document::open(&path, &OpenOptions { encoding: enc, temp_dir: None, zip_entry }, &mut |ph, d, t| {
            let pm = if t > 0 { d * 1000 / t } else { 0 };
            if (ph, pm / 5) != (last.0, last.1 / 5) {
                last = (ph, pm);
                let code = match ph {
                    Phase::Detecting => 0,
                    Phase::Decoding => 1,
                    Phase::Indexing => 2,
                    Phase::Unpacking => 3,
                    Phase::Converting => 4,
                    Phase::Repairing => 5,
                };
                unsafe { PostMessageW(hwnd as HWND, WM_OPEN_PROGRESS, code, pm as isize) };
            }
            true
        });
        job.lock().unwrap().result = Some(r);
        unsafe { PostMessageW(hwnd as HWND, WM_OPEN_DONE, 0, 0) };
    });
}

fn clear_document(a: &App) {
    tablewin::close_table();
    *a.doc.borrow_mut() = None;
    unsafe {
        send(a.tree.get(), TVM_DELETEITEM, 0, TVI_ROOT);
        set_text(a.value.get(), "");
    }
    a.nodes.borrow_mut().clear();
    *a.diff.borrow_mut() = None;
    *a.problems.borrow_mut() = None;
    a.hits.lock().unwrap().clear();
    a.hit_cache.borrow_mut().clear();
    unsafe { send(a.results.get(), LVM_SETITEMCOUNT, 0, 0) };
    a.show_results.set(false);
    unsafe { layout(a) };
    for i in 0..5 {
        a.set_status(i, "");
    }
}

fn open_hint() -> String {
    tr!(
        "Відкрийте файл: Ctrl+O або перетягніть його у вікно",
        "Откройте файл: Ctrl+O или перетащите его в окно",
        "Open a file: Ctrl+O or drag it into the window"
    )
}

/// Кодировка и размер файла в строке состояния.
fn file_status(a: &App, doc: &Document) {
    let fmt = doc.format_name();
    let packed = match &doc.packed {
        Some(p) => format!(" · {}", if p == "gzip" { "gz".to_string() } else { "zip".to_string() }),
        None => String::new(),
    };
    a.set_status(3, &format!("{fmt} · {}{packed}", doc.encoding.encoding.name()));
    let mut info = human_size(doc.file_size);
    if doc.is_multi_root() {
        let n = doc.index.root.child_count;
        info += &tr!(", {n} рядків", ", {n} строк", ", {n} lines");
    }
    a.set_status(4, &info);
}

/// Перерисовать тексты строки состояния (после смены языка).
fn refresh_status(a: &App) {
    match a.doc() {
        Some(doc) => {
            file_status(a, &doc);
            unsafe { on_selchanged(a) };
            if a.show_results.get() && a.search_cancel.borrow().is_none() && a.diff.borrow().is_none() && a.problems.borrow().is_none() {
                on_search_update(a, true);
            }
        }
        None => a.set_status(0, &open_hint()),
    }
}

/// Показать открытый документ в дереве. `fresh` — только что открыт (а не возврат на вкладку).
fn show_doc(a: &Rc<App>, path: &Path, doc: Arc<Document>, after: AfterOpen, quiet: bool, fresh: bool) {
    *a.doc.borrow_mut() = Some(doc.clone());
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    unsafe { set_text(a.hwnd.get(), &format!("{name} — JView {}", jview_core::version())) };
    if fresh {
        remember_recent(a, path);
        a.history.borrow_mut().clear();
    }
    let removed = a.bookmarks.borrow_mut().validate(&path.display().to_string(), doc.file_size, &doc.view());
    if removed > 0 {
        save_bookmarks(&a.bookmarks.borrow());
    }
    unsafe { rebuild_marks_menu(a) };
    let v = doc.view();
    let top = outline::top_level(&v);
    let main = outline::main_root(&v, &top);
    unsafe {
        insert_nodes(a, TVI_ROOT, top);
        if let Some(m) = main {
            let first = nth_child(a, TVI_ROOT, m).unwrap_or(0);
            if first != 0 {
                send(a.tree.get(), TVM_EXPAND, TVE_EXPAND as usize, first);
                send(a.tree.get(), TVM_SELECTITEM, TVGN_CARET as usize, first);
                record_selection(a);
            }
        }
        SetFocus(a.tree.get());
        match after {
            AfterOpen::Restore(off) if off < doc.data().len() as u64 => reveal(a, off),
            AfterOpen::End => reveal_end(a),
            _ => {}
        }
    }
    file_status(a, &doc);
    unsafe { update_search_cue(a) };
    let shown = path.display();
    if doc.file_size == 0 || doc.index.root.child_count == 0 {
        a.set_status(0, &tr!("Файл порожній — у ньому немає даних", "Файл пустой — в нём нет данных", "The file is empty — it contains no data"));
        if !quiet {
            message(
                a,
                &tr!("Файл порожній — у ньому немає даних:\n{shown}", "Файл пустой — в нём нет данных:\n{shown}", "The file is empty — it contains no data:\n{shown}"),
                MB_ICONINFORMATION,
            );
        }
    } else if !doc.repairs.is_empty() {
        let n = doc.repairs.len();
        a.set_status(
            0,
            &tr!(
                "У файлі були помилки — виправлено: {n}. Показано виправлену копію (F8 — що виправлено)",
                "В файле были ошибки — исправлено: {n}. Показана исправленная копия (F8 — что исправлено)",
                "The file had errors — repaired: {n}. A repaired copy is shown (F8 — what was fixed)"
            ),
        );
        if !quiet {
            show_problems(a, &doc);
        }
    } else if let Some(e) = &doc.index.error {
        let (off, msg) = (e.offset, &e.message);
        let (l, c) = doc.error_context().map(|c| (c.line, c.col)).unwrap_or((0, 0));
        a.set_status(
            0,
            &tr!(
                "Помилка в рядку {l}, позиції {c}: {msg} (показано до неї; F8 — подробиці)",
                "Ошибка в строке {l}, позиции {c}: {msg} (показано до неё; F8 — подробности)",
                "Error at line {l}, column {c}: {msg} (shown up to it; F8 — details)"
            ),
        );
        let _ = off;
        if !quiet {
            show_problems(a, &doc);
        }
    }
    unsafe { layout(a) };
    tabs::redraw(a);
}

/// Окно «Ошибки в файле»: что исправлено или где ошибка (с текстом вокруг).
fn show_problems(a: &App, doc: &Document) {
    let name = doc.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let text = if !doc.repairs.is_empty() {
        let n = doc.repairs.len();
        let list = doc.repairs_text(500);
        tr!(
            "{name}\n\nУ файлі були помилки, JView їх виправив ({n}):\n\n{list}\nСам файл не змінено. Показано виправлену копію; зберегти її — Ctrl+S.",
            "{name}\n\nВ файле были ошибки, JView их исправил ({n}):\n\n{list}\nСам файл не изменён. Показана исправленная копия; сохранить её — Ctrl+S.",
            "{name}\n\nThe file had errors, JView repaired them ({n}):\n\n{list}\nThe file itself is unchanged. A repaired copy is shown; save it with Ctrl+S."
        )
    } else if let (Some(e), Some(c)) = (&doc.index.error, doc.error_context()) {
        let (l, col, msg, off, snip) = (c.line, c.col, &e.message, e.offset, &c.snippet);
        tr!(
            "{name}\n\nПомилка в рядку {l}, позиції {col} (байт {off}):\n{msg}\n\n{snip}\nВиправити автоматично не вдалося. Дані показано до місця помилки; F4 — перейти до неї в дереві.",
            "{name}\n\nОшибка в строке {l}, позиции {col} (байт {off}):\n{msg}\n\n{snip}\nИсправить автоматически не удалось. Данные показаны до места ошибки; F4 — перейти к ней в дереве.",
            "{name}\n\nError at line {l}, column {col} (byte {off}):\n{msg}\n\n{snip}\nIt could not be repaired automatically. The data is shown up to the error; F4 jumps to it in the tree."
        )
    } else {
        message(a, &tr!("У файлі немає помилок.", "В файле нет ошибок.", "The file has no errors."), MB_ICONINFORMATION);
        return;
    };
    unsafe { helpwin::show_text(a, &tr!("Помилки у файлі", "Ошибки в файле", "Errors in the file"), &text, true) };
}

fn on_open_done(a: &Rc<App>) {
    a.opening.set(false);
    let after = a.after_open.replace(AfterOpen::Nothing);
    // при обновлении (F5, слежение) окна с сообщениями не показываем — хватит строки состояния
    let quiet = after != AfterOpen::Nothing;
    if let Some(t) = a.open_started.get() {
        // следующее автообновление не раньше, чем через удвоенное время открытия
        let took = t.elapsed();
        a.reload_after.set(Some(std::time::Instant::now() + took * 2));
    }
    let (path, res) = {
        let mut j = a.open_job.lock().unwrap();
        (j.path.clone(), j.result.take())
    };
    match res {
        Some(Ok(doc)) => show_doc(a, &path, Arc::new(doc), after, quiet, true),
        Some(Err(OpenError::ChooseEntry(list))) => {
            // в ZIP несколько файлов — спросить, какой открыть
            a.set_status(0, &tr!("Виберіть файл в архіві", "Выберите файл в архиве", "Choose a file in the archive"));
            if let Some(name) = unsafe { choose_zip_entry(a, &list) } {
                *a.zip_entry.borrow_mut() = Some(name);
                open_path(a, path);
            } else {
                a.set_status(0, &open_hint());
            }
        }
        Some(Err(e)) => {
            let shown = path.display();
            a.set_status(0, &tr!("Не вдалося відкрити: {e}", "Не удалось открыть: {e}", "Could not open: {e}"));
            if !quiet {
                message(
                    a,
                    &tr!("Не вдалося відкрити файл:\n{shown}\n\n{e}", "Не удалось открыть файл:\n{shown}\n\n{e}", "Could not open the file:\n{shown}\n\n{e}"),
                    MB_ICONERROR,
                );
            }
        }
        None => {}
    }
    unsafe { layout(a) };
    tabs::redraw(a);
    tabs::open_pending(a);
}

/// Меню со списком файлов архива; None — отказались.
unsafe fn choose_zip_entry(a: &App, list: &[String]) -> Option<String> {
    unsafe {
        let m = CreatePopupMenu();
        let title = wide(&tr!("Який файл відкрити з архіву?", "Какой файл открыть из архива?", "Which file to open from the archive?"));
        AppendMenuW(m, MF_STRING | MF_GRAYED, 0, title.as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        for (i, n) in list.iter().take(500).enumerate() {
            let w = wide(&n.replace('&', "&&"));
            AppendMenuW(m, MF_STRING, i + 1, w.as_ptr());
        }
        let mut rc: RECT = std::mem::zeroed();
        GetWindowRect(a.tree.get(), &mut rc);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY, rc.left + a.s(40), rc.top + a.s(20), 0, a.hwnd.get(), std::ptr::null());
        DestroyMenu(m);
        if cmd > 0 { list.get(cmd as usize - 1).cloned() } else { None }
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
        let filter: Vec<u16> = tr!(
            "JSON, XML, YAML, TOML\0*.json;*.jsonl;*.ndjson;*.geojson;*.xml;*.yaml;*.yml;*.toml;*.json5;*.jsonc;*.csv;*.tsv;*.html;*.htm;*.gz;*.zip\0JSON / NDJSON\0*.json;*.jsonl;*.ndjson;*.geojson\0XML\0*.xml\0HTML (JSON-LD, Microdata, Open Graph)\0*.html;*.htm\0YAML / TOML / JSON5 / CSV\0*.yaml;*.yml;*.toml;*.json5;*.jsonc;*.csv;*.tsv\0.gz / .zip\0*.gz;*.zip\0Усі файли (*.*)\0*.*\0\0",
            "JSON, XML, YAML, TOML\0*.json;*.jsonl;*.ndjson;*.geojson;*.xml;*.yaml;*.yml;*.toml;*.json5;*.jsonc;*.csv;*.tsv;*.html;*.htm;*.gz;*.zip\0JSON / NDJSON\0*.json;*.jsonl;*.ndjson;*.geojson\0XML\0*.xml\0HTML (JSON-LD, Microdata, Open Graph)\0*.html;*.htm\0YAML / TOML / JSON5 / CSV\0*.yaml;*.yml;*.toml;*.json5;*.jsonc;*.csv;*.tsv\0.gz / .zip\0*.gz;*.zip\0Все файлы (*.*)\0*.*\0\0",
            "JSON, XML, YAML, TOML\0*.json;*.jsonl;*.ndjson;*.geojson;*.xml;*.yaml;*.yml;*.toml;*.json5;*.jsonc;*.csv;*.tsv;*.html;*.htm;*.gz;*.zip\0JSON / NDJSON\0*.json;*.jsonl;*.ndjson;*.geojson\0XML\0*.xml\0HTML (JSON-LD, Microdata, Open Graph)\0*.html;*.htm\0YAML / TOML / JSON5 / CSV\0*.yaml;*.yml;*.toml;*.json5;*.jsonc;*.csv;*.tsv\0.gz / .zip\0*.gz;*.zip\0All files (*.*)\0*.*\0\0"
        )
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
        let key = doc.path.display().to_string();
        let marked: std::collections::HashSet<Option<u64>> = a.bookmarks.borrow().list(&key).iter().map(|m| Some(m.offset)).collect();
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
            tvis.Anonymous.item.mask = TVIF_TEXT | TVIF_PARAM | TVIF_CHILDREN | TVIF_STATE;
            if marked.contains(&mark_offset(&nodes_ref(a, idx))) {
                tvis.Anonymous.item.state = TVIS_BOLD;
            }
            tvis.Anonymous.item.stateMask = TVIS_BOLD;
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

unsafe fn on_selchanged(a: &App) {
    unsafe {
        let Some(doc) = a.doc() else { return };
        let Some(n) = selected_node(a) else { return };
        let v = doc.view();
        if a.editing.get() {
            editing::prepare(a, &doc, &n);
        } else {
            let decode = a.settings.borrow().decode_unicode;
            let text = crlf(&outline::value_text_ex(&v, &n, VALUE_MAX_BYTES, decode));
            set_text(a.value.get(), &text);
            editing::readonly(a);
        }
        a.set_status(0, &outline::node_path(&v, &n));
        a.set_status(1, &outline::describe(&v, &n));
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
        let positions = outline::reveal_positions(&doc.view(), off);
        let mut parent = TVI_ROOT;
        for p in positions {
            match nth_child(a, parent, p) {
                Some(it) => parent = it,
                None => return,
            }
        }
        if parent != TVI_ROOT {
            send(a.tree.get(), TVM_SELECTITEM, TVGN_CARET as usize, parent);
            send(a.tree.get(), TVM_ENSUREVISIBLE, 0, parent);
            record_selection(a);
        }
    }
}

/// Свернуть всё и раскрыть дерево на `level` уровней вглубь (0 — только корни).
/// Узлы раскрываются по уровням (сначала все первого уровня, потом второго…),
/// пока не добавлено `LEVEL_NODE_LIMIT` узлов: так огромный файл не подвесит окно.
fn expand_to_level(a: &App, level: usize) {
    if a.doc().is_none() {
        return;
    }
    unsafe {
        let tree = a.tree.get();
        let first = |it: isize| send(tree, TVM_GETNEXTITEM, TVGN_CHILD as usize, it);
        let next = |it: isize| send(tree, TVM_GETNEXTITEM, TVGN_NEXT as usize, it);
        let expanded = |it: isize| send(tree, TVM_GETITEMSTATE, it as usize, TVIS_EXPANDED as isize) as u32 & TVIS_EXPANDED != 0;
        send(tree, WM_SETREDRAW, 0, 0);
        // свернуть всё раскрытое (дети остаются в дереве — повторно не читаются)
        fn collapse(tree: HWND, mut it: isize) {
            unsafe {
                while it != 0 {
                    if send(tree, TVM_GETITEMSTATE, it as usize, TVIS_EXPANDED as isize) as u32 & TVIS_EXPANDED != 0 {
                        collapse(tree, send(tree, TVM_GETNEXTITEM, TVGN_CHILD as usize, it));
                        send(tree, TVM_EXPAND, TVE_COLLAPSE as usize, it);
                    }
                    it = send(tree, TVM_GETNEXTITEM, TVGN_NEXT as usize, it);
                }
            }
        }
        collapse(tree, send(tree, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0));
        // раскрытие по уровням
        let mut layer = Vec::new();
        let mut it = send(tree, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0);
        while it != 0 {
            layer.push(it);
            it = next(it);
        }
        let start_nodes = a.nodes.borrow().len();
        let mut truncated = false;
        'outer: for _ in 0..level {
            let mut below = Vec::new();
            for &item in &layer {
                if a.nodes.borrow().len() - start_nodes > LEVEL_NODE_LIMIT {
                    truncated = true;
                    break 'outer;
                }
                send(tree, TVM_EXPAND, TVE_EXPAND as usize, item);
                if !expanded(item) {
                    continue;
                }
                let mut c = first(item);
                while c != 0 {
                    below.push(c);
                    c = next(c);
                }
            }
            if below.is_empty() {
                break;
            }
            layer = below;
        }
        send(tree, WM_SETREDRAW, 1, 0);
        InvalidateRect(tree, std::ptr::null(), 1);
        let sel = send(tree, TVM_GETNEXTITEM, TVGN_CARET as usize, 0);
        if sel != 0 {
            send(tree, TVM_ENSUREVISIBLE, 0, sel);
        }
        a.set_status(
            2,
            &match (level, truncated) {
                (0, _) => tr!("Усе згорнуто", "Всё свёрнуто", "All collapsed"),
                (n, false) => tr!("Розгорнуто до рівня {n}", "Развёрнуто до уровня {n}", "Expanded to level {n}"),
                (n, true) => tr!(
                    "Розгорнуто до рівня {n} частково: вузлів дуже багато",
                    "Развёрнуто до уровня {n} частично: узлов очень много",
                    "Expanded to level {n} partially: too many nodes"
                ),
            },
        );
    }
}

/// Выделить последний элемент (последнюю строку NDJSON, последний элемент массива).
fn reveal_end(a: &App) {
    let Some(doc) = a.doc() else { return };
    let pos = outline::end_positions(&doc.view());
    unsafe {
        let mut parent = TVI_ROOT;
        for p in pos {
            match nth_child(a, parent, p) {
                Some(it) => parent = it,
                None => break,
            }
        }
        if parent != TVI_ROOT {
            send(a.tree.get(), TVM_SELECTITEM, TVGN_CARET as usize, parent);
            send(a.tree.get(), TVM_ENSUREVISIBLE, 0, parent);
        }
    }
}

/// Открыть файл заново, сохранив выделенный узел (или перейти к концу).
fn reload(a: &Rc<App>, to_end: bool) {
    let Some(p) = a.path.borrow().clone() else { return };
    let keep = match (a.doc(), unsafe { selected_node(a) }) {
        (Some(doc), Some(n)) => outline::node_offset(&doc.view(), &n),
        _ => None,
    };
    a.after_open.set(match (to_end, keep) {
        (true, _) => AfterOpen::End,
        (false, Some(off)) => AfterOpen::Restore(off),
        _ => AfterOpen::Nothing,
    });
    open_path(a, p);
}

/// Раз в секунду: не изменился ли открытый файл.
fn on_watch_timer(a: &Rc<App>) {
    use jview_core::watch::Change;
    if a.opening.get() || a.search_cancel.borrow().is_some() {
        return;
    }
    if a.reload_after.get().is_some_and(|t| std::time::Instant::now() < t) {
        return;
    }
    let Some(doc) = a.doc() else {
        // при слежении файл мог исчезнуть на время (ротация лога): ждём, пока появится снова
        let p = a.path.borrow().clone();
        if let Some(p) = p.filter(|p| a.watch.get() && p.is_file()) {
            a.after_open.set(AfterOpen::End);
            open_path(a, p);
        }
        return;
    };
    let ch = doc.changed();
    if ch == Change::Same {
        return;
    }
    if a.watch.get() && ch != Change::Gone {
        drop(doc);
        reload(a, ch == Change::Appended);
    } else if !a.change_noted.get() {
        a.change_noted.set(true);
        a.set_status(
            0,
            &match ch {
                Change::Gone => tr!("Файл видалено або він недоступний", "Файл удалён или недоступен", "The file was deleted or is unavailable"),
                _ => tr!(
                    "Файл змінився на диску — F5, щоб оновити, Ctrl+L — стежити",
                    "Файл изменился на диске — F5, чтобы обновить, Ctrl+L — следить",
                    "The file changed on disk — F5 to reload, Ctrl+L to follow"
                ),
            },
        );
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
        let text = match what {
            CMD_COPY_PATH => outline::node_path(&v, &n),
            CMD_COPY_KEY => match outline::key_text(&v, &n) {
                Some(k) => k,
                None => return,
            },
            _ => match outline::copy_text(&v, &n, 256 << 20) {
                Some(t) => t,
                None => {
                    if matches!(n, Node::Value { .. }) {
                        message(
                            a,
                            &tr!(
                                "Значення більше 256 МБ — завелике для буфера обміну.",
                                "Значение больше 256 МБ — слишком велико для буфера обмена.",
                                "The value is larger than 256 MB — too large for the clipboard."
                            ),
                            MB_ICONWARNING,
                        );
                    }
                    return;
                }
            },
        };
        set_clipboard(a, &text);
        a.set_status(1, &tr!("Скопійовано", "Скопировано", "Copied"));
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
        for (id, t) in [
            (CMD_COPY_VALUE, tr!("Копіювати значення", "Копировать значение", "Copy value")),
            (CMD_COPY_PATH, tr!("Копіювати шлях", "Копировать путь", "Copy path")),
            (CMD_COPY_KEY, tr!("Копіювати ключ", "Копировать ключ", "Copy key")),
            (CMD_SAVE_NODE, tr!("Зберегти вузол у файл…", "Сохранить узел в файл…", "Save node to file…")),
            (CMD_BM_TOGGLE, tr!("Закладка (додати / прибрати)", "Закладка (добавить / убрать)", "Bookmark (add / remove)")),
            (CMD_TABLE, tr!("Показати таблицею…", "Показать таблицей…", "Show as table…")),
        ] {
            let w = wide(&t);
            AppendMenuW(m, MF_STRING, id as usize, w.as_ptr());
        }
        TrackPopupMenu(m, TPM_RIGHTBUTTON, pt.x, pt.y, 0, a.hwnd.get(), std::ptr::null());
        DestroyMenu(m);
    }
}

// ---------- сохранение в файл ----------
/// Диалог «Сохранить как»: путь и режим (по выбранному типу файла).
unsafe fn choose_save_file(a: &App, suggested: &str, xml: bool) -> Option<(PathBuf, ExportMode)> {
    unsafe {
        let mut buf = vec![0u16; 32768];
        for (i, c) in suggested.encode_utf16().take(buf.len() - 1).enumerate() {
            buf[i] = c;
        }
        let ext = if xml { "*.xml" } else { "*.json;*.jsonl;*.ndjson;*.geojson" };
        // конвертация: из JSON — в YAML и XML, из XML — в JSON и YAML
        let (c1, c2) = if xml { ("JSON\0*.json", "YAML\0*.yaml;*.yml") } else { ("YAML\0*.yaml;*.yml", "XML\0*.xml") };
        let filter: Vec<u16> = tr!(
            "З відступами\0{ext}\0Стиснутий (без пробілів)\0{ext}\0Як у файлі\0{ext}\0Перетворити в {c1}\0Перетворити в {c2}\0\0",
            "С отступами\0{ext}\0Сжатый (без пробелов)\0{ext}\0Как в файле\0{ext}\0Преобразовать в {c1}\0Преобразовать в {c2}\0\0",
            "Pretty (indented)\0{ext}\0Minified\0{ext}\0As in the file\0{ext}\0Convert to {c1}\0Convert to {c2}\0\0"
        )
        .encode_utf16()
        .collect();
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = a.hwnd.get();
        ofn.lpstrFilter = filter.as_ptr();
        ofn.nFilterIndex = 1;
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as u32;
        ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_NOCHANGEDIR;
        if GetSaveFileNameW(&mut ofn) == 0 {
            return None;
        }
        use jview_core::transform::Target;
        let mode = match (ofn.nFilterIndex, xml) {
            (2, _) => ExportMode::Minify,
            (3, _) => ExportMode::AsIs,
            (4, false) | (5, true) => ExportMode::Convert(Target::Yaml),
            (4, true) => ExportMode::Convert(Target::Json),
            (5, false) => ExportMode::Convert(Target::Xml),
            _ => ExportMode::Pretty,
        };
        let mut out = PathBuf::from(from_wide(&buf));
        // при конвертации — расширение нового формата
        if let ExportMode::Convert(t) = mode {
            let name = out.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if Target::from_name(&name) != Some(t) {
                out.set_extension(&t.ext()[1..]);
            }
        }
        Some((out, mode))
    }
}

/// Один и тот же файл? (сравнение полных путей без учёта регистра)
fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x.to_string_lossy().to_lowercase() == y.to_string_lossy().to_lowercase(),
        _ => false,
    }
}

/// Сохранить весь документ (`node = false`) или выбранный узел.
unsafe fn save_cmd(a: &App, node: bool) {
    unsafe {
        let Some(doc) = a.doc() else {
            message(a, &tr!("Спочатку відкрийте файл.", "Сначала откройте файл.", "Open a file first."), MB_ICONINFORMATION);
            return;
        };
        if a.saving.get() {
            message(a, &tr!("Зачекайте: попереднє збереження ще триває.", "Подождите: предыдущее сохранение ещё идёт.", "Please wait: the previous save is still running."), MB_ICONINFORMATION);
            return;
        }
        let sel = if node {
            match selected_node(a) {
                Some(n) => Some(n),
                None => {
                    message(a, &tr!("Виберіть вузол у дереві.", "Выберите узел в дереве.", "Select a node in the tree."), MB_ICONINFORMATION);
                    return;
                }
            }
        } else {
            None
        };
        let src_name = doc.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "data.json".into());
        let suggested = match &sel {
            Some(n) => {
                let v = doc.view();
                let key = outline::key_text(&v, n).filter(|k| !k.is_empty()).unwrap_or_else(|| "node".into());
                let key: String = key.chars().map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { '_' } else { c }).take(60).collect();
                format!("{key}{}", if doc.index.xml { ".xml" } else { ".json" })
            }
            None => export::suggested_name(&src_name, ExportMode::Pretty, doc.index.xml),
        };
        let Some((out, mode)) = choose_save_file(a, &suggested, doc.index.xml) else { return };
        if same_file(&out, &doc.path) {
            message(
                a,
                &tr!(
                    "Не можна зберегти у файл, який зараз відкритий. Виберіть інше ім'я.",
                    "Нельзя сохранить в файл, который сейчас открыт. Выберите другое имя.",
                    "Cannot save into the file that is open now. Choose another name."
                ),
                MB_ICONWARNING,
            );
            return;
        }
        a.saving.set(true);
        a.set_status(2, &tr!("Збереження…", "Сохранение…", "Saving…"));
        let slot = a.save_result.clone();
        let hwnd = a.hwnd.get() as isize;
        std::thread::spawn(move || {
            let r = write_export(&doc, sel.as_ref(), mode, &out, hwnd);
            *slot.lock().unwrap() = Some((out, r));
            PostMessageW(hwnd as HWND, WM_SAVE_DONE, 0, 0);
        });
    }
}

/// Пишет во временный файл рядом и переименовывает: при ошибке старый файл не портится.
fn write_export(doc: &Document, node: Option<&Node>, mode: ExportMode, out: &Path, hwnd: isize) -> Result<bool, String> {
    let mut tmp_name = out.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".jview-tmp");
    let tmp = out.with_file_name(tmp_name);
    let r = (|| -> std::io::Result<bool> {
        let f = std::fs::File::create(&tmp)?;
        let mut w = std::io::BufWriter::with_capacity(4 << 20, f);
        let v = doc.view();
        let mut last = u64::MAX;
        let mut progress = |d: u64, t: u64| {
            let pm = if t > 0 { d.min(t) * 1000 / t } else { 0 };
            if pm / 5 != last / 5 {
                last = pm;
                unsafe { PostMessageW(hwnd as HWND, WM_SAVE_PROGRESS, pm as usize, 0) };
            }
            true
        };
        let done = match node {
            Some(n) => export::export_node(&v, n, mode, &mut w, &mut progress)?,
            None => export::export_document(&v, mode, &mut w, &mut progress)?,
        };
        std::io::Write::flush(&mut w)?;
        drop(w);
        if done {
            std::fs::rename(&tmp, out)?;
        }
        Ok(done)
    })();
    if !matches!(r, Ok(true)) {
        let _ = std::fs::remove_file(&tmp);
    }
    r.map_err(|e| e.to_string())
}

fn on_save_done(a: &App) {
    a.saving.set(false);
    let Some((out, r)) = a.save_result.lock().unwrap().take() else { return };
    let shown = out.display();
    match r {
        Ok(true) => {
            let size = std::fs::metadata(&out).map(|m| human_size(m.len())).unwrap_or_default();
            a.set_status(2, &tr!("Збережено: {shown} ({size})", "Сохранено: {shown} ({size})", "Saved: {shown} ({size})"));
        }
        Ok(false) => a.set_status(2, &tr!("Збереження скасовано", "Сохранение отменено", "Save cancelled")),
        Err(e) => {
            a.set_status(2, &tr!("Не вдалося зберегти", "Не удалось сохранить", "Could not save"));
            message(a, &tr!("Не вдалося зберегти файл:\n{shown}\n\n{e}", "Не удалось сохранить файл:\n{shown}\n\n{e}", "Could not save the file:\n{shown}\n\n{e}"), MB_ICONERROR);
        }
    }
}

// ---------- статистика ----------
fn start_stats(a: &App) {
    let Some(doc) = a.doc() else {
        message(a, &tr!("Спочатку відкрийте файл.", "Сначала откройте файл.", "Open a file first."), MB_ICONINFORMATION);
        return;
    };
    if a.stats_running.get() {
        return;
    }
    a.stats_running.set(true);
    a.set_status(2, &tr!("Статистика…", "Статистика…", "Statistics…"));
    let slot = a.stats_result.clone();
    let hwnd = a.hwnd.get() as isize;
    let id = Arc::as_ptr(&doc) as usize;
    std::thread::spawn(move || {
        let mut last = u64::MAX;
        let st = jview_core::stats::compute(&doc.view(), &mut |d, t| {
            let pm = if t > 0 { d.min(t) * 1000 / t } else { 0 };
            if pm / 10 != last / 10 {
                last = pm;
                unsafe { PostMessageW(hwnd as HWND, WM_STATS_PROGRESS, pm as usize, 0) };
            }
            true
        });
        *slot.lock().unwrap() = Some((id, st.map(|s| jview_core::stats::report(&s))));
        unsafe { PostMessageW(hwnd as HWND, WM_STATS_DONE, 0, 0) };
    });
}

/// Отчёт — в панель значения (его можно выделить и скопировать).
fn on_stats_done(a: &App) {
    a.stats_running.set(false);
    let Some((id, text)) = a.stats_result.lock().unwrap().take() else { return };
    let Some(doc) = a.doc() else { return };
    if Arc::as_ptr(&doc) as usize != id {
        return; // за это время открыли другой файл
    }
    let Some(text) = text else { return };
    let name = doc.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let head = tr!("Статистика: {name}", "Статистика: {name}", "Statistics: {name}");
    unsafe { set_text(a.value.get(), &crlf(&format!("{head}\n\n{text}"))) };
    a.set_status(2, &tr!("Статистику показано праворуч", "Статистика показана справа", "Statistics shown on the right"));
}

// ---------- закладки и история ----------
fn bookmarks_file() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("JView").join("bookmarks.txt"))
}

fn load_bookmarks() -> Bookmarks {
    bookmarks_file().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| Bookmarks::parse(&t)).unwrap_or_default()
}

fn save_bookmarks(b: &Bookmarks) {
    if let Some(f) = bookmarks_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = std::fs::write(f, b.serialize());
    }
}

/// Смещение узла для закладки (только значения, не диапазоны).
fn mark_offset(n: &Option<Node>) -> Option<u64> {
    match n {
        Some(Node::Value { child, .. }) => Some(child.value.start),
        _ => None,
    }
}

fn nodes_ref(a: &App, idx: usize) -> Option<Node> {
    a.nodes.borrow().get(idx).cloned()
}

fn doc_key(a: &App) -> Option<(Arc<Document>, String)> {
    let doc = a.doc()?;
    let key = doc.path.display().to_string();
    Some((doc, key))
}

/// Запомнить выбранный узел в истории переходов.
fn record_selection(a: &App) {
    let Some(doc) = a.doc() else { return };
    let Some(n) = (unsafe { selected_node(a) }) else { return };
    if let Some(off) = nav::node_offset(&doc.view(), &n) {
        a.history.borrow_mut().visit(off);
    }
}

fn go_history(a: &App, forward: bool) {
    let off = {
        let mut h = a.history.borrow_mut();
        if forward { h.forward() } else { h.back() }
    };
    match off {
        Some(o) => unsafe {
            // переход по истории сам в историю не пишется: reveal запишет тот же узел,
            // а History::visit повтор текущего пропускает
            reveal(a, o);
            SetFocus(a.tree.get());
        },
        None => a.set_status(
            1,
            &if forward { tr!("Далі нікуди", "Дальше некуда", "Nothing forward") } else { tr!("Назад нікуди", "Назад некуда", "Nothing back") },
        ),
    }
}

unsafe fn rebuild_marks_menu(a: &App) {
    unsafe {
        let m = a.menu_marks.get();
        if m.is_null() {
            return;
        }
        while GetMenuItemCount(m) > 0 {
            DeleteMenu(m, 0, MF_BYPOSITION);
        }
        let add = |id: u16, text: &str, flags: u32| {
            let w = wide(text);
            AppendMenuW(m, MF_STRING | flags, id as usize, w.as_ptr());
        };
        add(CMD_BM_TOGGLE, &tr!("Додати / прибрати закладку\tCtrl+D", "Добавить / убрать закладку\tCtrl+D", "Add / remove bookmark\tCtrl+D"), 0);
        add(CMD_BACK, &tr!("Назад\tAlt+←", "Назад\tAlt+←", "Back\tAlt+←"), 0);
        add(CMD_FORWARD, &tr!("Вперед\tAlt+→", "Вперёд\tAlt+→", "Forward\tAlt+→"), 0);
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        let marks: Vec<nav::Bookmark> = match doc_key(a) {
            Some((_, key)) => a.bookmarks.borrow().list(&key).to_vec(),
            None => Vec::new(),
        };
        if marks.is_empty() {
            add(0, &tr!("(закладок у цьому файлі немає)", "(закладок в этом файле нет)", "(no bookmarks in this file)"), MF_GRAYED);
        }
        for (i, mk) in marks.iter().enumerate() {
            let mut p = mk.path.replace('&', "&&");
            if p.chars().count() > 120 {
                p = p.chars().take(120).collect::<String>() + "…";
            }
            add(CMD_BM_BASE + i as u16, &p, 0);
        }
        if !marks.is_empty() {
            AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
            add(CMD_BM_CLEAR, &tr!("Видалити всі закладки цього файлу", "Удалить все закладки этого файла", "Remove all bookmarks of this file"), 0);
        }
        if a.dark.get() {
            DrawMenuBar(a.hwnd.get());
        }
    }
}

fn toggle_bookmark(a: &App) {
    let Some((doc, key)) = doc_key(a) else { return };
    let Some(n) = (unsafe { selected_node(a) }) else { return };
    let Some(off) = mark_offset(&Some(n.clone())) else {
        a.set_status(1, &tr!("Закладку можна поставити лише на значення", "Закладку можно поставить только на значение", "Only values can be bookmarked"));
        return;
    };
    let path = outline::node_path(&doc.view(), &n);
    let added = a.bookmarks.borrow_mut().toggle(&key, doc.file_size, off, &path);
    save_bookmarks(&a.bookmarks.borrow());
    unsafe {
        let item = send(a.tree.get(), TVM_GETNEXTITEM, TVGN_CARET as usize, 0);
        if item != 0 {
            let mut it: TVITEMW = std::mem::zeroed();
            it.mask = TVIF_STATE | TVIF_HANDLE;
            it.hItem = item;
            it.stateMask = TVIS_BOLD;
            it.state = if added { TVIS_BOLD } else { 0 };
            send(a.tree.get(), TVM_SETITEMW, 0, &it as *const _ as isize);
        }
        rebuild_marks_menu(a);
    }
    a.set_status(1, &if added { tr!("Закладку додано", "Закладка добавлена", "Bookmark added") } else { tr!("Закладку прибрано", "Закладка убрана", "Bookmark removed") });
}

fn goto_bookmark(a: &App, i: usize) {
    let Some((_, key)) = doc_key(a) else { return };
    let off = a.bookmarks.borrow().list(&key).get(i).map(|m| m.offset);
    if let Some(o) = off {
        unsafe {
            reveal(a, o);
            SetFocus(a.tree.get());
        }
    }
}

fn clear_bookmarks(a: &App) {
    let Some((_, key)) = doc_key(a) else { return };
    a.bookmarks.borrow_mut().clear_file(&key);
    save_bookmarks(&a.bookmarks.borrow());
    // снять выделение жирным со всех узлов
    unsafe {
        fn walk(tree: HWND, mut it: isize) {
            unsafe {
                while it != 0 {
                    let mut t: TVITEMW = std::mem::zeroed();
                    t.mask = TVIF_STATE | TVIF_HANDLE;
                    t.hItem = it;
                    t.stateMask = TVIS_BOLD;
                    send(tree, TVM_SETITEMW, 0, &t as *const _ as isize);
                    walk(tree, send(tree, TVM_GETNEXTITEM, TVGN_CHILD as usize, it));
                    it = send(tree, TVM_GETNEXTITEM, TVGN_NEXT as usize, it);
                }
            }
        }
        let tree = a.tree.get();
        walk(tree, send(tree, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0));
        rebuild_marks_menu(a);
    }
}

// ---------- поиск ----------
/// Подсказка в строке поиска: обычная или пример запроса JSONPath / XPath.
unsafe fn update_search_cue(a: &App) {
    unsafe {
        let query = send(a.scope.get(), CB_GETCURSEL, 0, 0) == 3;
        let xml = a.doc().is_some_and(|d| d.index.xml);
        let text = if !query {
            tr!("Пошук (Enter)…", "Поиск (Enter)…", "Search (Enter)…")
        } else if xml {
            tr!("XPath, напр. //book[@id='5']/title (Enter)", "XPath, напр. //book[@id='5']/title (Enter)", "XPath, e.g. //book[@id='5']/title (Enter)")
        } else {
            tr!("JSONPath, напр. $.users[?(@.age > 30)].name (Enter)", "JSONPath, напр. $.users[?(@.age > 30)].name (Enter)", "JSONPath, e.g. $.users[?(@.age > 30)].name (Enter)")
        };
        let cue = wide(&text);
        send(a.search.get(), EM_SETCUEBANNER, 1, cue.as_ptr() as isize);
    }
}

fn stop_search(a: &App) {
    if let Some(c) = a.search_cancel.borrow_mut().take() {
        c.store(true, Ordering::Relaxed);
    }
    if let Some(c) = a.diff_cancel.borrow_mut().take() {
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
        3 => Scope::Query,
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
    if let Err(e) = search::check(&opts, doc.index.xml) {
        message(a, &tr!("Помилка в запиті:\n{e}", "Ошибка в запросе:\n{e}", "Query error:\n{e}"), MB_ICONWARNING);
        return;
    }
    stop_search(a);
    *a.diff.borrow_mut() = None;
    *a.problems.borrow_mut() = None;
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
    a.set_status(2, &tr!("Пошук…", "Поиск…", "Searching…"));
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
            Some(SearchEnd::Limit(_)) => tr!(" (показано перші {MAX_HITS})", " (показаны первые {MAX_HITS})", " (first {MAX_HITS} shown)"),
            Some(SearchEnd::Cancelled) => tr!(" (зупинено)", " (остановлено)", " (stopped)"),
            _ => String::new(),
        };
        a.set_status(2, &tr!("Знайдено: {n}{tail}", "Найдено: {n}{tail}", "Found: {n}{tail}"));
        if n > 0 && unsafe { send(a.results.get(), LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize) } < 0 {
            select_result(a, 0);
        }
    } else {
        let pm = if t > 0 { d.min(t) * 1000 / t } else { 0 };
        let pct = pm / 10;
        a.set_progress(2, &tr!("Пошук… {pct}%, знайдено {n}", "Поиск… {pct}%, найдено {n}", "Searching… {pct}%, found {n}"), pm as usize);
    }
}

fn hit_texts(a: &App, i: usize) -> Option<(*mut u16, *mut u16)> {
    let doc = a.doc()?;
    let mut cache = a.hit_cache.borrow_mut();
    if !cache.contains_key(&i) {
        if let Some(ps) = a.problems.borrow().as_ref() {
            let p = ps.get(i)?;
            cache.insert(i, (wide(&p.path), wide(&p.message.replace(['\r', '\n'], " "))));
            let e = cache.get_mut(&i)?;
            return Some((e.0.as_mut_ptr(), e.1.as_mut_ptr()));
        }
        if let Some(dv) = a.diff.borrow().as_ref() {
            let d = dv.diffs.get(i)?;
            let what = match d.kind {
                DiffKind::Added => d.right_text.clone(),
                DiffKind::Removed => d.left_text.clone(),
                DiffKind::Changed => format!("{}  →  {}", d.left_text, d.right_text),
            };
            cache.insert(i, (wide(&format!("{} {}", diff::sign(d.kind), d.path)), wide(&what.replace(['\r', '\n'], " "))));
            let e = cache.get_mut(&i)?;
            return Some((e.0.as_mut_ptr(), e.1.as_mut_ptr()));
        }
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
    let n = match a.problems.borrow().as_ref() {
        Some(ps) => ps.len() as isize,
        None => match a.diff.borrow().as_ref() {
            Some(dv) => dv.diffs.len() as isize,
            None => a.hits.lock().unwrap().len() as isize,
        },
    };
    if n == 0 {
        return;
    }
    let cur = unsafe { send(a.results.get(), LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize) };
    let next = if cur < 0 { 0 } else { (cur + delta).rem_euclid(n) };
    select_result(a, next as usize);
}

// ---------- проверка по схеме ----------

fn choose_schema(a: &App) -> Option<PathBuf> {
    unsafe {
        let mut buf = vec![0u16; 32768];
        let filter: Vec<u16> = tr!(
            "Схеми (JSON Schema, XSD)\0*.json;*.schema.json;*.xsd\0JSON Schema\0*.json\0XSD\0*.xsd\0Усі файли (*.*)\0*.*\0\0",
            "Схемы (JSON Schema, XSD)\0*.json;*.schema.json;*.xsd\0JSON Schema\0*.json\0XSD\0*.xsd\0Все файлы (*.*)\0*.*\0\0",
            "Schemas (JSON Schema, XSD)\0*.json;*.schema.json;*.xsd\0JSON Schema\0*.json\0XSD\0*.xsd\0All files (*.*)\0*.*\0\0"
        )
        .encode_utf16()
        .collect();
        let title = wide(&tr!("Схема для перевірки", "Схема для проверки", "Schema to validate against"));
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = a.hwnd.get();
        ofn.lpstrFilter = filter.as_ptr();
        ofn.nFilterIndex = if a.doc().is_some_and(|d| d.index.xml) { 3 } else { 2 };
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_EXPLORER;
        if GetOpenFileNameW(&mut ofn) != 0 { Some(PathBuf::from(from_wide(&buf))) } else { None }
    }
}

fn start_validate(a: &Rc<App>, schema_path: PathBuf) {
    let Some(doc) = a.doc() else { return };
    stop_search(a);
    *a.schema_path.borrow_mut() = Some(schema_path.clone());
    let cancel = Arc::new(AtomicBool::new(false));
    *a.diff_cancel.borrow_mut() = Some(cancel.clone());
    unsafe { EnableWindow(a.btn_stop.get(), 1) };
    let job = a.validate_job.clone();
    let hwnd = a.hwnd.get() as isize;
    a.set_status(2, &tr!("Перевірка за схемою…", "Проверка по схеме…", "Validating…"));
    std::thread::spawn(move || {
        let r = (|| {
            let schema = validate::Schema::load(&schema_path)?;
            let mut last = u64::MAX;
            validate::validate(&doc.view(), &schema, MAX_HITS, &mut |d, t| {
                let pm = if t > 0 { d.min(t) * 1000 / t } else { 0 };
                if pm / 10 != last / 10 {
                    last = pm;
                    unsafe { PostMessageW(hwnd as HWND, WM_VALIDATE_PROGRESS, pm as usize, 0) };
                }
                !cancel.load(Ordering::Relaxed)
            })
            .map_err(|_| tr!("зупинено", "остановлено", "stopped"))
        })();
        *job.lock().unwrap() = Some(r);
        unsafe { PostMessageW(hwnd as HWND, WM_VALIDATE_DONE, 0, 0) };
    });
}

fn on_validate_done(a: &App) {
    let Some(r) = a.validate_job.lock().unwrap().take() else { return };
    *a.diff_cancel.borrow_mut() = None;
    unsafe { EnableWindow(a.btn_stop.get(), 0) };
    let schema = a.schema_path.borrow().clone().unwrap_or_default();
    let sname = schema.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    match r {
        Err(e) => {
            a.set_status(2, &tr!("Схема: {e}", "Схема: {e}", "Schema: {e}"));
            message(a, &tr!("Не вдалося перевірити за схемою\n{sname}\n\n{e}", "Не удалось проверить по схеме\n{sname}\n\n{e}", "Could not validate against\n{sname}\n\n{e}"), MB_ICONERROR);
        }
        Ok(rep) => {
            let summary = validate::summary(&rep);
            a.set_status(2, &format!("{sname}: {summary}"));
            let n = rep.problems.len();
            a.hits.lock().unwrap().clear();
            a.hit_cache.borrow_mut().clear();
            *a.diff.borrow_mut() = None;
            *a.problems.borrow_mut() = Some(rep.problems);
            a.show_results.set(n > 0);
            unsafe {
                send(a.results.get(), LVM_SETITEMCOUNT, n, 0);
                layout(a);
            }
            if n > 0 {
                select_result(a, 0);
            } else {
                message(a, &tr!("Документ відповідає схемі\n{sname}", "Документ соответствует схеме\n{sname}", "The document matches the schema\n{sname}"), MB_ICONINFORMATION);
            }
        }
    }
}

// ---------- создание схемы по файлу ----------

fn choose_schema_save(a: &App, suggested: &Path, xml: bool) -> Option<PathBuf> {
    unsafe {
        let mut buf = vec![0u16; 32768];
        for (i, c) in suggested.as_os_str().to_string_lossy().encode_utf16().take(buf.len() - 1).enumerate() {
            buf[i] = c;
        }
        let filter: Vec<u16> = if xml { "XSD (*.xsd)\0*.xsd\0\0".to_string() } else { "JSON Schema (*.json)\0*.json\0\0".to_string() }.encode_utf16().collect();
        let ext = wide(if xml { "xsd" } else { "json" });
        let title = wide(&tr!("Зберегти схему", "Сохранить схему", "Save schema"));
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = a.hwnd.get();
        ofn.lpstrFilter = filter.as_ptr();
        ofn.nFilterIndex = 1;
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as u32;
        ofn.lpstrDefExt = ext.as_ptr();
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_NOCHANGEDIR;
        if GetSaveFileNameW(&mut ofn) != 0 { Some(PathBuf::from(from_wide(&buf))) } else { None }
    }
}

/// Файл → Создать схему по файлу: JSON Schema или XSD по всем данным документа.
fn start_make_schema(a: &Rc<App>) {
    let Some(doc) = a.doc() else {
        message(a, &tr!("Спочатку відкрийте файл", "Сначала откройте файл", "Open a file first"), MB_ICONINFORMATION);
        return;
    };
    if a.diff_cancel.borrow().is_some() {
        return;
    }
    let src = a.path.borrow().clone().unwrap_or_default();
    let xml = doc.index.xml;
    let name = jview_core::infer::suggested_name(&src.display().to_string(), xml);
    let suggested = src.parent().map(|d| d.join(&name)).unwrap_or_else(|| PathBuf::from(&name));
    let Some(out) = choose_schema_save(a, &suggested, xml) else { return };
    stop_search(a);
    let cancel = Arc::new(AtomicBool::new(false));
    *a.diff_cancel.borrow_mut() = Some(cancel.clone());
    unsafe { EnableWindow(a.btn_stop.get(), 1) };
    let job = a.schema_job.clone();
    let hwnd = a.hwnd.get() as isize;
    let title = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    a.set_status(2, &tr!("Створення схеми…", "Создание схемы…", "Generating schema…"));
    std::thread::spawn(move || {
        let mut last = u64::MAX;
        let r = jview_core::infer::infer(&doc.view(), &title, &mut |d, t| {
            let pm = if t > 0 { d.min(t) * 1000 / t } else { 0 };
            if pm / 10 != last / 10 {
                last = pm;
                unsafe { PostMessageW(hwnd as HWND, WM_SCHEMA_PROGRESS, pm as usize, 0) };
            }
            !cancel.load(Ordering::Relaxed)
        })
        .map_err(|_| tr!("зупинено", "остановлено", "stopped"))
        .and_then(|text| std::fs::write(&out, text).map_err(|e| e.to_string()))
        .map(|_| out);
        *job.lock().unwrap() = Some(r);
        unsafe { PostMessageW(hwnd as HWND, WM_SCHEMA_DONE, 0, 0) };
    });
}

fn on_make_schema_done(a: &Rc<App>) {
    let Some(r) = a.schema_job.lock().unwrap().take() else { return };
    *a.diff_cancel.borrow_mut() = None;
    unsafe { EnableWindow(a.btn_stop.get(), 0) };
    match r {
        Err(e) => {
            a.set_status(2, &tr!("Схема: {e}", "Схема: {e}", "Schema: {e}"));
            message(a, &tr!("Не вдалося створити схему:\n{e}", "Не удалось создать схему:\n{e}", "Could not generate the schema:\n{e}"), MB_ICONERROR);
        }
        Ok(p) => {
            let shown = p.display().to_string();
            a.set_status(2, &tr!("Схему збережено: {shown}", "Схема сохранена: {shown}", "Schema saved: {shown}"));
            // F7 теперь проверяет по новой схеме
            *a.schema_path.borrow_mut() = Some(p);
            message(
                a,
                &tr!(
                    "Схему збережено:\n{shown}\n\nЇї побудовано за всіма даними файлу: типи, обов’язкові поля, вкладеність, формати й переліки значень. Перегляньте її та за потреби поправте вручну.\n\nF7 — перевірити файл за цією схемою.",
                    "Схема сохранена:\n{shown}\n\nОна построена по всем данным файла: типы, обязательные поля, вложенность, форматы и списки значений. Просмотрите её и при необходимости поправьте вручную.\n\nF7 — проверить файл по этой схеме.",
                    "Schema saved:\n{shown}\n\nIt is built from all the data in the file: types, required fields, nesting, formats and value lists. Review it and adjust by hand if needed.\n\nPress F7 to validate the file against it."
                ),
                MB_ICONINFORMATION,
            );
        }
    }
}

// ---------- сравнение двух файлов ----------

fn start_diff(a: &Rc<App>) {
    let Some(left) = a.doc() else {
        message(a, &tr!("Спочатку відкрийте перший файл", "Сначала откройте первый файл", "Open the first file first"), MB_ICONINFORMATION);
        return;
    };
    let Some(path) = (unsafe { choose_file(a) }) else { return };
    stop_search(a);
    *a.diff_path.borrow_mut() = path.clone();
    let cancel = Arc::new(AtomicBool::new(false));
    *a.diff_cancel.borrow_mut() = Some(cancel.clone());
    unsafe { EnableWindow(a.btn_stop.get(), 1) };
    let job = a.diff_job.clone();
    let enc = a.enc_override.borrow().clone();
    let hwnd = a.hwnd.get() as isize;
    a.set_status(2, &tr!("Порівняння…", "Сравнение…", "Comparing…"));
    std::thread::spawn(move || {
        let mut last = u64::MAX;
        // открытие второго файла — первая половина прогресса, сравнение — вторая
        let mut post = |pm: u64| {
            if pm / 10 != last / 10 {
                last = pm;
                unsafe { PostMessageW(hwnd as HWND, WM_DIFF_PROGRESS, pm as usize, 0) };
            }
            !cancel.load(Ordering::Relaxed)
        };
        let r = (|| {
            let right = Document::open(&path, &OpenOptions { encoding: enc, ..Default::default() }, &mut |_, d, t| post(if t > 0 { d * 500 / t } else { 0 }))
                .map_err(|e| e.to_string())?;
            let res = diff::diff(&left.view(), &right.view(), &diff::DiffOptions::default(), &mut |d, t| post(500 + if t > 0 { d * 500 / t } else { 0 }))
                .map_err(|_| tr!("зупинено", "остановлено", "stopped"))?;
            Ok((right, res))
        })();
        *job.lock().unwrap() = Some(r);
        unsafe { PostMessageW(hwnd as HWND, WM_DIFF_DONE, 0, 0) };
    });
}

fn on_diff_done(a: &App) {
    let Some(r) = a.diff_job.lock().unwrap().take() else { return };
    *a.diff_cancel.borrow_mut() = None;
    unsafe { EnableWindow(a.btn_stop.get(), 0) };
    let path = a.diff_path.borrow().clone();
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    match r {
        Err(e) => {
            a.set_status(2, &tr!("Порівняння: {e}", "Сравнение: {e}", "Compare: {e}"));
            if a.diff.borrow().is_none() && !a.show_results.get() {
                let shown = path.display();
                message(a, &tr!("Не вдалося порівняти з\n{shown}\n\n{e}", "Не удалось сравнить с\n{shown}\n\n{e}", "Could not compare with\n{shown}\n\n{e}"), MB_ICONERROR);
            }
        }
        Ok((right, res)) => {
            let summary = diff::summary(&res);
            a.set_status(2, &format!("{name}: {summary}"));
            let n = res.diffs.len();
            a.hits.lock().unwrap().clear();
            a.hit_cache.borrow_mut().clear();
            *a.problems.borrow_mut() = None;
            *a.diff.borrow_mut() = Some(DiffView { right: Arc::new(right), right_name: name.clone(), diffs: res.diffs });
            a.show_results.set(n > 0);
            unsafe {
                send(a.results.get(), LVM_SETITEMCOUNT, n, 0);
                layout(a);
            }
            if n > 0 {
                select_result(a, 0);
            } else {
                message(a, &tr!("Файли однакові за змістом:\n{name}", "Файлы одинаковы по содержимому:\n{name}", "The files have the same content:\n{name}"), MB_ICONINFORMATION);
            }
        }
    }
}

/// Полное значение узла, начинающегося в `off` (для панели значения).
fn value_at(doc: &Document, off: u64) -> String {
    let v = doc.view();
    match v.locate(off).path.last() {
        Some(ch) => outline::value_text(&v, &Node::Value { child: ch.clone(), in_array: false }, VALUE_MAX_BYTES / 2),
        None => String::new(),
    }
}

/// Перейти к отличию в дереве и показать «было / стало» в панели значения.
fn show_diff(a: &App, i: usize) {
    let Some(doc) = a.doc() else { return };
    let (kind, path, left, right) = {
        let dv = a.diff.borrow();
        let Some(dv) = dv.as_ref() else { return };
        let Some(d) = dv.diffs.get(i) else { return };
        (d.kind, d.path.clone(), d.left, d.right.map(|r| (r, dv.right.clone(), dv.right_name.clone())))
    };
    unsafe { reveal(a, left) };
    let first = doc.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut text = format!("{} {path}\n\n", diff::sign(kind));
    if kind != DiffKind::Added {
        text += &format!("── {first} ──\n{}\n\n", value_at(&doc, left));
    } else {
        text += &format!("── {first} ──\n{}\n\n", tr!("(немає)", "(нет)", "(none)"));
    }
    match right {
        Some((off, rdoc, rname)) => text += &format!("── {rname} ──\n{}\n", value_at(&rdoc, off)),
        None => {
            let rname = a.diff.borrow().as_ref().map(|d| d.right_name.clone()).unwrap_or_default();
            text += &format!("── {rname} ──\n{}\n", tr!("(немає)", "(нет)", "(none)"));
        }
    }
    unsafe { set_text(a.value.get(), &crlf(&text)) };
}

/// Полоска прогресса справа в части строки состояния; `rc` сужается до места под текст.
unsafe fn draw_progress_bar(a: &App, hdc: HDC, rc: &mut RECT, permille: u32) {
    unsafe {
        let width = rc.right - rc.left;
        let bar_w = a.s(110).min(width / 3);
        if bar_w < a.s(24) {
            return;
        }
        let h = (rc.bottom - rc.top).min(a.s(12));
        let top = rc.top + (rc.bottom - rc.top - h) / 2;
        let frame = RECT { left: rc.right - bar_w, top, right: rc.right, bottom: top + h };
        let (border, track, fill) = if a.dark.get() {
            (dark::LINE, dark::BG, dark::ACCENT)
        } else {
            (GetSysColor(COLOR_BTNSHADOW), GetSysColor(COLOR_WINDOW), GetSysColor(COLOR_HIGHLIGHT))
        };
        let br = CreateSolidBrush(border);
        FillRect(hdc, &frame, br);
        DeleteObject(br as HGDIOBJ);
        let inner = RECT { left: frame.left + 1, top: frame.top + 1, right: frame.right - 1, bottom: frame.bottom - 1 };
        let br = CreateSolidBrush(track);
        FillRect(hdc, &inner, br);
        DeleteObject(br as HGDIOBJ);
        let done = RECT { right: inner.left + (inner.right - inner.left) * permille.min(1000) as i32 / 1000, ..inner };
        if done.right > done.left {
            let br = CreateSolidBrush(fill);
            FillRect(hdc, &done, br);
            DeleteObject(br as HGDIOBJ);
        }
        rc.right = frame.left - a.s(6);
    }
}

// ---------- оконная процедура ----------
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let Some(a) = app() else { return DefWindowProcW(hwnd, msg, wp, lp) };
        if a.hwnd.get().is_null() || hwnd != a.hwnd.get() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        match msg {
            WM_ERASEBKGND => {
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                FillRect(wp as HDC, &rc, a.br_panel.get());
                1
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN if a.dark.get() => {
                let hdc = wp as HDC;
                let ctl = lp as HWND;
                // флажки и кнопки стоят на панели, поля ввода — на фоне редактора
                let on_panel = [a.chk_case.get(), a.chk_word.get(), a.chk_regex.get(), a.btn_find.get(), a.btn_stop.get(), a.btn_replace.get()].contains(&ctl);
                let (bg, br, fg) = if on_panel { (dark::PANEL, a.br_panel.get(), dark::PANEL_TEXT) } else { (dark::BG, a.br_bg.get(), dark::TEXT) };
                SetTextColor(hdc, fg);
                SetBkColor(hdc, bg);
                br as LRESULT
            }
            WM_DRAWITEM => {
                let dis = &*(lp as *const DRAWITEMSTRUCT);
                if dis.CtlID as i32 != ID_STATUS {
                    return DefWindowProcW(hwnd, msg, wp, lp);
                }
                let text = a.status_texts.borrow().get(dis.itemData).cloned().unwrap_or_default();
                let permille = a.status_progress.borrow().get(dis.itemData).copied().flatten();
                let mut rc = dis.rcItem;
                if a.dark.get() {
                    FillRect(dis.hDC, &rc, a.br_panel.get());
                }
                rc.left += a.s(4);
                rc.right -= a.s(2);
                if let Some(pm) = permille {
                    draw_progress_bar(&a, dis.hDC, &mut rc, pm);
                }
                SetBkMode(dis.hDC, TRANSPARENT as i32);
                SetTextColor(dis.hDC, if a.dark.get() { dark::PANEL_TEXT } else { GetSysColor(COLOR_BTNTEXT) });
                // строка с нулём в конце: у пустого Vec «висячий» указатель, и Windows по нему читает
                let w = wide(&text);
                DrawTextW(dis.hDC, w.as_ptr(), (w.len() - 1) as i32, &mut rc, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
                1
            }
            theme::WM_UAHDRAWMENU if a.dark.get() => {
                theme::draw_menubar(hwnd, lp, a.br_panel.get());
                0
            }
            theme::WM_UAHDRAWMENUITEM if a.dark.get() => {
                theme::draw_menuitem(lp, a.br_panel.get(), a.br_hot.get());
                0
            }
            WM_NCPAINT | WM_NCACTIVATE if a.dark.get() => {
                let r = DefWindowProcW(hwnd, msg, wp, lp);
                theme::cover_menubar_line(hwnd, a.br_panel.get());
                r
            }
            WM_SETTINGCHANGE => {
                // пользователь переключил тему Windows
                if lp != 0 && a.settings.borrow().theme == ThemeChoice::Auto {
                    let p = lp as *const u16;
                    let mut n = 0;
                    while *p.add(n) != 0 && n < 64 {
                        n += 1;
                    }
                    if String::from_utf16_lossy(std::slice::from_raw_parts(p, n)) == "ImmersiveColorSet" {
                        apply_theme(&a);
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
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
                let count = DragQueryFileW(hdrop, u32::MAX, std::ptr::null_mut(), 0);
                let mut files = Vec::new();
                for i in 0..count {
                    if DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as u32) > 0 {
                        files.push(PathBuf::from(from_wide(&buf)));
                    }
                }
                DragFinish(hdrop);
                // каждый файл — в своей вкладке
                for f in files {
                    tabs::open_in_tab(&a, f);
                }
                0
            }
            WM_COMMAND => {
                let id = (wp & 0xFFFF) as u16;
                let notify = ((wp >> 16) & 0xFFFF) as u32;
                match id {
                    CMD_OPEN => {
                        if let Some(p) = choose_file(&a) {
                            tabs::open_in_tab(&a, p);
                        }
                    }
                    CMD_TAB_NEW => tabs::new_tab(&a),
                    CMD_OPEN_URL => fetching::ask_url(&a),
                    CMD_PASTE => fetching::paste(&a),
                    CMD_EDIT_MODE => editing::toggle(&a),
                    CMD_EDIT_VALUE => editing::focus_value(&a),
                    CMD_EDIT_RENAME => editing::start_rename(&a),
                    CMD_EDIT_DELETE => editing::delete(&a),
                    CMD_EDIT_UNDO => editing::undo(&a),
                    CMD_TAB_CLOSE => tabs::close_current(&a),
                    CMD_TAB_NEXT => tabs::step(&a, 1),
                    CMD_TAB_PREV => tabs::step(&a, -1),
                    CMD_REOPEN => reload(&a, false),
                    CMD_WATCH => {
                        a.watch.set(!a.watch.get());
                        update_enc_menu(&a);
                        if a.watch.get() {
                            // сразу показать конец, а если файл уже изменился — обновить
                            if a.doc().is_some_and(|d| d.changed() != jview_core::watch::Change::Same) {
                                reload(&a, true);
                            } else {
                                reveal_end(&a);
                            }
                        } else if a.doc().is_some() {
                            refresh_status(&a);
                        }
                    }
                    CMD_EXIT => {
                        DestroyWindow(hwnd);
                    }
                    CMD_COPY_VALUE | CMD_COPY_PATH | CMD_COPY_KEY => copy_cmd(&a, id),
                    CMD_SAVE_DOC => save_cmd(&a, false),
                    CMD_SAVE_NODE => save_cmd(&a, true),
                    CMD_FIND => {
                        SetFocus(a.search.get());
                        send(a.search.get(), EM_SETSEL, 0, -1);
                    }
                    CMD_DIFF => start_diff(&a),
                    CMD_REPLACE => replacing::toggle(&a),
                    CMD_VALIDATE => {
                        if a.doc().is_none() {
                            message(&a, &tr!("Спочатку відкрийте файл", "Сначала откройте файл", "Open a file first"), MB_ICONINFORMATION);
                        } else if let Some(p) = choose_schema(&a) {
                            start_validate(&a, p);
                        }
                    }
                    CMD_REVALIDATE => {
                        let p = a.schema_path.borrow().clone();
                        match p {
                            Some(p) if a.doc().is_some() => start_validate(&a, p),
                            _ => {
                                if a.doc().is_some() {
                                    if let Some(p) = choose_schema(&a) {
                                        start_validate(&a, p);
                                    }
                                }
                            }
                        }
                    }
                    CMD_MAKE_SCHEMA => start_make_schema(&a),
                    CMD_STATS => start_stats(&a),
                    CMD_BM_TOGGLE => toggle_bookmark(&a),
                    CMD_BACK => go_history(&a, false),
                    CMD_FORWARD => go_history(&a, true),
                    CMD_BM_CLEAR => clear_bookmarks(&a),
                    _ if (CMD_BM_BASE..CMD_BM_BASE + nav::MARKS_MAX as u16).contains(&id) => goto_bookmark(&a, (id - CMD_BM_BASE) as usize),
                    CMD_TABLE => tablewin::open_table(&a),
                    _ if (CMD_LEVEL_BASE..=CMD_LEVEL_BASE + LEVEL_MAX).contains(&id) => expand_to_level(&a, (id - CMD_LEVEL_BASE) as usize),
                    CMD_NEXT => step_result(&a, 1),
                    CMD_PREV => step_result(&a, -1),
                    CMD_GOTO_ERROR => {
                        // ошибка; в исправленном файле — первое исправление
                        let off = a.doc().and_then(|d| d.index.error.as_ref().map(|e| e.offset).or_else(|| d.repairs.first().map(|f| f.at + 1)));
                        match off {
                            Some(o) => {
                                reveal(&a, o.saturating_sub(1));
                                SetFocus(a.tree.get());
                            }
                            None => message(&a, &tr!("У файлі немає помилок.", "В файле нет ошибок.", "The file has no errors."), MB_ICONINFORMATION),
                        }
                    }
                    CMD_PROBLEMS => match a.doc() {
                        Some(d) => show_problems(&a, &d),
                        None => message(&a, &tr!("Спочатку відкрийте файл.", "Сначала откройте файл.", "Open a file first."), MB_ICONINFORMATION),
                    },
                    CMD_DECODE_UNICODE => {
                        let on = !a.settings.borrow().decode_unicode;
                        a.settings.borrow_mut().decode_unicode = on;
                        save_settings(&a.settings.borrow());
                        update_enc_menu(&a);
                        on_selchanged(&a);
                    }
                    CMD_WRAP => {
                        a.wrap.set(!a.wrap.get());
                        create_value_edit(&a);
                        layout(&a);
                        apply_theme(&a);
                        if a.editing.get() {
                            on_selchanged(&a);
                        }
                    }
                    CMD_HELP => helpwin::show_help(&a),
                    CMD_UPDATES => updates::start(&a, true),
                    CMD_UPDATES_AUTO => {
                        let on = !a.settings.borrow().check_updates;
                        a.settings.borrow_mut().check_updates = on;
                        save_settings(&a.settings.borrow());
                        update_enc_menu(&a);
                    }
                    CMD_ABOUT => message(
                        &a,
                        &{
                            let ver = jview_core::version();
                            tr!(
                                "JView {ver}\n\nПереглядач величезних файлів JSON і XML.\nДерево, пошук, кодування, файли на кілька гігабайт.\n\nF1 — довідка: усі функції та клавіші.\n\nhttps://github.com/alexsumf-blip/jview",
                                "JView {ver}\n\nПросмотрщик огромных файлов JSON и XML.\nДерево, поиск, кодировки, файлы в несколько гигабайт.\n\nF1 — справка: все функции и клавиши.\n\nhttps://github.com/alexsumf-blip/jview",
                                "JView {ver}\n\nViewer for huge JSON and XML files.\nTree, search, encodings, multi-gigabyte files.\n\nF1 — help: all features and keys.\n\nhttps://github.com/alexsumf-blip/jview"
                            )
                        },
                        MB_ICONINFORMATION,
                    ),
                    _ if (CMD_ASSOC_BASE..CMD_ASSOC_BASE + crate::assoc::EXTENSIONS.len() as u16).contains(&id) => {
                        toggle_assoc(&a, crate::assoc::EXTENSIONS[(id - CMD_ASSOC_BASE) as usize])
                    }
                    CMD_ASSOC_SETTINGS => crate::assoc::open_settings(),
                    CMD_ASSOC_ALL => assoc_all(&a),
                    CMD_ASSOC_MENU => toggle_context_menu(&a),
                    CMD_ASSOC_REMOVE => remove_from_windows(&a),
                    CMD_LANG_AUTO => set_language(&a, None),
                    _ if (CMD_LANG_BASE..CMD_LANG_BASE + Lang::ALL.len() as u16).contains(&id) => {
                        set_language(&a, Some(Lang::ALL[(id - CMD_LANG_BASE) as usize]))
                    }
                    CMD_THEME_AUTO => set_theme_choice(&a, ThemeChoice::Auto),
                    CMD_THEME_LIGHT => set_theme_choice(&a, ThemeChoice::Light),
                    CMD_THEME_DARK => set_theme_choice(&a, ThemeChoice::Dark),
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
                            tabs::open_in_tab(&a, p);
                        }
                    }
                    x if x == ID_FIND as u16 && notify == BN_CLICKED => start_search(&a),
                    x if x == ID_SCOPE as u16 && notify == CBN_SELCHANGE => update_search_cue(&a),
                    x if x == ID_STOP as u16 && notify == BN_CLICKED => stop_search(&a),
                    x if x == ID_REPLACE_ALL as u16 && notify == BN_CLICKED => replacing::start(&a),
                    _ => return DefWindowProcW(hwnd, msg, wp, lp),
                }
                0
            }
            WM_NOTIFY => {
                let hdr = &*(lp as *const NMHDR);
                if hdr.hwndFrom == a.tree.get() {
                    match hdr.code {
                        TVN_ITEMEXPANDINGW => on_expanding(&a, &*(lp as *const NMTREEVIEWW)),
                        TVN_SELCHANGEDW => {
                            on_selchanged(&a);
                            if (*(lp as *const NMTREEVIEWW)).action == TVC_BYMOUSE {
                                record_selection(&a);
                            }
                        }
                        NM_RCLICK => {
                            tree_context_menu(&a);
                            return 1;
                        }
                        _ => {}
                    }
                } else if hdr.hwndFrom == a.start.get() {
                    if hdr.code == LVN_ITEMACTIVATE {
                        let ia = &*(lp as *const NMITEMACTIVATE);
                        tabs::start_activate(&a, ia.iItem);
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
                                let prob = a.problems.borrow().as_ref().and_then(|ps| ps.get(nm.iItem as usize).map(|p| p.offset));
                                if let Some(off) = prob {
                                    reveal(&a, off);
                                } else if a.diff.borrow().is_some() {
                                    show_diff(&a, nm.iItem as usize);
                                } else {
                                    let off = a.hits.lock().unwrap().get(nm.iItem as usize).map(|h| h.offset);
                                    if let Some(o) = off {
                                        reveal(&a, o);
                                    }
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
                let phase = match wp {
                    0 => tr!("Перевірка кодування", "Проверка кодировки", "Checking encoding"),
                    1 => tr!("Перекодування", "Перекодирование", "Converting encoding"),
                    3 => tr!("Розпакування", "Распаковка", "Unpacking"),
                    4 => tr!("Перетворення в JSON", "Преобразование в JSON", "Converting to JSON"),
                    5 => tr!("Виправлення помилок", "Исправление ошибок", "Repairing errors"),
                    _ => tr!("Індексація", "Индексация", "Indexing"),
                };
                a.set_progress(0, &format!("{phase}… {}%", lp / 10), lp as usize);
                0
            }
            WM_OPEN_DONE => {
                on_open_done(&a);
                0
            }
            WM_DIFF_PROGRESS => {
                let pct = wp / 10;
                a.set_progress(2, &tr!("Порівняння… {pct}%", "Сравнение… {pct}%", "Comparing… {pct}%"), wp);
                0
            }
            WM_VALIDATE_PROGRESS => {
                let pct = wp / 10;
                a.set_progress(2, &tr!("Перевірка за схемою… {pct}%", "Проверка по схеме… {pct}%", "Validating… {pct}%"), wp);
                0
            }
            WM_VALIDATE_DONE => {
                on_validate_done(&a);
                0
            }
            WM_SCHEMA_PROGRESS => {
                let pct = wp / 10;
                a.set_progress(2, &tr!("Створення схеми… {pct}%", "Создание схемы… {pct}%", "Generating schema… {pct}%"), wp);
                0
            }
            WM_SCHEMA_DONE => {
                on_make_schema_done(&a);
                0
            }
            WM_DIFF_DONE => {
                on_diff_done(&a);
                0
            }
            WM_SAVE_PROGRESS => {
                let pct = wp / 10;
                a.set_progress(2, &tr!("Збереження… {pct}%", "Сохранение… {pct}%", "Saving… {pct}%"), wp);
                0
            }
            WM_SAVE_DONE => {
                on_save_done(&a);
                0
            }
            WM_EDIT_PROGRESS => {
                editing::on_progress(&a, wp);
                0
            }
            WM_DOWNLOAD_PROGRESS => {
                fetching::on_progress(&a, wp, lp);
                0
            }
            WM_UPDATE_DONE => {
                updates::on_done(&a);
                0
            }
            WM_DOWNLOAD_DONE => {
                fetching::on_done(&a);
                0
            }
            WM_REPLACE_PROGRESS => {
                replacing::on_progress(&a, wp);
                0
            }
            WM_REPLACE_DONE => {
                replacing::on_done(&a);
                0
            }
            WM_EDIT_DONE => {
                editing::on_done(&a);
                0
            }
            WM_STATS_PROGRESS => {
                let pct = wp / 10;
                a.set_progress(2, &tr!("Статистика… {pct}%", "Статистика… {pct}%", "Statistics… {pct}%"), wp);
                0
            }
            WM_STATS_DONE => {
                on_stats_done(&a);
                0
            }
            WM_SEARCH_UPDATE | WM_SEARCH_DONE => {
                if wp == a.search_gen.get() {
                    on_search_update(&a, msg == WM_SEARCH_DONE);
                }
                0
            }
            WM_TIMER if wp == TIMER_WATCH => {
                on_watch_timer(&a);
                0
            }
            WM_APPCOMMAND => {
                // кнопки «назад» / «вперёд» на мыши и клавиатуре
                match (lp >> 16) as u32 & 0x0FFF {
                    1 => go_history(&a, false), // APPCOMMAND_BROWSER_BACKWARD
                    2 => go_history(&a, true),  // APPCOMMAND_BROWSER_FORWARD
                    _ => return DefWindowProcW(hwnd, msg, wp, lp),
                }
                1
            }
            WM_DESTROY => {
                KillTimer(hwnd, TIMER_WATCH);
                stop_search(&a);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
