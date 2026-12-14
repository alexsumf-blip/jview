fn main() {
    // Ресурсы exe: иконка, манифест (визуальные стили, DPI, Windows 7–11), сведения о версии.
    println!("cargo:rerun-if-changed=assets/jview.rc");
    println!("cargo:rerun-if-changed=assets/jview.ico");
    println!("cargo:rerun-if-changed=assets/jview.manifest");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_resource::compile("assets/jview.rc", embed_resource::NONE)
            .manifest_required()
            .expect("не удалось встроить ресурсы (иконку и манифест)");
    }
}
