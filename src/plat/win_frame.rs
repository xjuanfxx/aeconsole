//! Windows: guardar y copiar frames (WIC), y las imágenes de la demo.

use crate::ae;
use crate::gfx::{Canvas, Gfx};
use std::path::Path;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GENERIC_WRITE, HANDLE, HGLOBAL};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

/// Guarda el frame como PNG, o como JPG con la calidad dada (0–1).
pub fn save_frame(fr: &ae::Frame, dest: &Path, jpg: Option<f32>) -> Result<(), String> {
    encode(fr, Some(dest), jpg).map(drop).map_err(|e| e.to_string())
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
                ws.InitializeFromFilename(PCWSTR(wd.as_ptr()), GENERIC_WRITE.0)?;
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
pub fn copy_frame(fr: &ae::Frame) -> Result<(), String> {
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

/// Dibuja en una imagen y la guarda (demo).
pub fn save_png(draw: impl FnOnce(&Canvas), g: &Gfx, w: f32, h: f32, dpi: f32, out: &str) {
    unsafe {
        let s = dpi / 96.0;
        let (pw, ph) = ((w * s).ceil() as u32, (h * s).ceil() as u32);
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
        let bmp = wic.CreateBitmap(pw, ph, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).unwrap();
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: dpi,
            dpiY: dpi,
            ..Default::default()
        };
        let rt = g.d2d.CreateWicBitmapRenderTarget(&bmp, &props).unwrap();
        rt.BeginDraw();
        draw(&rt);
        let _ = rt.EndDraw(None, None);
        let stream = wic.CreateStream().unwrap();
        let wout: Vec<u16> = out.encode_utf16().chain(Some(0)).collect();
        stream.InitializeFromFilename(PCWSTR(wout.as_ptr()), GENERIC_WRITE.0).unwrap();
        let enc = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).unwrap();
        enc.Initialize(&stream, WICBitmapEncoderNoCache).unwrap();
        let mut frame = None;
        enc.CreateNewFrame(&mut frame, std::ptr::null_mut()).unwrap();
        let frame = frame.unwrap();
        frame.Initialize(None).unwrap();
        frame.WriteSource(&bmp, std::ptr::null()).unwrap();
        frame.Commit().unwrap();
        enc.Commit().unwrap();
    }
}
