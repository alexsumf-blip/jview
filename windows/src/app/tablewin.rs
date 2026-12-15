//! Окно «Таблица»: массив однотипных объектов (строки NDJSON, повторяющиеся
//! элементы XML) в виде таблицы и выгрузка в CSV.

use super::*;
use jview_core::table::Table;

const ID_TLIST: i32 = 300;
const ID_TLABEL: i32 = 301;
const ID_TCSV: i32 = 302;
const ID_TPROG: i32 = 303;
const WM_CSV_PROGRESS: u32 = WM_APP + 21;
const WM_CSV_DONE: u32 = WM_APP + 22;
/// Сколько символов показывать в ячейке.
const CELL_CHARS: usize = 200;

struct TableWin {
    hwnd: HWND,
    list: HWND,
    label: HWND,
    btn: HWND,
    /// Полоска прогресса выгрузки в CSV (видна во время выгрузки).
    prog: HWND,
    doc: Arc<Document>,
    table: Table,
    title: String,
    cache: HashMap<usize, Vec<Vec<u16>>>,
    exporting: bool,
    csv_result: Arc<Mutex<Option<(PathBuf, Result<bool, String>)>>>,
}

thread_local! {
    static TW: RefCell<Option<TableWin>> = const { RefCell::new(None) };
}

/// Показать выбранный узел (или весь документ NDJSON) таблицей.
pub(super) unsafe fn open_table(a: &App) {
    unsafe {
        let Some(doc) = a.doc() else {
            message(a, &tr!("Спочатку відкрийте файл.", "Сначала откройте файл.", "Open a file first."), MB_ICONINFORMATION);
            return;
        };
        let v = doc.view();
        let node = selected_node(a);
        let table = match &node {
            Some(n) => Table::for_node(&v, n),
            None => Table::for_document(&v),
        };
        let Some(table) = table else {
            message(
                a,
                &tr!(
                    "Виберіть у дереві масив (наприклад, список записів) або елемент XML з повторюваними дочірніми елементами.",
                    "Выберите в дереве массив (например, список записей) или элемент XML с повторяющимися дочерними элементами.",
                    "Select an array in the tree (for example, a list of records) or an XML element with repeated child elements."
                ),
                MB_ICONINFORMATION,
            );
            return;
        };
        let title = match &node {
            Some(n) if !matches!(n, Node::Value { child, .. } if !outline::is_container(child.kind)) && table.container.kind != jview_core::CKind::Document => {
                outline::node_path(&v, n)
            }
            _ => doc.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        };
        close_table();
        create(a, doc.clone(), table, title);
    }
}

pub(super) fn close_table() {
    let h = TW.with(|t| t.borrow().as_ref().map(|w| w.hwnd));
    if let Some(h) = h {
        unsafe { DestroyWindow(h) };
    }
}

