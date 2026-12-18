//! Недавние файлы (меню и стартовый экран), закладки и история переходов.
//!
//! Списки хранятся в `~/Library/Application Support/JView/` в том же формате,
//! что у Windows-версии (`recent.txt`, `bookmarks.txt`).

use crate::ui::{item, ns, tagged};
use crate::viewer::{self, Viewer};
use jview_core::nav::{self, Bookmarks};
use jview_core::outline::{self, Node};
use jview_core::tr;
use objc2::rc::Retained;
use objc2::{sel, DefinedClass};
use objc2_app_kit::{NSMenu, NSMenuItem};
use objc2_foundation::MainThreadMarker;
use std::cell::RefCell;
use std::path::{Path, PathBuf};

const MAX_RECENT: usize = 10;

thread_local! {
    static RECENT: RefCell<Vec<PathBuf>> = RefCell::new(load_recent());
    static RECENT_MENU: RefCell<Option<Retained<NSMenu>>> = const { RefCell::new(None) };
    static MARKS: RefCell<Bookmarks> = RefCell::new(load_marks());
}

pub(crate) fn data_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library").join("Application Support").join("JView"))
}

pub(crate) fn write_data(name: &str, text: &str) {
    if let Some(d) = data_dir() {
        let _ = std::fs::create_dir_all(&d);
        let _ = std::fs::write(d.join(name), text);
    }
}

// ---------- недавние файлы ----------

fn load_recent() -> Vec<PathBuf> {
    data_dir()
        .and_then(|d| std::fs::read_to_string(d.join("recent.txt")).ok())
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).map(PathBuf::from).take(MAX_RECENT).collect())
        .unwrap_or_default()
}

pub fn recent() -> Vec<PathBuf> {
    RECENT.with(|r| r.borrow().clone())
}

fn save_recent(mtm: MainThreadMarker) {
    let text: Vec<String> = recent().iter().map(|p| p.display().to_string()).collect();
    write_data("recent.txt", &text.join("\n"));
    rebuild_recent_menu(mtm);
    viewer::refresh_start_screens();
}

/// Запомнить открытый файл (временные — скачанные и из буфера — не запоминаются).
pub fn remember_recent(mtm: MainThreadMarker, p: &Path) {
    if p.starts_with(viewer::temp_dir("")) {
        return;
    }
    RECENT.with(|r| {
        let mut r = r.borrow_mut();
        r.retain(|x| x != p);
        r.insert(0, p.to_path_buf());
        r.truncate(MAX_RECENT);
    });
    save_recent(mtm);
}

pub fn forget_recent(mtm: MainThreadMarker, p: &Path) {
    RECENT.with(|r| r.borrow_mut().retain(|x| x != p));
    save_recent(mtm);
}

pub fn clear_recent(mtm: MainThreadMarker) {
    RECENT.with(|r| r.borrow_mut().clear());
    save_recent(mtm);
}

pub fn recent_at(i: usize) -> Option<PathBuf> {
    RECENT.with(|r| r.borrow().get(i).cloned())
}

/// Подменю «Недавние файлы» (заполняется сразу и после каждого изменения списка).
pub fn recent_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let m = crate::ui::menu(mtm, "");
    RECENT_MENU.with(|r| *r.borrow_mut() = Some(m.clone()));
    rebuild_recent_menu(mtm);
    m
}

fn rebuild_recent_menu(mtm: MainThreadMarker) {
    let Some(m) = RECENT_MENU.with(|r| r.borrow().clone()) else { return };
    m.removeAllItems();
    let list = recent();
    if list.is_empty() {
        let it = item(mtm, &tr!("(порожньо)", "(пусто)", "(empty)"), None, "");
        it.setEnabled(false);
        m.addItem(&it);
        return;
    }
    for (i, p) in list.iter().enumerate() {
        let name = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
        let it = tagged(mtm, &name, sel!(openRecent:), "", i as isize);
        it.setToolTip(Some(&ns(&p.display().to_string())));
        m.addItem(&it);
    }
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Очистити меню", "Очистить меню", "Clear Menu"), Some(sel!(clearRecent:)), ""));
}

/// Строки стартового экрана: имя файла и папка.
pub fn start_rows() -> (Vec<(String, String, u64)>, Vec<PathBuf>) {
    let list = recent();
    let rows = list
        .iter()
        .map(|p| {
            let name = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let dir = p.parent().map(|d| d.display().to_string()).unwrap_or_default();
            (name, dir, 0)
        })
        .collect();
    (rows, list)
}

// ---------- закладки ----------

fn load_marks() -> Bookmarks {
    data_dir().and_then(|d| std::fs::read_to_string(d.join("bookmarks.txt")).ok()).map(|t| Bookmarks::parse(&t)).unwrap_or_default()
}

fn save_marks() {
    let text = MARKS.with(|m| m.borrow().serialize());
    write_data("bookmarks.txt", &text);
}

/// Смещение узла для закладки (только значения, не диапазоны).
pub fn mark_offset(n: &Node) -> Option<u64> {
    match n {
        Node::Value { child, .. } => Some(child.value.start),
        _ => None,
    }
}

pub fn is_marked(key: &str, n: &Node) -> bool {
    mark_offset(n).is_some_and(|o| MARKS.with(|m| m.borrow().contains(key, o)))
}

/// Файл открыт заново: если он изменился, убрать закладки, которые уехали.
pub fn validate_marks(key: &str, size: u64, v: &jview_core::node::View) -> usize {
    let removed = MARKS.with(|m| m.borrow_mut().validate(key, size, v));
    if removed > 0 {
        save_marks();
    }
    removed
}

