//! Ресурсы exe: иконка, манифест (визуальные стили, DPI, Windows 7–11) и сведения
//! о версии. Файл .rc создаётся здесь, чтобы в свойствах exe была настоящая версия.
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/jview.ico");
    println!("cargo:rerun-if-changed=assets/jview.manifest");
    println!("cargo:rerun-if-env-changed=JVIEW_VERSION");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let version = std::env::var("JVIEW_VERSION")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| format!("{}-dev", std::env::var("CARGO_PKG_VERSION").unwrap()));
    // "1.2.3-dev" → 1,2,3,0
    let mut nums: Vec<u16> = version
        .split(|c: char| !c.is_ascii_digit())
        .take_while(|p| !p.is_empty())
        .take(4)
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    nums.resize(4, 0);
    let numeric = nums.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(",");

    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets");
    let path = |name: &str| dir.join(name).display().to_string().replace('\\', "/");
    let rc = format!(
        r#"#pragma code_page(65001)

1 ICON "{icon}"
1 24 "{manifest}"

1 VERSIONINFO
FILEVERSION {numeric}
PRODUCTVERSION {numeric}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "041904B0"
    BEGIN
      VALUE "CompanyName", "JView"
      VALUE "FileDescription", "JView — просмотрщик JSON"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "JView"
      VALUE "OriginalFilename", "JView.exe"
      VALUE "ProductName", "JView"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x419, 1200
  END
END
"#,
        icon = path("jview.ico"),
        manifest = path("jview.manifest"),
    );
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("jview.rc");
    std::fs::write(&out, rc).unwrap();
    embed_resource::compile(&out, embed_resource::NONE)
        .manifest_required()
        .expect("не удалось встроить ресурсы (иконку и манифест)");
}
