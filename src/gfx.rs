//! Dibujo compartido por la consola, los menús y la ventana de ajustes: fábricas de Direct2D/DirectWrite,
//! las fuentes de AeTint (Inter, Archivo Expanded, JetBrains Mono, embebidas) y primitivas pequeñas.

use crate::theme::Rgb;
use std::path::Path;
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows_numerics::Vector2;

// Los mismos nombres que en macOS (gfx_mac.rs), para que la interfaz no dependa del sistema.
pub type Rect = D2D_RECT_F;
/// Donde se dibuja: una ventana o una imagen.
pub type Canvas = ID2D1RenderTarget;
pub type Font = IDWriteTextFormat;

const FONTS: &[(&str, &[u8])] = &[
    ("Inter-Regular.ttf", include_bytes!("../fonts/Inter-Regular.ttf")),
    ("Inter-Medium.ttf", include_bytes!("../fonts/Inter-Medium.ttf")),
    ("Inter-SemiBold.ttf", include_bytes!("../fonts/Inter-SemiBold.ttf")),
    ("ArchivoExpanded-ExtraBold.ttf", include_bytes!("../fonts/ArchivoExpanded-ExtraBold.ttf")),
    ("JetBrainsMono-Medium.ttf", include_bytes!("../fonts/JetBrainsMono-Medium.ttf")),
];

#[derive(Clone, Copy, PartialEq)]
pub enum Fam {
    Inter,
    Archivo,
    Mono,
    Icons,
}

// (algunas solo las usa el setup)
#[allow(dead_code)]
pub struct F {
    pub query: Font,
    pub row: Font,
    pub row_med: Font,
    pub small: Font,
    pub small_med: Font,
    pub tiny: Font,
    pub cap: Font,
    pub cap_lg: Font,
    pub btn: Font,
    pub mono: Font,
    pub mono_sm: Font,
    pub icon_sm: Font,
    pub icon: Font,
    pub icon_lg: Font,
    pub fx: Font,
    pub title: Font,
    pub heading: Font,
    pub icon_xl: Font,
    pub ae: Font,
}

pub struct Gfx {
    pub d2d: ID2D1Factory,
    pub dw: IDWriteFactory,
    pub f: F,
}

fn font_collection(dw: &IDWriteFactory) -> Option<IDWriteFontCollection> {
    let dir = crate::settings::dir().join("fonts");
    let _ = std::fs::create_dir_all(&dir);
    unsafe {
        let f6: IDWriteFactory6 = dw.cast().ok()?;
        let b = f6.CreateFontSetBuilder().ok()?;
        for (name, bytes) in FONTS {
            let p = dir.join(name);
            if std::fs::metadata(&p).map(|m| m.len() as usize != bytes.len()).unwrap_or(true) {
                let _ = std::fs::write(&p, bytes);
            }
            if let Err(e) = b.AddFontFile(&HSTRING::from(p.as_os_str())) {
                crate::log(&format!("fuente {name}: {e}"));
            }
        }
        let set = b.CreateFontSet().ok()?;
        let c = f6.CreateFontCollectionFromFontSet(&set, DWRITE_FONT_FAMILY_MODEL_TYPOGRAPHIC).ok()?;
        c.cast().ok()
    }
}

fn has_family(coll: &IDWriteFontCollection, name: PCWSTR) -> bool {
    let mut i = 0;
    let mut ok = windows::core::BOOL(0);
    unsafe { coll.FindFamilyName(name, &mut i, &mut ok).is_ok() && ok.as_bool() }
}

fn system_has(dw: &IDWriteFactory, name: PCWSTR) -> bool {
    unsafe {
        let mut c: Option<IDWriteFontCollection> = None;
        dw.GetSystemFontCollection(&mut c, false).is_ok() && c.map(|c| has_family(&c, name)).unwrap_or(false)
    }
}

