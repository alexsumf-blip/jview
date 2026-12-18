//! Правка файла: поиск с заменой (⌥⌘F), режим редактирования (⌘E),
//! переименование и удаление узлов, отмена правок, раскрытие до уровня.
//!
//! Как и на Windows: правка или замена пишется в фоне во временный файл рядом
//! с исходным, затем временный файл заменяет исходный, и файл открывается
//! заново с тем же выделенным узлом.

use crate::ui::{alert, ask, ns, save_panel};
use crate::viewer::Viewer;
use jview_core::edit::{self, Patch};
use jview_core::outline::{self, Node};
use jview_core::replace::{self, ReplaceOptions};
use jview_core::{tr, Document, Scope, SearchOptions};
use objc2::runtime::AnyObject;
use objc2::DefinedClass;
use objc2::MainThreadOnly;
use objc2_app_kit::{NSControlStateValueOff, NSControlStateValueOn, NSMenuItem};
use std::path::{Path, PathBuf};

/// Отмена хранит заменённые байты в памяти; больше — без отмены.
const UNDO_MAX: u64 = 64 << 20;
/// Сколько строк дерева можно раскрыть командой «до уровня N».
const LEVEL_MAX_ROWS: isize = 20_000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Value,
    Rename,
}

/// Что сейчас правится в панели значения.
pub struct EditSession {
    node: Node,
    op: Op,
    raw: bool,
    orig: String,
}

