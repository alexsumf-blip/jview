//! Проверка новых версий: «Справка → Проверить обновления…» и раз в день
//! при запуске (можно отключить). Номер последней версии берётся с GitHub,
//! скачать её предлагается со страницы программы.

use super::*;

/// (проверка вручную, результат: номер последней версии или ошибка).
pub(super) type Job = Arc<Mutex<Option<(bool, Result<String, String>)>>>;

fn today() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86400).unwrap_or(0)
}

/// При запуске: не чаще раза в день, если не отключено.
pub(super) fn startup(a: &Rc<App>) {
    let due = {
        let st = a.settings.borrow();
        st.check_updates && st.update_day != today()
    };
    if due {
        start(a, false);
    }
}

pub(super) fn start(a: &Rc<App>, manual: bool) {
    if a.update_running.get() {
        return;
    }
    a.update_running.set(true);
    if manual {
        a.set_status(0, &tr!("Перевірка оновлень…", "Проверка обновлений…", "Checking for updates…"));
    }
    let job = a.update_job.clone();
    let hwnd = a.hwnd.get() as isize;
    std::thread::spawn(move || {
        let r = crate::net::get_text(jview_core::fetch::RELEASES_API, 1 << 20).and_then(|t| {
            jview_core::fetch::latest_version(&t).ok_or_else(|| tr!("незрозуміла відповідь сервера", "непонятный ответ сервера", "unexpected server reply"))
        });
        *job.lock().unwrap() = Some((manual, r));
        unsafe { PostMessageW(hwnd as HWND, WM_UPDATE_DONE, 0, 0) };
    });
}

pub(super) fn on_done(a: &Rc<App>) {
    a.update_running.set(false);
    let Some((manual, r)) = a.update_job.lock().unwrap().take() else { return };
    let cur = jview_core::version();
    match r {
        Ok(latest) => {
            let newer = jview_core::fetch::is_newer(&latest, cur);
            let seen = {
                let mut st = a.settings.borrow_mut();
                st.update_day = today();
                let seen = st.update_seen == latest;
                if newer {
                    st.update_seen = latest.clone();
                }
                seen
            };
            save_settings(&a.settings.borrow());
            if manual {
                refresh_status(a);
            }
            // при запуске о той же версии напоминаем один раз
            if newer && (manual || !seen) {
                let page = jview_core::fetch::HOME_PAGE;
                let text = tr!(
                    "Доступна нова версія JView {latest} (у вас {cur}).\n\nВідкрити сторінку завантаження?\n{page}",
                    "Доступна новая версия JView {latest} (у вас {cur}).\n\nОткрыть страницу загрузки?\n{page}",
                    "A new version of JView is available: {latest} (you have {cur}).\n\nOpen the download page?\n{page}"
                );
                let t = wide(&text);
                let c = wide("JView");
                if unsafe { MessageBoxW(a.hwnd.get(), t.as_ptr(), c.as_ptr(), MB_YESNO | MB_ICONINFORMATION) } == IDYES {
                    open_page(page);
                }
            } else if manual {
                message(a, &tr!("У вас остання версія JView ({cur}).", "У вас последняя версия JView ({cur}).", "You have the latest version of JView ({cur})."), MB_ICONINFORMATION);
            }
        }
        Err(e) => {
            if manual {
                refresh_status(a);
                message(a, &tr!("Не вдалося перевірити оновлення:\n\n{e}", "Не удалось проверить обновления:\n\n{e}", "Could not check for updates:\n\n{e}"), MB_ICONWARNING);
            }
        }
    }
}

pub(super) fn open_page(url: &str) {
    let u = wide(url);
    let verb = wide("open");
    unsafe { windows_sys::Win32::UI::Shell::ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), u.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
}
