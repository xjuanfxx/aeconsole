//! PiPL: la "tarjeta" que After Effects lee para saber que esto es un plugin general (AEGP)
//! y que su función de entrada es `EntryPointFunc`. Mismo formato que el loader de AeTint.
use std::io::Write;

fn four(code: &[u8; 4]) -> [u8; 4] {
    u32::from_be_bytes(*code).to_le_bytes()
}

fn prop(out: &mut Vec<u8>, key: &[u8; 4], data: &[u8]) {
    let mut d = data.to_vec();
    while d.len() % 4 != 0 {
        d.push(0);
    }
    out.extend_from_slice(&four(b"8BIM"));
    out.extend_from_slice(&four(key));
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(d.len() as u32).to_le_bytes());
    out.extend_from_slice(&d);
}

fn pascal(s: &str) -> Vec<u8> {
    let mut v = vec![s.len() as u8];
    v.extend_from_slice(s.as_bytes());
    v
}

fn main() {
    let mut props = Vec::new();
    prop(&mut props, b"kind", &four(b"AEgx")); // AEGP = 'AEgx' (AE_General.r); 'AEgp' es otro tipo
    prop(&mut props, b"name", &pascal("AeConsole"));
    prop(&mut props, b"catg", &pascal("General Plugin"));
    prop(&mut props, b"vers", &196608u32.to_le_bytes());
    prop(&mut props, b"8664", b"EntryPointFunc\0");

    let mut pipl = Vec::new();
    pipl.extend_from_slice(&1u16.to_le_bytes());
    pipl.extend_from_slice(&0u32.to_le_bytes());
    pipl.extend_from_slice(&5u32.to_le_bytes());
    pipl.extend_from_slice(&props);

    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let bin = out.join("pipl.bin");
    std::fs::File::create(&bin).unwrap().write_all(&pipl).unwrap();

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set("FileDescription", "AeConsole for After Effects");
        res.set("ProductName", "AeConsole");
        let path = bin.display().to_string().replace('\\', "\\\\");
        res.append_rc_content(&format!("16000 PiPL \"{path}\"\n"));
        res.compile().expect("no se pudo compilar el recurso PiPL");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
