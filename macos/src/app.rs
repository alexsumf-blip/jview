//! Приложение: делегат, главное меню, открытие файлов.

use crate::ui::{item, item_mod, menu, ns, on_main, submenu, tagged};
use crate::viewer::{self, Viewer};
use jview_core::tr;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSMenu, NSMenuDelegate, NSMenuItem, NSModalResponseOK, NSOpenPanel, NSWorkspace,
};
use objc2_foundation::{MainThreadMarker, NSArray, NSNotification, NSObject, NSObjectProtocol, NSString, NSURL};
use std::path::PathBuf;

define_class!(
    // SAFETY: NSObject не требует ничего особого от подклассов, Drop не реализован.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    pub struct AppDelegate;

    unsafe impl NSObjectProtocol for AppDelegate {}

    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _n: &NSNotification) {
            let mtm = self.mtm();
            let app = NSApplication::sharedApplication(mtm);
            app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);
            // путь в командной строке: JView file.json
            for a in std::env::args_os().skip(1) {
                let p = PathBuf::from(a);
                if p.is_file() {
                    open_path(mtm, p);
                }
            }
            crate::extra::start_watcher();
            crate::extra::check_updates_at_startup();
            // если Finder ничего не передал — пустое окно (файл можно перетащить)
            on_main(|mtm| {
                if viewer::count() == 0 {
                    Viewer::create(mtm);
                }
            });
        }

        /// Файлы из Finder («Открыть с помощью», перетаскивание на иконку в Dock).
        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _app: &NSApplication, urls: &NSArray<NSURL>) {
            let mtm = self.mtm();
            for u in urls.iter() {
                if let Some(p) = u.path() {
                    open_path(mtm, PathBuf::from(p.to_string()));
                }
            }
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _app: &NSApplication, visible: bool) -> bool {
            if !visible && viewer::count() == 0 {
                Viewer::create(self.mtm());
            }
            true
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn quit_after_last(&self, _app: &NSApplication) -> bool {
            false
        }
    }

    unsafe impl NSMenuDelegate for AppDelegate {
        /// Меню «Закладки» заполняется перед показом — для активного окна.
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, m: &NSMenu) {
            crate::nav::fill_marks_menu(self.mtm(), m);
        }
    }

    impl AppDelegate {
        /// Файл → Недавние файлы → …
        #[unsafe(method(openRecent:))]
        fn open_recent(&self, sender: Option<&AnyObject>) {
            let mtm = self.mtm();
            let tag = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()).map_or(-1, |m| m.tag());
            let Some(p) = (tag >= 0).then(|| crate::nav::recent_at(tag as usize)).flatten() else { return };
            if p.exists() {
                open_path(mtm, p);
            } else {
                crate::nav::forget_recent(mtm, &p);
                crate::ui::alert(mtm, &tr!("Файл не знайдено", "Файл не найден", "File not found"), &p.display().to_string(), true);
            }
        }

        #[unsafe(method(toggleWrap:))]
        fn toggle_wrap(&self, _sender: Option<&AnyObject>) {
            crate::extra::toggle_wrap();
        }

        #[unsafe(method(toggleAutoUpdates:))]
        fn toggle_auto_updates(&self, _sender: Option<&AnyObject>) {
            crate::extra::toggle_auto_updates();
        }

        #[unsafe(method(showHelp:))]
        fn show_help(&self, _sender: Option<&AnyObject>) {
            crate::extra::show_help(self.mtm());
        }

        #[unsafe(method(checkUpdates:))]
        fn check_updates(&self, _sender: Option<&AnyObject>) {
            crate::extra::check_updates(true);
        }

        #[unsafe(method(makeDefaultApp:))]
        fn make_default_app(&self, _sender: Option<&AnyObject>) {
            crate::extra::make_default(self.mtm());
        }

        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            let st = crate::extra::settings();
            let on = match item.action() {
                Some(a) if a == sel!(toggleWrap:) => Some(st.wrap),
                Some(a) if a == sel!(toggleAutoUpdates:) => Some(st.check_updates),
                _ => None,
            };
            if let Some(on) = on {
                item.setState(if on { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
            }
            true
        }

        #[unsafe(method(clearRecent:))]
        fn clear_recent(&self, _sender: Option<&AnyObject>) {
            crate::nav::clear_recent(self.mtm());
        }

        /// Файл → Открыть… (⌘O)
        #[unsafe(method(openDocument:))]
        fn open_document(&self, _sender: Option<&AnyObject>) {
            let mtm = self.mtm();
            for p in choose_files(mtm) {
                open_path(mtm, p);
            }
        }

        /// Файл → Открыть по адресу (URL)… (⇧⌘O)
        #[unsafe(method(openLocation:))]
        fn open_location(&self, _sender: Option<&AnyObject>) {
            let mtm = self.mtm();
            let initial = clipboard_text().filter(|t| jview_core::fetch::is_url(t)).map(|t| t.trim().to_string()).unwrap_or_else(|| "https://".into());
            if let Some(url) = ask_url(mtm, &initial) {
                open_url(mtm, url);
            }
        }

        /// Вставить (⌘V в дереве): адрес — скачать, текст — открыть как файл.
        /// В поле поиска ⌘V вставляет текст как обычно (поле обрабатывает его раньше).
        #[unsafe(method(paste:))]
        fn paste(&self, _sender: Option<&AnyObject>) {
            paste_clipboard(self.mtm());
        }

        #[unsafe(method(pasteFromClipboard:))]
        fn paste_from_clipboard(&self, _sender: Option<&AnyObject>) {
            paste_clipboard(self.mtm());
        }

        /// Новое пустое окно (⌘N).
        #[unsafe(method(newWindow:))]
        fn new_window(&self, _sender: Option<&AnyObject>) {
            Viewer::create(self.mtm());
        }

        #[unsafe(method(openWebsite:))]
        fn open_website(&self, _sender: Option<&AnyObject>) {
            if let Some(url) = NSURL::URLWithString(&ns("https://diy-app.org/jview")) {
                NSWorkspace::sharedWorkspace().openURL(&url);
            }
        }
    }
);

