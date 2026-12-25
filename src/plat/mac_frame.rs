//! macOS: guardar y copiar frames (ImageIO), y las imágenes de la demo.

use crate::ae;
use crate::gfx::{srgb, Canvas, Gfx};
use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeTIFF};
use objc2_core_foundation::{CFData, CFDictionary, CFMutableData, CFNumber, CFRetained, CFString, CFURL};
use objc2_core_graphics::{CGBitmapInfo, CGColorRenderingIntent, CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo};
use objc2_foundation::NSData;
use objc2_image_io::{kCGImageDestinationLossyCompressionQuality, CGImageDestination};
use std::path::Path;

const PNG: &str = "public.png";
const JPEG: &str = "public.jpeg";
const TIFF: &str = "public.tiff";

/// Imagen a partir de píxeles BGRA sin premultiplicar.
fn image(w: u32, h: u32, bgra: &[u8], opaque: bool) -> Option<CFRetained<CGImage>> {
    let alpha = if opaque { CGImageAlphaInfo::NoneSkipFirst } else { CGImageAlphaInfo::First };
    let data = CFData::from_bytes(bgra);
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    let info = CGBitmapInfo(alpha.0 | CGImageByteOrderInfo::Order32Little.0);
    unsafe { CGImage::new(w as usize, h as usize, 8, 32, w as usize * 4, srgb().as_deref(), info, Some(&provider), std::ptr::null(), false, CGColorRenderingIntent::RenderingIntentDefault) }
}

fn finish(d: &CGImageDestination, img: &CGImage, quality: Option<f32>) -> Result<(), String> {
    let props = quality.map(|q| {
        let q = CFNumber::new_cgfloat(q as f64);
        CFDictionary::from_slices(&[unsafe { kCGImageDestinationLossyCompressionQuality }], &[&*q])
    });
    unsafe { d.add_image(img, props.as_deref().map(|p| p.as_opaque())) };
    if unsafe { d.finalize() } {
        Ok(())
    } else {
        Err("could not write the image".into())
    }
}

fn write(img: &CGImage, dest: &Path, kind: &str, quality: Option<f32>) -> Result<(), String> {
    let url = CFURL::from_file_path(dest).ok_or("invalid path")?;
    let d = unsafe { CGImageDestination::with_url(&url, &CFString::from_str(kind), 1, None) }.ok_or_else(|| format!("could not create {}", dest.display()))?;
    finish(&d, img, quality)
}

fn bytes(img: &CGImage, kind: &str) -> Result<Vec<u8>, String> {
    let data = CFMutableData::new(None, 0).ok_or("out of memory")?;
    let d = unsafe { CGImageDestination::with_data(&data, &CFString::from_str(kind), 1, None) }.ok_or("could not encode the image")?;
    finish(&d, img, None)?;
    Ok(data.to_vec())
}

/// Guarda el frame como PNG, o como JPG con la calidad dada (0–1).
pub fn save_frame(fr: &ae::Frame, dest: &Path, jpg: Option<f32>) -> Result<(), String> {
    let img = match jpg {
        // JPG no tiene transparencia: va sobre el fondo de la comp
        Some(_) => image(fr.width, fr.height, &fr.flattened(), true),
        None => image(fr.width, fr.height, &fr.bgra, false),
    };
    write(&*img.ok_or("no image")?, dest, if jpg.is_some() { JPEG } else { PNG }, jpg)
}

/// Pone el frame en el portapapeles en dos formatos: PNG (con alfa) y TIFF (opaco sobre el fondo de
/// la comp, para todo lo demás).
pub fn copy_frame(fr: &ae::Frame) -> Result<(), String> {
    let png = bytes(&*image(fr.width, fr.height, &fr.bgra, false).ok_or("no image")?, PNG)?;
    let tiff = bytes(&*image(fr.width, fr.height, &fr.flattened(), true).ok_or("no image")?, TIFF)?;
    // convertir es lo lento y ya está hecho; el portapapeles, en el hilo principal
    let ok = dispatch2::run_on_main(move |_| {
        let pb = NSPasteboard::generalPasteboard();
        pb.clearContents();
        unsafe { pb.setData_forType(Some(&NSData::with_bytes(&png)), NSPasteboardTypePNG) && pb.setData_forType(Some(&NSData::with_bytes(&tiff)), NSPasteboardTypeTIFF) }
    });
    if ok {
        Ok(())
    } else {
        Err("clipboard busy".into())
    }
}

/// Dibuja en una imagen y la guarda (demo).
pub fn save_png(draw: impl FnOnce(&Canvas), _g: &Gfx, w: f32, h: f32, dpi: f32, out: &str) {
    let Some(c) = Canvas::new(w, h, dpi / 96.0) else { return };
    draw(&c);
    if let Some(e) = c.image().and_then(|i| write(&i, Path::new(out), PNG, None).err()) {
        crate::log(&format!("demo: {e}"));
    }
}