unsafe fn create(a: &App, doc: Arc<Document>, table: Table, title: String) {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide("JViewTable");
        static REGISTERED: std::sync::Once = std::sync::Once::new();
        REGISTERED.call_once(|| {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(table_proc),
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
        });
        let caption = wide(&format!("{} — {title}", tr!("Таблиця", "Таблица", "Table")));
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            caption.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            a.s(1000),
            a.s(600),
            a.hwnd.get(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        let mk = |ex: u32, cls: *const u16, text: &str, style: u32, id: i32| {
            let t = wide(text);
            let h = CreateWindowExW(ex, cls, t.as_ptr(), WS_CHILD | WS_VISIBLE | style, 0, 0, 10, 10, hwnd, id as usize as HMENU, hinst, std::ptr::null());
            send(h, WM_SETFONT, a.font.get() as usize, 1);
            h
        };
        let list = mk(
            WS_EX_CLIENTEDGE,
            WC_LISTVIEWW,
            "",
            WS_TABSTOP | LVS_REPORT | LVS_OWNERDATA | LVS_SINGLESEL | LVS_SHOWSELALWAYS,
            ID_TLIST,
        );
        let ex = (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER | LVS_EX_GRIDLINES) as isize;
        send(list, LVM_SETEXTENDEDLISTVIEWSTYLE, ex as usize, ex);
        for (i, c) in table.columns.iter().enumerate() {
            let mut t = wide(&c.name);
            let mut col: LVCOLUMNW = std::mem::zeroed();
            col.mask = LVCF_TEXT | LVCF_WIDTH;
            col.cx = a.s(if i == 0 { 70 } else { 140 });
            col.pszText = t.as_mut_ptr();
            send(list, LVM_INSERTCOLUMNW, i, &col as *const _ as isize);
        }
        send(list, LVM_SETITEMCOUNT, table.rows().min(i32::MAX as u64) as usize, 0);
        let label = mk(0, WC_STATICW, "", 0x200 /* SS_CENTERIMAGE */ | 0x4000 /* SS_ENDELLIPSIS */, ID_TLABEL);
        let btn = mk(0, WC_BUTTONW, &tr!("Експорт у CSV…", "Экспорт в CSV…", "Export to CSV…"), WS_TABSTOP | BS_PUSHBUTTON as u32, ID_TCSV);
        let prog = mk(0, PROGRESS_CLASSW, "", 0, ID_TPROG);
        send(prog, PBM_SETRANGE32, 0, 1000);
        ShowWindow(prog, SW_HIDE);
        if a.dark.get() {
            theme::allow_dark(hwnd, true);
            theme::title_bar(hwnd, true);
            theme::set_theme(list, Some(if theme::dark_supported() { "DarkMode_Explorer" } else { "Explorer" }));
            send(list, LVM_SETBKCOLOR, 0, dark::BG as isize);
            send(list, LVM_SETTEXTBKCOLOR, 0, dark::BG as isize);
            send(list, LVM_SETTEXTCOLOR, 0, dark::TEXT as isize);
            let header = send(list, LVM_GETHEADER, 0, 0) as HWND;
            if !header.is_null() && theme::dark_supported() {
                theme::set_theme(header, Some("DarkMode_ItemsView"));
            }
            theme::set_theme(btn, Some(if theme::dark_supported() { "DarkMode_Explorer" } else { "Explorer" }));
        }
        let desc = table.describe();
        set_text(label, &format!("{desc}. {}", tr!("Подвійний клік — показати рядок у дереві.", "Двойной клик — показать строку в дереве.", "Double-click a row to show it in the tree.")));
        TW.with(|t| {
            *t.borrow_mut() = Some(TableWin {
                hwnd,
                list,
                label,
                btn,
                prog,
                doc,
                table,
                title,
                cache: HashMap::new(),
                exporting: false,
                csv_result: Arc::new(Mutex::new(None)),
            })
        });
        layout_table(a, hwnd);
        ShowWindow(hwnd, SW_SHOW);
        SetFocus(list);
    }
}

unsafe fn layout_table(a: &App, hwnd: HWND) {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        let bar = a.s(34);
        let pad = a.s(4);
        TW.with(|t| {
            if let Some(tw) = t.borrow().as_ref() {
                MoveWindow(tw.list, 0, 0, w, (h - bar).max(0), 1);
                let bw = a.s(150);
                // во время выгрузки справа от надписи — полоска прогресса
                let pw = if tw.exporting { a.s(160) } else { 0 };
                MoveWindow(tw.label, pad * 2, h - bar + pad, (w - bw - pw - pad * 6).max(0), bar - pad * 2, 1);
                MoveWindow(tw.prog, w - bw - pw - pad * 3, h - bar + pad * 2, pw, bar - pad * 4, 1);
                MoveWindow(tw.btn, w - bw - pad * 2, h - bar + pad, bw, bar - pad * 2, 1);
            }
        });
    }
}

