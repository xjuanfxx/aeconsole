// Mete en el ejecutable el plugin (../dist/AeConsole.aex) y los logos de ../vendors,
// y le pone un manifiesto que pide administrador y usa los controles comunes v6 (TaskDialog).
use std::{env, fs, path::PathBuf};

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("..");
    let aex = root.join("dist").join("AeConsole.aex");
    let vendors = root.join("vendors");
    println!("cargo:rerun-if-changed={}", aex.display());
    println!("cargo:rerun-if-changed={}", vendors.display());

    let mut list = String::from("pub static LOGOS: &[(&str, &[u8])] = &[\n");
    let mut files: Vec<_> = fs::read_dir(&vendors).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    files.sort();
    for p in files {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        // sin asignar ("pendiente-…") y archivos auxiliares ("_detected.txt") no se instalan
        if name.starts_with("pendiente") || name.starts_with('_') || !(ext == "png" || ext == "svg") {
            continue;
        }
        println!("cargo:rerun-if-changed={}", p.display());
        list += &format!("    ({:?}, include_bytes!({:?})),\n", name, p.canonicalize().unwrap());
    }
    list += "];\n";
    list += &format!("pub static AEX: &[u8] = include_bytes!({:?});\n", aex.canonicalize().expect("falta dist/AeConsole.aex"));
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("payload.rs"), list).unwrap();

    // SETUP_PREVIEW=1: compila sin pedir administrador (solo para renderizar capturas del diseño)
    println!("cargo:rerun-if-env-changed=SETUP_PREVIEW");
    let level = if env::var("SETUP_PREVIEW").is_ok() { "asInvoker" } else { "requireAdministrator" };
    let mut res = winresource::WindowsResource::new();
    println!("cargo:rerun-if-changed=assets/AeConsole.ico");
    res.set_icon_with_id("assets/AeConsole.ico", "1");
    res.set("FileDescription", "AeConsole Setup");
    res.set("ProductName", "AeConsole");
    res.set_manifest(&r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="LEVEL" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
  </windowsSettings></application>
</assembly>"#
            .replace("LEVEL", level),
    );
    res.compile().unwrap();
}
