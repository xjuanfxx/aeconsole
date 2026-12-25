//! PiPL: la "tarjeta" que After Effects lee para saber que esto es un plugin general (AEGP)
//! y que su función de entrada es `EntryPointFunc`. Mismo formato que el loader de AeTint.
//!
//! En Windows va como recurso dentro del .aex. En macOS es un archivo aparte, `AeConsole.rsrc`, que
//! `macos/bundle.sh` pone en los recursos del plugin.
use std::path::Path;

const ENTRY: &str = "EntryPointFunc";

fn pascal(s: &str) -> Vec<u8> {
    let mut v = vec![s.len() as u8];
    v.extend_from_slice(s.as_bytes());
    v
}

fn pad(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

/// Windows: todo en little-endian, con 2 bytes reservados delante.
fn pipl_win() -> Vec<u8> {
    fn four(code: &[u8; 4]) -> [u8; 4] {
        u32::from_be_bytes(*code).to_le_bytes()
    }
    let props: [(&[u8; 4], Vec<u8>); 5] = [
        (b"kind", four(b"AEgx").to_vec()), // AEGP = 'AEgx' (AE_General.r); 'AEgp' es otro tipo
        (b"name", pascal("AeConsole")),
        (b"catg", pascal("General Plugin")),
        (b"vers", 196608u32.to_le_bytes().to_vec()),
        (b"8664", format!("{ENTRY}\0").into_bytes()),
    ];
    let mut out = Vec::new();
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(props.len() as u32).to_le_bytes());
    for (key, mut data) in props {
        pad(&mut data);
        out.extend_from_slice(&four(b"8BIM"));
        out.extend_from_slice(&four(key));
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
    }
    out
}

/// macOS: todo en big-endian; el largo de cada propiedad no cuenta el relleno.
fn pipl_mac() -> Vec<u8> {
    let props: [(&[u8; 4], Vec<u8>); 6] = [
        (b"kind", b"AEgx".to_vec()),
        (b"name", pascal("AeConsole")),
        (b"catg", pascal("General Plugin")),
        (b"vers", 196608u32.to_be_bytes().to_vec()),
        (b"mi64", pascal(ENTRY)), // Intel
        (b"ma64", pascal(ENTRY)), // Apple Silicon
    ];
    let mut out = Vec::new();
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&(props.len() as u32).to_be_bytes());
    for (key, mut data) in props {
        out.extend_from_slice(b"8BIM");
        out.extend_from_slice(key);
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        pad(&mut data);
        out.extend_from_slice(&data);
    }
    out
}

/// Archivo de recursos de Mac con un solo recurso.
fn rsrc(kind: &[u8; 4], id: i16, data: &[u8]) -> Vec<u8> {
    const DATA: u32 = 256;
    let data_len = 4 + data.len() as u32;
    let mut map = Vec::new();
    map.extend_from_slice(&[0; 24]); // copia de la cabecera (se rellena abajo), y reservado
    map.extend_from_slice(&28u16.to_be_bytes()); // lista de tipos
    map.extend_from_slice(&(28u16 + 2 + 8 + 12).to_be_bytes()); // lista de nombres (vacía)
    map.extend_from_slice(&0u16.to_be_bytes()); // número de tipos - 1
    map.extend_from_slice(kind);
    map.extend_from_slice(&0u16.to_be_bytes()); // recursos de este tipo - 1
    map.extend_from_slice(&10u16.to_be_bytes()); // dónde empiezan, desde la lista de tipos
    map.extend_from_slice(&id.to_be_bytes());
    map.extend_from_slice(&0xFFFFu16.to_be_bytes()); // sin nombre
    map.extend_from_slice(&0u32.to_be_bytes()); // atributos y posición en los datos
    map.extend_from_slice(&0u32.to_be_bytes());

    let mut head = Vec::new();
    for v in [DATA, DATA + data_len, data_len, map.len() as u32] {
        head.extend_from_slice(&v.to_be_bytes());
    }
    map[..16].copy_from_slice(&head);

    let mut out = head;
    out.resize(DATA as usize, 0);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    out.extend_from_slice(&map);
    out
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = std::env::var("OUT_DIR").unwrap();
    let out = Path::new(&out);
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("windows") => {
            let bin = out.join("pipl.bin");
            std::fs::write(&bin, pipl_win()).unwrap();
            let mut res = winresource::WindowsResource::new();
            res.set("FileDescription", "AeConsole for After Effects");
            res.set("ProductName", "AeConsole");
            let path = bin.display().to_string().replace('\\', "\\\\");
            res.append_rc_content(&format!("16000 PiPL \"{path}\"\n"));
            res.compile().expect("no se pudo compilar el recurso PiPL");
        }
        Ok("macos") => std::fs::write(out.join("AeConsole.rsrc"), rsrc(b"PiPL", 16000, &pipl_mac())).unwrap(),
        _ => {}
    }
}
