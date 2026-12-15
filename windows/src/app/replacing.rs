//! Поиск с заменой (Правка → Заменить…, Ctrl+H).
//!
//! Под строкой поиска появляется строка «Заменить на» и кнопка «Заменить всё».
//! Опции те же, что у поиска (регистр, слово, Regex, где искать). Замена
//! пишется в фоне во временный файл, потом JView спрашивает: записать в
//! открытый файл, сохранить результат в новый файл или ничего не менять.

use super::*;
use jview_core::edit;
use jview_core::replace::{self, ReplaceOptions};

/// Результат фоновой замены: временный файл и число замен (None — отменено).
pub(super) type Job = Arc<Mutex<Option<Result<Option<(PathBuf, u64)>, String>>>>;

/// Показать или спрятать строку замены.
pub(super) fn toggle(a: &App) {
    let on = !a.show_replace.get();
    a.show_replace.set(on);
    unsafe {
        layout(a);
        if on {
            let f = if get_text(a.search.get()).is_empty() { a.search.get() } else { a.replace_edit.get() };
            SetFocus(f);
            send(f, EM_SETSEL, 0, -1);
        } else {
            SetFocus(a.tree.get());
        }
    }
}

/// Куда писать результат: рядом с файлом (чтобы быстро подменить), иначе во временную папку.
fn temp_for(path: &Path) -> PathBuf {
    let near = edit::temp_path(path);
    if std::fs::File::create(&near).is_ok() {
        return near;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    std::env::temp_dir().join(format!("{name}.jview-replace"))
}

pub(super) fn start(a: &Rc<App>) {
    let Some(doc) = a.doc() else {
        message(a, &tr!("Спочатку відкрийте файл.", "Сначала откройте файл.", "Open a file first."), MB_ICONINFORMATION);
        return;
    };
    let pattern = unsafe { get_text(a.search.get()) };
    if pattern.is_empty() {
        unsafe { SetFocus(a.search.get()) };
        a.set_status(2, &tr!("Введіть, що шукати", "Введите, что искать", "Enter what to find"));
        return;
    }
    let scope = match unsafe { send(a.scope.get(), CB_GETCURSEL, 0, 0) } {
        1 => Scope::Keys,
        2 => Scope::Values,
        3 => Scope::Query,
        _ => Scope::All,
    };
    let o = unsafe {
        ReplaceOptions {
            find: SearchOptions {
                pattern,
                regex: checked(a.chk_regex.get()),
                case_sensitive: checked(a.chk_case.get()),
                whole_word: checked(a.chk_word.get()),
                scope,
                max_results: usize::MAX,
            },
            replacement: get_text(a.replace_edit.get()),
        }
    };
    if let Err(e) = replace::check(&o) {
        message(a, &tr!("Помилка в запиті:\n{e}", "Ошибка в запросе:\n{e}", "Query error:\n{e}"), MB_ICONWARNING);
        return;
    }
    if a.opening.get() || a.saving.get() {
        a.set_status(2, &tr!("Зачекайте завершення іншої операції", "Дождитесь окончания другой операции", "Wait for the other operation to finish"));
        return;
    }
    stop_search(a);
    a.saving.set(true);
    a.set_progress(2, &tr!("Заміна… 0%", "Замена… 0%", "Replacing… 0%"), 0);
    let job = a.replace_job.clone();
    let hwnd = a.hwnd.get() as isize;
    std::thread::spawn(move || {
        let tmp = temp_for(&doc.path);
        let r = (|| -> std::io::Result<Option<u64>> {
            let f = std::fs::File::create(&tmp)?;
            let mut w = std::io::BufWriter::with_capacity(4 << 20, f);
            let mut last = u64::MAX;
            let n = replace::replace_all(&doc.view(), doc.head(), &o, &mut w, &mut |d, t| {
                let pm = if t > 0 { d.min(t) * 1000 / t } else { 0 };
                if pm / 10 != last / 10 {
                    last = pm;
                    unsafe { PostMessageW(hwnd as HWND, WM_REPLACE_PROGRESS, pm as usize, 0) };
                }
                true
            })?;
            std::io::Write::flush(&mut w)?;
            Ok(n)
        })();
        let r = match r {
            Ok(Some(n)) if n > 0 => Ok(Some((tmp, n))),
            Ok(Some(_)) => {
                let _ = std::fs::remove_file(&tmp);
                Ok(Some((PathBuf::new(), 0)))
            }
            Ok(None) => {
                let _ = std::fs::remove_file(&tmp);
                Ok(None)
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e.to_string())
            }
        };
        drop(doc);
        *job.lock().unwrap() = Some(r);
        unsafe { PostMessageW(hwnd as HWND, WM_REPLACE_DONE, 0, 0) };
    });
}

pub(super) fn on_progress(a: &App, pm: usize) {
    let pct = pm / 10;
    a.set_progress(2, &tr!("Заміна… {pct}%", "Замена… {pct}%", "Replacing… {pct}%"), pm);
}

