fn main() {
    // Манифест: визуальные стили (Common Controls 6), учёт DPI, поддержка Windows 7–11.
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        use embed_manifest::{embed_manifest, manifest::DpiAwareness, new_manifest};
        embed_manifest(new_manifest("JView").dpi_awareness(DpiAwareness::System)).expect("не удалось встроить манифест");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
