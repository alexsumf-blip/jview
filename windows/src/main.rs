#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod theme;
#[cfg(windows)]
mod assoc;
#[cfg(windows)]
mod net;

fn main() {
    #[cfg(windows)]
    app::run();
    #[cfg(not(windows))]
    eprintln!("JView — программа для Windows. Для проверки ядра на этой системе используйте консольную утилиту jview.");
}
