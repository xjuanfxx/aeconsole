//! Capturas del fotograma actual de la composición (render nativo de AE) a archivo o al portapapeles.

use crate::{ae, log, shared, ui};
use std::path::{Path, PathBuf};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

pub fn folder() -> PathBuf {
    let custom = shared().settings.capture_folder.clone();
    if !custom.trim().is_empty() {
        return PathBuf::from(custom);
    }
    let pics = unsafe { SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None).ok().and_then(|p| p.to_string().ok()) };
    pics.map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("AeConsole")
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
    let e = |e: windows::core::Error| e.to_string();
    let q = quality as f32 / 100.0;
    match mode {
        Mode::Clipboard => {
            copy_frame(fr)?;
            Ok(format!("Frame copied to clipboard · {}×{}", fr.width, fr.height))
        }
        Mode::SaveAs(dest) => {
            let jpg = dest.extension().map(|x| x.eq_ignore_ascii_case("jpg") || x.eq_ignore_ascii_case("jpeg")).unwrap_or(false);
            encode(fr, Some(dest), jpg.then_some(q)).map_err(e)?;
            Ok(format!("Saved {}", dest.file_name().unwrap_or_default().to_string_lossy()))
        }
        _ => {
            std::fs::create_dir_all(dir).map_err(|x| x.to_string())?;
            let jpg = matches!(mode, Mode::Jpg);
            let dest = unique(dir, base, if jpg { "jpg" } else { "png" });
            encode(fr, Some(&dest), jpg.then_some(q)).map_err(e)?;
            Ok(format!("Saved {}", dest.file_name().unwrap_or_default().to_string_lossy()))
        }
    }
}

/// Codifica el frame como PNG (o JPG con la calidad dada) en `dest`, o en memoria si es None
/// (devuelve el HGLOBAL, listo para el portapapeles).
fn encode(fr: &ae::Frame, dest: Option<&Path>, jpg: Option<f32>) -> windows::core::Result<Option<HGLOBAL>> {
    use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream, PROPBAG2};
    use windows::Win32::System::Com::IStream;
    use windows::Win32::System::Variant::VARIANT;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        // JPG no tiene transparencia: sin esto los bordes suaves salen con dientes
        let flat = jpg.map(|_| fr.flattened());
        let bmp = f.CreateBitmapFromMemory(fr.width, fr.height, &GUID_WICPixelFormat32bppBGRA, fr.width * 4, flat.as_ref().unwrap_or(&fr.bgra))?;
        let (stream, mem): (IStream, Option<IStream>) = match dest {
            Some(d) => {
                let ws = f.CreateStream()?;
                let wd: Vec<u16> = d.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
                ws.InitializeFromFilename(PCWSTR(wd.as_ptr()), windows::Win32::Foundation::GENERIC_WRITE.0)?;
                (ws.into(), None)
            }
            None => {
                let m = CreateStreamOnHGlobal(HGLOBAL::default(), false)?;
                (m.clone(), Some(m))
            }
        };
        let enc = f.CreateEncoder(if jpg.is_some() { &GUID_ContainerFormatJpeg } else { &GUID_ContainerFormatPng }, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut out = None;
        let mut bag = None;
        enc.CreateNewFrame(&mut out, &mut bag)?;
        let out = out.unwrap();
        if let (Some(q), Some(bag)) = (jpg, &bag) {
            let name: Vec<u16> = "ImageQuality\0".encode_utf16().collect();
            let pb = PROPBAG2 { pstrName: windows::core::PWSTR(name.as_ptr() as *mut _), ..Default::default() };
            let _ = bag.Write(1, &pb, &VARIANT::from(q));
        }
        out.Initialize(bag.as_ref())?;
        out.SetSize(fr.width, fr.height)?;
        if jpg.is_some() {
            let conv = f.CreateFormatConverter()?;
            conv.Initialize(&bmp, &GUID_WICPixelFormat24bppBGR, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            let mut fmt = GUID_WICPixelFormat24bppBGR;
            out.SetPixelFormat(&mut fmt)?;
            out.WriteSource(&conv, std::ptr::null())?;
        } else {
            let mut fmt = GUID_WICPixelFormat32bppBGRA;
            out.SetPixelFormat(&mut fmt)?;
            out.WriteSource(&bmp, std::ptr::null())?;
        }
        out.Commit()?;
        enc.Commit()?;
        match mem {
            Some(m) => Ok(Some(GetHGlobalFromStream(&m)?)),
            None => Ok(None),
        }
    }
}

fn global_from(bytes: &[u8]) -> windows::core::Result<HGLOBAL> {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let p = GlobalLock(h) as *mut u8;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(h);
        Ok(h)
    }
}

/// Pone el frame en el portapapeles en dos formatos: "PNG" (con alfa, para Photoshop, Figma, navegadores…)
/// y CF_DIB (opaco sobre el fondo de la comp, para todo lo demás).
fn copy_frame(fr: &ae::Frame) -> Result<(), String> {
    let png = encode(fr, None, None).map_err(|e| e.to_string())?.ok_or("no PNG data")?;
    let (w, h) = (fr.width as usize, fr.height as usize);
    // DIB de abajo arriba, 32 bpp
    let mut dib = Vec::with_capacity(40 + fr.bgra.len());
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&(w as i32).to_le_bytes());
    dib.extend_from_slice(&(h as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    dib.extend_from_slice(&(fr.bgra.len() as u32).to_le_bytes());
    dib.extend_from_slice(&[0u8; 16]);
    let stride = w * 4;
    let flat = fr.flattened();
    for row in (0..h).rev() {
        dib.extend_from_slice(&flat[row * stride..(row + 1) * stride]);
    }
    unsafe {
        let mut opened = false;
        for _ in 0..20 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if !opened {
            return Err("clipboard busy".into());
        }
        let _ = EmptyClipboard();
        let _ = SetClipboardData(RegisterClipboardFormatW(w!("PNG")), Some(HANDLE(png.0)));
        if let Ok(g) = global_from(&dib) {
            let _ = SetClipboardData(8 /* CF_DIB */, Some(HANDLE(g.0)));
        }
        let _ = CloseClipboard();
    }
    Ok(())
}

pub fn open_folder() {
    let d = folder();
    let _ = std::fs::create_dir_all(&d);
    let _ = std::process::Command::new("explorer").arg(&d).spawn();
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
