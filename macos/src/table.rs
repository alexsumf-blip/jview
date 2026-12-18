//! Вид → Таблица (⌘T): массив объектов (или NDJSON) таблицей, строки
//! подгружаются по мере прокрутки; выделенная строка показывается в дереве.
//! Экспорт в CSV (для Excel — с «;» и BOM).

use crate::ui::{alert, ask, label, ns, rect, save_panel};
use crate::viewer::{by_id, Viewer};
use jview_core::table::Table;
use jview_core::{tr, Document};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSAutoresizingMaskOptions as M, NSBackingStoreType, NSButton, NSControlTextEditingDelegate, NSScrollView, NSTableColumn, NSTableView,
    NSTableViewColumnAutoresizingStyle, NSTableViewDataSource, NSTableViewDelegate, NSWindow, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{MainThreadMarker, NSInteger, NSNotification, NSObject, NSString};
use std::cell::{OnceCell, RefCell};
use std::sync::Arc;

const PAGE: u64 = 200;
const CELL_CHARS: usize = 300;

thread_local! {
    static TABLES: RefCell<Vec<Retained<TableWin>>> = const { RefCell::new(Vec::new()) };
}

pub struct TableIvars {
    owner: usize,
    doc: Arc<Document>,
    table: Table,
    /// Подгруженные строки: (номер первой, ячейки).
    cache: RefCell<(u64, Vec<Vec<Retained<NSString>>>)>,
    window: OnceCell<Retained<NSWindow>>,
    view: OnceCell<Retained<NSTableView>>,
}

define_class!(
    // SAFETY: NSObject не требует ничего особого от подклассов, Drop не реализован.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = TableIvars]
    pub struct TableWin;

    unsafe impl NSObjectProtocol for TableWin {}

    unsafe impl NSTableViewDataSource for TableWin {
        #[unsafe(method(numberOfRowsInTableView:))]
        fn rows_count(&self, _t: &NSTableView) -> NSInteger {
            self.ivars().table.rows().min(isize::MAX as u64) as NSInteger
        }

        #[unsafe(method_id(tableView:objectValueForTableColumn:row:))]
        fn value(&self, _t: &NSTableView, col: Option<&NSTableColumn>, row: NSInteger) -> Option<Retained<AnyObject>> {
            self.cell(col, row)
        }
    }

    unsafe impl NSControlTextEditingDelegate for TableWin {}

    unsafe impl NSTableViewDelegate for TableWin {
        #[unsafe(method(tableViewSelectionDidChange:))]
        fn selection_changed(&self, _n: &NSNotification) {
            self.row_selected();
        }
    }

    unsafe impl NSWindowDelegate for TableWin {
        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, _n: &NSNotification) {
            if let Some(t) = self.ivars().view.get() {
                // SAFETY: None — допустимое значение.
                unsafe {
                    t.setDataSource(None);
                    t.setDelegate(None);
                }
            }
            if let Some(w) = self.ivars().window.get() {
                w.setDelegate(None);
            }
            let me = self as *const TableWin as usize;
            crate::ui::on_main(move |_| TABLES.with(|v| v.borrow_mut().retain(|x| &**x as *const TableWin as usize != me)));
        }
    }

    impl TableWin {
        #[unsafe(method(exportCsv:))]
        fn export_csv_action(&self, _sender: Option<&AnyObject>) {
            self.export_csv();
        }
    }
);

impl TableWin {
    fn cell(&self, col: Option<&NSTableColumn>, row: NSInteger) -> Option<Retained<AnyObject>> {
        let ci: usize = col?.identifier().to_string().parse().ok()?;
        let row = row.max(0) as u64;
        let iv = self.ivars();
        {
            let c = iv.cache.borrow();
            if row < c.0 || row >= c.0 + c.1.len() as u64 {
                drop(c);
                let first = row - row % PAGE;
                let v = iv.doc.view();
                let kids = iv.table.row_children(&v, first, PAGE as usize);
                let rows = kids
                    .iter()
                    .map(|r| iv.table.cells(&v, r, CELL_CHARS).iter().map(|s| ns(&s.replace(['\t', '\n', '\r'], " "))).collect())
                    .collect();
                *iv.cache.borrow_mut() = (first, rows);
            }
        }
        let c = iv.cache.borrow();
        let s = c.1.get((row - c.0) as usize)?.get(ci)?.clone();
        Some(Retained::into_super(Retained::into_super(s)))
    }

    fn row_selected(&self) {
        let Some(t) = self.ivars().view.get() else { return };
        let row = t.selectedRow();
        if row < 0 {
            return;
        }
        let iv = self.ivars();
        if let (Some(off), Some(v)) = (iv.table.row_offset(&iv.doc.view(), row as u64), by_id(iv.owner)) {
            v.reveal(off);
        }
    }

