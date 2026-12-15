//! Вкладки (несколько файлов в одном окне) и стартовый экран с недавними файлами.
//!
//! Открытый документ, путь, кодировка и т.п. живут в полях `App` — это всегда
//! текущая вкладка. При переключении они складываются в `Tab` («stash»),
//! а состояние другой вкладки разворачивается обратно в `App`: дерево
//! строится заново, выделенный узел восстанавливается по смещению.

use super::*;

#[derive(Default)]
pub(super) struct Tab {
    path: Option<PathBuf>,
    doc: Option<Arc<Document>>,
    enc: Option<String>,
    zip: Option<String>,
    sel: Option<u64>,
    watch: bool,
    history: History,
}

pub(super) fn initial() -> Vec<Tab> {
    vec![Tab::default()]
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string())
}

/// Подписи вкладок (текущая берётся из `App`).
fn titles(a: &App) -> Vec<String> {
    let cur = a.cur_tab.get();
    let new_tab = tr!("Нова вкладка", "Новая вкладка", "New tab");
    a.tabs
        .borrow()
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let p = if i == cur { a.path.borrow().clone() } else { t.path.clone() };
            p.map(|p| file_name(&p)).unwrap_or_else(|| new_tab.clone())
        })
        .collect()
}

/// Занято фоновой работой текущего документа: переключать вкладку нельзя.
fn busy(a: &App) -> bool {
    let b = a.opening.get() || a.saving.get() || a.stats_running.get() || a.diff_cancel.borrow().is_some();
    if b {
        a.set_status(0, &tr!(
            "Зачекайте: ще триває відкриття, збереження або підрахунок",
            "Подождите: ещё идёт открытие, сохранение или подсчёт",
            "Please wait: opening, saving or counting is still in progress"
        ));
    }
    b
}

/// Сложить состояние текущей вкладки из `App` в `Tab`.
fn stash(a: &App) {
    let cur = a.cur_tab.get();
    let doc = a.doc();
    let sel = match (&doc, unsafe { selected_node(a) }) {
        (Some(d), Some(n)) => outline::node_offset(&d.view(), &n),
        _ => None,
    };
    let mut tabs = a.tabs.borrow_mut();
    let t = &mut tabs[cur];
    t.path = a.path.borrow().clone();
    t.doc = doc;
    t.enc = a.enc_override.borrow().clone();
    t.zip = a.zip_entry.borrow().clone();
    t.sel = sel;
    t.watch = a.watch.get();
    t.history = std::mem::take(&mut *a.history.borrow_mut());
}

/// Сделать вкладку `i` текущей: развернуть её состояние в `App`.
fn load(a: &Rc<App>, i: usize) {
    stop_search(a);
    clear_document(a);
    a.cur_tab.set(i);
    let (path, doc, sel, history) = {
        let mut tabs = a.tabs.borrow_mut();
        let t = &mut tabs[i];
        *a.enc_override.borrow_mut() = t.enc.clone();
        *a.zip_entry.borrow_mut() = t.zip.clone();
        a.watch.set(t.watch);
        (t.path.clone(), t.doc.take(), t.sel, std::mem::take(&mut t.history))
    };
    *a.path.borrow_mut() = path.clone();
    a.change_noted.set(false);
    match (path, doc) {
        (Some(p), Some(doc)) => {
            let after = sel.map(AfterOpen::Restore).unwrap_or(AfterOpen::Nothing);
            show_doc(a, &p, doc, after, true, false);
            *a.history.borrow_mut() = history;
        }
        _ => {
            unsafe { set_text(a.hwnd.get(), &format!("JView {}", jview_core::version())) };
            a.set_status(0, &open_hint());
            *a.history.borrow_mut() = History::new();
            unsafe { rebuild_marks_menu(a) };
        }
    }
    unsafe {
        update_enc_menu(a);
        layout(a);
        if a.doc().is_none() {
            SetFocus(a.start.get());
        }
    }
    redraw(a);
}

/// Номер вкладки, где уже открыт этот файл.
fn find(a: &App, p: &Path) -> Option<usize> {
    let cur = a.cur_tab.get();
    a.tabs.borrow().iter().enumerate().position(|(i, t)| {
        if i == cur {
            a.doc().is_some() && a.path.borrow().as_deref().is_some_and(|x| same_file(x, p))
        } else {
            t.path.as_deref().is_some_and(|x| same_file(x, p))
        }
    })
}