impl AppDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: init у NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

/// Открыть файл: в пустом окне, если оно есть, иначе в новом.
pub fn open_path(mtm: MainThreadMarker, path: PathBuf) {
    let v = viewer::find_empty().unwrap_or_else(|| Viewer::create(mtm));
    v.load(path, String::new(), String::new());
}

fn clipboard_text() -> Option<String> {
    let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
    // SAFETY: NSPasteboardTypeString — константа AppKit.
    pb.stringForType(unsafe { objc2_app_kit::NSPasteboardTypeString }).map(|s| s.to_string())
}

/// Спросить адрес.
fn ask_url(mtm: MainThreadMarker, initial: &str) -> Option<String> {
    let a = objc2_app_kit::NSAlert::new(mtm);
    a.setMessageText(&ns(&tr!("Відкрити за адресою", "Открыть по адресу", "Open URL")));
    a.setInformativeText(&ns(&tr!(
        "Адреса файлу JSON, XML, YAML… або сторінки сайту (http:// чи https://):",
        "Адрес файла JSON, XML, YAML… или страницы сайта (http:// или https://):",
        "Address of a JSON, XML, YAML… file or a web page (http:// or https://):"
    )));
    let field = objc2_app_kit::NSTextField::textFieldWithString(&ns(initial), mtm);
    field.setFrame(crate::ui::rect(0.0, 0.0, 420.0, 24.0));
    a.setAccessoryView(Some(&field));
    a.addButtonWithTitle(&ns(&tr!("Відкрити", "Открыть", "Open")));
    a.addButtonWithTitle(&ns(&tr!("Скасувати", "Отмена", "Cancel")));
    a.window().setInitialFirstResponder(Some(&field));
    // первая кнопка — NSAlertFirstButtonReturn (1000)
    if a.runModal() != 1000 {
        return None;
    }
    Some(field.stringValue().to_string().trim().to_string()).filter(|s| !s.is_empty())
}

pub fn open_url(mtm: MainThreadMarker, url: String) {
    if !jview_core::fetch::is_url(&url) {
        crate::ui::alert(
            mtm,
            &tr!("Неправильна адреса", "Неправильный адрес", "Invalid address"),
            &tr!("Адреса має починатися з http:// або https://", "Адрес должен начинаться с http:// или https://", "The address must start with http:// or https://"),
            true,
        );
        return;
    }
    let v = viewer::find_empty().unwrap_or_else(|| Viewer::create(mtm));
    v.download(url);
}