impl Gfx {
    pub fn new() -> Gfx {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            let coll = font_collection(&dw).filter(|c| has_family(c, w!("Inter")));
            if coll.is_none() {
                crate::log("no se pudieron cargar las fuentes propias; se usa Segoe UI");
            }
            let icons = if system_has(&dw, w!("Segoe Fluent Icons")) { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" };
            let m = |fam, wt, sz| make_fmt(&dw, coll.as_ref(), icons, fam, wt, sz);
            let f = F {
                query: m(Fam::Inter, 400, 13.5),
                row: m(Fam::Inter, 400, 12.5),
                row_med: m(Fam::Inter, 500, 12.5),
                small: m(Fam::Inter, 400, 11.0),
                small_med: m(Fam::Inter, 500, 11.0),
                tiny: m(Fam::Inter, 400, 10.0),
                cap: m(Fam::Archivo, 800, 8.5),
                cap_lg: m(Fam::Archivo, 800, 11.0),
                btn: m(Fam::Archivo, 800, 9.5),
                mono: m(Fam::Mono, 500, 11.0),
                mono_sm: m(Fam::Mono, 500, 9.5),
                icon_sm: m(Fam::Icons, 400, 10.0),
                icon: m(Fam::Icons, 400, 12.0),
                icon_lg: m(Fam::Icons, 400, 14.0),
                fx: m(Fam::Mono, 500, 9.5),
                title: m(Fam::Archivo, 800, 17.0),
                heading: m(Fam::Inter, 600, 15.0),
                icon_xl: m(Fam::Icons, 400, 26.0),
                ae: m(Fam::Inter, 700, 8.5),
            };
            Gfx { d2d, dw, f }
        }
    }

    /// Una fuente fuera de las habituales (la usa el setup para el nombre).
    #[allow(dead_code)]
    pub fn font(&self, fam: Fam, weight: i32, size: f32) -> Font {
        let coll = font_collection(&self.dw).filter(|c| has_family(c, w!("Inter")));
        make_fmt(&self.dw, coll.as_ref(), "Segoe Fluent Icons", fam, weight, size)
    }
}

fn make_fmt(dw: &IDWriteFactory, coll: Option<&IDWriteFontCollection>, icons: &str, fam: Fam, weight: i32, size: f32) -> IDWriteTextFormat {
        unsafe {
            let (name, coll): (String, Option<&IDWriteFontCollection>) = match (fam, coll) {
                (Fam::Icons, _) => (icons.into(), None),
                (Fam::Inter, Some(c)) => ("Inter".into(), Some(c)),
                (Fam::Archivo, Some(c)) => ("Archivo Expanded".into(), Some(c)),
                (Fam::Mono, Some(c)) => ("JetBrains Mono".into(), Some(c)),
                (Fam::Mono, None) => ("Consolas".into(), None),
                (_, None) => ("Segoe UI".into(), None),
            };
            let f = dw
                .CreateTextFormat(&HSTRING::from(name), coll, DWRITE_FONT_WEIGHT(weight), DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))
                .unwrap();
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            if let Ok(sign) = dw.CreateEllipsisTrimmingSign(&f) {
                let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                let _ = f.SetTrimming(&trim, &sign);
            }
            f
        }
}

impl Gfx {

    pub fn layout(&self, s: &str, f: &Font, w: f32, h: f32) -> Option<IDWriteTextLayout> {
        let ws: Vec<u16> = s.encode_utf16().collect();
        unsafe { self.dw.CreateTextLayout(&ws, f, w.max(1.0), h.max(1.0)).ok() }
    }

    pub fn width(&self, s: &str, f: &Font) -> f32 {
        self.width_sp(s, f, 0.0)
    }