/// Открыть файл: в текущей вкладке, если она пустая, иначе в новой.
/// Если файл уже открыт — перейти на его вкладку.
pub(super) fn open_in_tab(a: &Rc<App>, path: PathBuf) {
    if a.opening.get() {
        a.pending_open.borrow_mut().push_back(path);
        return;
    }
    if let Some(i) = find(a, &path) {
        switch(a, i);
        return;
    }
    if a.doc().is_some() {
        if busy(a) {
            return;
        }
        stash(a);
        let n = {
            let mut tabs = a.tabs.borrow_mut();
            tabs.push(Tab::default());
            tabs.len() - 1
        };
        load(a, n);
    }
    open_path(a, path);
    redraw(a);
}

/// Открыть следующий файл из очереди (перетащили несколько файлов сразу).
pub(super) fn open_pending(a: &Rc<App>) {
    if a.opening.get() {
        return;
    }
    let next = a.pending_open.borrow_mut().pop_front();
    if let Some(p) = next {
        open_in_tab(a, p);
    }
}

/// Новая пустая вкладка (стартовый экран).
pub(super) fn new_tab(a: &Rc<App>) {
    if a.doc().is_none() && a.tabs.borrow().len() == 1 {
        return;
    }
    if busy(a) {
        return;
    }
    stash(a);
    let n = {
        let mut tabs = a.tabs.borrow_mut();
        tabs.push(Tab::default());
        tabs.len() - 1
    };
    load(a, n);
}

pub(super) fn switch(a: &Rc<App>, i: usize) {
    if i == a.cur_tab.get() || i >= a.tabs.borrow().len() || busy(a) {
        return;
    }
    stash(a);
    load(a, i);
}

/// Следующая (+1) или предыдущая (−1) вкладка по кругу.
pub(super) fn step(a: &Rc<App>, delta: isize) {
    let n = a.tabs.borrow().len() as isize;
    if n > 1 {
        switch(a, (a.cur_tab.get() as isize + delta).rem_euclid(n) as usize);
    }
}

pub(super) fn close(a: &Rc<App>, i: usize) {
    let cur = a.cur_tab.get();
    let n = a.tabs.borrow().len();
    if i >= n {
        return;
    }
    if i != cur {
        a.tabs.borrow_mut().remove(i);
        if i < cur {
            a.cur_tab.set(cur - 1);
        }
        unsafe { layout(a) };
        redraw(a);
        return;
    }
    if busy(a) {
        return;
    }
    if n == 1 {
        // единственная вкладка — просто закрыть файл
        a.tabs.borrow_mut()[0] = Tab::default();
        load(a, 0);
        return;
    }
    stop_search(a);
    clear_document(a);
    a.tabs.borrow_mut().remove(i);
    load(a, i.min(n - 2));
}

pub(super) fn close_current(a: &Rc<App>) {
    close(a, a.cur_tab.get());
}

/// Перерисовать полосу вкладок (и показать или спрятать её).
pub(super) fn redraw(a: &App) {
    unsafe {
        let visible = a.tabs.borrow().len() > 1;
        let was = IsWindowVisible(a.tabbar.get()) != 0;
        if visible != was {
            layout(a);
        }
        InvalidateRect(a.tabbar.get(), std::ptr::null(), 1);
    }
}

pub(super) fn bar_visible(a: &App) -> bool {
    a.tabs.borrow().len() > 1
}

pub(super) fn bar_height(a: &App) -> i32 {
    a.s(28)
}

// ---------- полоса вкладок (своё окно: так она одинаково выглядит в светлой и тёмной теме) ----------

pub(super) unsafe fn create_bar(a: &App, hinst: HINSTANCE) -> HWND {
    unsafe {
        let class = wide("JViewTabs");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(bar_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        RegisterClassExW(&wc);
        CreateWindowExW(0, class.as_ptr(), std::ptr::null(), WS_CHILD, 0, 0, 10, 10, a.hwnd.get(), std::ptr::null_mut(), hinst, std::ptr::null())
    }
}

/// Прямоугольники вкладок и их кнопок «×».
unsafe fn rects(a: &App, hdc: HDC, width: i32, titles: &[String]) -> Vec<(RECT, RECT)> {
    unsafe {
        let h = bar_height(a);
        let close_w = a.s(20);
        let mut ws: Vec<i32> = titles
            .iter()
            .map(|t| {
                let w = wide(t);
                let mut sz: SIZE = std::mem::zeroed();
                GetTextExtentPoint32W(hdc, w.as_ptr(), (w.len() - 1) as i32, &mut sz);
                (sz.cx + a.s(16) + close_w).clamp(a.s(90), a.s(240))
            })
            .collect();
        let total: i32 = ws.iter().sum();
        if total > width && !ws.is_empty() {
            let each = (width / ws.len() as i32).max(a.s(48));
            ws.iter_mut().for_each(|w| *w = each);
        }
        let mut x = 0;
        ws.iter()
            .map(|&w| {
                let r = RECT { left: x, top: a.s(3), right: x + w - a.s(2), bottom: h };
                let c = RECT { left: r.right - close_w, top: r.top, right: r.right - a.s(2), bottom: r.bottom };
                x += w;
                (r, c)
            })
            .collect()
    }
}

unsafe fn hit(a: &App, hwnd: HWND, x: i32, y: i32) -> Option<(usize, bool)> {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let hdc = GetDC(hwnd);
        let old = SelectObject(hdc, a.font.get() as HGDIOBJ);
        let rs = rects(a, hdc, rc.right, &titles(a));
        SelectObject(hdc, old);
        ReleaseDC(hwnd, hdc);
        let pt = POINT { x, y };
        rs.iter().position(|(r, _)| PtInRect(r, pt) != 0).map(|i| (i, PtInRect(&rs[i].1, pt) != 0))
    }
}

