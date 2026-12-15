//! Режим редактирования (Правка → Режим редактирования, Ctrl+E). По умолчанию выключен.
//!
//! Значение выбранного узла правится прямо в панели справа: Ctrl+Enter
//! записывает правку в файл, Esc возвращает прежний текст. Shift+F2 —
//! переименовать ключ/элемент/атрибут, Delete в дереве — удалить узел,
//! Ctrl+Z в дереве — отменить последнюю правку.
//!
//! Правка пишется во временный файл рядом с исходным, потом документ
//! закрывается, временный файл заменяет исходный, и файл открывается заново
//! с тем же выделенным узлом.

use super::*;
use jview_core::edit::{self, Patch};

/// Отмена хранит заменённые байты в памяти; больше — без отмены.
const UNDO_MAX: u64 = 64 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Op {
    #[default]
    Value,
    Rename,
}

/// Что сейчас правится в панели значения.
#[derive(Default)]
pub(super) struct Session {
    node: Option<Node>,
    op: Op,
    raw: bool,
    orig: String,
}

pub(super) type Job = Arc<Mutex<Option<Result<Option<(PathBuf, Patch, u64, bool)>, String>>>>;

fn set_readonly(a: &App, ro: bool) {
    unsafe { send(a.value.get(), EM_SETREADONLY, ro as usize, 0) };
}

fn hint(a: &App) {
    a.set_status(
        2,
        &tr!(
            "Правка: Ctrl+Enter — записати у файл, Esc — повернути",
            "Правка: Ctrl+Enter — записать в файл, Esc — вернуть",
            "Editing: Ctrl+Enter writes to the file, Esc reverts"
        ),
    );
}

/// Включить или выключить режим редактирования.
pub(super) fn toggle(a: &Rc<App>) {
    let on = !a.editing.get();
    if on {
        if let Some(doc) = a.doc() {
            if let Err(e) = edit::check_document(&doc) {
                message(a, &e, MB_ICONINFORMATION);
                return;
            }
        }
    }
    a.editing.set(on);
    unsafe {
        update_enc_menu(a);
        on_selchanged(a);
    }
    if on {
        hint(a);
    } else {
        a.set_status(2, "");
        *a.edit_session.borrow_mut() = Session::default();
    }
}

/// Показать выбранный узел в панели для правки (вызывается при смене выделения).
pub(super) fn prepare(a: &App, doc: &Document, n: &Node) {
    let v = doc.view();
    *a.edit_session.borrow_mut() = Session::default();
    if let Err(e) = edit::check_document(doc) {
        unsafe { set_text(a.value.get(), &e) };
        set_readonly(a, true);
        return;
    }
    match edit::begin(&v, n) {
        Ok(e) => {
            if let Some(msg) = &e.too_large {
                unsafe { set_text(a.value.get(), msg) };
                set_readonly(a, true);
            } else {
                unsafe { set_text(a.value.get(), &crlf(&e.text)) };
                set_readonly(a, false);
            }
            *a.edit_session.borrow_mut() = Session { node: Some(n.clone()), op: Op::Value, raw: e.raw, orig: e.text };
            hint(a);
        }
        Err(e) => {
            unsafe { set_text(a.value.get(), &e) };
            set_readonly(a, true);
        }
    }
}

/// Вне режима редактирования панель только для чтения.
pub(super) fn readonly(a: &App) {
    set_readonly(a, true);
}

/// F2: перейти в панель значения.
pub(super) fn focus_value(a: &App) {
    if !a.editing.get() {
        message(
            a,
            &tr!(
                "Спочатку ввімкніть Правка → Режим редагування (Ctrl+E).",
                "Сначала включите Правка → Режим редактирования (Ctrl+E).",
                "Turn on Edit → Editing mode (Ctrl+E) first."
            ),
            MB_ICONINFORMATION,
        );
        return;
    }
    unsafe {
        SetFocus(a.value.get());
        send(a.value.get(), EM_SETSEL, 0, -1);
    }
}

