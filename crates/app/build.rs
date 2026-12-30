//! アイコン、マニフェスト、バージョン情報を実行ファイルに入れる。
use std::{env, fs, path::Path, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=../../brand.env");
    println!("cargo:rerun-if-changed=icon.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let brand = fs::read_to_string("../../brand.env").expect("brand.env");
    let get = |k: &str| brand.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).unwrap_or("").trim().to_string();
    let (name, id, ver) = (get("BRAND_NAME"), get("BRAND_ID"), get("BRAND_VERSION"));
    let nums = ver.split('.').chain(["0", "0", "0", "0"]).take(4).collect::<Vec<_>>().join(",");
    let out = env::var("OUT_DIR").unwrap();
    let manifest = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security></trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application></compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
  </windowsSettings></application>
</assembly>"#;
    fs::write(Path::new(&out).join("app.manifest"), manifest).unwrap();
    let icon = Path::new("icon.ico").canonicalize().map(|p| p.display().to_string()).unwrap_or_default();
    let mut rc = String::from("#pragma code_page(65001)\n1 24 \"app.manifest\"\n");
    if !icon.is_empty() {
        rc += &format!("1 ICON \"{icon}\"\n");
    }
    rc += &format!(
        "1 VERSIONINFO\nFILEVERSION {nums}\nPRODUCTVERSION {nums}\nBEGIN\nBLOCK \"StringFileInfo\"\nBEGIN\nBLOCK \"040904B0\"\nBEGIN\nVALUE \"CompanyName\", \"{}\"\nVALUE \"FileDescription\", \"{name}\"\nVALUE \"FileVersion\", \"{ver}\"\nVALUE \"InternalName\", \"{id}\"\nVALUE \"OriginalFilename\", \"{id}.exe\"\nVALUE \"ProductName\", \"{name}\"\nVALUE \"ProductVersion\", \"{ver}\"\nVALUE \"LegalCopyright\", \"GPL-3.0-or-later\"\nEND\nEND\nBLOCK \"VarFileInfo\"\nBEGIN\nVALUE \"Translation\", 0x409, 1200\nEND\nEND\n",
        get("BRAND_PUBLISHER")
    );
    fs::write(Path::new(&out).join("app.rc"), rc).unwrap();
    let ok = Command::new("x86_64-w64-mingw32-windres").current_dir(&out).args(["-c", "65001", "-O", "coff", "app.rc", "app_res.o"]).status().is_ok_and(|s| s.success());
    assert!(ok, "windres に失敗");
    println!("cargo:rustc-link-arg-bins={out}/app_res.o");
}
