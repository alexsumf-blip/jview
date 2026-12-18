//! Окно просмотра: поиск сверху, дерево слева, значение справа,
//! результаты поиска снизу, строка состояния.

use crate::ui::{self, alert, label, mono, ns, on_main, rect, text_alert};
use jview_core::outline::{self, Node};
use jview_core::{search, tr, Document, HitPlace, OpenOptions, Phase, Scope, SearchEnd, SearchOptions, ValueKind};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, ClassType, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAutoresizingMaskOptions, NSBackingStoreType, NSBezelStyle, NSButton, NSColor, NSControlTextEditingDelegate, NSUserInterfaceItemIdentification, NSDragOperation, NSDraggingInfo,
    NSFontAttributeName, NSForegroundColorAttributeName, NSLineBreakMode, NSModalResponseOK, NSOutlineView, NSOutlineViewDataSource, NSOutlineViewDelegate,
    NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypeString, NSPopUpButton, NSProgressIndicator, NSProgressIndicatorStyle,
    NSSavePanel, NSScrollView, NSSearchField, NSSplitView, NSSplitViewDividerStyle, NSTableColumn, NSTableView,
    NSTableViewColumnAutoresizingStyle, NSTableViewDataSource, NSTableViewDelegate, NSTextField, NSTextView, NSView, NSWindow,
    NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSInteger, NSMutableAttributedString, NSNotification, NSObject, NSRange, NSString, NSURL,
};
use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub const SAVE_PRETTY: isize = 0;
pub const SAVE_MINIFY: isize = 1;
pub const SAVE_AS_IS: isize = 2;
pub const SAVE_YAML: isize = 3;
/// XML для JSON-документа, JSON для XML-документа.
pub const SAVE_OTHER: isize = 9;

const MAX_HITS: usize = 10_000;
const VALUE_BYTES: usize = 2 << 20;
const COPY_BYTES: usize = 64 << 20;

// ---------- окна ----------

thread_local! {
    static VIEWERS: RefCell<Vec<Retained<Viewer>>> = const { RefCell::new(Vec::new()) };
}
static NEXT_ID: AtomicUsize = AtomicUsize::new(1);

pub fn count() -> usize {
    VIEWERS.with(|v| v.borrow().len())
}

pub(crate) fn by_id(id: usize) -> Option<Retained<Viewer>> {
    VIEWERS.with(|v| v.borrow().iter().find(|x| x.ivars().id == id).cloned())
}

/// Все окна просмотра.
pub fn all() -> Vec<Retained<Viewer>> {
    VIEWERS.with(|v| v.borrow().clone())
}

/// Окно просмотра, которое сейчас активно.
pub fn key_viewer(_mtm: MainThreadMarker) -> Option<Retained<Viewer>> {
    VIEWERS.with(|v| v.borrow().iter().find(|x| x.ui().window.isKeyWindow()).cloned())
}

/// Обновить список недавних файлов в пустых окнах.
pub fn refresh_start_screens() {
    let list: Vec<Retained<Viewer>> = VIEWERS.with(|v| v.borrow().clone());
    for v in list {
        if v.ivars().state.borrow().doc.is_none() && v.ivars().job.borrow().is_none() {
            v.show_start();
        }
    }
}

/// Пустое (без документа и без работы) окно — сперва активное.
pub fn find_empty() -> Option<Retained<Viewer>> {
    VIEWERS.with(|v| {
        let list = v.borrow();
        let empty = |x: &&Retained<Viewer>| x.ivars().state.borrow().doc.is_none() && x.ivars().job.borrow().is_none();
        list.iter().filter(empty).find(|x| x.ui().window.isKeyWindow()).or_else(|| list.iter().find(empty)).cloned()
    })
}

// ---------- узел дерева ----------

pub struct ItemIvars {
    pub(crate) node: Node,
    pub(crate) label: String,
    /// Длина «ключ: » в начале подписи (UTF-16), чтобы раскрасить значение.
    pub(crate) prefix: usize,
    pub(crate) expandable: bool,
    /// Тип значения; None — диапазон элементов.
    pub(crate) kind: Option<ValueKind>,
    pub(crate) children: RefCell<Option<Vec<Retained<TreeItem>>>>,
}

define_class!(
    // SAFETY: NSObject не требует ничего особого от подклассов, Drop не реализован.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = ItemIvars]
    pub struct TreeItem;

    unsafe impl NSObjectProtocol for TreeItem {}
);

impl TreeItem {
    fn new(mtm: MainThreadMarker, iv: ItemIvars) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(iv);
        // SAFETY: init у NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

fn make_items(mtm: MainThreadMarker, doc: &Document, nodes: Vec<Node>) -> Vec<Retained<TreeItem>> {
    let v = doc.view();
    nodes
        .into_iter()
        .map(|n| {
            let label = outline::label(&v, &n);
            let (prefix, kind) = match &n {
                Node::Value { child, in_array } => {
                    let p = if v.idx.xml {
                        String::new()
                    } else if let Some(k) = v.key_text(child) {
                        format!("{k}: ")
                    } else if *in_array {
                        format!("[{}] ", child.index)
                    } else {
                        String::new()
                    };
                    let p = if label.starts_with(&p) { p.encode_utf16().count() } else { 0 };
                    (p, Some(child.kind))
                }
                Node::Group { .. } => (0, None),
            };
            let expandable = outline::has_children(&v, &n);
            TreeItem::new(mtm, ItemIvars { node: n, label, prefix, expandable, kind, children: RefCell::new(None) })
        })
        .collect()
}

fn kind_color(kind: Option<ValueKind>) -> Retained<NSColor> {
    match kind {
        None => NSColor::secondaryLabelColor(),
        Some(ValueKind::String) | Some(ValueKind::Text) | Some(ValueKind::CData) => NSColor::systemGreenColor(),
        Some(ValueKind::Number) => NSColor::systemBlueColor(),
        Some(ValueKind::Bool) | Some(ValueKind::Null) => NSColor::systemPurpleColor(),
        Some(ValueKind::Invalid) => NSColor::systemRedColor(),
        Some(ValueKind::Attribute) => NSColor::systemOrangeColor(),
        Some(ValueKind::Comment) | Some(ValueKind::Pi) => NSColor::tertiaryLabelColor(),
        Some(ValueKind::Object) | Some(ValueKind::Array) | Some(ValueKind::Element) => NSColor::labelColor(),
    }
}

// ---------- результаты поиска ----------

pub struct HitsIvars {
    owner: usize,
    /// (путь, значение, смещение)
    rows: RefCell<Vec<(Retained<NSString>, Retained<NSString>, u64)>>,
    /// Недавние файлы (стартовый экран): щелчок открывает файл.
    files: RefCell<Vec<PathBuf>>,
}

define_class!(
    // SAFETY: NSObject не требует ничего особого от подклассов, Drop не реализован.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = HitsIvars]
    pub struct HitsSource;

    unsafe impl NSObjectProtocol for HitsSource {}

    unsafe impl NSTableViewDataSource for HitsSource {
        #[unsafe(method(numberOfRowsInTableView:))]
        fn rows_count(&self, _t: &NSTableView) -> NSInteger {
            self.ivars().rows.borrow().len() as NSInteger
        }

        #[unsafe(method_id(tableView:objectValueForTableColumn:row:))]
        fn value(&self, _t: &NSTableView, col: Option<&NSTableColumn>, row: NSInteger) -> Option<Retained<AnyObject>> {
            self.cell_value(col, row)
        }
    }

    unsafe impl NSControlTextEditingDelegate for HitsSource {}

    unsafe impl NSTableViewDelegate for HitsSource {
        #[unsafe(method(tableViewSelectionDidChange:))]
        fn selection_changed(&self, _n: &NSNotification) {
            if let Some(v) = by_id(self.ivars().owner) {
                v.hit_selected();
            }
        }
    }
);

impl HitsSource {
    fn cell_value(&self, col: Option<&NSTableColumn>, row: NSInteger) -> Option<Retained<AnyObject>> {
        let rows = self.ivars().rows.borrow();
        let r = rows.get(row as usize)?;
        let s = if col.is_some_and(|c| c.identifier().to_string() == "path") { r.0.clone() } else { r.1.clone() };
        Some(Retained::into_super(Retained::into_super(s)))
    }