    fn export_csv(&self) {
        let mtm = self.mtm();
        let iv = self.ivars();
        let Some(owner) = by_id(iv.owner) else { return };
        let excel = tr!("CSV для Excel (;)", "CSV для Excel (;)", "CSV for Excel (;)");
        let plain = tr!("CSV (,)", "CSV (,)", "CSV (,)");
        let cancel = tr!("Скасувати", "Отмена", "Cancel");
        let choice = ask(mtm, &tr!("Експорт у CSV", "Экспорт в CSV", "Export to CSV"), &iv.table.describe(), &[&excel, &plain, &cancel]);
        if choice > 1 {
            return;
        }
        let for_excel = choice == 0;
        let stem = iv.doc.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "table".into());
        let Some(dest) = save_panel(mtm, &format!("{stem}.csv")) else { return };
        let (doc, table) = (iv.doc.clone(), iv.table.clone());
        owner.start_job(
            tr!("Експорт у CSV…", "Экспорт в CSV…", "Exporting to CSV…"),
            move |progress| -> Result<Option<std::path::PathBuf>, String> {
                let r = (|| -> std::io::Result<bool> {
                    let f = std::fs::File::create(&dest)?;
                    let mut w = std::io::BufWriter::with_capacity(1 << 20, f);
                    let done = table.export_csv(&doc.view(), if for_excel { b';' } else { b',' }, for_excel, &mut w, &mut |d, t| progress("", d, t))?;
                    std::io::Write::flush(&mut w)?;
                    Ok(done)
                })();
                match r {
                    Ok(true) => Ok(Some(dest)),
                    Ok(false) => {
                        let _ = std::fs::remove_file(&dest);
                        Ok(None)
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&dest);
                        Err(e.to_string())
                    }
                }
            },
            |v, r| match r {
                Ok(Some(d)) => {
                    let d = d.display();
                    v.set_status(&tr!("Збережено: {d}", "Сохранено: {d}", "Saved: {d}"));
                }
                Ok(None) => {}
                Err(e) => alert(v.mtm(), &tr!("Не вдалося зберегти", "Не удалось сохранить", "Cannot save"), &e, true),
            },
        );
    }
}

impl Viewer {
    /// Показать выбранный узел (или весь NDJSON) таблицей.
    pub(crate) fn show_table(&self) {
        let mtm = self.mtm();
        let Some(doc) = self.doc() else { return };
        let v = doc.view();
        let t = match self.selected() {
            Some((_, it)) => Table::for_node(&v, &it.ivars().node).or_else(|| Table::for_document(&v)),
            None => Table::for_document(&v),
        };
        let Some(table) = t else {
            alert(
                mtm,
                &tr!("Це не схоже на таблицю", "Это не похоже на таблицу", "This doesn't look like a table"),
                &tr!(
                    "Виберіть у дереві масив об’єктів (або елемент XML з однаковими дочірніми елементами).",
                    "Выберите в дереве массив объектов (или элемент XML с одинаковыми дочерними элементами).",
                    "Select an array of objects in the tree (or an XML element with repeating children)."
                ),
                false,
            );
            return;
        };
        open_window(mtm, self.ivars().id, doc, table);
    }
}

fn open_window(mtm: MainThreadMarker, owner: usize, doc: Arc<Document>, table: Table) {
    let (w, h) = (960.0, 600.0);
    let name = doc.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let describe = table.describe();
    let cols: Vec<String> = table.columns.iter().map(|c| c.name.clone()).collect();
    let this = TableWin::alloc(mtm).set_ivars(TableIvars {
        owner,
        doc,
        table,
        cache: RefCell::new((0, Vec::new())),
        window: OnceCell::new(),
        view: OnceCell::new(),
    });
    // SAFETY: init у NSObject.
    let this: Retained<TableWin> = unsafe { msg_send![super(this), init] };

    // SAFETY: окно хранится в TableWin (setReleasedWhenClosed(false)).
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect(0.0, 0.0, w, h),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: см. выше.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&ns(&tr!("Таблиця — {name}", "Таблица — {name}", "Table — {name}")));
    let content = window.contentView().expect("contentView");

    let bottom = 40.0;
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(0.0, bottom, w, h - bottom));
    scroll.setAutoresizingMask(M::ViewWidthSizable | M::ViewHeightSizable);
    scroll.setHasVerticalScroller(true);
    scroll.setHasHorizontalScroller(true);
    let tv = NSTableView::initWithFrame(NSTableView::alloc(mtm), rect(0.0, 0.0, w, h - bottom));
    for (i, c) in cols.iter().enumerate() {
        let col = NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), &ns(&i.to_string()));
        col.setTitle(&ns(c));
        col.setWidth(if i == 0 { 70.0 } else { 160.0 });
        tv.addTableColumn(&col);
    }
    tv.setUsesAlternatingRowBackgroundColors(true);
    tv.setColumnAutoresizingStyle(NSTableViewColumnAutoresizingStyle::NoColumnAutoresizing);
    // SAFETY: TableWin живёт, пока открыто окно (отвязывается в windowWillClose).
    unsafe {
        tv.setDataSource(Some(ProtocolObject::from_ref(&*this)));
        tv.setDelegate(Some(ProtocolObject::from_ref(&*this)));
    }
    scroll.setDocumentView(Some(&tv));
    content.addSubview(&scroll);

    let info = label(mtm, &describe);
    info.setFrame(rect(12.0, 11.0, w - 230.0, 18.0));
    info.setAutoresizingMask(M::ViewWidthSizable | M::ViewMaxYMargin);
    content.addSubview(&info);
    let target: &AnyObject = this.as_ref();
    // SAFETY: действие exportCsv: реализовано в TableWin.
    let btn = unsafe { NSButton::buttonWithTitle_target_action(&ns(&tr!("Експорт у CSV…", "Экспорт в CSV…", "Export to CSV…")), Some(target), Some(sel!(exportCsv:)), mtm) };
    btn.setFrame(rect(w - 200.0, 6.0, 188.0, 28.0));
    btn.setAutoresizingMask(M::ViewMinXMargin | M::ViewMaxYMargin);
    content.addSubview(&btn);

    window.setDelegate(Some(ProtocolObject::from_ref(&*this)));
    window.center();
    window.makeKeyAndOrderFront(None);
    let _ = this.ivars().window.set(window);
    let _ = this.ivars().view.set(tv);
    TABLES.with(|v| v.borrow_mut().push(this));
}
