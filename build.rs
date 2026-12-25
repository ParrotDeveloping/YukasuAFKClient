use std::path::PathBuf;
use std::process::Command;

fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("arayüz derlenemedi");

    println!("cargo:rerun-if-changed=assets/icon.ico");
    if let Err(e) = embed_icon() {
        println!("cargo:warning=exe simgesi eklenemedi: {e}");
    }
}

/// Puts the icon and version info into the exe. windres cannot cope with spaces in paths,
/// so it runs inside OUT_DIR with relative names only.
fn embed_icon() -> Result<(), String> {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let version = env!("CARGO_PKG_VERSION");
    let numbers = version.replace('.', ",");
    let script = format!(
        r#"1 ICON "icon.ico"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "041F04B0"
    BEGIN
      VALUE "FileDescription", "Yukasu AFK"
      VALUE "ProductName", "Yukasu AFK"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x041F, 1200
  END
END
"#
    );
    std::fs::copy("assets/icon.ico", out.join("icon.ico")).map_err(|e| e.to_string())?;
    std::fs::write(out.join("app.rc"), script).map_err(|e| e.to_string())?;
    let run = Command::new("windres").current_dir(&out).args(["app.rc", "-O", "coff", "-o", "app.o"]).output();
    let run = run.map_err(|e| format!("windres çalıştırılamadı ({e})"))?;
    if !run.status.success() {
        return Err(String::from_utf8_lossy(&run.stderr).into_owned());
    }
    println!("cargo:rustc-link-arg-bins={}", out.join("app.o").display());
    Ok(())
}
