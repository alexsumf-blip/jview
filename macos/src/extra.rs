//! Слежение за файлом (как tail -f), перенос строк, справка, проверка
//! обновлений, настройки и «программа по умолчанию».

use crate::nav;
use crate::ui::{alert, ask, mono, ns, on_main, rect};
use crate::viewer::{self, Viewer};
use jview_core::tr;
use jview_core::watch::Change;
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadOnly};
use objc2_app_kit::{NSBackingStoreType, NSTextView, NSWindow, NSWindowStyleMask, NSWorkspace};
use objc2_foundation::{MainThreadMarker, NSSize, NSString, NSURL};
use std::cell::RefCell;

// ---------- настройки ----------

#[derive(Clone)]
pub struct Settings {
    pub wrap: bool,
    pub check_updates: bool,
    pub update_day: u64,
    pub update_seen: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { wrap: true, check_updates: true, update_day: 0, update_seen: String::new() }
    }
}

thread_local! {
    static SETTINGS: RefCell<Settings> = RefCell::new(load_settings());
    static HELP: RefCell<Option<Retained<NSWindow>>> = const { RefCell::new(None) };
}

fn load_settings() -> Settings {
    let mut st = Settings::default();
    let text = nav::data_dir().and_then(|d| std::fs::read_to_string(d.join("settings.txt")).ok()).unwrap_or_default();
    for line in text.lines() {
        match line.split_once('=') {
            Some(("wrap", v)) => st.wrap = v == "1",
            Some(("check_updates", v)) => st.check_updates = v == "1",
            Some(("update_day", v)) => st.update_day = v.parse().unwrap_or(0),
            Some(("update_seen", v)) => st.update_seen = v.to_string(),
            _ => {}
        }
    }
    st
}

pub fn settings() -> Settings {
    SETTINGS.with(|s| s.borrow().clone())
}

fn change_settings(f: impl FnOnce(&mut Settings)) {
    let text = SETTINGS.with(|s| {
        let mut s = s.borrow_mut();
        f(&mut s);
        format!(
            "wrap={}\ncheck_updates={}\nupdate_day={}\nupdate_seen={}\n",
            s.wrap as u8, s.check_updates as u8, s.update_day, s.update_seen
        )
    });
    nav::write_data("settings.txt", &text);
}

// ---------- слежение за файлом ----------

/// Раз в секунду проверять открытые файлы (запускается один раз при старте).
pub fn start_watcher() {
    std::thread::spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        on_main(|_| {
            for v in viewer::all() {
                v.watch_tick();
            }
        });
    });
}

impl Viewer {
    fn watch_tick(&self) {
        if self.ivars().job.borrow().is_some() {
            return;
        }
        let watch = self.ivars().watch.get();
        let Some(doc) = self.doc() else {
            // при слежении файл мог исчезнуть на время (ротация лога): ждём, пока появится снова
            let p = self.ivars().state.borrow().path.clone();
            if let Some(p) = p.filter(|p| watch && p.is_file()) {
                self.ivars().follow_end.set(true);
                self.reopen(p, None);
            }
            return;
        };
        let ch = doc.changed();
        if ch == Change::Same {
            return;
        }
        if watch && ch != Change::Gone {
            let Some(p) = self.ivars().state.borrow().path.clone() else { return };
            if ch == Change::Appended {
                // дописано в конец — показать конец, как tail -f
                self.ivars().follow_end.set(true);
                self.reopen(p, None);
            } else {
                let keep = self.selected().and_then(|(d, it)| jview_core::nav::node_offset(&d.view(), &it.ivars().node));
                self.reopen(p, keep);
            }
        } else if !self.ivars().change_noted.get() {
            self.ivars().change_noted.set(true);
            self.set_status(&match ch {
                Change::Gone => tr!("Файл видалено або він недоступний", "Файл удалён или недоступен", "The file was deleted or is unavailable"),
                _ => tr!(
                    "Файл змінився на диску — ⌘R, щоб оновити, ⌘L — стежити",
                    "Файл изменился на диске — ⌘R, чтобы обновить, ⌘L — следить",
                    "The file changed on disk — ⌘R to reload, ⌘L to follow"
                ),
            });
        }
    }

    pub(crate) fn toggle_watch(&self) {
        let on = !self.ivars().watch.get();
        self.ivars().watch.set(on);
        self.set_status(&if on {
            tr!(
                "Стеження увімкнено: при зміні файл відкривається знову, дописане в кінець — показується",
                "Слежение включено: при изменении файл открывается заново, дописанное в конец — показывается",
                "Following: the file reopens when it changes, appended data is shown"
            )
        } else {
            tr!("Стеження вимкнено", "Слежение выключено", "Following is off")
        });
        if on {
            self.watch_tick();
        }
    }