    /// Ancho con espaciado entre letras (para las etiquetas en mayúsculas).
    pub fn width_sp(&self, s: &str, f: &Font, sp: f32) -> f32 {
        let Some(l) = self.layout(s, f, 4000.0, 50.0) else { return 0.0 };
        unsafe {
            if sp != 0.0 {
                if let Ok(l1) = l.cast::<IDWriteTextLayout1>() {
                    let _ = l1.SetCharacterSpacing(0.0, sp, 0.0, DWRITE_TEXT_RANGE { startPosition: 0, length: u32::MAX });
                }
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = l.GetMetrics(&mut m);
            m.widthIncludingTrailingWhitespace
        }
    }

    /// Posición del cursor de texto antes del carácter `at`, y ancho de todo el texto.
    pub fn caret(&self, s: &str, f: &Font, w: f32, h: f32, at: usize) -> (f32, f32) {
        let Some(l) = self.layout(s, f, w, h) else { return (0.0, 0.0) };
        // DirectWrite cuenta en UTF-16
        let at = s.chars().take(at).map(|c| c.len_utf16() as u32).sum();
        unsafe {
            let (mut x, mut y) = (0f32, 0f32);
            let mut hm = DWRITE_HIT_TEST_METRICS::default();
            let _ = l.HitTestTextPosition(at, false, &mut x, &mut y, &mut hm);
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = l.GetMetrics(&mut m);
            (x, m.width)
        }
    }
}

pub fn rect(l: f32, t: f32, r: f32, b: f32) -> Rect {
    Rect { left: l, top: t, right: r, bottom: b }
}

pub fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

pub fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

pub fn col(c: Rgb, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a }
}

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Pincel único que cambia de color en cada llamada.
pub struct Painter<'a> {
    pub rt: &'a Canvas,
    pub g: &'a Gfx,
    br: ID2D1SolidColorBrush,
}