    fn new(mtm: MainThreadMarker, owner: usize) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(HitsIvars { owner, rows: RefCell::new(Vec::new()), files: RefCell::new(Vec::new()) });
        // SAFETY: init у NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

// ---------- окно просмотра ----------

pub(crate) struct Ui {
    pub(crate) window: Retained<NSWindow>,
    pub(crate) search: Retained<NSSearchField>,
    pub(crate) replace_field: Retained<NSTextField>,
    pub(crate) replace_btn: Retained<NSButton>,
    pub(crate) scope: Retained<NSPopUpButton>,
    pub(crate) case: Retained<NSButton>,
    pub(crate) word: Retained<NSButton>,
    pub(crate) regex: Retained<NSButton>,
    pub(crate) outline: Retained<NSOutlineView>,
    pub(crate) path: Retained<NSTextField>,
    pub(crate) text: Retained<NSTextView>,
    pub(crate) split: Retained<NSSplitView>,
    pub(crate) hits_scroll: Retained<NSScrollView>,
    pub(crate) hits: Retained<NSTableView>,
    pub(crate) hits_src: Retained<HitsSource>,
    pub(crate) status: Retained<NSTextField>,
    pub(crate) busy_label: Retained<NSTextField>,
    pub(crate) progress: Retained<NSProgressIndicator>,
    pub(crate) cancel: Retained<NSButton>,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) doc: Option<Arc<Document>>,
    pub(crate) path: Option<PathBuf>,
    pub(crate) encoding: String,
    pub(crate) zip_entry: String,
    pub(crate) roots: Vec<Retained<TreeItem>>,
    /// После открытия выделить узел с этим смещением (после правки или замены).
    pub(crate) restore: Option<u64>,
}

pub struct ViewerIvars {
    pub(crate) id: usize,
    pub(crate) ui: OnceCell<Ui>,
    pub(crate) state: RefCell<State>,
    /// Флаг отмены текущей долгой операции (None — ничего не идёт).
    pub(crate) job: RefCell<Option<Arc<AtomicBool>>>,
    pub(crate) hits_shown: Cell<bool>,
    /// Строка «Заменить на» показана.
    pub(crate) replace_shown: Cell<bool>,
    /// Режим редактирования включён.
    pub(crate) editing: Cell<bool>,
    /// Что сейчас правится в панели значения.
    pub(crate) edit: RefCell<Option<crate::edit::EditSession>>,
    /// История переходов (назад/вперёд).
    pub(crate) history: RefCell<jview_core::nav::History>,
    /// Следить за файлом (как tail -f).
    pub(crate) watch: Cell<bool>,
    /// О том, что файл изменился, уже сказано.
    pub(crate) change_noted: Cell<bool>,
    /// После открытия перейти к концу (файл дописан при слежении).
    pub(crate) follow_end: Cell<bool>,
}

define_class!(
    // SAFETY: NSObject не требует ничего особого от подклассов, Drop не реализован.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = ViewerIvars]
    pub struct Viewer;

    unsafe impl NSObjectProtocol for Viewer {}

    unsafe impl NSWindowDelegate for Viewer {
        #[unsafe(method(windowDidResize:))]
        fn did_resize(&self, _n: &NSNotification) {
            if self.ivars().ui.get().is_some() {
                self.layout();
            }
        }

        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, _n: &NSNotification) {
            self.cancel_job();
            let ui = self.ui();
            // источники данных у таблиц — слабые ссылки: отвязать до удаления
            // SAFETY: None — допустимое значение.
            unsafe {
                ui.outline.setDataSource(None);
                ui.outline.setDelegate(None);
                ui.hits.setDataSource(None);
                ui.hits.setDelegate(None);
            }
            ui.window.setDelegate(None);
            let id = self.ivars().id;
            // убрать из списка позже: сейчас мы внутри собственного метода
            on_main(move |_| VIEWERS.with(|v| v.borrow_mut().retain(|x| x.ivars().id != id)));
        }
    }

    unsafe impl NSOutlineViewDataSource for Viewer {
        #[unsafe(method(outlineView:numberOfChildrenOfItem:))]
        fn children_count(&self, _ov: &NSOutlineView, item: Option<&AnyObject>) -> NSInteger {
            match item.and_then(|i| i.downcast_ref::<TreeItem>()) {
                Some(it) => self.children(it).len() as NSInteger,
                None => self.ivars().state.borrow().roots.len() as NSInteger,
            }
        }

        #[unsafe(method_id(outlineView:child:ofItem:))]
        fn child(&self, _ov: &NSOutlineView, index: NSInteger, item: Option<&AnyObject>) -> Retained<AnyObject> {
            let it = match item.and_then(|i| i.downcast_ref::<TreeItem>()) {
                Some(it) => self.children(it)[index as usize].clone(),
                None => self.ivars().state.borrow().roots[index as usize].clone(),
            };
            Retained::into_super(Retained::into_super(it))
        }

        #[unsafe(method(outlineView:isItemExpandable:))]
        fn expandable(&self, _ov: &NSOutlineView, item: &AnyObject) -> bool {
            item.downcast_ref::<TreeItem>().is_some_and(|it| it.ivars().expandable)
        }
    }

    unsafe impl NSControlTextEditingDelegate for Viewer {}

    unsafe impl NSOutlineViewDelegate for Viewer {
        #[unsafe(method_id(outlineView:viewForTableColumn:item:))]
        fn cell(&self, ov: &NSOutlineView, _col: Option<&NSTableColumn>, item: &AnyObject) -> Option<Retained<NSView>> {
            self.make_cell(ov, item)
        }

        #[unsafe(method(outlineViewSelectionDidChange:))]
        fn selection_changed(&self, _n: &NSNotification) {
            self.show_selected();
            self.record_selection();
        }
    }

    // перетаскивание файлов на окно (окно передаёт эти вызовы делегату)
    impl Viewer {
        #[unsafe(method(draggingEntered:))]
        fn drag_entered(&self, _info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            NSDragOperation::Copy
        }

        #[unsafe(method(performDragOperation:))]
        fn drag_perform(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            self.drop_files(info)
        }
    }

    // команды меню и кнопок
    impl Viewer {
        #[unsafe(method(find:))]
        fn find_action(&self, _sender: Option<&AnyObject>) {
            self.run_search();
        }

        #[unsafe(method(cancelJob:))]
        fn cancel_action(&self, _sender: Option<&AnyObject>) {
            self.cancel_job();
        }

        #[unsafe(method(focusSearch:))]
        fn focus_search(&self, _sender: Option<&AnyObject>) {
            let ui = self.ui();
            ui.window.makeFirstResponder(Some(&ui.search));
        }

        #[unsafe(method(copy:))]
        fn copy(&self, _sender: Option<&AnyObject>) {
            let Some((doc, it)) = self.selected() else { return };
            match outline::copy_text(&doc.view(), &it.ivars().node, COPY_BYTES) {
                Some(t) => set_clipboard(&t),
                None => alert(
                    self.mtm(),
                    &tr!("Занадто велике значення", "Слишком большое значение", "Value is too large"),
                    &tr!(
                        "Збережіть вузол у файл: Файл → Зберегти вибраний вузол.",
                        "Сохраните узел в файл: Файл → Сохранить выбранный узел.",
                        "Save the node to a file: File → Save Selected Node."
                    ),
                    false,
                ),
            }
        }

        #[unsafe(method(copyPath:))]
        fn copy_path(&self, _sender: Option<&AnyObject>) {
            if let Some((doc, it)) = self.selected() {
                set_clipboard(&outline::node_path(&doc.view(), &it.ivars().node));
            }
        }

        #[unsafe(method(reloadFile:))]
        fn reload_file(&self, _sender: Option<&AnyObject>) {
            let st = self.ivars().state.borrow();
            let Some(p) = st.path.clone() else { return };
            let (e, z) = (st.encoding.clone(), st.zip_entry.clone());
            drop(st);
            self.load(p, e, z);
        }

        #[unsafe(method(reopenWithEncoding:))]
        fn reopen_encoding(&self, sender: Option<&AnyObject>) {
            let tag = sender.and_then(|s| s.downcast_ref::<objc2_app_kit::NSMenuItem>()).map_or(-1, |m| m.tag());
            let enc = if tag < 0 { String::new() } else { jview_core::encoding::COMMON_LABELS.get(tag as usize).map_or(String::new(), |s| s.to_string()) };
            let st = self.ivars().state.borrow();
            let Some(p) = st.path.clone() else { return };
            let z = st.zip_entry.clone();
            drop(st);
            self.load(p, enc, z);
        }

        #[unsafe(method(saveAs:))]
        fn save_as(&self, sender: Option<&AnyObject>) {
            let tag = sender.and_then(|s| s.downcast_ref::<objc2_app_kit::NSMenuItem>()).map_or(SAVE_PRETTY, |m| m.tag());
            self.save(tag, false);
        }

