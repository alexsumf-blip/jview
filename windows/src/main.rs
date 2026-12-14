#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod outline;

#[cfg(windows)]
mod app;

fn main() {
    #[cfg(windows)]
    app::run();
    #[cfg(not(windows))]
    eprintln!("JView — программа для Windows. Для проверки ядра на этой системе используйте консольную утилиту jview.");
}