    /// После открытия со слежением: перейти к последней строке дерева.
    pub(crate) fn show_end(&self) {
        let ui = self.ui();
        let n = ui.outline.numberOfRows();
        if n > 0 {
            self.select_row(n - 1);
        }
    }

    /// Перенос строк в панели значения.
    pub(crate) fn apply_wrap(&self, wrap: bool) {
        let ui = self.ui();
        set_wrap(&ui.text, wrap);
    }
}

pub fn set_wrap(tv: &NSTextView, wrap: bool) {
    let Some(scroll) = tv.enclosingScrollView() else { return };
    let Some(tc) = (unsafe { tv.textContainer() }) else { return };
    const BIG: f64 = 1.0e7;
    scroll.setHasHorizontalScroller(!wrap);
    tv.setHorizontallyResizable(!wrap);
    tv.setMaxSize(NSSize::new(BIG, BIG));
    if wrap {
        let w = scroll.contentSize().width;
        tc.setContainerSize(NSSize::new(w, BIG));
        tc.setWidthTracksTextView(true);
        let mut f = tv.frame();
        f.size.width = w;
        tv.setFrame(f);
    } else {
        tc.setWidthTracksTextView(false);
        tc.setContainerSize(NSSize::new(BIG, BIG));
    }
}

pub fn toggle_wrap() {
    let on = !settings().wrap;
    change_settings(|s| s.wrap = on);
    for v in viewer::all() {
        v.apply_wrap(on);
    }
}

pub fn toggle_auto_updates() {
    let on = !settings().check_updates;
    change_settings(|s| s.check_updates = on);
}

// ---------- справка ----------

fn help_text() -> &'static str {
    match jview_core::i18n::lang() {
        jview_core::i18n::Lang::Uk => include_str!("../help/uk.txt"),
        jview_core::i18n::Lang::Ru => include_str!("../help/ru.txt"),
        jview_core::i18n::Lang::En => include_str!("../help/en.txt"),
    }
}

/// Окно справки (одно на приложение).
pub fn show_help(mtm: MainThreadMarker) {
    if let Some(w) = HELP.with(|h| h.borrow().clone()) {
        w.makeKeyAndOrderFront(None);
        return;
    }
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable | NSWindowStyleMask::Miniaturizable;
    // SAFETY: обычное создание окна.
    let w = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), rect(0.0, 0.0, 720.0, 620.0), style, NSBackingStoreType::Buffered, false)
    };
    // SAFETY: окно хранится в HELP, AppKit не должен освобождать его сам.
    unsafe { w.setReleasedWhenClosed(false) };
    w.setTitle(&ns(&tr!("Довідка JView", "Справка JView", "JView Help")));
    let scroll = NSTextView::scrollableTextView(mtm);
    if let Some(tv) = crate::ui::text_view_of(&scroll) {
        tv.setEditable(false);
        tv.setRichText(false);
        tv.setFont(Some(&mono(12.0)));
        tv.setTextContainerInset(NSSize::new(10.0, 10.0));
        tv.setString(&ns(help_text()));
    }
    w.setContentView(Some(&scroll));
    w.center();
    w.makeKeyAndOrderFront(None);
    HELP.with(|h| *h.borrow_mut() = Some(w));
}

// ---------- обновления ----------

fn today() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86400).unwrap_or(0)
}

/// При запуске: не чаще раза в день, если не отключено.
pub fn check_updates_at_startup() {
    let st = settings();
    if st.check_updates && st.update_day != today() {
        check_updates(false);
    }
}

pub fn check_updates(manual: bool) {
    std::thread::spawn(move || {
        let r = get_text(jview_core::fetch::RELEASES_API).and_then(|t| {
            jview_core::fetch::latest_version(&t).ok_or_else(|| tr!("незрозуміла відповідь сервера", "непонятный ответ сервера", "unexpected server reply"))
        });
        on_main(move |mtm| updates_done(mtm, manual, r));
    });
}