        #[unsafe(method(saveNode:))]
        fn save_node(&self, _sender: Option<&AnyObject>) {
            self.save(SAVE_PRETTY, true);
        }

        #[unsafe(method(expandAllInside:))]
        fn expand_all(&self, _sender: Option<&AnyObject>) {
            let ui = self.ui();
            let row = ui.outline.selectedRow();
            if row < 0 {
                return;
            }
            // не больше разумного: огромные массивы разбиты на диапазоны
            if let Some(obj) = ui.outline.itemAtRow(row) {
                // SAFETY: элемент получен из этого же дерева.
                unsafe { ui.outline.expandItem_expandChildren(Some(&obj), true) };
            }
        }

        #[unsafe(method(collapseAll:))]
        fn collapse_all(&self, _sender: Option<&AnyObject>) {
            // SAFETY: None — все элементы.
            unsafe { self.ui().outline.collapseItem_collapseChildren(None, true) };
        }

        #[unsafe(method(gotoError:))]
        fn goto_error(&self, _sender: Option<&AnyObject>) {
            let Some(doc) = self.doc() else { return };
            let off = doc.index.error.as_ref().map(|e| e.offset).or_else(|| doc.repairs.first().map(|f| f.at));
            match off {
                Some(o) => self.reveal(o),
                None => alert(self.mtm(), &tr!("Помилок немає", "Ошибок нет", "No errors"), "", false),
            }
        }

        #[unsafe(method(toggleReplace:))]
        fn toggle_replace_action(&self, _sender: Option<&AnyObject>) {
            self.toggle_replace();
        }

        #[unsafe(method(replaceAll:))]
        fn replace_all_action(&self, _sender: Option<&AnyObject>) {
            self.replace_all();
        }

        #[unsafe(method(toggleEditing:))]
        fn toggle_editing_action(&self, sender: Option<&AnyObject>) {
            self.toggle_editing(sender.and_then(|s| s.downcast_ref::<objc2_app_kit::NSMenuItem>()));
        }

        #[unsafe(method(applyEdit:))]
        fn apply_edit_action(&self, _sender: Option<&AnyObject>) {
            self.apply_edit();
        }

        #[unsafe(method(revertEdit:))]
        fn revert_edit_action(&self, _sender: Option<&AnyObject>) {
            self.show_selected();
        }

        #[unsafe(method(renameNode:))]
        fn rename_node_action(&self, _sender: Option<&AnyObject>) {
            self.start_rename();
        }

        #[unsafe(method(deleteNode:))]
        fn delete_node_action(&self, _sender: Option<&AnyObject>) {
            self.delete_node();
        }

        #[unsafe(method(undoEdit:))]
        fn undo_edit_action(&self, _sender: Option<&AnyObject>) {
            self.undo_edit();
        }

        #[unsafe(method(expandToLevel:))]
        fn expand_level_action(&self, sender: Option<&AnyObject>) {
            let n = sender.and_then(|s| s.downcast_ref::<objc2_app_kit::NSMenuItem>()).map_or(1, |m| m.tag());
            self.expand_to_level(n.max(0) as usize);
        }

        #[unsafe(method(showTable:))]
        fn show_table_action(&self, _sender: Option<&AnyObject>) {
            self.show_table();
        }

        #[unsafe(method(compareWith:))]
        fn compare_action(&self, _sender: Option<&AnyObject>) {
            self.compare_with();
        }

        #[unsafe(method(validateSchema:))]
        fn validate_action(&self, _sender: Option<&AnyObject>) {
            self.validate_schema();
        }

        #[unsafe(method(makeSchema:))]
        fn make_schema_action(&self, _sender: Option<&AnyObject>) {
            self.make_schema();
        }

        #[unsafe(method(toggleBookmark:))]
        fn toggle_bookmark_action(&self, _sender: Option<&AnyObject>) {
            self.toggle_bookmark();
        }

        #[unsafe(method(gotoBookmark:))]
        fn goto_bookmark_action(&self, sender: Option<&AnyObject>) {
            if let Some(t) = sender.and_then(|s| s.downcast_ref::<objc2_app_kit::NSMenuItem>()) {
                self.goto_bookmark(t.tag().max(0) as usize);
            }
        }

        #[unsafe(method(clearBookmarks:))]
        fn clear_bookmarks_action(&self, _sender: Option<&AnyObject>) {
            self.clear_bookmarks();
        }

        #[unsafe(method(toggleWatch:))]
        fn toggle_watch_action(&self, _sender: Option<&AnyObject>) {
            self.toggle_watch();
        }

        /// Галочки у переключателей этого окна.
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &objc2_app_kit::NSMenuItem) -> bool {
            let on = match item.action() {
                Some(a) if a == objc2::sel!(toggleWatch:) => Some(self.ivars().watch.get()),
                Some(a) if a == objc2::sel!(toggleEditing:) => Some(self.ivars().editing.get()),
                _ => None,
            };
            if let Some(on) = on {
                item.setState(if on { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
            }
            true
        }

        #[unsafe(method(goBack:))]
        fn go_back_action(&self, _sender: Option<&AnyObject>) {
            self.go_history(false);
        }

        #[unsafe(method(goForward:))]
        fn go_forward_action(&self, _sender: Option<&AnyObject>) {
            self.go_history(true);
        }

        #[unsafe(method(showStats:))]
        fn show_stats(&self, _sender: Option<&AnyObject>) {
            let Some(doc) = self.doc() else { return };
            self.start_job(
                tr!("Статистика…", "Статистика…", "Statistics…"),
                move |progress| jview_core::stats::compute(&doc.view(), &mut |d, t| progress("", d, t)).map(|s| jview_core::stats::report(&s)),
                |v, r: Option<String>| {
                    if let Some(text) = r {
                        text_alert(v.mtm(), &tr!("Статистика файлу", "Статистика файла", "File statistics"), &text);
                    }
                },
            );
        }
    }
);

fn set_clipboard(text: &str) {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    // SAFETY: NSPasteboardTypeString — константа AppKit.
    pb.setString_forType(&ns(text), unsafe { NSPasteboardTypeString });
}

/// Флажок с подписью.
fn checkbox(mtm: MainThreadMarker, title: &str) -> Retained<NSButton> {
    // SAFETY: без цели и действия.
    unsafe { NSButton::checkboxWithTitle_target_action(&ns(title), None, None, mtm) }
}

fn phase_name(p: Phase) -> String {
    match p {
        Phase::Detecting => tr!("Визначення кодування…", "Определение кодировки…", "Detecting encoding…"),
        Phase::Decoding => tr!("Перекодування…", "Перекодирование…", "Converting encoding…"),
        Phase::Indexing => tr!("Індексування…", "Индексирование…", "Indexing…"),
        Phase::Unpacking => tr!("Розпакування…", "Распаковка…", "Unpacking…"),
        Phase::Converting => tr!("Переведення в JSON…", "Перевод в JSON…", "Converting to JSON…"),
        Phase::Repairing => tr!("Виправлення помилок…", "Исправление ошибок…", "Repairing…"),
    }
}

enum Loaded {
    Ok(Arc<Document>),
    Zip(Vec<String>),
    Failed(String),
    Cancelled,
}

impl Viewer {
    fn make_cell(&self, ov: &NSOutlineView, item: &AnyObject) -> Option<Retained<NSView>> {
        let it = item.downcast_ref::<TreeItem>()?;
        let id = ns("cell");
        // SAFETY: owner = None.
        let tf = unsafe { ov.makeViewWithIdentifier_owner(&id, None) }
            .and_then(|v| v.downcast::<NSTextField>().ok())
            .unwrap_or_else(|| {
                let tf = label(self.mtm(), "");
                tf.setIdentifier(Some(&id));
                tf.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
                tf.setFont(Some(&mono(12.0)));
                tf
            });
        let iv = it.ivars();
        let marked = self.doc().is_some_and(|d| crate::nav::is_marked(&d.path.display().to_string(), &iv.node));
        let font = if marked {
            // SAFETY: NSFontWeightBold — константа AppKit.
            objc2_app_kit::NSFont::monospacedSystemFontOfSize_weight(12.0, unsafe { objc2_app_kit::NSFontWeightBold })
        } else {
            mono(12.0)
        };
        let s = NSMutableAttributedString::from_nsstring(&ns(&iv.label));
        let total = s.length();
        let prefix = iv.prefix.min(total);
        // SAFETY: атрибуты шрифта (NSFont) и цвета (NSColor), диапазоны внутри строки.
        unsafe {
            s.addAttribute_value_range(NSFontAttributeName, &font, NSRange::new(0, total));
            s.addAttribute_value_range(NSForegroundColorAttributeName, &NSColor::labelColor(), NSRange::new(0, prefix));
            s.addAttribute_value_range(NSForegroundColorAttributeName, &kind_color(iv.kind), NSRange::new(prefix, total - prefix));
        }
        tf.setAttributedStringValue(&s);
        Some(Retained::into_super(Retained::into_super(tf)))
    }

