//! Dibujo compartido por la consola, los menús y la ventana de ajustes: fábricas de Direct2D/DirectWrite,
//! las fuentes de AeTint (Inter, Archivo Expanded, JetBrains Mono, embebidas) y primitivas pequeñas.

use crate::theme::Rgb;
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows_numerics::Vector2;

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

pub struct F {
    pub query: IDWriteTextFormat,
    pub row: IDWriteTextFormat,
    pub row_med: IDWriteTextFormat,
    pub small: IDWriteTextFormat,
    pub small_med: IDWriteTextFormat,
    pub tiny: IDWriteTextFormat,
    pub cap: IDWriteTextFormat,
    pub cap_lg: IDWriteTextFormat,
    pub btn: IDWriteTextFormat,
    pub mono: IDWriteTextFormat,
    pub mono_sm: IDWriteTextFormat,
    pub icon_sm: IDWriteTextFormat,
    pub icon: IDWriteTextFormat,
    pub icon_lg: IDWriteTextFormat,
    pub fx: IDWriteTextFormat,
    pub title: IDWriteTextFormat,
    pub heading: IDWriteTextFormat,
    pub icon_xl: IDWriteTextFormat,
    pub ae: IDWriteTextFormat,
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

    pub fn layout(&self, s: &str, f: &IDWriteTextFormat, w: f32, h: f32) -> Option<IDWriteTextLayout> {
        let ws: Vec<u16> = s.encode_utf16().collect();
        unsafe { self.dw.CreateTextLayout(&ws, f, w.max(1.0), h.max(1.0)).ok() }
    }

    pub fn width(&self, s: &str, f: &IDWriteTextFormat) -> f32 {
        self.width_sp(s, f, 0.0)
    }

    /// Ancho con espaciado entre letras (para las etiquetas en mayúsculas).
    pub fn width_sp(&self, s: &str, f: &IDWriteTextFormat, sp: f32) -> f32 {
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
}

pub fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}

pub fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

pub fn inside(r: &D2D_RECT_F, x: f32, y: f32) -> bool {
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
    pub rt: &'a ID2D1RenderTarget,
    pub g: &'a Gfx,
    br: ID2D1SolidColorBrush,
}

impl<'a> Painter<'a> {
    pub fn new(rt: &'a ID2D1RenderTarget, g: &'a Gfx) -> Painter<'a> {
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

    pub fn fill(&self, r: D2D_RECT_F, rad: f32, c: Rgb, a: f32) {
        unsafe {
            if rad > 0.0 {
                self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad }, self.brush(c, a));
            } else {
                self.rt.FillRectangle(&r, self.brush(c, a));
            }
        }
    }

    pub fn stroke(&self, r: D2D_RECT_F, rad: f32, c: Rgb, a: f32, w: f32) {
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

    pub fn text(&self, s: &str, f: &IDWriteTextFormat, r: D2D_RECT_F, c: Rgb, a: f32, al: Align) {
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

    /// Etiqueta en mayúsculas con espaciado (estilo AeTint). Devuelve el ancho.
    pub fn caps(&self, s: &str, f: &IDWriteTextFormat, x: f32, y: f32, h: f32, c: Rgb, a: f32, sp: f32) -> f32 {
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
    pub fn marked(&self, s: &str, f: &IDWriteTextFormat, x: f32, y: f32, w: f32, h: f32, c: Rgb, mark: Rgb, marks: &[usize]) {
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

    pub fn clip(&self, r: D2D_RECT_F) {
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