/// Shift+F2: ввести новое имя в панели.
pub(super) fn start_rename(a: &App) {
    if !a.editing.get() {
        focus_value(a);
        return;
    }
    let Some(doc) = a.doc() else { return };
    let Some(n) = (unsafe { selected_node(a) }) else { return };
    let Ok(e) = edit::begin(&doc.view(), &n) else { return };
    let Some(name) = e.name else {
        message(a, &tr!("У цього вузла немає імені", "У этого узла нет имени", "This node has no name"), MB_ICONINFORMATION);
        return;
    };
    unsafe {
        set_text(a.value.get(), &name);
        set_readonly(a, false);
        SetFocus(a.value.get());
        send(a.value.get(), EM_SETSEL, 0, -1);
    }
    *a.edit_session.borrow_mut() = Session { node: Some(n), op: Op::Rename, raw: false, orig: name };
    a.set_status(
        2,
        &tr!(
            "Нове ім’я: Ctrl+Enter — записати у файл, Esc — скасувати",
            "Новое имя: Ctrl+Enter — записать в файл, Esc — отмена",
            "New name: Ctrl+Enter writes to the file, Esc cancels"
        ),
    );
}

/// Esc в панели: вернуть текст узла.
pub(super) fn revert(a: &App) {
    unsafe { on_selchanged(a) };
}

/// Ctrl+Enter в панели: записать правку.
pub(super) fn apply(a: &Rc<App>) {
    if !a.editing.get() {
        return;
    }
    let Some(doc) = a.doc() else { return };
    let (node, op, raw, orig) = {
        let s = a.edit_session.borrow();
        let Some(n) = s.node.clone() else { return };
        (n, s.op, s.raw, s.orig.clone())
    };
    let text = unsafe { get_text(a.value.get()) }.replace("\r\n", "\n");
    if text == orig {
        a.set_status(2, &tr!("Нічого не змінено", "Ничего не изменено", "Nothing changed"));
        return;
    }
    let v = doc.view();
    let r = match op {
        Op::Value => edit::set_value(&v, &node, &text, raw),
        Op::Rename => edit::rename(&v, &node, text.trim()),
    };
    match r {
        Ok(p) => start_write(a, p, false),
        Err(e) => message(a, &e, MB_ICONWARNING),
    }
}

/// Delete в дереве: удалить выбранный узел (с подтверждением).
pub(super) fn delete(a: &Rc<App>) {
    if !a.editing.get() {
        return;
    }
    let Some(doc) = a.doc() else { return };
    let Some(n) = (unsafe { selected_node(a) }) else { return };
    let v = doc.view();
    let p = match edit::delete(&v, &n) {
        Ok(p) => p,
        Err(e) => {
            message(a, &e, MB_ICONINFORMATION);
            return;
        }
    };
    let path = outline::node_path(&v, &n);
    let t = wide(&tr!("Видалити з файлу\n{path}?", "Удалить из файла\n{path}?", "Delete from the file\n{path}?"));
    let c = wide("JView");
    if unsafe { MessageBoxW(a.hwnd.get(), t.as_ptr(), c.as_ptr(), MB_YESNO | MB_ICONQUESTION) } == IDYES {
        start_write(a, p, false);
    }
}

/// Ctrl+Z в дереве: отменить последнюю правку этого файла.
pub(super) fn undo(a: &Rc<App>) {
    let path = a.path.borrow().clone();
    let top = a.undo.borrow().last().map(|(p, _)| Some(p) == path.as_ref());
    if top != Some(true) {
        a.set_status(2, &tr!("Немає правок для скасування", "Нет правок для отмены", "Nothing to undo"));
        return;
    }
    let (_, p) = a.undo.borrow_mut().pop().unwrap();
    start_write(a, p, true);
}