    fn drop_files(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
        let pb = info.draggingPasteboard();
        let classes = NSArray::from_slice(&[NSURL::class()]);
        // SAFETY: просим только NSURL.
        let Some(objs) = (unsafe { pb.readObjectsForClasses_options(&classes, None) }) else { return false };
        let paths: Vec<PathBuf> = objs
            .iter()
            .filter_map(|o| o.downcast::<NSURL>().ok())
            .filter_map(|u| u.path().map(|p| PathBuf::from(p.to_string())))
            .collect();
        let mut first = true;
        for p in paths {
            if first && self.ivars().job.borrow().is_none() {
                self.load(p, String::new(), String::new());
            } else {
                crate::app::open_path(self.mtm(), p);
            }
            first = false;
        }
        true
    }

    pub(crate) fn ui(&self) -> &Ui {
        self.ivars().ui.get().expect("окно создано")
    }

    pub(crate) fn doc(&self) -> Option<Arc<Document>> {
        self.ivars().state.borrow().doc.clone()
    }

    /// Новое пустое окно.
    pub fn create(mtm: MainThreadMarker) -> Retained<Viewer> {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let this = Self::alloc(mtm).set_ivars(ViewerIvars {
            id,
            ui: OnceCell::new(),
            state: RefCell::new(State::default()),
            job: RefCell::new(None),
            hits_shown: Cell::new(false),
            replace_shown: Cell::new(false),
            editing: Cell::new(false),
            edit: RefCell::new(None),
            history: RefCell::new(jview_core::nav::History::new()),
            watch: Cell::new(false),
            change_noted: Cell::new(false),
            follow_end: Cell::new(false),
        });
        // SAFETY: init у NSObject.
        let this: Retained<Viewer> = unsafe { msg_send![super(this), init] };
        this.build(mtm);
        VIEWERS.with(|v| v.borrow_mut().push(this.clone()));
        this.apply_wrap(crate::extra::settings().wrap);
        this.show_start();
        this
    }

    fn build(&self, mtm: MainThreadMarker) {
        use NSAutoresizingMaskOptions as M;
        let (w, h) = (1100.0, 720.0);
        let (top_h, bottom_h) = (40.0, 28.0);

        // SAFETY: окно не освобождается само при закрытии (setReleasedWhenClosed(false) ниже).
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect(0.0, 0.0, w, h),
                NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: окно хранится в Ui, пока жив Viewer.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&ns("JView"));
        window.setContentMinSize(objc2_foundation::NSSize::new(600.0, 400.0));
        let content = window.contentView().expect("contentView");
        let target: &AnyObject = self.as_ref();

        // ---- поиск ----
        let y = h - top_h + 8.0;
        let right = 470.0;
        let search = NSSearchField::new(mtm);
        search.setFrame(rect(10.0, y, w - right - 20.0, 24.0));
        search.setAutoresizingMask(M::ViewWidthSizable | M::ViewMinYMargin);
        search.setPlaceholderString(Some(&ns(&tr!(
            "Пошук: текст, regex або запит $.users[*].name / //item",
            "Поиск: текст, regex или запрос $.users[*].name / //item",
            "Search: text, regex or query $.users[*].name / //item"
        ))));
        search.setSendsWholeSearchString(true);
        // SAFETY: действие find: реализовано в Viewer.
        unsafe {
            search.setTarget(Some(target));
            search.setAction(Some(sel!(find:)));
        }
        content.addSubview(&search);