/// Спросить, куда записать результат.
pub(super) fn on_done(a: &Rc<App>) {
    a.saving.set(false);
    let Some(r) = a.replace_job.lock().unwrap().take() else { return };
    let (tmp, n) = match r {
        Err(e) => {
            a.set_status(2, "");
            message(a, &tr!("Не вдалося виконати заміну:\n{e}", "Не удалось выполнить замену:\n{e}", "Could not replace:\n{e}"), MB_ICONERROR);
            return;
        }
        Ok(None) => {
            a.set_status(2, &tr!("Заміну скасовано", "Замена отменена", "Replace cancelled"));
            return;
        }
        Ok(Some((_, 0))) => {
            a.set_status(2, &tr!("Нічого не знайдено — замінювати нічого", "Ничего не найдено — заменять нечего", "Nothing found — nothing to replace"));
            message(a, &tr!("Нічого не знайдено.", "Ничего не найдено.", "Nothing found."), MB_ICONINFORMATION);
            return;
        }
        Ok(Some(x)) => x,
    };
    let Some(doc) = a.doc() else {
        let _ = std::fs::remove_file(&tmp);
        return;
    };
    let path = doc.path.clone();
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let in_place = edit::check_document(&doc);
    let text = match &in_place {
        Ok(()) => tr!(
            "Замін: {n}.\n\nТак — записати зміни у файл {name}\nНі — зберегти результат у новий файл…\nСкасувати — нічого не змінювати\n\nЗаміну у файлі не можна скасувати через Ctrl+Z.",
            "Замен: {n}.\n\nДа — записать изменения в файл {name}\nНет — сохранить результат в новый файл…\nОтмена — ничего не менять\n\nЗамену в файле нельзя отменить через Ctrl+Z.",
            "Replacements: {n}.\n\nYes — write the changes to {name}\nNo — save the result to a new file…\nCancel — change nothing\n\nReplacing in the file can't be undone with Ctrl+Z."
        ),
        Err(e) => tr!(
            "Замін: {n}.\n\nУ цей файл записати не можна: {e}\n\nЗберегти результат у новий файл?",
            "Замен: {n}.\n\nВ этот файл записать нельзя: {e}\n\nСохранить результат в новый файл?",
            "Replacements: {n}.\n\nThis file can't be written: {e}\n\nSave the result to a new file?"
        ),
    };
    let t = wide(&text);
    let c = wide("JView");
    let flags = if in_place.is_ok() { MB_YESNOCANCEL } else { MB_OKCANCEL } | MB_ICONQUESTION;
    let answer = unsafe { MessageBoxW(a.hwnd.get(), t.as_ptr(), c.as_ptr(), flags) };
    match (in_place.is_ok(), answer) {
        (true, IDYES) => {
            let keep = unsafe { selected_node(a) }.and_then(|nd| outline::node_offset(&doc.view(), &nd));
            drop(doc);
            stop_search(a);
            clear_document(a);
            match edit::commit(&tmp, &path) {
                Ok(()) => a.set_status(2, &tr!("Замін: {n} — записано у файл", "Замен: {n} — записано в файл", "Replacements: {n} — written to the file")),
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    message(a, &tr!("Не вдалося замінити файл:\n{e}", "Не удалось заменить файл:\n{e}", "Could not replace the file:\n{e}"), MB_ICONERROR);
                }
            }
            a.after_open.set(keep.map_or(AfterOpen::Nothing, AfterOpen::Restore));
            open_path(a, path);
        }
        (true, IDNO) | (false, IDOK) => {
            drop(doc);
            let ext = path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_else(|| "json".into());
            let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "data".into());
            match unsafe { choose_plain_save(a, &format!("{stem}-replaced.{ext}"), &ext) } {
                Some(out) if same_file(&out, &path) => {
                    let _ = std::fs::remove_file(&tmp);
                    message(
                        a,
                        &tr!(
                            "Щоб записати у відкритий файл, виберіть «Так». Нічого не змінено.",
                            "Чтобы записать в открытый файл, выберите «Да». Ничего не изменено.",
                            "To write into the open file, choose Yes. Nothing was changed."
                        ),
                        MB_ICONINFORMATION,
                    );
                }
                Some(out) => match edit::commit(&tmp, &out) {
                    Ok(()) => {
                        let shown = out.display();
                        a.set_status(2, &tr!("Збережено: {shown}", "Сохранено: {shown}", "Saved: {shown}"));
                    }
                    Err(e) => message(a, &tr!("Не вдалося зберегти файл:\n{e}", "Не удалось сохранить файл:\n{e}", "Could not save the file:\n{e}"), MB_ICONERROR),
                },
                None => {
                    let _ = std::fs::remove_file(&tmp);
                    a.set_status(2, &tr!("Нічого не змінено", "Ничего не изменено", "Nothing changed"));
                }
            }
        }
        _ => {
            let _ = std::fs::remove_file(&tmp);
            a.set_status(2, &tr!("Нічого не змінено", "Ничего не изменено", "Nothing changed"));
        }
    }
}

/// Обычный диалог «Сохранить как» с одним типом файла.
pub(super) unsafe fn choose_plain_save(a: &App, suggested: &str, ext: &str) -> Option<PathBuf> {
    unsafe {
        let mut buf = vec![0u16; 32768];
        for (i, c) in suggested.encode_utf16().take(buf.len() - 1).enumerate() {
            buf[i] = c;
        }
        let up = ext.to_uppercase();
        let filter: Vec<u16> = tr!("{up}\0*.{ext}\0Усі файли (*.*)\0*.*\0\0", "{up}\0*.{ext}\0Все файлы (*.*)\0*.*\0\0", "{up}\0*.{ext}\0All files (*.*)\0*.*\0\0")
            .encode_utf16()
            .collect();
        let def = wide(ext);
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = a.hwnd.get();
        ofn.lpstrFilter = filter.as_ptr();
        ofn.nFilterIndex = 1;
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as u32;
        ofn.lpstrDefExt = def.as_ptr();
        ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_NOCHANGEDIR;
        if GetSaveFileNameW(&mut ofn) == 0 {
            return None;
        }
        Some(PathBuf::from(from_wide(&buf)))
    }
}