/// Тексты ячеек строки (из кэша или из файла).
fn fill_cache(tw: &mut TableWin, from: usize, to: usize) {
    if tw.cache.len() > 20_000 {
        tw.cache.clear();
    }
    let v = tw.doc.view();
    let mut i = from;
    while i <= to {
        if tw.cache.contains_key(&i) {
            i += 1;
            continue;
        }
        // подряд идущие отсутствующие строки — одним чтением
        let mut j = i;
        while j < to && !tw.cache.contains_key(&(j + 1)) {
            j += 1;
        }
        let rows = tw.table.row_children(&v, i as u64, j - i + 1);
        for (k, r) in rows.iter().enumerate() {
            let cells = tw.table.cells(&v, r, CELL_CHARS).into_iter().map(|c| wide(&c.replace(['\r', '\n', '\t'], " "))).collect();
            tw.cache.insert(i + k, cells);
        }
        if rows.is_empty() {
            break;
        }
        i = j + 1;
    }
}

unsafe fn export_csv(a: &App, hwnd: HWND) {
    unsafe {
        let (doc, table, title, slot, busy) = match TW.with(|t| {
            t.borrow().as_ref().map(|w| (w.doc.clone(), w.table.clone(), w.title.clone(), w.csv_result.clone(), w.exporting))
        }) {
            Some(x) => x,
            None => return,
        };
        if busy {
            return;
        }
        let mut buf = vec![0u16; 32768];
        let base: String = title.trim_start_matches('$').trim_start_matches(['.', '/']).chars().map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).take(60).collect();
        let name = format!("{}.csv", if base.is_empty() { "table".to_string() } else { base });
        for (i, c) in name.encode_utf16().take(buf.len() - 1).enumerate() {
            buf[i] = c;
        }
        let filter: Vec<u16> = tr!(
            "CSV для Excel (роздільник ;)\0*.csv\0CSV (роздільник ,)\0*.csv\0\0",
            "CSV для Excel (разделитель ;)\0*.csv\0CSV (разделитель ,)\0*.csv\0\0",
            "CSV for Excel (; separator)\0*.csv\0CSV (, separator)\0*.csv\0\0"
        )
        .encode_utf16()
        .collect();
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = hwnd;
        ofn.lpstrFilter = filter.as_ptr();
        // в английской Windows Excel ждёт запятую, в русской и украинской — точку с запятой
        ofn.nFilterIndex = if i18n::lang() == Lang::En { 2 } else { 1 };
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as u32;
        ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_NOCHANGEDIR;
        let def = wide("csv");
        ofn.lpstrDefExt = def.as_ptr();
        if GetSaveFileNameW(&mut ofn) == 0 {
            return;
        }
        let excel = ofn.nFilterIndex == 1;
        let out = PathBuf::from(from_wide(&buf));
        TW.with(|t| {
            if let Some(w) = t.borrow_mut().as_mut() {
                w.exporting = true;
                EnableWindow(w.btn, 0);
                send(w.prog, PBM_SETPOS, 0, 0);
                ShowWindow(w.prog, SW_SHOW);
            }
        });
        layout_table(a, hwnd);
        let _ = a;
        let h = hwnd as isize;
        std::thread::spawn(move || {
            let r = (|| -> std::io::Result<bool> {
                let mut f = std::fs::File::create(&out)?;
                let v = doc.view();
                let mut last = u64::MAX;
                table.export_csv(&v, if excel { b';' } else { b',' }, excel, &mut f, &mut |d, t| {
                    let pm = if t > 0 { d * 1000 / t } else { 0 };
                    if pm / 10 != last / 10 {
                        last = pm;
                        PostMessageW(h as HWND, WM_CSV_PROGRESS, pm as usize, 0);
                    }
                    true
                })
            })();
            *slot.lock().unwrap() = Some((out, r.map_err(|e| e.to_string())));
            PostMessageW(h as HWND, WM_CSV_DONE, 0, 0);
        });
    }
}

