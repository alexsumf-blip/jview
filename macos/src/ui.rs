//! Мелкие помощники для AppKit.

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::MainThreadOnly;
use objc2_app_kit::{NSAlert, NSAlertStyle, NSFont, NSFontWeightRegular, NSMenu, NSMenuItem, NSScrollView, NSTextField, NSTextView};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString};

pub fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

pub fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

/// Выполнить `f` в главном потоке (из любого потока).
pub fn on_main(f: impl FnOnce(MainThreadMarker) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            f(mtm)
        }
    });
}

pub fn mono(size: f64) -> Retained<NSFont> {
    // SAFETY: NSFontWeightRegular — константа AppKit.
    NSFont::monospacedSystemFontOfSize_weight(size, unsafe { NSFontWeightRegular })
}

pub fn label(mtm: MainThreadMarker, text: &str) -> Retained<NSTextField> {
    NSTextField::labelWithString(&ns(text), mtm)
}

/// Сообщение (модальное окно с одной кнопкой).
pub fn alert(mtm: MainThreadMarker, title: &str, text: &str, warning: bool) {
    let a = NSAlert::new(mtm);
    a.setMessageText(&ns(title));
    a.setInformativeText(&ns(text));
    a.setAlertStyle(if warning { NSAlertStyle::Warning } else { NSAlertStyle::Informational });
    a.runModal();
}

/// Длинный текст в окне сообщения (со прокруткой).
pub fn text_alert(mtm: MainThreadMarker, title: &str, text: &str) {
    let a = NSAlert::new(mtm);
    a.setMessageText(&ns(title));
    let scroll = NSTextView::scrollableTextView(mtm);
    scroll.setFrame(rect(0.0, 0.0, 560.0, 360.0));
    if let Some(tv) = text_view_of(&scroll) {
        tv.setEditable(false);
        tv.setFont(Some(&mono(12.0)));
        tv.setString(&ns(text));
    }
    a.setAccessoryView(Some(&scroll));
    a.runModal();
}

pub fn text_view_of(scroll: &NSScrollView) -> Option<Retained<NSTextView>> {
    scroll.documentView()?.downcast::<NSTextView>().ok()
}

pub fn menu(mtm: MainThreadMarker, title: &str) -> Retained<NSMenu> {
    NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns(title))
}

/// Пункт меню. Действие без цели идёт по цепочке ответчиков:
/// окно → его делегат (окно просмотра) → приложение → делегат приложения.
pub fn item(mtm: MainThreadMarker, title: &str, action: Option<Sel>, key: &str) -> Retained<NSMenuItem> {
    // SAFETY: действия — селекторы методов с одним аргументом sender.
    unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns(title), action, &ns(key)) }
}

pub fn tagged(mtm: MainThreadMarker, title: &str, action: Sel, key: &str, tag: isize) -> Retained<NSMenuItem> {
    let it = item(mtm, title, Some(action), key);
    it.setTag(tag);
    it
}

/// Пункт верхнего меню с подменю.
pub fn submenu(mtm: MainThreadMarker, bar: &NSMenu, title: &str, sub: &NSMenu) -> Retained<NSMenuItem> {
    let it = item(mtm, title, None, "");
    it.setSubmenu(Some(sub));
    bar.addItem(&it);
    it
}