        let mut x = w - right;
        let scope = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), rect(x, y - 1.0, 150.0, 26.0), false);
        for t in [
            tr!("Скрізь", "Везде", "Everywhere"),
            tr!("Ключі", "Ключи", "Keys"),
            tr!("Значення", "Значения", "Values"),
            tr!("Запит JSONPath/XPath", "Запрос JSONPath/XPath", "JSONPath/XPath query"),
        ] {
            scope.addItemWithTitle(&ns(&t));
        }
        scope.setAutoresizingMask(M::ViewMinXMargin | M::ViewMinYMargin);
        content.addSubview(&scope);
        x += 158.0;

        let case = checkbox(mtm, &tr!("Аа", "Аа", "Aa"));
        case.setToolTip(Some(&ns(&tr!("Враховувати регістр", "Учитывать регистр", "Match case"))));
        let word = checkbox(mtm, &tr!("Слово", "Слово", "Word"));
        word.setToolTip(Some(&ns(&tr!("Ціле слово", "Целое слово", "Whole word"))));
        let regex = checkbox(mtm, ".*");
        regex.setToolTip(Some(&ns(&tr!("Регулярний вираз", "Регулярное выражение", "Regular expression"))));
        for (cb, cw) in [(&case, 52.0), (&word, 70.0), (&regex, 48.0)] {
            cb.setFrame(rect(x, y + 2.0, cw, 20.0));
            cb.setAutoresizingMask(M::ViewMinXMargin | M::ViewMinYMargin);
            content.addSubview(cb);
            x += cw + 4.0;
        }
        // SAFETY: действие find: реализовано в Viewer.
        let find = unsafe { NSButton::buttonWithTitle_target_action(&ns(&tr!("Знайти", "Найти", "Find")), Some(target), Some(sel!(find:)), mtm) };
        find.setFrame(rect(w - 10.0 - 80.0, y - 2.0, 80.0, 28.0));
        find.setBezelStyle(NSBezelStyle::Push);
        find.setAutoresizingMask(M::ViewMinXMargin | M::ViewMinYMargin);
        content.addSubview(&find);

        // строка «Заменить на» (Правка → Заменить, ⌥⌘F), по умолчанию скрыта
        let replace_field = NSTextField::new(mtm);
        replace_field.setFrame(rect(10.0, y - 32.0, w - right - 20.0, 24.0));
        replace_field.setAutoresizingMask(M::ViewWidthSizable | M::ViewMinYMargin);
        replace_field.setPlaceholderString(Some(&ns(&tr!("Замінити на…", "Заменить на…", "Replace with…"))));
        replace_field.setHidden(true);
        content.addSubview(&replace_field);
        // SAFETY: действие replaceAll: реализовано в Viewer.
        let replace_btn = unsafe {
            NSButton::buttonWithTitle_target_action(&ns(&tr!("Замінити все", "Заменить всё", "Replace All")), Some(target), Some(sel!(replaceAll:)), mtm)
        };
        replace_btn.setFrame(rect(w - right, y - 34.0, 160.0, 28.0));
        replace_btn.setAutoresizingMask(M::ViewMinXMargin | M::ViewMinYMargin);
        replace_btn.setHidden(true);
        content.addSubview(&replace_btn);

        // ---- середина: дерево | значение, снизу результаты поиска ----
        let mid_h = h - top_h - bottom_h;
        // Раскладка средней части задаётся явно (layout): вложенные NSSplitView
        // на macOS 26 схлопывали панели в нулевую высоту.
        let hsplit = NSSplitView::initWithFrame(NSSplitView::alloc(mtm), rect(0.0, bottom_h, w, mid_h));
        hsplit.setAutoresizingMask(M::ViewWidthSizable | M::ViewHeightSizable);
        hsplit.setVertical(true);
        hsplit.setDividerStyle(NSSplitViewDividerStyle::Thin);

        // дерево
        let tree_w = 460.0;
        let tree_scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(0.0, 0.0, tree_w, mid_h));
        tree_scroll.setAutoresizingMask(M::ViewHeightSizable);
        tree_scroll.setHasVerticalScroller(true);
        tree_scroll.setAutohidesScrollers(true);
        let outline = NSOutlineView::initWithFrame(NSOutlineView::alloc(mtm), rect(0.0, 0.0, tree_w, mid_h));
        let col = NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), &ns("tree"));
        col.setWidth(tree_w - 20.0);
        outline.addTableColumn(&col);
        // SAFETY: колонка добавлена в это дерево.
        unsafe { outline.setOutlineTableColumn(Some(&col)) };
        outline.setHeaderView(None);
        outline.setColumnAutoresizingStyle(NSTableViewColumnAutoresizingStyle::FirstColumnOnlyAutoresizingStyle);
        outline.setRowHeight(20.0);
        outline.setAutoresizesOutlineColumn(false);
        // SAFETY: Viewer живёт дольше таблицы (отвязывается в windowWillClose).
        unsafe {
            outline.setDataSource(Some(ProtocolObject::from_ref(self)));
            outline.setDelegate(Some(ProtocolObject::from_ref(self)));
        }
        tree_scroll.setDocumentView(Some(&outline));
        hsplit.addSubview(&tree_scroll);

        // значение: путь и описание сверху, текст ниже
        let vw = w - tree_w - 1.0;
        let right_panel = NSView::initWithFrame(NSView::alloc(mtm), rect(tree_w + 1.0, 0.0, vw, mid_h));
        right_panel.setAutoresizingMask(M::ViewWidthSizable | M::ViewHeightSizable);
        let path = label(mtm, "");
        path.setFrame(rect(8.0, mid_h - 44.0, vw - 16.0, 40.0));
        path.setAutoresizingMask(M::ViewWidthSizable | M::ViewMinYMargin);
        path.setSelectable(true);
        path.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        path.setMaximumNumberOfLines(2);
        path.setTextColor(Some(&NSColor::secondaryLabelColor()));
        right_panel.addSubview(&path);
        let text_scroll = NSTextView::scrollableTextView(mtm);
        text_scroll.setFrame(rect(0.0, 0.0, vw, mid_h - 48.0));
        text_scroll.setAutoresizingMask(M::ViewWidthSizable | M::ViewHeightSizable);
        let text = ui::text_view_of(&text_scroll).expect("NSTextView");
        text.setEditable(false);
        text.setRichText(false);
        text.setFont(Some(&mono(12.0)));
        text.setTextContainerInset(objc2_foundation::NSSize::new(6.0, 6.0));
        right_panel.addSubview(&text_scroll);
        hsplit.addSubview(&right_panel);
        content.addSubview(&hsplit);

        // результаты поиска
        let hits_scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(0.0, bottom_h, w, 0.0));
        hits_scroll.setAutoresizingMask(M::ViewWidthSizable | M::ViewMaxYMargin);
        hits_scroll.setHidden(true);
        hits_scroll.setHasVerticalScroller(true);
        hits_scroll.setAutohidesScrollers(true);
        let hits = NSTableView::initWithFrame(NSTableView::alloc(mtm), rect(0.0, 0.0, w, 200.0));
        for (ident, title, width) in [("path", tr!("Шлях", "Путь", "Path"), 380.0), ("value", tr!("Значення", "Значение", "Value"), 680.0)] {
            let c = NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), &ns(ident));
            c.setTitle(&ns(&title));
            c.setWidth(width);
            hits.addTableColumn(&c);
        }
        hits.setUsesAlternatingRowBackgroundColors(true);
        hits.setColumnAutoresizingStyle(NSTableViewColumnAutoresizingStyle::LastColumnOnlyAutoresizingStyle);
        let hits_src = HitsSource::new(mtm, self.ivars().id);
        // SAFETY: HitsSource хранится в Ui, отвязывается в windowWillClose.
        unsafe {
            hits.setDataSource(Some(ProtocolObject::from_ref(&*hits_src)));
            hits.setDelegate(Some(ProtocolObject::from_ref(&*hits_src)));
        }
        hits_scroll.setDocumentView(Some(&hits));
        content.addSubview(&hits_scroll);

        // ---- строка состояния ----
        let status = label(
            mtm,
            &tr!(
                "Відкрийте файл (⌘O) або перетягніть його у вікно",
                "Откройте файл (⌘O) или перетащите его в окно",
                "Open a file (⌘O) or drop it onto the window"
            ),
        );
        status.setFrame(rect(10.0, 5.0, w - 20.0, 18.0));
        status.setAutoresizingMask(M::ViewWidthSizable | M::ViewMaxYMargin);
        status.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        status.setTextColor(Some(&NSColor::secondaryLabelColor()));
        content.addSubview(&status);

        let busy_label = label(mtm, "");
        busy_label.setFrame(rect(10.0, 5.0, w - 320.0, 18.0));
        busy_label.setAutoresizingMask(M::ViewWidthSizable | M::ViewMaxYMargin);
        busy_label.setHidden(true);
        content.addSubview(&busy_label);
        let progress = NSProgressIndicator::initWithFrame(NSProgressIndicator::alloc(mtm), rect(w - 300.0, 6.0, 200.0, 16.0));
        progress.setStyle(NSProgressIndicatorStyle::Bar);
        progress.setIndeterminate(false);
        progress.setMinValue(0.0);
        progress.setMaxValue(1.0);
        progress.setAutoresizingMask(M::ViewMinXMargin | M::ViewMaxYMargin);
        progress.setHidden(true);
        content.addSubview(&progress);
        // SAFETY: действие cancelJob: реализовано в Viewer.
        let cancel = unsafe { NSButton::buttonWithTitle_target_action(&ns(&tr!("Скасувати", "Отмена", "Cancel")), Some(target), Some(sel!(cancelJob:)), mtm) };
        cancel.setFrame(rect(w - 92.0, 1.0, 84.0, 26.0));
        cancel.setAutoresizingMask(M::ViewMinXMargin | M::ViewMaxYMargin);
        cancel.setHidden(true);
        content.addSubview(&cancel);

        // перетаскивание файлов
        // SAFETY: NSPasteboardTypeFileURL — константа AppKit.
        window.registerForDraggedTypes(&NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }]));
        window.setDelegate(Some(ProtocolObject::from_ref(self)));

        let _ = self.ivars().ui.set(Ui {
            window,
            search,
            replace_field,
            replace_btn,
            scope,
            case,
            word,
            regex,
            outline,
            path,
            text,
            split: hsplit,
            hits_scroll,
            hits,
            hits_src,
            status,
            busy_label,
            progress,
            cancel,
        });

        // каскадом от последнего окна
        let ui = self.ui();
        let last = VIEWERS.with(|v| v.borrow().last().map(|x| x.ui().window.frame()));
        match last {
            Some(f) => {
                let p = objc2_foundation::NSPoint::new(f.origin.x, f.origin.y + f.size.height);
                ui.window.cascadeTopLeftFromPoint(ui.window.cascadeTopLeftFromPoint(p));
            }
            None => ui.window.center(),
        }
        ui.window.makeKeyAndOrderFront(None);
        // делители: дерево слева, результаты поиска скрыты
        self.layout();
    }

    // ---------- долгие операции ----------

    /// Запустить `work` в фоновом потоке. `work` получает функцию прогресса
    /// (сделано, всего) → продолжать?; `done` вызывается в главном потоке.
    pub(crate) fn start_job<T: Send + 'static>(
        &self,
        title: String,
        work: impl FnOnce(&mut dyn FnMut(&str, u64, u64) -> bool) -> T + Send + 'static,
        done: fn(&Viewer, T),
    ) -> bool {
        if self.ivars().job.borrow().is_some() {
            objc2_app_kit::NSBeep();
            return false;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *self.ivars().job.borrow_mut() = Some(cancel.clone());
        self.show_busy(&title, 0.0);
        let id = self.ivars().id;
        std::thread::spawn(move || {
            let shown = Mutex::new((title, -1i64));
            let mut progress = |phase: &str, d: u64, t: u64| {
                let pct = if t > 0 { (d.min(t) * 100 / t) as i64 } else { 0 };
                let mut s = shown.lock().unwrap();
                let renamed = !phase.is_empty() && s.0 != phase;
                if renamed {
                    s.0 = phase.to_string();
                }
                if s.1 != pct || renamed {
                    s.1 = pct;
                    let title = s.0.clone();
                    on_main(move |_| {
                        if let Some(v) = by_id(id) {
                            v.show_busy(&title, pct as f64 / 100.0);
                        }
                    });
                }
                !cancel.load(Ordering::Relaxed)
            };
            let r = work(&mut progress);
            on_main(move |_| {
                if let Some(v) = by_id(id) {
                    *v.ivars().job.borrow_mut() = None;
                    v.hide_busy();
                    done(&v, r);
                }
            });
        });
        true
    }

    fn cancel_job(&self) {
        if let Some(c) = self.ivars().job.borrow().as_ref() {
            c.store(true, Ordering::Relaxed);
        }
    }

    fn show_busy(&self, title: &str, frac: f64) {
        let ui = self.ui();
        ui.busy_label.setStringValue(&ns(title));
        ui.progress.setDoubleValue(frac);
        ui.status.setHidden(true);
        ui.busy_label.setHidden(false);
        ui.progress.setHidden(false);
        ui.cancel.setHidden(false);
    }

    fn hide_busy(&self) {
        let ui = self.ui();
        ui.status.setHidden(false);
        ui.busy_label.setHidden(true);
        ui.progress.setHidden(true);
        ui.cancel.setHidden(true);
    }

    // ---------- открытие ----------

    pub fn load(&self, path: PathBuf, encoding: String, zip_entry: String) {
        let (p, e, z) = (path.clone(), encoding.clone(), zip_entry.clone());
        let started = self.start_job(
            tr!("Відкриття…", "Открытие…", "Opening…"),
            move |progress| {
                let opts = OpenOptions {
                    encoding: (!e.is_empty()).then(|| e.clone()),
                    temp_dir: None,
                    zip_entry: (!z.is_empty()).then(|| z.clone()),
                };
                let r = Document::open(&p, &opts, &mut |ph, d, t| progress(&phase_name(ph), d, t));
                let r = match r {
                    Ok(doc) => Loaded::Ok(Arc::new(doc)),
                    Err(jview_core::OpenError::ChooseEntry(list)) => Loaded::Zip(list),
                    Err(jview_core::OpenError::Cancelled) => Loaded::Cancelled,
                    Err(e) => Loaded::Failed(e.to_string()),
                };
                (p, e, z, r)
            },
            |v, (path, encoding, zip_entry, r)| v.loaded(path, encoding, zip_entry, r),
        );
        if !started {
            // окно занято — открыть в новом
            Viewer::create(self.mtm()).load(path, encoding, zip_entry);
        }
    }

    /// Скачать файл по адресу и открыть его в этом окне.
    pub fn download(&self, url: String) {
        let title = tr!("Завантаження…", "Загрузка…", "Downloading…");
        let started = self.start_job(
            title,
            move |progress| (download(&url, progress), url),
            |v, (r, url): (Result<Option<PathBuf>, String>, String)| match r {
                Ok(Some(path)) => v.load(path, String::new(), String::new()),
                Ok(None) => {}
                Err(e) => alert(v.mtm(), &tr!("Не вдалося завантажити", "Не удалось загрузить", "Could not download"), &format!("{url}\n\n{e}"), true),
            },
        );
        if !started {
            alert(self.mtm(), &tr!("Зачекайте", "Подождите", "Please wait"), &tr!("Попередня операція ще триває.", "Предыдущая операция ещё идёт.", "The previous operation is still running."), false);
        }
    }

    fn loaded(&self, path: PathBuf, encoding: String, zip_entry: String, r: Loaded) {
        let mtm = self.mtm();
        let doc = match r {
            Loaded::Ok(d) => d,
            Loaded::Cancelled => return,
            Loaded::Failed(msg) => {
                alert(mtm, &tr!("Не вдалося відкрити файл", "Не удалось открыть файл", "Cannot open the file"), &format!("{}\n\n{msg}", path.display()), true);
                return;
            }
            Loaded::Zip(list) => {
                if let Some(entry) = choose_entry(mtm, &list) {
                    self.load(path, encoding, entry);
                }
                return;
            }
        };
        let ui = self.ui();
        let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        ui.window.setTitle(&ns(&name));
        ui.window.setRepresentedURL(Some(&NSURL::fileURLWithPath(&ns(&path.to_string_lossy()))));
        let top = outline::top_level(&doc.view());
        let main_root = outline::main_root(&doc.view(), &top);
        let single = top.len() == 1;
        let roots = make_items(mtm, &doc, top);
        let fresh = self.ivars().state.borrow().path.as_deref() != Some(path.as_path());
        if fresh {
            self.ivars().history.borrow_mut().clear();
        }
        crate::nav::remember_recent(mtm, &path);
        let removed = crate::nav::validate_marks(&doc.path.display().to_string(), doc.file_size, &doc.view());
        {
            let mut st = self.ivars().state.borrow_mut();
            st.doc = Some(doc.clone());
            st.path = Some(path);
            st.encoding = encoding;
            st.zip_entry = zip_entry;
            st.roots = roots.clone();
        }
        ui.hits_src.ivars().rows.borrow_mut().clear();
        ui.hits_src.ivars().files.borrow_mut().clear();
        ui.hits.reloadData();
        self.set_hits_visible(false);
        ui.outline.reloadData();
        let open = main_root.or(if single { Some(0) } else { None });
        if let Some(i) = open.and_then(|i| roots.get(i)) {
            // SAFETY: элемент — TreeItem из этого же дерева.
            unsafe { ui.outline.expandItem(Some(i)) };
        }
        ui.status.setStringValue(&ns(&status_text(&doc)));
        if removed > 0 {
            self.set_status(&tr!(
                "Файл змінився: прибрано закладок, що зʼїхали: {removed}",
                "Файл изменился: убрано съехавших закладок: {removed}",
                "The file changed: {removed} stale bookmarks removed"
            ));
        }
        self.ivars().change_noted.set(false);
        let restore = self.ivars().state.borrow_mut().restore.take();
        if self.ivars().follow_end.replace(false) {
            self.show_end();
        } else if let Some(off) = restore {
            self.reveal(off);
        } else if let Some(first) = roots.first() {
            // SAFETY: элемент — TreeItem из этого же дерева.
            let row = unsafe { ui.outline.rowForItem(Some(first)) };
            if row >= 0 {
                self.select_row(row);
            }
        }
        if doc.index.error.is_some() {
            ui.text.setString(&ns(&error_text(&doc)));
        }
        ui.window.makeFirstResponder(Some(&ui.outline));
        self.debug_dump("loaded");
        if std::env::var_os("JVIEW_DEBUG").is_some() {
            let id = self.ivars().id;
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(1500));
                on_main(move |_| {
                    if let Some(v) = by_id(id) {
                        v.debug_dump("later");
                    }
                });
            });
        }
    }

    /// Отладка: размеры панелей и число строк (JVIEW_DEBUG=1, вывод в stderr).
    fn debug_dump(&self, when: &str) {
        if std::env::var_os("JVIEW_DEBUG").is_none() {
            return;
        }
        let ui = self.ui();
        let f = |r: objc2_foundation::NSRect| format!("({:.0},{:.0} {:.0}x{:.0})", r.origin.x, r.origin.y, r.size.width, r.size.height);
        let roots = self.ivars().state.borrow().roots.len();
        let mut out = format!(
            "[{when}] roots={roots} rows={} outline={} window={} content={}",
            ui.outline.numberOfRows(),
            f(ui.outline.frame()),
            f(ui.window.frame()),
            ui.window.contentView().map(|v| f(v.frame())).unwrap_or_default()
        );
        if let Some(sv) = ui.outline.enclosingScrollView() {
            out.push_str(&format!(" treeScroll={} hidden={}", f(sv.frame()), sv.isHidden()));
        }
        out.push_str(&format!(" split={} hits={}", f(ui.split.frame()), f(ui.hits_scroll.frame())));
        for (i, v) in ui.split.subviews().iter().enumerate() {
            out.push_str(&format!(" p{i}={}", f(v.frame())));
        }
        let cols = ui.outline.tableColumns();
        if let Some(c) = cols.iter().next() {
            out.push_str(&format!(" colWidth={:.0}", c.width()));
        }
        if ui.outline.numberOfRows() > 0 {
            match ui.outline.viewAtColumn_row_makeIfNecessary(0, 0, true) {
                Some(cell) => {
                    let tf = cell.downcast_ref::<NSTextField>().map(|t| t.stringValue().to_string()).unwrap_or_else(|| "?".into());
                    out.push_str(&format!(" cell0={} text={tf:?}", f(cell.frame())));
                }
                None => out.push_str(" cell0=none"),
            }
        }
        out.push_str(&format!(" textLen={} textView={}", ui.text.string().length(), f(ui.text.frame())));
        out.push_str(&format!(" status={:?}", ui.status.stringValue().to_string()));
        eprintln!("{out}");
    }

    pub(crate) fn children(&self, it: &TreeItem) -> Vec<Retained<TreeItem>> {
        if let Some(c) = it.ivars().children.borrow().as_ref() {
            return c.clone();
        }
        let Some(doc) = self.doc() else { return Vec::new() };
        let kids = outline::expand(&doc.view(), &it.ivars().node);
        let items = make_items(self.mtm(), &doc, kids);
        *it.ivars().children.borrow_mut() = Some(items.clone());
        items
    }

    pub(crate) fn selected(&self) -> Option<(Arc<Document>, Retained<TreeItem>)> {
        let ui = self.ui();
        let row = ui.outline.selectedRow();
        if row < 0 {
            return None;
        }
        let it = ui.outline.itemAtRow(row)?.downcast::<TreeItem>().ok()?;
        Some((self.doc()?, it))
    }

    pub(crate) fn show_selected(&self) {
        let ui = self.ui();
        let Some((doc, it)) = self.selected() else {
            ui.path.setStringValue(&ns(""));
            ui.text.setString(&ns(""));
            return;
        };
        let v = doc.view();
        let n = &it.ivars().node;
        ui.path.setStringValue(&ns(&format!("{}\n{}", outline::node_path(&v, n), outline::describe(&v, n))));
        if self.ivars().editing.get() {
            self.prepare_edit(&doc, n);
        } else {
            ui.text.setString(&ns(&outline::value_text_ex(&v, n, VALUE_BYTES, true)));
        }
        ui.text.scrollRangeToVisible(NSRange::new(0, 0));
    }

    pub(crate) fn select_row(&self, row: NSInteger) {
        let ui = self.ui();
        let set = objc2_foundation::NSIndexSet::indexSetWithIndex(row as usize);
        ui.outline.selectRowIndexes_byExtendingSelection(&set, false);
        ui.outline.scrollRowToVisible(row);
    }

    /// Раскрыть дерево до узла со смещением `off` и выделить его.
    pub(crate) fn reveal(&self, off: u64) {
        let Some(doc) = self.doc() else { return };
        let pos = outline::reveal_positions(&doc.view(), off);
        let ui = self.ui();
        let mut list = self.ivars().state.borrow().roots.clone();
        let mut target = None;
        for (i, p) in pos.iter().enumerate() {
            let Some(it) = list.get(*p).cloned() else { break };
            if i + 1 < pos.len() {
                // SAFETY: элемент — TreeItem из этого же дерева.
                unsafe { ui.outline.expandItem(Some(&it)) };
                list = self.children(&it);
            }
            target = Some(it);
        }
        if let Some(it) = target {
            // SAFETY: элемент — TreeItem из этого же дерева.
            let row = unsafe { ui.outline.rowForItem(Some(&it)) };
            if row >= 0 {
                self.select_row(row);
            }
        }
    }

    // ---------- поиск ----------

    /// Раскладка средней части: дерево | значение сверху, результаты поиска снизу.
    /// Размеры задаются явно, панели не могут схлопнуться.
    pub(crate) fn layout(&self) {
        let ui = self.ui();
        let Some(content) = ui.window.contentView() else { return };
        let b = content.bounds().size;
        let repl = self.ivars().replace_shown.get();
        ui.replace_field.setHidden(!repl);
        ui.replace_btn.setHidden(!repl);
        let (top_h, bottom_h) = (if repl { 72.0 } else { 40.0 }, 28.0);
        let mid_h = (b.height - top_h - bottom_h).max(100.0);
        let show = self.ivars().hits_shown.get();
        let hits_h = if show { (mid_h * 0.32).round().max(80.0) } else { 0.0 };
        ui.hits_scroll.setHidden(!show);
        ui.hits_scroll.setFrame(rect(0.0, bottom_h, b.width, hits_h));
        let split_h = mid_h - hits_h - if show { 1.0 } else { 0.0 };
        ui.split.setFrame(rect(0.0, bottom_h + mid_h - split_h, b.width, split_h));
        // панели внутри: ширина дерева — как была (или по умолчанию), высота — вся
        let subs = ui.split.subviews();
        if subs.len() == 2 {
            let div = ui.split.dividerThickness();
            let mut tw = subs.objectAtIndex(0).frame().size.width;
            if !(150.0..=b.width - 150.0).contains(&tw) {
                tw = (b.width * 0.42).round().clamp(150.0, (b.width - 150.0).max(150.0));
            }
            subs.objectAtIndex(0).setFrame(rect(0.0, 0.0, tw, split_h));
            subs.objectAtIndex(1).setFrame(rect(tw + div, 0.0, (b.width - tw - div).max(0.0), split_h));
        }
    }

    pub(crate) fn set_status(&self, text: &str) {
        self.ui().status.setStringValue(&ns(text));
    }

    pub(crate) fn set_hits_visible(&self, show: bool) {
        if self.ivars().hits_shown.get() == show {
            return;
        }
        self.ivars().hits_shown.set(show);
        self.layout();
    }

    fn run_search(&self) {
        let ui = self.ui();
        let Some(doc) = self.doc() else { return };
        let pattern = ui.search.stringValue().to_string();
        if pattern.trim().is_empty() {
            ui.hits_src.ivars().rows.borrow_mut().clear();
            ui.hits.reloadData();
            self.set_hits_visible(false);
            return;
        }
        let on = |b: &NSButton| b.state() == objc2_app_kit::NSControlStateValueOn;
        let opts = SearchOptions {
            pattern,
            regex: on(&ui.regex),
            case_sensitive: on(&ui.case),
            whole_word: on(&ui.word),
            scope: match ui.scope.indexOfSelectedItem() {
                1 => Scope::Keys,
                2 => Scope::Values,
                3 => Scope::Query,
                _ => Scope::All,
            },
            max_results: MAX_HITS,
        };
        if let Err(e) = search::check(&opts, doc.index.xml) {
            alert(self.mtm(), &tr!("Помилка в запиті", "Ошибка в запросе", "Query error"), &e.to_string(), true);
            return;
        }
        self.start_job(
            tr!("Пошук…", "Поиск…", "Searching…"),
            move |progress| {
                let v = doc.view();
                let mut hits = Vec::new();
                let r = search::search(&v, &opts, 0, &mut |d, t| progress("", d, t), &mut |h| hits.push(h));
                let rows: Vec<(String, String, u64)> = hits
                    .into_iter()
                    .map(|hit| {
                        let loc = hit.location.clone().unwrap_or_else(|| v.locate(hit.offset));
                        let path = v.path_string(&loc.path);
                        let preview = match (loc.place, loc.path.last()) {
                            (HitPlace::Key, Some(ch)) => format!("{}: {}", v.key_text(ch).unwrap_or_default(), v.preview(ch, 200)),
                            (_, Some(ch)) => v.preview(ch, 200),
                            _ => String::new(),
                        };
                        (path, preview.replace(['\t', '\n', '\r'], " "), hit.offset)
                    })
                    .collect();
                (r.map_err(|e| e.to_string()), rows)
            },
            |v, (r, rows)| v.search_done(r, rows),
        );
    }

    fn search_done(&self, r: Result<SearchEnd, String>, rows: Vec<(String, String, u64)>) {
        let ui = self.ui();
        let n = rows.len();
        self.show_results(&tr!("Шлях", "Путь", "Path"), &tr!("Значення", "Значение", "Value"), rows, Vec::new());
        let note = match &r {
            Err(e) => {
                alert(self.mtm(), &tr!("Помилка пошуку", "Ошибка поиска", "Search error"), e, true);
                return;
            }
            Ok(SearchEnd::Limit(_)) => tr!(" (показано перші {MAX_HITS})", " (показаны первые {MAX_HITS})", " (first {MAX_HITS} shown)"),
            Ok(SearchEnd::Cancelled) => tr!(" (пошук перервано)", " (поиск прерван)", " (search cancelled)"),
            Ok(SearchEnd::Finished) => String::new(),
        };
        let doc_status = self.doc().map(|d| status_text(&d)).unwrap_or_default();
        ui.status.setStringValue(&ns(&format!("{}{note} · {doc_status}", tr!("Знайдено: {n}", "Найдено: {n}", "Found: {n}"))));
        if n > 0 {
            let set = objc2_foundation::NSIndexSet::indexSetWithIndex(0);
            ui.hits.selectRowIndexes_byExtendingSelection(&set, false);
        } else {
            objc2_app_kit::NSBeep();
        }
    }

    /// Показать список снизу: результаты поиска, отличия, проблемы схемы или
    /// недавние файлы (`files` не пуст — щелчок открывает файл, иначе переходит к смещению).
    pub(crate) fn show_results(&self, col_a: &str, col_b: &str, rows: Vec<(String, String, u64)>, files: Vec<PathBuf>) {
        let ui = self.ui();
        let cols = ui.hits.tableColumns();
        for (i, t) in [col_a, col_b].iter().enumerate() {
            if let Some(c) = cols.iter().nth(i) {
                c.setTitle(&ns(t));
            }
        }
        *ui.hits_src.ivars().rows.borrow_mut() = rows.into_iter().map(|(p, v, o)| (ns(&p), ns(&v), o)).collect();
        *ui.hits_src.ivars().files.borrow_mut() = files;
        ui.hits.reloadData();
        ui.hits.headerView().map(|h| h.setNeedsDisplay(true));
        self.set_hits_visible(true);
    }

    pub fn hit_selected(&self) {
        let ui = self.ui();
        let row = ui.hits.selectedRow();
        if row < 0 {
            return;
        }
        let file = ui.hits_src.ivars().files.borrow().get(row as usize).cloned();
        if let Some(path) = file {
            if !path.exists() {
                crate::nav::forget_recent(self.mtm(), &path);
                self.set_status(&tr!("Файл не знайдено, прибрано зі списку", "Файл не найден, убран из списка", "File not found, removed from the list"));
                return;
            }
            // недавний файл: открыть в этом окне
            if self.doc().is_none() {
                self.load(path, String::new(), String::new());
            } else {
                crate::app::open_path(self.mtm(), path);
            }
            return;
        }
        let off = ui.hits_src.ivars().rows.borrow().get(row as usize).map(|r| r.2);
        if let Some(off) = off {
            self.reveal(off);
        }
    }

    // ---------- сохранение ----------

    fn save(&self, tag: isize, node: bool) {
        let mtm = self.mtm();
        let Some(doc) = self.doc() else { return };
        let item = if node {
            match self.selected() {
                Some((_, it)) => Some(it.ivars().node.clone()),
                None => return,
            }
        } else {
            None
        };
        let code = match tag {
            SAVE_OTHER if doc.index.xml => 5,
            SAVE_OTHER => 4,
            t => t as i32,
        };
        let mode = jview_core::export::ExportMode::from_code(code);
        let src = doc.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "data.json".into());
        let name = jview_core::export::suggested_name(&src, mode, doc.index.xml);
        let panel = NSSavePanel::savePanel(mtm);
        panel.setNameFieldStringValue(&ns(&name));
        if panel.runModal() != NSModalResponseOK {
            return;
        }
        let Some(dest) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };
        self.start_job(
            tr!("Збереження…", "Сохранение…", "Saving…"),
            move |progress| {
                let v = doc.view();
                let r = (|| -> std::io::Result<bool> {
                    let f = std::fs::File::create(&dest)?;
                    let mut w = std::io::BufWriter::with_capacity(1 << 20, f);
                    let mut p = |d: u64, t: u64| progress("", d, t);
                    let done = match &item {
                        Some(n) => jview_core::export::export_node(&v, n, mode, &mut w, &mut p)?,
                        None => jview_core::export::export_document(&v, mode, &mut w, &mut p)?,
                    };
                    std::io::Write::flush(&mut w)?;
                    Ok(done)
                })();
                if !matches!(r, Ok(true)) {
                    let _ = std::fs::remove_file(&dest);
                }
                (dest, r.map_err(|e| e.to_string()))
            },
            |v, (dest, r)| match r {
                Ok(true) => {
                    let d = dest.display();
                    v.ui().status.setStringValue(&ns(&tr!("Збережено: {d}", "Сохранено: {d}", "Saved: {d}")));
                }
                Ok(false) => {}
                Err(e) => alert(v.mtm(), &tr!("Не вдалося зберегти", "Не удалось сохранить", "Cannot save"), &e, true),
            },
        );
    }
}