unsafe extern "system" fn table_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let Some(a) = app() else { return DefWindowProcW(hwnd, msg, wp, lp) };
        match msg {
            WM_SIZE => {
                layout_table(&a, hwnd);
                0
            }
            WM_ERASEBKGND if a.dark.get() => {
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                FillRect(wp as HDC, &rc, a.br_panel.get());
                1
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN if a.dark.get() => {
                SetTextColor(wp as HDC, dark::PANEL_TEXT);
                SetBkColor(wp as HDC, dark::PANEL);
                a.br_panel.get() as LRESULT
            }
            WM_COMMAND => {
                if (wp & 0xFFFF) as i32 == ID_TCSV {
                    export_csv(&a, hwnd);
                }
                0
            }
            WM_CSV_PROGRESS => {
                let pct = wp / 10;
                TW.with(|t| {
                    if let Some(w) = t.borrow().as_ref() {
                        set_text(w.label, &tr!("Експорт у CSV… {pct}%", "Экспорт в CSV… {pct}%", "Exporting to CSV… {pct}%"));
                        send(w.prog, PBM_SETPOS, wp, 0);
                    }
                });
                0
            }
            WM_CSV_DONE => {
                let res = TW.with(|t| {
                    let mut b = t.borrow_mut();
                    let w = b.as_mut()?;
                    w.exporting = false;
                    EnableWindow(w.btn, 1);
                    ShowWindow(w.prog, SW_HIDE);
                    let r = w.csv_result.lock().unwrap().take()?;
                    Some((w.label, r))
                });
                layout_table(&a, hwnd);
                if let Some((label, (out, r))) = res {
                    let shown = out.display();
                    match r {
                        Ok(_) => set_text(label, &tr!("Збережено: {shown}", "Сохранено: {shown}", "Saved: {shown}")),
                        Err(e) => {
                            set_text(label, &tr!("Не вдалося зберегти", "Не удалось сохранить", "Could not save"));
                            let t = wide(&format!("{shown}\n\n{e}"));
                            let c = wide("JView");
                            MessageBoxW(hwnd, t.as_ptr(), c.as_ptr(), MB_OK | MB_ICONERROR);
                        }
                    }
                }
                0
            }
            WM_NOTIFY => {
                let hdr = &*(lp as *const NMHDR);
                if hdr.idFrom as i32 != ID_TLIST {
                    return DefWindowProcW(hwnd, msg, wp, lp);
                }
                match hdr.code {
                    LVN_GETDISPINFOW => {
                        let di = &mut *(lp as *mut NMLVDISPINFOW);
                        if di.item.mask & LVIF_TEXT != 0 {
                            let row = di.item.iItem as usize;
                            let col = di.item.iSubItem as usize;
                            TW.with(|t| {
                                if let Some(w) = t.borrow_mut().as_mut() {
                                    if !w.cache.contains_key(&row) {
                                        fill_cache(w, row, row);
                                    }
                                    if let Some(cell) = w.cache.get_mut(&row).and_then(|r| r.get_mut(col)) {
                                        di.item.pszText = cell.as_mut_ptr();
                                    }
                                }
                            });
                        }
                    }
                    LVN_ODCACHEHINT => {
                        let h = &*(lp as *const NMLVCACHEHINT);
                        TW.with(|t| {
                            if let Some(w) = t.borrow_mut().as_mut() {
                                fill_cache(w, h.iFrom.max(0) as usize, h.iTo.max(0) as usize);
                            }
                        });
                    }
                    LVN_ITEMACTIVATE | NM_DBLCLK => {
                        let row = send(hdr.hwndFrom, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
                        let off = TW.with(|t| {
                            t.borrow().as_ref().and_then(|w| {
                                if a.doc().is_some_and(|d| Arc::ptr_eq(&d, &w.doc)) && row >= 0 { w.table.row_offset(&w.doc.view(), row as u64) } else { None }
                            })
                        });
                        if let Some(o) = off {
                            reveal(&a, o);
                            SetForegroundWindow(a.hwnd.get());
                            SetFocus(a.tree.get());
                        }
                    }
                    _ => {}
                }
                0
            }
            WM_DESTROY => {
                TW.with(|t| {
                    let mut b = t.borrow_mut();
                    if b.as_ref().is_some_and(|w| w.hwnd == hwnd) {
                        *b = None;
                    }
                });
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