fn get_text(url: &str) -> Result<String, String> {
    let out = std::process::Command::new("/usr/bin/curl")
        .args(["-fsSL", "--max-time", "20", "-H", "Accept: application/vnd.github+json", "-A", "JView", url])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { format!("curl: {}", out.status) } else { err });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn updates_done(mtm: MainThreadMarker, manual: bool, r: Result<String, String>) {
    let cur = jview_core::version();
    match r {
        Ok(latest) => {
            let newer = jview_core::fetch::is_newer(&latest, cur);
            let seen = settings().update_seen == latest;
            change_settings(|s| {
                s.update_day = today();
                if newer {
                    s.update_seen = latest.clone();
                }
            });
            // при запуске о той же версии напоминаем один раз
            if newer && (manual || !seen) {
                let page = jview_core::fetch::HOME_PAGE;
                let text = tr!(
                    "Доступна нова версія JView {latest} (у вас {cur}).\n\nДля macOS: git pull і ./macos/build.sh. Відкрити сторінку програми?\n{page}",
                    "Доступна новая версия JView {latest} (у вас {cur}).\n\nДля macOS: git pull и ./macos/build.sh. Открыть страницу программы?\n{page}",
                    "A new version of JView is available: {latest} (you have {cur}).\n\nOn macOS: git pull and ./macos/build.sh. Open the program page?\n{page}"
                );
                let b = [tr!("Відкрити", "Открыть", "Open"), tr!("Пізніше", "Позже", "Later")];
                if ask(mtm, &tr!("Оновлення JView", "Обновление JView", "JView update"), &text, &[&b[0], &b[1]]) == 0 {
                    open_page(page);
                }
            } else if manual {
                alert(mtm, &tr!("Оновлень немає", "Обновлений нет", "No updates"), &tr!("У вас остання версія JView ({cur}).", "У вас последняя версия JView ({cur}).", "You have the latest version of JView ({cur})."), false);
            }
        }
        Err(e) => {
            if manual {
                alert(mtm, &tr!("Не вдалося перевірити оновлення", "Не удалось проверить обновления", "Could not check for updates"), &e, true);
            }
        }
    }
}

pub fn open_page(url: &str) {
    if let Some(u) = NSURL::URLWithString(&ns(url)) {
        NSWorkspace::sharedWorkspace().openURL(&u);
    }
}

// ---------- программа по умолчанию ----------

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    /// CFStringRef — то же, что NSString* (toll-free bridging).
    fn LSSetDefaultRoleHandlerForContentType(content_type: *const NSString, role: u32, bundle_id: *const NSString) -> i32;
}

const DEFAULT_TYPES: [(&str, &str); 3] = [("public.json", "JSON"), ("public.xml", "XML"), ("public.yaml", "YAML")];

pub fn make_default(mtm: MainThreadMarker) {
    let text = tr!(
        "Відкривати файли JSON, XML і YAML у JView подвійним клацанням у Finder?\n\nКраще спершу перенести JView.app у папку «Програми». Повернути як було можна у Finder: «Огляд» → «Відкривати в програмі» → «Змінити все…».",
        "Открывать файлы JSON, XML и YAML в JView двойным щелчком в Finder?\n\nЛучше сначала перенести JView.app в папку «Программы». Вернуть как было можно в Finder: «Свойства» → «Открывать в программе» → «Изменить всё…».",
        "Open JSON, XML and YAML files in JView on double-click in Finder?\n\nMove JView.app to Applications first. To undo: Finder → Get Info → Open with → Change All…"
    );
    let b = [tr!("Так", "Да", "Yes"), tr!("Скасувати", "Отмена", "Cancel")];
    if ask(mtm, &tr!("Програма за замовчуванням", "Программа по умолчанию", "Default app"), &text, &[&b[0], &b[1]]) != 0 {
        return;
    }
    let bundle = objc2_foundation::NSBundle::mainBundle().bundleIdentifier().map(|s| s.to_string()).unwrap_or_else(|| "org.diy-app.jview".into());
    let bid = ns(&bundle);
    let mut failed = Vec::new();
    for (uti, name) in DEFAULT_TYPES {
        let t = ns(uti);
        // SAFETY: обе строки живут до конца вызова; kLSRolesAll = 0xFFFFFFFF.
        let st = unsafe { LSSetDefaultRoleHandlerForContentType(&*t, 0xFFFF_FFFF, &*bid) };
        if st != 0 {
            failed.push(format!("{name} ({st})"));
        }
    }
    if failed.is_empty() {
        alert(mtm, &tr!("Готово", "Готово", "Done"), &tr!("JView відкриває файли JSON, XML і YAML.", "JView открывает файлы JSON, XML и YAML.", "JView now opens JSON, XML and YAML files."), false);
    } else {
        let list = failed.join(", ");
        alert(
            mtm,
            &tr!("Не вдалося", "Не удалось", "Failed"),
            &tr!(
                "Не вийшло для: {list}. Зробіть це у Finder: «Огляд» → «Відкривати в програмі» → «Змінити все…».",
                "Не получилось для: {list}. Сделайте это в Finder: «Свойства» → «Открывать в программе» → «Изменить всё…».",
                "Failed for: {list}. Do it in Finder: Get Info → Open with → Change All…"
            ),
            true,
        );
    }
}
