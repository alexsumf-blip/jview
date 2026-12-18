//! JView для macOS: окно на AppKit (через objc2), ядро — jview-core.
//!
//! Сборка universal-приложения (Apple Silicon + Intel): `macos/build.sh`.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

#[cfg(target_os = "macos")]
mod app;
#[cfg(target_os = "macos")]
mod edit;
#[cfg(target_os = "macos")]
mod extra;
#[cfg(target_os = "macos")]
mod nav;
#[cfg(target_os = "macos")]
mod table;
#[cfg(target_os = "macos")]
mod tools;
#[cfg(target_os = "macos")]
mod ui;
#[cfg(target_os = "macos")]
mod viewer;

#[cfg(target_os = "macos")]
fn main() {
    app::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("JView для macOS собирается только на macOS: macos/build.sh");
}