impl<'a> Painter<'a> {
    pub fn new(rt: &'a Canvas, g: &'a Gfx) -> Painter<'a> {
        let br = unsafe { rt.CreateSolidColorBrush(&col(Rgb(1.0, 1.0, 1.0), 1.0), None).unwrap() };
        Painter { rt, g, br }
    }

    pub fn brush(&self, c: Rgb, a: f32) -> &ID2D1SolidColorBrush {
        unsafe { self.br.SetColor(&col(c, a)) };
        &self.br
    }

    pub fn clear(&self, c: Rgb) {
        unsafe { self.rt.Clear(Some(&col(c, 1.0))) }
    }

    pub fn fill(&self, r: Rect, rad: f32, c: Rgb, a: f32) {
        unsafe {
            if rad > 0.0 {
                self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad }, self.brush(c, a));
            } else {
                self.rt.FillRectangle(&r, self.brush(c, a));
            }
        }
    }

    pub fn stroke(&self, r: Rect, rad: f32, c: Rgb, a: f32, w: f32) {
        let h = w / 2.0;
        let r = rect(r.left + h, r.top + h, r.right - h, r.bottom - h);
        unsafe { self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad }, self.brush(c, a), w, None) }
    }

    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgb, a: f32, w: f32) {
        unsafe { self.rt.DrawLine(v2(x0, y0), v2(x1, y1), self.brush(c, a), w, None) }
    }

    pub fn circle(&self, x: f32, y: f32, r: f32, c: Rgb, a: f32) {
        unsafe { self.rt.FillEllipse(&D2D1_ELLIPSE { point: v2(x, y), radiusX: r, radiusY: r }, self.brush(c, a)) }
    }

    pub fn text(&self, s: &str, f: &Font, r: Rect, c: Rgb, a: f32, al: Align) {
        unsafe {
            let _ = f.SetTextAlignment(match al {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let ws: Vec<u16> = s.encode_utf16().collect();
            self.rt.DrawText(&ws, f, &r, self.brush(c, a), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        }
    }

    /// Texto en una línea desde (x, y), centrado en la altura `h`.
    pub fn plain(&self, s: &str, f: &Font, x: f32, y: f32, w: f32, h: f32, c: Rgb) {
        if let Some(l) = self.g.layout(s, f, w, h) {
            unsafe { self.rt.DrawTextLayout(v2(x, y), &l, self.brush(c, 1.0), D2D1_DRAW_TEXT_OPTIONS_NONE) }
        }
    }

    pub fn image(&self, img: &Image, dst: Rect, a: f32) {
        unsafe {
            match img {
                Image::Bmp(b) => self.rt.DrawBitmap(b, Some(&dst), a, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None),
                Image::Svg(doc) => {
                    let Ok(dc) = self.rt.cast::<ID2D1DeviceContext5>() else { return };
                    let mut old = windows_numerics::Matrix3x2::default();
                    self.rt.GetTransform(&mut old);
                    let k = (dst.right - dst.left) / SVG_VP;
                    let local = windows_numerics::Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: dst.left, M32: dst.top };
                    self.rt.SetTransform(&(local * old));
                    dc.DrawSvgDocument(doc);
                    self.rt.SetTransform(&old);
                }
            }
        }
    }

    /// La silueta de la imagen, de un color.
    pub fn mask(&self, img: &Image, dst: Rect, c: Rgb, a: f32) {
        let Image::Bmp(b) = img else { return self.image(img, dst, a) };
        unsafe {
            let s = b.GetSize();
            let src = rect(0.0, 0.0, s.width, s.height);
            let old = self.rt.GetAntialiasMode();
            self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            self.rt.FillOpacityMask(b, self.brush(c, a), D2D1_OPACITY_MASK_CONTENT_GRAPHICS, Some(&dst), Some(&src));
            self.rt.SetAntialiasMode(old);
        }
    }

    /// Etiqueta en mayúsculas con espaciado (estilo AeTint). Devuelve el ancho.
    pub fn caps(&self, s: &str, f: &Font, x: f32, y: f32, h: f32, c: Rgb, a: f32, sp: f32) -> f32 {
        let up = s.to_uppercase();
        let Some(l) = self.g.layout(&up, f, 2000.0, h) else { return 0.0 };
        unsafe {
            if let Ok(l1) = l.cast::<IDWriteTextLayout1>() {
                let _ = l1.SetCharacterSpacing(0.0, sp, 0.0, DWRITE_TEXT_RANGE { startPosition: 0, length: u32::MAX });
            }
            self.rt.DrawTextLayout(v2(x, y), &l, self.brush(c, a), D2D1_DRAW_TEXT_OPTIONS_NONE);
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = l.GetMetrics(&mut m);
            m.widthIncludingTrailingWhitespace
        }
    }

    /// Texto con las letras de `marks` (posiciones en chars) resaltadas.
    pub fn marked(&self, s: &str, f: &Font, x: f32, y: f32, w: f32, h: f32, c: Rgb, mark: Rgb, marks: &[usize]) {
        let Some(l) = self.g.layout(s, f, w, h) else { return };
        unsafe {
            if !marks.is_empty() {
                let mb = self.rt.CreateSolidColorBrush(&col(mark, 1.0), None).unwrap();
                if let Ok(unk) = mb.cast::<windows::core::IUnknown>() {
                    let mut pos = Vec::new();
                    let mut acc = 0u32;
                    for ch in s.chars() {
                        pos.push((acc, ch.len_utf16() as u32));
                        acc += ch.len_utf16() as u32;
                    }
                    for &m in marks {
                        if let Some(&(p, n)) = pos.get(m) {
                            let r = DWRITE_TEXT_RANGE { startPosition: p, length: n };
                            let _ = l.SetDrawingEffect(&unk, r);
                            let _ = l.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, r);
                        }
                    }
                }
            }
            self.rt.DrawTextLayout(v2(x, y), &l, self.brush(c, 1.0), D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
    }

    pub fn clip(&self, r: Rect) {
        unsafe { self.rt.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED) }
    }

    pub fn unclip(&self) {
        unsafe { self.rt.PopAxisAlignedClip() }
    }
}

/// Color del texto sobre el acento (negro o blanco, el que contraste más).
pub fn on(c: Rgb) -> Rgb {
    if c.luma() > 0.55 {
        Rgb(0.07, 0.07, 0.1)
    } else {
        Rgb(1.0, 1.0, 1.0)
    }
}

// ---------------------------------------------------------------------------------------------
// Imágenes (logos)

const SVG_VP: f32 = 64.0;

/// Una imagen cargada para un `Canvas` concreto (y los de su misma ventana).
#[derive(Clone)]
pub enum Image {
    Bmp(ID2D1Bitmap),
    /// documento SVG con un viewport de SVG_VP×SVG_VP
    Svg(ID2D1SvgDocument),
}

impl Image {
    /// PNG o SVG, según la extensión.
    pub fn load(rt: &Canvas, p: &Path) -> Option<Image> {
        if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("svg")) {
            load_svg(rt, p).map(Image::Svg)
        } else {
            load_png(rt, p).map(Image::Bmp)
        }
    }

    pub fn size(&self) -> (f32, f32) {
        match self {
            Image::Bmp(b) => {
                let s = unsafe { b.GetSize() };
                (s.width, s.height)
            }
            Image::Svg(_) => (SVG_VP, SVG_VP),
        }
    }
}