unsafe fn paint(a: &App, hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        // двойная буферизация, чтобы не мигало
        let mem = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, rc.right.max(1), rc.bottom.max(1));
        let old_bmp = SelectObject(mem, bmp as HGDIOBJ);
        let old_font = SelectObject(mem, a.font.get() as HGDIOBJ);
        let dark_on = a.dark.get();
        FillRect(mem, &rc, a.br_panel.get());
        SetBkMode(mem, TRANSPARENT as i32);
        let titles = titles(a);
        let cur = a.cur_tab.get();
        let (text, dim) = if dark_on { (dark::TEXT, dark::GRAYED) } else { (GetSysColor(COLOR_WINDOWTEXT), GetSysColor(COLOR_GRAYTEXT)) };
        let line = CreateSolidBrush(if dark_on { dark::LINE } else { GetSysColor(COLOR_3DSHADOW) });
        let accent = CreateSolidBrush(GetSysColor(COLOR_HIGHLIGHT));
        for (i, (r, c)) in rects(a, mem, rc.right, &titles).iter().enumerate() {
            if i == cur {
                FillRect(mem, r, a.br_bg.get());
                let bar = RECT { left: r.left, top: r.top, right: r.right, bottom: r.top + a.s(2) };
                FillRect(mem, &bar, accent);
            } else {
                // тонкий разделитель справа
                let sepr = RECT { left: r.right, top: r.top + a.s(5), right: r.right + 1, bottom: r.bottom - a.s(5) };
                FillRect(mem, &sepr, line);
            }
            SetTextColor(mem, if i == cur { text } else { dim });
            let mut tr_ = RECT { left: r.left + a.s(8), top: r.top, right: c.left, bottom: r.bottom };
            let mut w = wide(&titles[i]);
            DrawTextW(mem, w.as_mut_ptr(), -1, &mut tr_, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
            let mut cr = *c;
            let mut x = wide("×");
            DrawTextW(mem, x.as_mut_ptr(), -1, &mut cr, DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX);
        }
        let bottom = RECT { left: 0, top: rc.bottom - 1, right: rc.right, bottom: rc.bottom };
        FillRect(mem, &bottom, line);
        DeleteObject(line as HGDIOBJ);
        DeleteObject(accent as HGDIOBJ);
        BitBlt(hdc, 0, 0, rc.right, rc.bottom, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old_font);
        SelectObject(mem, old_bmp);
        DeleteObject(bmp as HGDIOBJ);
        DeleteDC(mem);
        EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn bar_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let Some(a) = app() else { return DefWindowProcW(hwnd, msg, wp, lp) };
        let (x, y) = (loword(lp), hiword(lp));
        match msg {
            WM_PAINT => {
                paint(&a, hwnd);
                0
            }
            WM_ERASEBKGND => 1,
            WM_LBUTTONDOWN => {
                match hit(&a, hwnd, x, y) {
                    Some((i, true)) => close(&a, i),
                    Some((i, false)) => switch(&a, i),
                    None => {}
                }
                0
            }
            WM_MBUTTONUP => {
                if let Some((i, _)) = hit(&a, hwnd, x, y) {
                    close(&a, i);
                }
                0
            }
            WM_LBUTTONDBLCLK => {
                if hit(&a, hwnd, x, y).is_none() {
                    new_tab(&a);
                }
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

// ---------- стартовый экран: недавние файлы ----------

pub(super) unsafe fn create_start(a: &App, hinst: HINSTANCE) -> HWND {
    unsafe {
        let list = child(
            a,
            hinst,
            WS_EX_CLIENTEDGE,
            WC_LISTVIEWW,
            "",
            WS_TABSTOP | LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS | LVS_NOSORTHEADER,
            ID_START,
        );
        let ex = (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize;
        send(list, LVM_SETEXTENDEDLISTVIEWSTYLE, ex as usize, ex);
        for (i, w) in [300, 420, 100, 150].iter().enumerate() {
            let mut t = wide("");
            let mut col: LVCOLUMNW = std::mem::zeroed();
            col.mask = LVCF_TEXT | LVCF_WIDTH | LVCF_FMT;
            col.fmt = if i == 2 { LVCFMT_RIGHT } else { LVCFMT_LEFT };
            col.cx = a.s(*w);
            col.pszText = t.as_mut_ptr();
            send(list, LVM_INSERTCOLUMNW, i, &col as *const _ as isize);
        }
        list
    }
}

fn modified_text(m: &std::fs::Metadata) -> String {
    let Ok(t) = m.modified() else { return String::new() };
    let Ok(d) = t.duration_since(std::time::UNIX_EPOCH) else { return String::new() };
    // местное время через FileTimeToLocalFileTime + FileTimeToSystemTime
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ft100 = d.as_nanos() as u64 / 100 + 116_444_736_000_000_000;
    let ft = FILETIME { dwLowDateTime: ft100 as u32, dwHighDateTime: (ft100 >> 32) as u32 };
    unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut local: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&ft, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0 {
            return String::new();
        }
        format!("{:02}.{:02}.{} {:02}:{:02}", local.wDay, local.wMonth, local.wYear, local.wHour, local.wMinute)
    }
}

/// Заполнить список недавних файлов (и подписи колонок на текущем языке).
pub(super) fn fill_start(a: &App) {
    unsafe {
        let list = a.start.get();
        for (i, name) in [
            tr!("Нещодавні файли (Enter — відкрити, Delete — прибрати зі списку)", "Недавние файлы (Enter — открыть, Delete — убрать из списка)", "Recent files (Enter to open, Delete to remove)"),
            tr!("Папка", "Папка", "Folder"),
            tr!("Розмір", "Размер", "Size"),
            tr!("Змінено", "Изменён", "Modified"),
        ]
        .iter()
        .enumerate()
        {
            let mut t = wide(name);
            let mut col: LVCOLUMNW = std::mem::zeroed();
            col.mask = LVCF_TEXT;
            col.pszText = t.as_mut_ptr();
            send(list, LVM_SETCOLUMNW, i, &col as *const _ as isize);
        }
        send(list, LVM_DELETEALLITEMS, 0, 0);
        let recent = a.recent.borrow().clone();
        for (i, p) in recent.iter().enumerate() {
            let meta = std::fs::metadata(p).ok();
            let cells = [
                file_name(p),
                p.parent().map(|d| d.display().to_string()).unwrap_or_default(),
                match &meta {
                    Some(m) => human_size(m.len()),
                    None => tr!("немає файлу", "нет файла", "missing"),
                },
                meta.as_ref().map(modified_text).unwrap_or_default(),
            ];
            for (c, text) in cells.iter().enumerate() {
                let mut t = wide(text);
                let mut it: LVITEMW = std::mem::zeroed();
                it.mask = LVIF_TEXT;
                it.iItem = i as i32;
                it.iSubItem = c as i32;
                it.pszText = t.as_mut_ptr();
                if c == 0 {
                    send(list, LVM_INSERTITEMW, 0, &it as *const _ as isize);
                } else {
                    send(list, LVM_SETITEMTEXTW, i, &it as *const _ as isize);
                }
            }
        }
        if !recent.is_empty() {
            let mut it: LVITEMW = std::mem::zeroed();
            it.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
            it.state = LVIS_SELECTED | LVIS_FOCUSED;
            send(list, LVM_SETITEMSTATE, 0, &it as *const _ as isize);
        }
    }
}

/// Показывать ли стартовый экран вместо дерева.
pub(super) fn start_visible(a: &App) -> bool {
    a.doc().is_none() && !a.opening.get()
}

/// Двойной щелчок или Enter в списке недавних.
pub(super) fn start_activate(a: &Rc<App>, i: i32) {
    if i < 0 {
        return;
    }
    let p = a.recent.borrow().get(i as usize).cloned();
    if let Some(p) = p {
        open_in_tab(a, p);
    }
}

/// Delete в списке недавних — убрать файл из списка.
pub(super) fn start_delete(a: &App) {
    let i = unsafe { send(a.start.get(), LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize) };
    if i < 0 {
        return;
    }
    let p = a.recent.borrow().get(i as usize).cloned();
    if let Some(p) = p {
        forget_recent(a, &p);
        let n = a.recent.borrow().len();
        if n > 0 {
            let mut it: LVITEMW = unsafe { std::mem::zeroed() };
            it.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
            it.state = LVIS_SELECTED | LVIS_FOCUSED;
            unsafe { send(a.start.get(), LVM_SETITEMSTATE, (i as usize).min(n - 1), &it as *const _ as isize) };
        }
    }
}