thread_local! {
    /// Отмена правок: (файл, обратная правка), общая для всех окон.
    static UNDO: std::cell::RefCell<Vec<(PathBuf, Patch)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

impl Viewer {
    // ---------- замена ----------

    pub(crate) fn toggle_replace(&self) {
        let on = !self.ivars().replace_shown.get();
        self.ivars().replace_shown.set(on);
        self.layout();
        let ui = self.ui();
        if on {
            let field: &AnyObject = if ui.search.stringValue().length() == 0 { ui.search.as_ref() } else { ui.replace_field.as_ref() };
            ui.window.makeFirstResponder(field.downcast_ref::<objc2_app_kit::NSResponder>());
        } else {
            ui.window.makeFirstResponder(Some(&ui.outline));
        }
    }

    fn search_options(&self, max_results: usize) -> SearchOptions {
        let ui = self.ui();
        let on = |b: &objc2_app_kit::NSButton| b.state() == NSControlStateValueOn;
        SearchOptions {
            pattern: ui.search.stringValue().to_string(),
            regex: on(&ui.regex),
            case_sensitive: on(&ui.case),
            whole_word: on(&ui.word),
            scope: match ui.scope.indexOfSelectedItem() {
                1 => Scope::Keys,
                2 => Scope::Values,
                3 => Scope::Query,
                _ => Scope::All,
            },
            max_results,
        }
    }

    pub(crate) fn replace_all(&self) {
        let mtm = self.mtm();
        let Some(doc) = self.doc() else {
            alert(mtm, &tr!("Спочатку відкрийте файл", "Сначала откройте файл", "Open a file first"), "", false);
            return;
        };
        let ui = self.ui();
        if ui.search.stringValue().length() == 0 {
            ui.window.makeFirstResponder(Some(&ui.search));
            return;
        }
        let o = ReplaceOptions { find: self.search_options(usize::MAX), replacement: ui.replace_field.stringValue().to_string() };
        if let Err(e) = replace::check(&o) {
            alert(mtm, &tr!("Помилка в запиті", "Ошибка в запросе", "Query error"), &e, true);
            return;
        }
        self.start_job(
            tr!("Заміна…", "Замена…", "Replacing…"),
            move |progress| {
                let tmp = temp_for(&doc.path);
                let r = (|| -> std::io::Result<Option<u64>> {
                    let f = std::fs::File::create(&tmp)?;
                    let mut w = std::io::BufWriter::with_capacity(4 << 20, f);
                    let n = replace::replace_all(&doc.view(), doc.head(), &o, &mut w, &mut |d, t| progress("", d, t))?;
                    std::io::Write::flush(&mut w)?;
                    Ok(n)
                })();
                match r {
                    Ok(Some(n)) if n > 0 => Ok(Some((tmp, n))),
                    other => {
                        let _ = std::fs::remove_file(&tmp);
                        other.map(|o| o.map(|_| (PathBuf::new(), 0))).map_err(|e| e.to_string())
                    }
                }
            },
            |v, r| v.replace_done(r),
        );
    }

    fn replace_done(&self, r: Result<Option<(PathBuf, u64)>, String>) {
        let mtm = self.mtm();
        let (tmp, n) = match r {
            Err(e) => {
                alert(mtm, &tr!("Не вдалося виконати заміну", "Не удалось выполнить замену", "Could not replace"), &e, true);
                return;
            }
            Ok(None) => return,
            Ok(Some((_, 0))) => {
                alert(mtm, &tr!("Нічого не знайдено", "Ничего не найдено", "Nothing found"), &tr!("Замінювати нічого.", "Заменять нечего.", "Nothing to replace."), false);
                return;
            }
            Ok(Some(x)) => x,
        };
        let Some(doc) = self.doc() else {
            let _ = std::fs::remove_file(&tmp);
            return;
        };
        let path = doc.path.clone();
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let title = tr!("Замін: {n}", "Замен: {n}", "Replacements: {n}");
        let in_place = edit::check_document(&doc);
        let to_file = tr!("Записати у файл", "Записать в файл", "Write to the File");
        let to_new = tr!("Зберегти в новий файл…", "Сохранить в новый файл…", "Save to a New File…");
        let cancel = tr!("Скасувати", "Отмена", "Cancel");
        let choice = match &in_place {
            Ok(()) => {
                let text = tr!(
                    "Записати зміни у файл {name}? Заміну у файлі не можна скасувати.",
                    "Записать изменения в файл {name}? Замену в файле нельзя отменить.",
                    "Write the changes to {name}? Replacing in the file can't be undone."
                );
                ask(mtm, &title, &text, &[&to_file, &to_new, &cancel])
            }
            Err(e) => {
                let text = tr!("У цей файл записати не можна: {e}", "В этот файл записать нельзя: {e}", "This file can't be written: {e}");
                match ask(mtm, &title, &text, &[&to_new, &cancel]) {
                    0 => 1,
                    _ => 2,
                }
            }
        };
        match choice {
            0 => {
                let keep = self.selected().and_then(|(d, it)| outline::node_offset(&d.view(), &it.ivars().node));
                drop(doc);
                match edit::commit(&tmp, &path) {
                    Ok(()) => self.reopen(path, keep),
                    Err(e) => {
                        let _ = std::fs::remove_file(&tmp);
                        alert(mtm, &tr!("Не вдалося замінити файл", "Не удалось заменить файл", "Could not replace the file"), &e, true);
                    }
                }
            }
            1 => {
                let ext = path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_else(|| "json".into());
                let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "data".into());
                match save_panel(mtm, &format!("{stem}-replaced.{ext}")) {
                    Some(out) if same_file(&out, &path) => {
                        let _ = std::fs::remove_file(&tmp);
                        alert(
                            mtm,
                            &tr!("Нічого не змінено", "Ничего не изменено", "Nothing changed"),
                            &tr!(
                                "Щоб записати у відкритий файл, виберіть «Записати у файл».",
                                "Чтобы записать в открытый файл, выберите «Записать в файл».",
                                "To write into the open file, choose Write to the File."
                            ),
                            false,
                        );
                    }
                    Some(out) => match edit::commit(&tmp, &out) {
                        Ok(()) => {
                            let d = out.display();
                            self.set_status(&tr!("Збережено: {d}", "Сохранено: {d}", "Saved: {d}"));
                        }
                        Err(e) => alert(mtm, &tr!("Не вдалося зберегти файл", "Не удалось сохранить файл", "Could not save the file"), &e, true),
                    },
                    None => {
                        let _ = std::fs::remove_file(&tmp);
                    }
                }
            }
            _ => {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }

    /// Открыть файл заново и выделить узел со смещением `keep`.
    pub(crate) fn reopen(&self, path: PathBuf, keep: Option<u64>) {
        let (enc, zip) = {
            let mut st = self.ivars().state.borrow_mut();
            st.restore = keep;
            (st.encoding.clone(), st.zip_entry.clone())
        };
        self.load(path, enc, zip);
    }

    // ---------- режим редактирования ----------

    pub(crate) fn toggle_editing(&self, item: Option<&NSMenuItem>) {
        let on = !self.ivars().editing.get();
        if on {
            if let Some(doc) = self.doc() {
                if let Err(e) = edit::check_document(&doc) {
                    alert(self.mtm(), &tr!("Правити не можна", "Править нельзя", "Can't edit"), &e, false);
                    return;
                }
            }
        }
        self.ivars().editing.set(on);
        if let Some(m) = item {
            m.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
        }
        if !on {
            *self.ivars().edit.borrow_mut() = None;
            self.ui().text.setEditable(false);
        }
        self.show_selected();
        self.set_status(&if on {
            tr!(
                "Режим редагування: змініть значення праворуч, ⌘↩ — записати у файл, ⌥⌘R — перейменувати, ⌘⌫ — видалити вузол, ⌥⌘Z — скасувати правку",
                "Режим редактирования: измените значение справа, ⌘↩ — записать в файл, ⌥⌘R — переименовать, ⌘⌫ — удалить узел, ⌥⌘Z — отменить правку",
                "Editing mode: change the value on the right, ⌘↩ writes to the file, ⌥⌘R renames, ⌘⌫ deletes the node, ⌥⌘Z undoes an edit"
            )
        } else {
            tr!("Режим редагування вимкнено", "Режим редактирования выключен", "Editing mode is off")
        });
    }

    /// Показать значение узла для правки (вызывается из show_selected).
    pub(crate) fn prepare_edit(&self, doc: &Document, n: &Node) {
        let ui = self.ui();
        *self.ivars().edit.borrow_mut() = None;
        let fail = |msg: &str| {
            ui.text.setString(&ns(msg));
            ui.text.setEditable(false);
        };
        if let Err(e) = edit::check_document(doc) {
            fail(&e);
            return;
        }
        match edit::begin(&doc.view(), n) {
            Ok(e) => {
                if let Some(msg) = &e.too_large {
                    fail(msg);
                    return;
                }
                ui.text.setString(&ns(&e.text));
                ui.text.setEditable(true);
                *self.ivars().edit.borrow_mut() = Some(EditSession { node: n.clone(), op: Op::Value, raw: e.raw, orig: e.text });
            }
            Err(e) => fail(&e),
        }
    }

    fn need_editing(&self) -> bool {
        if self.ivars().editing.get() {
            return true;
        }
        alert(
            self.mtm(),
            &tr!("Режим редагування вимкнено", "Режим редактирования выключен", "Editing mode is off"),
            &tr!(
                "Спочатку ввімкніть Редагування → Режим редагування (⌘E).",
                "Сначала включите Правка → Режим редактирования (⌘E).",
                "Turn on Edit → Editing Mode (⌘E) first."
            ),
            false,
        );
        false
    }

    pub(crate) fn apply_edit(&self) {
        if !self.need_editing() {
            return;
        }
        let Some(doc) = self.doc() else { return };
        let (node, op, raw, orig) = match self.ivars().edit.borrow().as_ref() {
            Some(s) => (s.node.clone(), s.op, s.raw, s.orig.clone()),
            None => return,
        };
        let text = self.ui().text.string().to_string();
        if text == orig {
            self.set_status(&tr!("Нічого не змінено", "Ничего не изменено", "Nothing changed"));
            return;
        }
        let v = doc.view();
        let r = match op {
            Op::Value => edit::set_value(&v, &node, &text, raw),
            Op::Rename => edit::rename(&v, &node, text.trim()),
        };
        match r {
            Ok(p) => self.write_patch(p, false),
            Err(e) => alert(self.mtm(), &tr!("Правку не записано", "Правка не записана", "The edit was not written"), &e, true),
        }
    }

    pub(crate) fn start_rename(&self) {
        if !self.need_editing() {
            return;
        }
        let Some((doc, it)) = self.selected() else { return };
        let n = it.ivars().node.clone();
        let Ok(e) = edit::begin(&doc.view(), &n) else { return };
        let Some(name) = e.name else {
            alert(self.mtm(), &tr!("У цього вузла немає імені", "У этого узла нет имени", "This node has no name"), "", false);
            return;
        };
        let ui = self.ui();
        ui.text.setString(&ns(&name));
        ui.text.setEditable(true);
        ui.window.makeFirstResponder(Some(&ui.text));
        // SAFETY: sender = None.
        unsafe { ui.text.selectAll(None) };
        *self.ivars().edit.borrow_mut() = Some(EditSession { node: n, op: Op::Rename, raw: false, orig: name });
        self.set_status(&tr!(
            "Нове ім’я: ⌘↩ — записати у файл",
            "Новое имя: ⌘↩ — записать в файл",
            "New name: ⌘↩ writes to the file"
        ));
    }

    pub(crate) fn delete_node(&self) {
        if !self.need_editing() {
            return;
        }
        let Some((doc, it)) = self.selected() else { return };
        let v = doc.view();
        let n = &it.ivars().node;
        let p = match edit::delete(&v, n) {
            Ok(p) => p,
            Err(e) => {
                alert(self.mtm(), &tr!("Видалити не можна", "Удалить нельзя", "Can't delete"), &e, false);
                return;
            }
        };
        let path = outline::node_path(&v, n);
        let del = tr!("Видалити", "Удалить", "Delete");
        let cancel = tr!("Скасувати", "Отмена", "Cancel");
        if ask(self.mtm(), &tr!("Видалити з файлу?", "Удалить из файла?", "Delete from the file?"), &path, &[&del, &cancel]) == 0 {
            self.write_patch(p, false);
        }
    }

    pub(crate) fn undo_edit(&self) {
        let path = self.doc().map(|d| d.path.clone());
        let p = UNDO.with(|u| {
            let mut u = u.borrow_mut();
            match (u.last(), &path) {
                (Some((f, _)), Some(p)) if f == p => u.pop().map(|x| x.1),
                _ => None,
            }
        });
        match p {
            Some(p) => self.write_patch(p, true),
            None => self.set_status(&tr!("Немає правок для скасування", "Нет правок для отмены", "Nothing to undo")),
        }
    }

    /// Записать правку во временный файл (в фоне), подменить файл и открыть заново.
    fn write_patch(&self, p: Patch, is_undo: bool) {
        let Some(doc) = self.doc() else { return };
        if let Err(e) = edit::check_document(&doc) {
            alert(self.mtm(), &tr!("Правити не можна", "Править нельзя", "Can't edit"), &e, false);
            return;
        }
        if self.ivars().job.borrow().is_some() {
            if is_undo {
                UNDO.with(|u| u.borrow_mut().push((doc.path.clone(), p)));
            }
            self.set_status(&tr!(
                "Зачекайте завершення іншої операції",
                "Дождитесь окончания другой операции",
                "Wait for the other operation to finish"
            ));
            return;
        }
        self.start_job(
            tr!("Запис правки…", "Запись правки…", "Writing the edit…"),
            move |progress| {
                let anchor = p.anchor();
                let r = edit::write_temp(&doc, &p, &mut |d, t| progress("", d, t));
                (r, anchor, is_undo, p)
            },
            |v, (r, anchor, is_undo, p)| v.patch_done(r, anchor, is_undo, p),
        );
    }

    fn patch_done(&self, r: Result<Option<(PathBuf, Patch)>, String>, anchor: u64, is_undo: bool, original: Patch) {
        let mtm = self.mtm();
        let Some(path) = self.doc().map(|d| d.path.clone()) else { return };
        match r {
            Err(e) => {
                if is_undo {
                    UNDO.with(|u| u.borrow_mut().push((path, original)));
                }
                alert(mtm, &tr!("Не вдалося записати правку", "Не удалось записать правку", "Could not write the edit"), &e, true);
            }
            Ok(None) => {
                if is_undo {
                    UNDO.with(|u| u.borrow_mut().push((path, original)));
                }
            }
            Ok(Some((tmp, inv))) => {
                match edit::commit(&tmp, &path) {
                    Ok(()) => {
                        if !is_undo {
                            if inv.undo_size() <= UNDO_MAX {
                                UNDO.with(|u| {
                                    let mut u = u.borrow_mut();
                                    u.push((path.clone(), inv));
                                    if u.len() > 100 {
                                        u.remove(0);
                                    }
                                });
                            } else {
                                alert(
                                    mtm,
                                    &tr!("Правку записано", "Правка записана", "The edit is written"),
                                    &tr!(
                                        "Вона завелика, щоб її можна було скасувати.",
                                        "Она слишком большая, чтобы её можно было отменить.",
                                        "It is too large to be undone."
                                    ),
                                    false,
                                );
                            }
                        }
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&tmp);
                        alert(mtm, &tr!("Не вдалося замінити файл", "Не удалось заменить файл", "Could not replace the file"), &e, true);
                        return;
                    }
                }
                self.reopen(path, Some(anchor));
            }
        }
    }

    // ---------- раскрытие до уровня ----------

    /// ⌘0 — свернуть всё, ⌘1…⌘9 — раскрыть дерево до уровня N.
    pub(crate) fn expand_to_level(&self, level: usize) {
        let ui = self.ui();
        // SAFETY: None — все элементы.
        unsafe { ui.outline.collapseItem_collapseChildren(None, true) };
        if level == 0 {
            return;
        }
        let roots = self.ivars().state.borrow().roots.clone();
        let mut layer = roots;
        for _ in 0..level {
            let mut next = Vec::new();
            for it in &layer {
                if !it.ivars().expandable {
                    continue;
                }
                if ui.outline.numberOfRows() > LEVEL_MAX_ROWS {
                    self.set_status(&tr!(
                        "Розкрито не все: занадто багато рядків",
                        "Раскрыто не всё: слишком много строк",
                        "Not everything was expanded: too many rows"
                    ));
                    return;
                }
                // SAFETY: элемент — TreeItem из этого же дерева.
                unsafe { ui.outline.expandItem(Some(it)) };
                next.extend(self.children(it));
            }
            layer = next;
        }
    }
}

/// Куда писать результат замены: рядом с файлом (чтобы быстро подменить), иначе во временную папку.
fn temp_for(path: &Path) -> PathBuf {
    let near = edit::temp_path(path);
    if std::fs::File::create(&near).is_ok() {
        return near;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    std::env::temp_dir().join(format!("{name}.jview-replace"))
}