fn load_png(rt: &Canvas, p: &Path) -> Option<ID2D1Bitmap> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let dec = wic.CreateDecoderFromFilename(&HSTRING::from(p.as_os_str()), None, windows::Win32::Foundation::GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let conv = wic.CreateFormatConverter().ok()?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut).ok()?;
        rt.CreateBitmapFromWicBitmap(&conv, None).ok()
    }
}

fn load_svg(rt: &Canvas, p: &Path) -> Option<ID2D1SvgDocument> {
    let text = std::fs::read_to_string(p).ok()?;
    let bytes = normalize_svg(&text).into_bytes();
    unsafe {
        let dc: ID2D1DeviceContext5 = rt.cast().ok()?;
        let stream = windows::Win32::UI::Shell::SHCreateMemStream(Some(&bytes))?;
        dc.CreateSvgDocument(&stream, D2D_SIZE_F { width: SVG_VP, height: SVG_VP }).ok()
    }
}

/// Direct2D no entiende hojas de estilo CSS ni escala al viewport si el SVG trae width/height:
/// pasa las reglas `.clase { prop: valor }` a atributos y fija el tamaño a SVG_VP.
fn normalize_svg(src: &str) -> String {
    let mut s = src.to_string();
    // 1) reglas de clase de <style>
    let mut rules: Vec<(String, String)> = vec![];
    if let (Some(a), Some(b)) = (s.find("<style"), s.find("</style>")) {
        if let Some(open) = s[a..b].find('>') {
            let css = s[a + open + 1..b].to_string();
            for rule in css.split('}') {
                let Some((sel, body)) = rule.split_once('{') else { continue };
                let attrs: String = body
                    .split(';')
                    .filter_map(|d| d.split_once(':'))
                    .map(|(k, v)| format!(" {}=\"{}\"", k.trim(), v.trim()))
                    .collect();
                for sel in sel.split(',') {
                    if let Some(c) = sel.trim().strip_prefix('.') {
                        rules.push((c.to_string(), attrs.clone()));
                    }
                }
            }
        }
        s.replace_range(a..b + "</style>".len(), "");
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(i) = rest.find("class=\"") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 7..];
        let end = after.find('"').unwrap_or(after.len());
        let attrs: String = after[..end]
            .split_whitespace()
            .filter_map(|c| rules.iter().find(|(n, _)| n == c).map(|(_, a)| a.clone()))
            .collect();
        out.push_str(attrs.trim_start());
        rest = &after[(end + 1).min(after.len())..];
    }
    out.push_str(rest);
    // 2) etiqueta raíz: quitar width/height (guardando el viewBox) y poner SVG_VP
    let Some(a) = out.find("<svg") else { return out };
    let Some(len) = out[a..].find('>') else { return out };
    let tag = out[a..a + len].to_string();
    let attr = |name: &str| -> Option<String> {
        let mut from = 0;
        while let Some(i) = tag[from..].find(&format!("{name}=\"")) {
            let i = from + i;
            if i > 0 && tag.as_bytes()[i - 1].is_ascii_whitespace() {
                let v = &tag[i + name.len() + 2..];
                return v.find('"').map(|e| v[..e].to_string());
            }
            from = i + 1;
        }
        None
    };
    let num = |v: Option<String>| v.and_then(|v| v.trim_end_matches("px").trim().parse::<f32>().ok());
    let (w, h) = (num(attr("width")), num(attr("height")));
    let mut new = tag.clone();
    for name in ["width", "height"] {
        if let Some(v) = attr(name) {
            new = new.replacen(&format!(" {name}=\"{v}\""), "", 1).replacen(&format!("\n{name}=\"{v}\""), "", 1);
            for ws in ["\r\n   ", "\n   ", "\t"] {
                new = new.replacen(&format!("{ws}{name}=\"{v}\""), "", 1);
            }
        }
    }
    if attr("viewBox").is_none() {
        if let (Some(w), Some(h)) = (w, h) {
            new.push_str(&format!(" viewBox=\"0 0 {w} {h}\""));
        }
    }
    new.push_str(&format!(" width=\"{SVG_VP}\" height=\"{SVG_VP}\""));
    out.replace_range(a..a + len, &new);
    out
}