fn paste_clipboard(mtm: MainThreadMarker) {
    let Some(text) = clipboard_text().filter(|t| !t.trim().is_empty()) else {
        crate::ui::alert(mtm, &tr!("Буфер обміну порожній", "Буфер обмена пуст", "The clipboard is empty"), &tr!("У буфері обміну немає тексту.", "В буфере обмена нет текста.", "There is no text in the clipboard."), false);
        return;
    };
    if jview_core::fetch::is_url(&text) {
        open_url(mtm, text.trim().to_string());
        return;
    }
    let dir = viewer::temp_dir("clipboard");
    let _ = std::fs::create_dir_all(&dir);
    let ext = jview_core::fetch::ext_for_content(text.as_bytes());
    let n = (1..10_000).find(|i| !dir.join(format!("clipboard-{i}{ext}")).exists()).unwrap_or(0);
    let path = dir.join(format!("clipboard-{n}{ext}"));
    match std::fs::write(&path, text.as_bytes()) {
        Ok(()) => open_path(mtm, path),
        Err(e) => crate::ui::alert(mtm, &tr!("Не вдалося зберегти текст", "Не удалось сохранить текст", "Could not save the text"), &e.to_string(), true),
    }
}

/// Диалог выбора файлов.
pub fn choose_files(mtm: MainThreadMarker) -> Vec<PathBuf> {
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setAllowsMultipleSelection(true);
    panel.setCanChooseDirectories(false);
    panel.setCanChooseFiles(true);
    if panel.runModal() != NSModalResponseOK {
        return Vec::new();
    }
    panel.URLs().iter().filter_map(|u| u.path().map(|p| PathBuf::from(p.to_string()))).collect()
}

