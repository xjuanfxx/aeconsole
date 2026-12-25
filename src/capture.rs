//! Capturas del fotograma actual de la composición (render nativo de AE) a archivo o al portapapeles.

use crate::{ae, log, plat, shared, ui};
use std::path::{Path, PathBuf};

pub fn folder() -> PathBuf {
    let custom = shared().settings.capture_folder.clone();
    if !custom.trim().is_empty() {
        return PathBuf::from(custom);
    }
    plat::pictures().unwrap_or_else(std::env::temp_dir).join("AeConsole")
}

/// Qué hacer con el frame.
#[derive(Debug, Clone)]
pub enum Mode {
    /// lo que diga el ajuste "capture_default"
    Default,
    Clipboard,
    Png,
    Jpg,
    SaveAs(PathBuf),
}

/// En el hilo principal: AE renderiza el frame actual en memoria; un hilo aparte lo convierte y lo deja en su sitio.
pub fn run(mode: Mode) {
    // ojo: folder() también toma SHARED; llamarlo con el candado puesto congela el hilo principal
    let dir = folder();
    let (mode, quality, full) = {
        let st = shared().settings.clone();
        let m = match mode {
            Mode::Default => match st.capture_default.as_str() {
                "jpg" => Mode::Jpg,
                "clipboard" => Mode::Clipboard,
                _ => Mode::Png,
            },
            m => m,
        };
        (m, st.jpg_quality.clamp(50, 100), st.capture_resolution == "full")
    };
    // nombre de archivo (comp + número de frame), resolución de la comp (Full = 1,1; Half = 2,2…)
    // y su color de fondo; consulta rápida sin renderizar
    let info = ae::run_script(
        r#"(function(){var c=app.project.activeItem;if(!c||!(c instanceof CompItem))return "";
var r=c.resolutionFactor,b=c.bgColor;
return c.name.replace(/[\\\/:*?"<>|]/g,"_")+"_"+("00000"+Math.round(c.time*c.frameRate)).slice(-5)+"\u0001"+r[0]+","+r[1]+"\u0001"+b[0]+","+b[1]+","+b[2];})()"#,
    )
    .unwrap_or_default();
    let mut parts = info.splitn(3, '\u{1}');
    let base = parts.next().filter(|b| !b.trim().is_empty()).unwrap_or("frame").to_string();
    let factor = parts
        .next()
        .and_then(|r| r.split_once(','))
        .and_then(|(x, y)| Some((x.trim().parse::<i16>().ok()?, y.trim().parse::<i16>().ok()?)))
        .map(|(x, y)| (x.clamp(1, 64), y.clamp(1, 64)))
        .filter(|_| !full)
        .unwrap_or((1, 1));
    let rgb: Vec<u8> = parts.next().unwrap_or("").split(',').filter_map(|v| Some((v.trim().parse::<f32>().ok()?.clamp(0.0, 1.0) * 255.0).round() as u8)).collect();
    // render nativo en el hilo principal, a la resolución de la comp
    // (si tarda, AE muestra su progreso con Cancelar)
    let mut frame = match ae::render_active_frame(factor) {
        Ok(f) => f,
        Err(e) => {
            log(&format!("exportar frame: {e}"));
            ui::toast(&e, true);
            return;
        }
    };
    if let [r, g, b] = rgb[..] {
        frame.bg = [b, g, r];
    }
    // todo lo demás en memoria y en otro hilo: sin archivos temporales ni esperas
    std::thread::spawn(move || {
        let t0 = std::time::Instant::now();
        let r = deliver(&frame, &base, &mode, &dir, quality);
        log(&format!("captura entregada en {} ms", t0.elapsed().as_millis()));
        match r {
            Ok(m) => ui::toast(&m, false),
            Err(e) => {
                log(&format!("exportar frame: {e}"));
                ui::toast(&format!("Couldn't export the frame: {e}"), true)
            }
        }
    });
}

fn unique(dir: &Path, base: &str, ext: &str) -> PathBuf {
    let mut p = dir.join(format!("{base}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{base} ({n}).{ext}"));
        n += 1;
    }
    p
}

fn deliver(fr: &ae::Frame, base: &str, mode: &Mode, dir: &Path, quality: u32) -> Result<String, String> {
    let q = quality as f32 / 100.0;
    match mode {
        Mode::Clipboard => {
            plat::copy_frame(fr)?;
            Ok(format!("Frame copied to clipboard · {}×{}", fr.width, fr.height))
        }
        Mode::SaveAs(dest) => {
            let jpg = dest.extension().map(|x| x.eq_ignore_ascii_case("jpg") || x.eq_ignore_ascii_case("jpeg")).unwrap_or(false);
            plat::save_frame(fr, dest, jpg.then_some(q))?;
            Ok(format!("Saved {}", dest.file_name().unwrap_or_default().to_string_lossy()))
        }
        _ => {
            std::fs::create_dir_all(dir).map_err(|x| x.to_string())?;
            let jpg = matches!(mode, Mode::Jpg);
            let dest = unique(dir, base, if jpg { "jpg" } else { "png" });
            plat::save_frame(fr, &dest, jpg.then_some(q))?;
            Ok(format!("Saved {}", dest.file_name().unwrap_or_default().to_string_lossy()))
        }
    }
}

pub fn open_folder() {
    let d = folder();
    let _ = std::fs::create_dir_all(&d);
    plat::open_path(&d);
}

/// Prueba sin AE: un frame falso con degradado y transparencia → portapapeles, PNG y JPG en `dir`.
pub fn self_test(dir: &str) {
    let (w, h) = (640u32, 360u32);
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            bgra[i] = (x * 255 / w) as u8;
            bgra[i + 1] = (y * 255 / h) as u8;
            bgra[i + 2] = 200;
            bgra[i + 3] = if x < w / 4 { 0 } else if x < w / 2 { 128 } else { 255 };
        }
    }
    let fr = ae::Frame { width: w, height: h, bgra, bg: [0, 0, 0] };
    let d = PathBuf::from(dir);
    let _ = std::fs::create_dir_all(&d);
    let mut report = String::new();
    for (name, mode) in [("clipboard", Mode::Clipboard), ("png", Mode::Png), ("jpg", Mode::Jpg)] {
        let t0 = std::time::Instant::now();
        let r = deliver(&fr, "selftest", &mode, &d, 90);
        report += &format!("{name}: {:?} en {} ms\n", r, t0.elapsed().as_millis());
    }
    let _ = std::fs::write(d.join("selftest.txt"), report);
}