pub fn marks_of(key: &str) -> Vec<nav::Bookmark> {
    MARKS.with(|m| m.borrow().list(key).to_vec())
}

/// Заполнить меню «Закладки» для активного окна (вызывается перед показом меню).
pub fn fill_marks_menu(mtm: MainThreadMarker, m: &NSMenu) {
    m.removeAllItems();
    m.addItem(&item(mtm, &tr!("Додати / прибрати закладку", "Добавить / убрать закладку", "Add / Remove Bookmark"), Some(sel!(toggleBookmark:)), "d"));
    m.addItem(&item(mtm, &tr!("Назад", "Назад", "Back"), Some(sel!(goBack:)), "["));
    m.addItem(&item(mtm, &tr!("Вперед", "Вперёд", "Forward"), Some(sel!(goForward:)), "]"));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    let key = viewer::key_viewer(mtm).and_then(|v| v.doc()).map(|d| d.path.display().to_string());
    let marks = key.as_deref().map(marks_of).unwrap_or_default();
    if marks.is_empty() {
        let it = item(mtm, &tr!("(закладок у цьому файлі немає)", "(закладок в этом файле нет)", "(no bookmarks in this file)"), None, "");
        it.setEnabled(false);
        m.addItem(&it);
        return;
    }
    for (i, mk) in marks.iter().enumerate() {
        let mut p = mk.path.clone();
        if p.chars().count() > 120 {
            p = p.chars().take(120).collect::<String>() + "…";
        }
        m.addItem(&tagged(mtm, &p, sel!(gotoBookmark:), "", i as isize));
    }
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Видалити всі закладки цього файлу", "Удалить все закладки этого файла", "Remove All Bookmarks of This File"), Some(sel!(clearBookmarks:)), ""));
}

impl Viewer {
    fn doc_key(&self) -> Option<(std::sync::Arc<jview_core::Document>, String)> {
        let doc = self.doc()?;
        let key = doc.path.display().to_string();
        Some((doc, key))
    }

    pub(crate) fn toggle_bookmark(&self) {
        let Some((doc, key)) = self.doc_key() else { return };
        let Some((_, it)) = self.selected() else { return };
        let n = &it.ivars().node;
        let Some(off) = mark_offset(n) else {
            self.set_status(&tr!("Закладку можна поставити лише на значення", "Закладку можно поставить только на значение", "Only values can be bookmarked"));
            return;
        };
        let path = outline::node_path(&doc.view(), n);
        let added = MARKS.with(|m| m.borrow_mut().toggle(&key, doc.file_size, off, &path));
        save_marks();
        // SAFETY: элемент — TreeItem из этого же дерева.
        unsafe { self.ui().outline.reloadItem(Some(&it)) };
        self.set_status(&if added { tr!("Закладку додано", "Закладка добавлена", "Bookmark added") } else { tr!("Закладку прибрано", "Закладка убрана", "Bookmark removed") });
    }

    pub(crate) fn goto_bookmark(&self, i: usize) {
        let Some((_, key)) = self.doc_key() else { return };
        if let Some(mk) = marks_of(&key).get(i) {
            self.reveal(mk.offset);
            self.ui().window.makeFirstResponder(Some(&self.ui().outline));
        }
    }

    pub(crate) fn clear_bookmarks(&self) {
        let Some((_, key)) = self.doc_key() else { return };
        MARKS.with(|m| m.borrow_mut().clear_file(&key));
        save_marks();
        self.ui().outline.reloadData();
    }

    /// Запомнить выбранный узел в истории переходов.
    pub(crate) fn record_selection(&self) {
        let Some((doc, it)) = self.selected() else { return };
        if let Some(off) = nav::node_offset(&doc.view(), &it.ivars().node) {
            self.ivars().history.borrow_mut().visit(off);
        }
    }

    pub(crate) fn go_history(&self, forward: bool) {
        let off = {
            let mut h = self.ivars().history.borrow_mut();
            if forward { h.forward() } else { h.back() }
        };
        match off {
            // reveal выделит узел, и выделение запишет тот же узел — History::visit повтор пропускает
            Some(o) => self.reveal(o),
            None => self.set_status(&if forward { tr!("Далі нікуди", "Дальше некуда", "Nothing forward") } else { tr!("Назад нікуди", "Назад некуда", "Nothing back") }),
        }
    }

    /// Стартовый экран пустого окна: недавние файлы внизу.
    pub(crate) fn show_start(&self) {
        let (rows, files) = start_rows();
        if files.is_empty() {
            self.set_hits_visible(false);
            self.set_status(&tr!(
                "Відкрийте файл (⌘O), перетягніть його у вікно або відкрийте адресу (⇧⌘O)",
                "Откройте файл (⌘O), перетащите его в окно или откройте адрес (⇧⌘O)",
                "Open a file (⌘O), drop it on the window or open a URL (⇧⌘O)"
            ));
            return;
        }
        self.show_results(&tr!("Нещодавні файли", "Недавние файлы", "Recent files"), &tr!("Папка", "Папка", "Folder"), rows, files);
        self.set_status(&tr!(
            "Недавні файли: клацніть, щоб відкрити. ⌘O — інший файл, ⇧⌘O — адреса",
            "Недавние файлы: щёлкните, чтобы открыть. ⌘O — другой файл, ⇧⌘O — адрес",
            "Recent files: click to open. ⌘O for another file, ⇧⌘O for a URL"
        ));
    }
}