fn status_text(doc: &Document) -> String {
    let mut parts = vec![doc.format_name().to_string(), doc.encoding.encoding.name().to_string(), outline::human_size(doc.file_size)];
    let n = doc.index.root.child_count;
    if doc.is_multi_root() {
        parts.push(tr!("записів: {n}", "записей: {n}", "records: {n}"));
    }
    if let Some(p) = &doc.packed {
        parts.push(p.clone());
    }
    if !doc.repairs.is_empty() {
        let r = doc.repairs.len();
        parts.push(tr!("виправлено помилок: {r}", "исправлено ошибок: {r}", "errors repaired: {r}"));
    }
    if let (Some(e), Some(c)) = (&doc.index.error, doc.error_context()) {
        let (m, l, col) = (&e.message, c.line, c.col);
        parts.push(tr!("помилка: {m} (рядок {l}, стовпець {col})", "ошибка: {m} (строка {l}, столбец {col})", "error: {m} (line {l}, column {col})"));
    }
    parts.join(" · ")
}

fn error_text(doc: &Document) -> String {
    match (&doc.index.error, doc.error_context()) {
        (Some(e), Some(c)) => {
            let (m, l, col) = (&e.message, c.line, c.col);
            format!(
                "{}\n{}\n\n{}",
                tr!("Помилка у файлі (показано те, що вдалося прочитати):", "Ошибка в файле (показано то, что удалось прочитать):", "Error in the file (showing what could be read):"),
                tr!("{m} — рядок {l}, стовпець {col}", "{m} — строка {l}, столбец {col}", "{m} — line {l}, column {col}"),
                c.snippet
            )
        }
        _ => String::new(),
    }
}