/// Записать правку во временный файл (в фоне), затем `on_done`.
fn start_write(a: &Rc<App>, p: Patch, is_undo: bool) {
    let Some(doc) = a.doc() else { return };
    if a.opening.get() || a.saving.get() || a.diff_cancel.borrow().is_some() || a.stats_running.get() {
        a.set_status(2, &tr!("Зачекайте завершення іншої операції", "Дождитесь окончания другой операции", "Wait for the other operation to finish"));
        if is_undo {
            let path = a.path.borrow().clone().unwrap_or_default();
            a.undo.borrow_mut().push((path, p));
        }
        return;
    }
    if let Err(e) = edit::check_document(&doc) {
        message(a, &e, MB_ICONINFORMATION);
        return;
    }
    stop_search(a);
    a.saving.set(true);
    a.set_status(2, &tr!("Запис правки…", "Запись правки…", "Writing the edit…"));
    let job = a.edit_job.clone();
    let hwnd = a.hwnd.get() as isize;
    std::thread::spawn(move || {
        let anchor = p.anchor();
        let mut last = u64::MAX;
        let r = edit::write_temp(&doc, &p, &mut |d, t| {
            let pm = if t > 0 { d.min(t) * 1000 / t } else { 0 };
            if pm / 10 != last / 10 {
                last = pm;
                unsafe { PostMessageW(hwnd as HWND, WM_EDIT_PROGRESS, pm as usize, 0) };
            }
            true
        })
        .map(|o| o.map(|(tmp, inv)| (tmp, inv, anchor, is_undo)));
        // документ должен быть закрыт до замены файла
        drop(doc);
        *job.lock().unwrap() = Some(r);
        unsafe { PostMessageW(hwnd as HWND, WM_EDIT_DONE, 0, 0) };
    });
}

pub(super) fn on_progress(a: &App, pm: usize) {
    let pct = pm / 10;
    a.set_progress(2, &tr!("Запис правки… {pct}%", "Запись правки… {pct}%", "Writing the edit… {pct}%"), pm);
}

pub(super) fn on_done(a: &Rc<App>) {
    a.saving.set(false);
    let Some(r) = a.edit_job.lock().unwrap().take() else { return };
    let Some(path) = a.path.borrow().clone() else { return };
    match r {
        Err(e) => message(a, &tr!("Не вдалося записати правку:\n{e}", "Не удалось записать правку:\n{e}", "Could not write the edit:\n{e}"), MB_ICONERROR),
        Ok(None) => {}
        Ok(Some((tmp, inv, anchor, is_undo))) => {
            // закрыть документ (снять отображение файла в память) и подменить файл
            stop_search(a);
            clear_document(a);
            match edit::commit(&tmp, &path) {
                Ok(()) => {
                    if !is_undo {
                        if inv.undo_size() <= UNDO_MAX {
                            let mut u = a.undo.borrow_mut();
                            u.push((path.clone(), inv));
                            if u.len() > 100 {
                                u.remove(0);
                            }
                        } else {
                            message(
                                a,
                                &tr!(
                                    "Правку записано. Вона завелика, щоб її можна було скасувати (Ctrl+Z).",
                                    "Правка записана. Она слишком большая, чтобы её можно было отменить (Ctrl+Z).",
                                    "The edit is written. It is too large to be undone (Ctrl+Z)."
                                ),
                                MB_ICONINFORMATION,
                            );
                        }
                    }
                    a.set_status(2, &if is_undo { tr!("Правку скасовано", "Правка отменена", "Edit undone") } else { tr!("Правку записано у файл", "Правка записана в файл", "Edit written to the file") });
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    message(a, &tr!("Не вдалося замінити файл:\n{e}", "Не удалось заменить файл:\n{e}", "Could not replace the file:\n{e}"), MB_ICONERROR);
                }
            }
            a.after_open.set(AfterOpen::Restore(anchor));
            open_path(a, path);
        }
    }
}