fn build_menu(mtm: MainThreadMarker, app: &NSApplication, delegate: &AppDelegate) {
    let bar = menu(mtm, "");

    // ---- JView ----
    let m = menu(mtm, "JView");
    m.addItem(&item(mtm, &tr!("Про JView", "О программе JView", "About JView"), Some(sel!(orderFrontStandardAboutPanel:)), ""));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Зробити програмою за замовчуванням…", "Сделать программой по умолчанию…", "Make Default App…"), Some(sel!(makeDefaultApp:)), ""));
    m.addItem(&item(mtm, &tr!("Перевірити оновлення…", "Проверить обновления…", "Check for Updates…"), Some(sel!(checkUpdates:)), ""));
    m.addItem(&item(mtm, &tr!("Перевіряти оновлення під час запуску", "Проверять обновления при запуске", "Check for Updates at Startup"), Some(sel!(toggleAutoUpdates:)), ""));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    let services = menu(mtm, "Services");
    let it = item(mtm, &tr!("Служби", "Службы", "Services"), None, "");
    it.setSubmenu(Some(&services));
    m.addItem(&it);
    app.setServicesMenu(Some(&services));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Сховати JView", "Скрыть JView", "Hide JView"), Some(sel!(hide:)), "h"));
    let others = item(mtm, &tr!("Сховати інші", "Скрыть остальные", "Hide Others"), Some(sel!(hideOtherApplications:)), "h");
    others.setKeyEquivalentModifierMask(objc2_app_kit::NSEventModifierFlags::Command | objc2_app_kit::NSEventModifierFlags::Option);
    m.addItem(&others);
    m.addItem(&item(mtm, &tr!("Показати всі", "Показать все", "Show All"), Some(sel!(unhideAllApplications:)), ""));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Вийти з JView", "Завершить JView", "Quit JView"), Some(sel!(terminate:)), "q"));
    submenu(mtm, &bar, "JView", &m);

    // ---- Файл ----
    let file_title = tr!("Файл", "Файл", "File");
    let m = menu(mtm, &file_title);
    m.addItem(&item(mtm, &tr!("Нове вікно", "Новое окно", "New Window"), Some(sel!(newWindow:)), "n"));
    m.addItem(&item(mtm, &tr!("Відкрити…", "Открыть…", "Open…"), Some(sel!(openDocument:)), "o"));
    m.addItem(&item(mtm, &tr!("Відкрити за адресою (URL)…", "Открыть по адресу (URL)…", "Open URL…"), Some(sel!(openLocation:)), "O"));
    let it = item(mtm, &tr!("Нещодавні файли", "Недавние файлы", "Open Recent"), None, "");
    it.setSubmenu(Some(&crate::nav::recent_menu(mtm)));
    m.addItem(&it);
    m.addItem(&item(mtm, &tr!("Відкрити текст із буфера обміну", "Открыть текст из буфера обмена", "Open Text from Clipboard"), Some(sel!(pasteFromClipboard:)), ""));
    let enc = menu(mtm, "");
    enc.addItem(&tagged(mtm, &tr!("Автоматично", "Автоматически", "Automatic"), sel!(reopenWithEncoding:), "", -1));
    enc.addItem(&NSMenuItem::separatorItem(mtm));
    for (i, name) in jview_core::encoding::COMMON_LABELS.iter().enumerate() {
        enc.addItem(&tagged(mtm, name, sel!(reopenWithEncoding:), "", i as isize));
    }
    let it = item(mtm, &tr!("Відкрити в кодуванні", "Открыть в кодировке", "Reopen with Encoding"), None, "");
    it.setSubmenu(Some(&enc));
    m.addItem(&it);
    m.addItem(&item(mtm, &tr!("Перечитати файл", "Перечитать файл", "Reload File"), Some(sel!(reloadFile:)), "r"));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    let save = menu(mtm, "");
    save.addItem(&tagged(mtm, &tr!("З відступами…", "С отступами…", "Pretty-printed…"), sel!(saveAs:), "s", viewer::SAVE_PRETTY));
    save.addItem(&tagged(mtm, &tr!("Стиснуто…", "Сжато…", "Minified…"), sel!(saveAs:), "", viewer::SAVE_MINIFY));
    save.addItem(&tagged(mtm, &tr!("Як у файлі…", "Как в файле…", "As in file…"), sel!(saveAs:), "", viewer::SAVE_AS_IS));
    save.addItem(&NSMenuItem::separatorItem(mtm));
    save.addItem(&tagged(mtm, "YAML…", sel!(saveAs:), "", viewer::SAVE_YAML));
    save.addItem(&tagged(mtm, &tr!("XML (з JSON) / JSON (з XML)…", "XML (из JSON) / JSON (из XML)…", "XML (from JSON) / JSON (from XML)…"), sel!(saveAs:), "", viewer::SAVE_OTHER));
    let it = item(mtm, &tr!("Зберегти як", "Сохранить как", "Save As"), None, "");
    it.setSubmenu(Some(&save));
    m.addItem(&it);
    m.addItem(&item(mtm, &tr!("Зберегти вибраний вузол…", "Сохранить выбранный узел…", "Save Selected Node…"), Some(sel!(saveNode:)), "S"));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Порівняти з іншим файлом…", "Сравнить с другим файлом…", "Compare with Another File…"), Some(sel!(compareWith:)), "D"));
    m.addItem(&item(mtm, &tr!("Перевірити за схемою…", "Проверить по схеме…", "Validate Against Schema…"), Some(sel!(validateSchema:)), "V"));
    m.addItem(&item(mtm, &tr!("Створити схему за файлом…", "Создать схему по файлу…", "Create Schema from File…"), Some(sel!(makeSchema:)), ""));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Закрити", "Закрыть", "Close"), Some(sel!(performClose:)), "w"));
    submenu(mtm, &bar, &file_title, &m);

    // ---- Правка ----
    let edit_title = tr!("Редагування", "Правка", "Edit");
    let m = menu(mtm, &edit_title);
    m.addItem(&item(mtm, &tr!("Копіювати", "Копировать", "Copy"), Some(sel!(copy:)), "c"));
    m.addItem(&item(mtm, &tr!("Копіювати шлях", "Копировать путь", "Copy Path"), Some(sel!(copyPath:)), "C"));
    m.addItem(&item(mtm, &tr!("Вставити", "Вставить", "Paste"), Some(sel!(paste:)), "v"));
    m.addItem(&item(mtm, &tr!("Виділити все", "Выделить всё", "Select All"), Some(sel!(selectAll:)), "a"));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Знайти…", "Найти…", "Find…"), Some(sel!(focusSearch:)), "f"));
    m.addItem(&item_mod(mtm, &tr!("Знайти і замінити…", "Найти и заменить…", "Find and Replace…"), sel!(toggleReplace:), "f", true, false));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Режим редагування", "Режим редактирования", "Editing Mode"), Some(sel!(toggleEditing:)), "e"));
    m.addItem(&item(mtm, &tr!("Записати правку у файл", "Записать правку в файл", "Write Edit to File"), Some(sel!(applyEdit:)), "\r"));
    m.addItem(&item(mtm, &tr!("Повернути значення", "Вернуть значение", "Revert Value"), Some(sel!(revertEdit:)), ""));
    m.addItem(&item_mod(mtm, &tr!("Перейменувати…", "Переименовать…", "Rename…"), sel!(renameNode:), "r", true, false));
    m.addItem(&item(mtm, &tr!("Видалити вузол…", "Удалить узел…", "Delete Node…"), Some(sel!(deleteNode:)), "\u{8}"));
    m.addItem(&item_mod(mtm, &tr!("Скасувати правку у файлі", "Отменить правку в файле", "Undo File Edit"), sel!(undoEdit:), "z", true, false));
    submenu(mtm, &bar, &edit_title, &m);

    // ---- Вид ----
    let view_title = tr!("Вигляд", "Вид", "View");
    let m = menu(mtm, &view_title);
    m.addItem(&item_mod(mtm, &tr!("Розгорнути все всередині", "Раскрыть всё внутри", "Expand All Inside"), sel!(expandAllInside:), "e", true, false));
    m.addItem(&tagged(mtm, &tr!("Згорнути все", "Свернуть всё", "Collapse All"), sel!(expandToLevel:), "0", 0));
    let lv = menu(mtm, "");
    for n in 1..=9 {
        lv.addItem(&tagged(mtm, &tr!("Рівень {n}", "Уровень {n}", "Level {n}"), sel!(expandToLevel:), &n.to_string(), n));
    }
    let it = item(mtm, &tr!("Розгорнути до рівня", "Раскрыть до уровня", "Expand to Level"), None, "");
    it.setSubmenu(Some(&lv));
    m.addItem(&it);
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Перенесення рядків у значенні", "Перенос строк в значении", "Wrap Lines in Value"), Some(sel!(toggleWrap:)), ""));
    m.addItem(&item(mtm, &tr!("Стежити за файлом (як tail -f)", "Следить за файлом (как tail -f)", "Follow File Changes (like tail -f)"), Some(sel!(toggleWatch:)), "l"));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Таблиця", "Таблица", "Table"), Some(sel!(showTable:)), "t"));
    m.addItem(&item(mtm, &tr!("Перейти до помилки", "Перейти к ошибке", "Go to Error"), Some(sel!(gotoError:)), "j"));
    m.addItem(&item(mtm, &tr!("Статистика файлу…", "Статистика файла…", "File Statistics…"), Some(sel!(showStats:)), "i"));
    submenu(mtm, &bar, &view_title, &m);

    // ---- Закладки ----
    let marks_title = tr!("Закладки", "Закладки", "Bookmarks");
    let m = menu(mtm, &marks_title);
    crate::nav::fill_marks_menu(mtm, &m);
    m.setDelegate(Some(ProtocolObject::from_ref(delegate)));
    submenu(mtm, &bar, &marks_title, &m);

    // ---- Окно ----
    let win_title = tr!("Вікно", "Окно", "Window");
    let m = menu(mtm, &win_title);
    m.addItem(&item(mtm, &tr!("Згорнути", "Свернуть", "Minimize"), Some(sel!(performMiniaturize:)), "m"));
    m.addItem(&item(mtm, &tr!("Масштабувати", "Изменить масштаб", "Zoom"), Some(sel!(performZoom:)), ""));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Усі вікна наперед", "Все окна — на передний план", "Bring All to Front"), Some(sel!(arrangeInFront:)), ""));
    submenu(mtm, &bar, &win_title, &m);
    app.setWindowsMenu(Some(&m));

    // ---- Справка ----
    let help_title = tr!("Довідка", "Справка", "Help");
    let m = menu(mtm, &help_title);
    m.addItem(&item(mtm, &tr!("Довідка JView: функції та клавіші", "Справка JView: функции и клавиши", "JView Help: Features and Keys"), Some(sel!(showHelp:)), "?"));
    m.addItem(&item(mtm, &tr!("Сайт JView", "Сайт JView", "JView Website"), Some(sel!(openWebsite:)), ""));
    submenu(mtm, &bar, &help_title, &m);
    app.setHelpMenu(Some(&m));

    app.setMainMenu(Some(&bar));
}

/// Язык: первый из предпочитаемых языков системы.
fn system_lang() -> String {
    let langs = objc2_foundation::NSLocale::preferredLanguages();
    langs.iter().next().map(|s: Retained<NSString>| s.to_string()).unwrap_or_else(|| "en".into())
}

pub fn run() {
    let mtm = MainThreadMarker::new().expect("главный поток");
    jview_core::i18n::set_lang(jview_core::i18n::Lang::from_system(&system_lang()));
    let app = NSApplication::sharedApplication(mtm);
    let delegate = AppDelegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    build_menu(mtm, &app, &delegate);
    app.run();
}