/// В ZIP несколько файлов: какой открыть?
fn choose_entry(mtm: MainThreadMarker, list: &[String]) -> Option<String> {
    let a = NSAlert::new(mtm);
    a.setMessageText(&ns(&tr!("Який файл відкрити з архіву?", "Какой файл открыть из архива?", "Which file to open from the archive?")));
    let popup = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), rect(0.0, 0.0, 360.0, 26.0), false);
    for s in list {
        popup.addItemWithTitle(&ns(s));
    }
    a.setAccessoryView(Some(&popup));
    a.addButtonWithTitle(&ns(&tr!("Відкрити", "Открыть", "Open")));
    a.addButtonWithTitle(&ns(&tr!("Скасувати", "Отмена", "Cancel")));
    let r = a.runModal();
    // первая кнопка — NSAlertFirstButtonReturn (1000)
    if r != 1000 {
        return None;
    }
    list.get(popup.indexOfSelectedItem().max(0) as usize).cloned()
}

/// Временная папка JView (загрузки, текст из буфера обмена).
pub fn temp_dir(sub: &str) -> PathBuf {
    std::env::temp_dir().join("JView").join(sub)
}

/// Скачать `url` системным curl во временную папку. Ok(None) — отменено.
fn download(url: &str, progress: &mut dyn FnMut(&str, u64, u64) -> bool) -> Result<Option<PathBuf>, String> {
    use std::process::{Command, Stdio};
    let dir = temp_dir("downloads");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let part = dir.join(format!("download-{stamp}.part"));
    let headers = dir.join(format!("download-{stamp}.headers"));
    let mut child = Command::new("/usr/bin/curl")
        .args(["-fsSL", "--compressed", "--connect-timeout", "30", "-A"])
        .arg(format!("JView/{}", jview_core::version()))
        .arg("-D")
        .arg(&headers)
        .arg("-o")
        .arg(&part)
        .arg("--")
        .arg(url.trim())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let status = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        let got = std::fs::metadata(&part).map_or(0, |m| m.len());
        let size = outline::human_size(got);
        if !progress(&tr!("Завантаження… {size}", "Загрузка… {size}", "Downloading… {size}"), 0, 0) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&part);
            let _ = std::fs::remove_file(&headers);
            return Ok(None);
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = std::io::Read::read_to_string(&mut e, &mut err);
    }
    let head_text = std::fs::read_to_string(&headers).unwrap_or_default();
    let _ = std::fs::remove_file(&headers);
    if !status.success() {
        let _ = std::fs::remove_file(&part);
        let msg = err.trim().trim_start_matches("curl: ").to_string();
        return Err(if msg.is_empty() { format!("curl: {status}") } else { msg });
    }
    // тип содержимого — из последнего ответа (после перенаправлений)
    let content_type = head_text
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.trim().to_string())
        .last();
    let mut head = vec![0u8; 4096];
    let n = std::fs::File::open(&part).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).unwrap_or(0);
    head.truncate(n);
    let name = jview_core::fetch::file_name_for_url(url.trim(), content_type.as_deref(), &head);
    let sub = dir.join(format!("{stamp}"));
    std::fs::create_dir_all(&sub).map_err(|e| e.to_string())?;
    let dest = sub.join(name);
    std::fs::rename(&part, &dest).map_err(|e| e.to_string())?;
    Ok(Some(dest))
}
