//! Приложение: делегат, главное меню, открытие файлов.

use crate::ui::{item, menu, ns, on_main, submenu, tagged};
use crate::viewer::{self, Viewer};
use jview_core::tr;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSMenuItem, NSModalResponseOK, NSOpenPanel, NSWorkspace,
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

    impl AppDelegate {
        /// Файл → Открыть… (⌘O)
        #[unsafe(method(openDocument:))]
        fn open_document(&self, _sender: Option<&AnyObject>) {
            let mtm = self.mtm();
            for p in choose_files(mtm) {
                open_path(mtm, p);
            }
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

fn build_menu(mtm: MainThreadMarker, app: &NSApplication) {
    let bar = menu(mtm, "");

    // ---- JView ----
    let m = menu(mtm, "JView");
    m.addItem(&item(mtm, &tr!("Про JView", "О программе JView", "About JView"), Some(sel!(orderFrontStandardAboutPanel:)), ""));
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
    m.addItem(&item(mtm, &tr!("Закрити", "Закрыть", "Close"), Some(sel!(performClose:)), "w"));
    submenu(mtm, &bar, &file_title, &m);

    // ---- Правка ----
    let edit_title = tr!("Редагування", "Правка", "Edit");
    let m = menu(mtm, &edit_title);
    m.addItem(&item(mtm, &tr!("Копіювати", "Копировать", "Copy"), Some(sel!(copy:)), "c"));
    m.addItem(&item(mtm, &tr!("Копіювати шлях", "Копировать путь", "Copy Path"), Some(sel!(copyPath:)), "C"));
    m.addItem(&item(mtm, &tr!("Виділити все", "Выделить всё", "Select All"), Some(sel!(selectAll:)), "a"));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Знайти…", "Найти…", "Find…"), Some(sel!(focusSearch:)), "f"));
    submenu(mtm, &bar, &edit_title, &m);

    // ---- Вид ----
    let view_title = tr!("Вигляд", "Вид", "View");
    let m = menu(mtm, &view_title);
    m.addItem(&item(mtm, &tr!("Розгорнути все всередині", "Раскрыть всё внутри", "Expand All Inside"), Some(sel!(expandAllInside:)), "e"));
    m.addItem(&item(mtm, &tr!("Згорнути все", "Свернуть всё", "Collapse All"), Some(sel!(collapseAll:)), "E"));
    m.addItem(&NSMenuItem::separatorItem(mtm));
    m.addItem(&item(mtm, &tr!("Перейти до помилки", "Перейти к ошибке", "Go to Error"), Some(sel!(gotoError:)), "j"));
    m.addItem(&item(mtm, &tr!("Статистика файлу…", "Статистика файла…", "File Statistics…"), Some(sel!(showStats:)), "i"));
    submenu(mtm, &bar, &view_title, &m);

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
    build_menu(mtm, &app);
    app.run();
}
