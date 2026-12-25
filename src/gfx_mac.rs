//! El dibujo en macOS, con CoreGraphics y CoreText. Ofrece los mismos nombres que gfx.rs (Direct2D),
//! con las mismas medidas, para que la interfaz se dibuje igual en los dos sistemas. Los iconos son
//! SF Symbols en vez de Segoe Fluent Icons.
//!
//! Se dibuja en una imagen en memoria (`Canvas`) que luego se pone en la ventana.

use crate::theme::Rgb;
use objc2::rc::Retained;
use objc2::AllocAnyThread;
use objc2_app_kit::{NSCompositingOperation, NSFontWeightMedium, NSGraphicsContext, NSImage, NSImageSymbolConfiguration};
use objc2_core_foundation::{CFAttributedString, CFData, CFMutableAttributedString, CFNumber, CFRange, CFRetained, CFString, CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreate, CGBitmapContextCreateImage, CGBlendMode, CGColor, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo, CGInterpolationQuality, CGPath, kCGColorSpaceSRGB};
use objc2_core_text::{kCTFontAttributeName, kCTForegroundColorAttributeName, kCTKernAttributeName, CTFont, CTFontManagerCreateFontDescriptorFromData, CTLine, CTLineTruncationType};
use objc2_foundation::NSString;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::ptr::null_mut;

const INTER: &[u8] = include_bytes!("../fonts/Inter-Regular.ttf");
const INTER_MEDIUM: &[u8] = include_bytes!("../fonts/Inter-Medium.ttf");
const INTER_SEMIBOLD: &[u8] = include_bytes!("../fonts/Inter-SemiBold.ttf");
const ARCHIVO: &[u8] = include_bytes!("../fonts/ArchivoExpanded-ExtraBold.ttf");
const MONO: &[u8] = include_bytes!("../fonts/JetBrainsMono-Medium.ttf");

/// Rectángulo en puntos, con el origen arriba a la izquierda.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    fn cg(&self) -> CGRect {
        CGRect { origin: CGPoint { x: self.left as CGFloat, y: self.top as CGFloat }, size: CGSize { width: (self.right - self.left).max(0.0) as CGFloat, height: (self.bottom - self.top).max(0.0) as CGFloat } }
    }
}

pub fn rect(l: f32, t: f32, r: f32, b: f32) -> Rect {
    Rect { left: l, top: t, right: r, bottom: b }
}

pub fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn cg_color(c: Rgb, a: f32) -> CFRetained<CGColor> {
    CGColor::new_srgb(c.0 as CGFloat, c.1 as CGFloat, c.2 as CGFloat, a as CGFloat)
}

pub fn srgb() -> Option<CFRetained<CGColorSpace>> {
    CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
}

// ---------------------------------------------------------------------------------------------
// Fuentes

pub enum Font {
    Text {
        font: CFRetained<CTFont>,
        /// para las letras resaltadas
        heavy: CFRetained<CTFont>,
        ascent: CGFloat,
        descent: CGFloat,
    },
    Icons(f32),
}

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
    pub fx: Font,
    pub ae: Font,
}

pub struct Gfx {
    pub f: F,
    /// iconos ya creados: (glifo, tamaño) → imagen
    icons: RefCell<HashMap<(char, u32), Option<Retained<NSImage>>>>,
}

fn load(bytes: &'static [u8], size: f32) -> CFRetained<CTFont> {
    let data = CFData::from_static_bytes(bytes);
    unsafe {
        match CTFontManagerCreateFontDescriptorFromData(&data) {
            Some(d) => CTFont::with_font_descriptor(&d, size as CGFloat, std::ptr::null()),
            None => {
                crate::log("no se pudo cargar una fuente propia; se usa la del sistema");
                CTFont::with_name(&CFString::from_static_str("Helvetica Neue"), size as CGFloat, std::ptr::null())
            }
        }
    }
}

fn text_font(bytes: &'static [u8], size: f32) -> Font {
    let font = load(bytes, size);
    let heavy = if std::ptr::eq(bytes, INTER) || std::ptr::eq(bytes, INTER_MEDIUM) { load(INTER_SEMIBOLD, size) } else { font.clone() };
    let (ascent, descent) = unsafe { (font.ascent(), font.descent()) };
    Font::Text { font, heavy, ascent, descent }
}

impl Gfx {
    pub fn new() -> Gfx {
        let f = F {
            query: text_font(INTER, 13.5),
            row: text_font(INTER, 12.5),
            row_med: text_font(INTER_MEDIUM, 12.5),
            small: text_font(INTER, 11.0),
            small_med: text_font(INTER_MEDIUM, 11.0),
            tiny: text_font(INTER, 10.0),
            cap: text_font(ARCHIVO, 8.5),
            cap_lg: text_font(ARCHIVO, 11.0),
            btn: text_font(ARCHIVO, 9.5),
            mono: text_font(MONO, 11.0),
            mono_sm: text_font(MONO, 9.5),
            icon_sm: Font::Icons(10.0),
            icon: Font::Icons(12.0),
            fx: text_font(MONO, 9.5),
            ae: text_font(INTER_SEMIBOLD, 8.5),
        };
        Gfx { f, icons: Default::default() }
    }

    pub fn width(&self, s: &str, f: &Font) -> f32 {
        self.width_sp(s, f, 0.0)
    }

    /// Ancho con espaciado entre letras (para las etiquetas en mayúsculas).
    pub fn width_sp(&self, s: &str, f: &Font, sp: f32) -> f32 {
        match f {
            Font::Icons(size) => *size,
            _ => line(s, f, sp, None, &[]).map(|l| line_width(&l) as f32).unwrap_or(0.0),
        }
    }

    /// Posición del cursor de texto antes del carácter `at`, y ancho de todo el texto.
    pub fn caret(&self, s: &str, f: &Font, w: f32, _h: f32, at: usize) -> (f32, f32) {
        let Some(l) = line(s, f, 0.0, None, &[]) else { return (0.0, 0.0) };
        // CoreText cuenta en UTF-16
        let at: usize = s.chars().take(at).map(char::len_utf16).sum();
        let x = unsafe { l.offset_for_string_index(at as isize, null_mut()) };
        ((x as f32).min(w), (line_width(&l) as f32).min(w))
    }

    /// El icono de un glifo de Segoe Fluent Icons, como SF Symbol.
    fn icon(&self, c: char, size: f32) -> Option<Retained<NSImage>> {
        self.icons.borrow_mut().entry((c, size.to_bits())).or_insert_with(|| symbol(c, size)).clone()
    }
}

/// SF Symbols equivalentes (todos existen desde macOS 11).
fn symbol_name(c: char) -> &'static str {
    match c {
        '\u{E721}' => "magnifyingglass",
        '\u{E722}' => "camera",
        '\u{E712}' => "ellipsis",
        '\u{E734}' => "star",
        '\u{E735}' => "star.fill",
        '\u{E8C8}' => "doc.on.doc",
        '\u{E74E}' => "square.and.arrow.down",
        '\u{E792}' => "square.and.arrow.down.on.square",
        '\u{E838}' => "folder",
        '\u{E8DA}' => "folder.badge.plus",
        '\u{E790}' => "paintpalette",
        '\u{E765}' => "keyboard",
        '\u{E72C}' => "arrow.clockwise",
        '\u{E713}' => "gearshape",
        '\u{E768}' => "play",
        '\u{E81E}' => "square.stack.3d.up",
        '\u{E8AC}' => "tag",
        '\u{E894}' => "xmark.circle",
        '\u{E8F1}' => "books.vertical",
        '\u{E711}' | '\u{E8BB}' => "xmark",
        '\u{E73E}' => "checkmark",
        '\u{E72A}' => "arrow.right",
        '\u{E72B}' => "arrow.left",
        '\u{E738}' => "minus",
        '\u{E710}' => "plus",
        '\u{E70E}' => "chevron.up",
        '\u{E70D}' => "chevron.down",
        _ => "questionmark",
    }
}

/// Un SF Symbol del tamaño de una letra de `size` puntos.
pub fn symbol(c: char, size: f32) -> Option<Retained<NSImage>> {
    let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol_name(c)), None);
    if img.is_none() {
        crate::log(&format!("falta el icono {}", symbol_name(c)));
    }
    let conf = NSImageSymbolConfiguration::configurationWithPointSize_weight(size as CGFloat, unsafe { NSFontWeightMedium });
    img?.imageWithSymbolConfiguration(&conf)
}

// ---------------------------------------------------------------------------------------------
// Texto

/// Una línea de texto lista para medir o dibujar. `marks`: caracteres resaltados y su color.
fn line(s: &str, f: &Font, sp: f32, color: Option<&CGColor>, marks: &[(usize, &CGColor)]) -> Option<CFRetained<CTLine>> {
    let Font::Text { font, heavy, .. } = f else { return None };
    let text = CFString::from_str(s);
    let all = CFRange { location: 0, length: text.length() };
    unsafe {
        let a = CFMutableAttributedString::new(None, 0)?;
        CFMutableAttributedString::replace_string(Some(&a), CFRange { location: 0, length: 0 }, Some(&text));
        let set = |r: CFRange, k: &CFString, v: &objc2_core_foundation::CFType| CFMutableAttributedString::set_attribute(Some(&a), r, Some(k), Some(v));
        set(all, kCTFontAttributeName, font);
        if sp != 0.0 {
            set(all, kCTKernAttributeName, &CFNumber::new_cgfloat(sp as CGFloat));
        }
        if let Some(c) = color {
            set(all, kCTForegroundColorAttributeName, c);
        }
        if !marks.is_empty() {
            let mut pos = 0;
            for (i, ch) in s.chars().enumerate() {
                let n = ch.len_utf16() as isize;
                if let Some((_, c)) = marks.iter().find(|(m, _)| *m == i) {
                    let r = CFRange { location: pos, length: n };
                    set(r, kCTFontAttributeName, heavy);
                    set(r, kCTForegroundColorAttributeName, c);
                }
                pos += n;
            }
        }
        let a: &CFAttributedString = &a;
        Some(CTLine::with_attributed_string(a))
    }
}

fn line_width(l: &CTLine) -> CGFloat {
    unsafe { l.typographic_bounds(null_mut(), null_mut(), null_mut()) }
}

/// Si no cabe en `w`, la corta y acaba en "…".
fn fit(l: CFRetained<CTLine>, f: &Font, w: f32, color: &CGColor) -> Option<CFRetained<CTLine>> {
    // medio punto de margen: muchos rectángulos se calculan con el ancho exacto del texto
    if line_width(&l) <= w as CGFloat + 0.5 {
        return Some(l);
    }
    let dots = line("…", f, 0.0, Some(color), &[])?;
    unsafe { l.truncated_line(w as CGFloat, CTLineTruncationType::End, Some(&dots)) }
}

// ---------------------------------------------------------------------------------------------
// Lienzo

/// Imagen en memoria donde se dibuja, en puntos y con el origen arriba a la izquierda.
pub struct Canvas {
    ctx: CFRetained<CGContext>,
    size: (usize, usize),
    scale: f32,
}

impl Canvas {
    /// `scale`: píxeles por punto (2 en las pantallas Retina).
    pub fn new(w: f32, h: f32, scale: f32) -> Option<Canvas> {
        let size = Self::pixels(w, h, scale);
        let info = CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0;
        let ctx = unsafe { CGBitmapContextCreate(null_mut(), size.0, size.1, 8, 0, srgb().as_deref(), info) }?;
        let c = Some(&*ctx);
        CGContext::translate_ctm(c, 0.0, size.1 as CGFloat);
        CGContext::scale_ctm(c, scale as CGFloat, -scale as CGFloat);
        CGContext::set_text_matrix(c, CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: -1.0, tx: 0.0, ty: 0.0 });
        CGContext::set_interpolation_quality(c, CGInterpolationQuality::High);
        // macOS engorda la letra por defecto; así queda con el grosor de la fuente, como en Windows
        CGContext::set_should_smooth_fonts(c, false);
        Some(Canvas { ctx, size, scale })
    }

    fn pixels(w: f32, h: f32, scale: f32) -> (usize, usize) {
        (((w * scale).ceil() as usize).max(1), ((h * scale).ceil() as usize).max(1))
    }

    /// ¿Sirve para dibujar este tamaño?
    pub fn fits(&self, w: f32, h: f32, scale: f32) -> bool {
        self.scale == scale && self.size == Self::pixels(w, h, scale)
    }

    pub fn image(&self) -> Option<CFRetained<CGImage>> {
        CGBitmapContextCreateImage(Some(&self.ctx))
    }
}

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
    Right,
}

pub struct Painter<'a> {
    pub rt: &'a Canvas,
    pub g: &'a Gfx,
}

impl<'a> Painter<'a> {
    pub fn new(rt: &'a Canvas, g: &'a Gfx) -> Painter<'a> {
        Painter { rt, g }
    }

    fn ctx(&self) -> Option<&CGContext> {
        Some(&self.rt.ctx)
    }

    fn fill_color(&self, c: Rgb, a: f32) {
        CGContext::set_fill_color_with_color(self.ctx(), Some(&cg_color(c, a)));
    }

    fn stroke_color(&self, c: Rgb, a: f32, w: f32) {
        CGContext::set_stroke_color_with_color(self.ctx(), Some(&cg_color(c, a)));
        CGContext::set_line_width(self.ctx(), w as CGFloat);
    }

    /// Añade el rectángulo redondeado al trazado. CoreGraphics cierra el programa si el radio
    /// no cabe, así que se ajusta.
    fn rounded(&self, r: Rect, rad: f32) {
        let q = r.cg();
        let rad = (rad as CGFloat).min(q.size.width / 2.0).min(q.size.height / 2.0).max(0.0);
        let path = unsafe { CGPath::with_rounded_rect(q, rad, rad, std::ptr::null()) };
        CGContext::begin_path(self.ctx());
        CGContext::add_path(self.ctx(), Some(&path));
    }

    pub fn clear(&self, c: Rgb) {
        self.fill_color(c, 1.0);
        let (w, h) = (self.rt.size.0 as f32 / self.rt.scale, self.rt.size.1 as f32 / self.rt.scale);
        CGContext::fill_rect(self.ctx(), rect(0.0, 0.0, w, h).cg());
    }

    pub fn fill(&self, r: Rect, rad: f32, c: Rgb, a: f32) {
        self.fill_color(c, a);
        if rad > 0.0 {
            self.rounded(r, rad);
            CGContext::fill_path(self.ctx());
        } else {
            CGContext::fill_rect(self.ctx(), r.cg());
        }
    }

    pub fn stroke(&self, r: Rect, rad: f32, c: Rgb, a: f32, w: f32) {
        let h = w / 2.0;
        self.stroke_color(c, a, w);
        self.rounded(rect(r.left + h, r.top + h, r.right - h, r.bottom - h), rad);
        CGContext::stroke_path(self.ctx());
    }

    #[allow(clippy::too_many_arguments)]
    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgb, a: f32, w: f32) {
        self.stroke_color(c, a, w);
        let pts = [CGPoint { x: x0 as CGFloat, y: y0 as CGFloat }, CGPoint { x: x1 as CGFloat, y: y1 as CGFloat }];
        unsafe { CGContext::stroke_line_segments(self.ctx(), pts.as_ptr(), pts.len()) }
    }

    pub fn circle(&self, x: f32, y: f32, r: f32, c: Rgb, a: f32) {
        self.fill_color(c, a);
        CGContext::fill_ellipse_in_rect(self.ctx(), rect(x - r, y - r, x + r, y + r).cg());
    }

    /// Al píxel más cercano, para que se vea nítido en pantallas que no son Retina.
    fn snap(&self, v: CGFloat) -> CGFloat {
        let s = self.rt.scale as CGFloat;
        (v * s).round() / s
    }

    /// Dibuja la línea desde `x`, centrada en la altura entre `y` e `y + h`.
    fn put(&self, l: &CTLine, f: &Font, x: f32, y: f32, h: f32) {
        let Font::Text { ascent, descent, .. } = f else { return };
        let base = self.snap(y as CGFloat + (h as CGFloat - ascent - descent) / 2.0 + ascent);
        CGContext::set_text_position(self.ctx(), x as CGFloat, base);
        unsafe { l.draw(&self.rt.ctx) }
    }

    pub fn text(&self, s: &str, f: &Font, r: Rect, c: Rgb, a: f32, al: Align) {
        let w = r.right - r.left;
        let at = |tw: f32| match al {
            Align::Left => r.left,
            Align::Center => r.left + (w - tw) / 2.0,
            Align::Right => r.right - tw,
        };
        if let Font::Icons(size) = f {
            let Some(img) = s.chars().next().and_then(|ch| self.g.icon(ch, *size)) else { return };
            let sz = img.size();
            let (iw, ih) = (sz.width as f32, sz.height as f32);
            let x = self.snap(at(iw) as CGFloat) as f32;
            let y = self.snap(((r.top + r.bottom - ih) / 2.0) as CGFloat) as f32;
            self.tinted(&img, rect(x, y, x + iw, y + ih), c, a);
            return;
        }
        let col = cg_color(c, a);
        let Some(l) = line(s, f, 0.0, Some(&col), &[]).and_then(|l| fit(l, f, w, &col)) else { return };
        self.put(&l, f, at(line_width(&l) as f32), r.top, r.bottom - r.top);
    }

    /// Texto en una línea desde (x, y), centrado en la altura `h`.
    #[allow(clippy::too_many_arguments)]
    pub fn plain(&self, s: &str, f: &Font, x: f32, y: f32, w: f32, h: f32, c: Rgb) {
        self.text(s, f, rect(x, y, x + w, y + h), c, 1.0, Align::Left);
    }

    /// Etiqueta en mayúsculas con espaciado (estilo AeTint). Devuelve el ancho.
    #[allow(clippy::too_many_arguments)]
    pub fn caps(&self, s: &str, f: &Font, x: f32, y: f32, h: f32, c: Rgb, a: f32, sp: f32) -> f32 {
        let Some(l) = line(&s.to_uppercase(), f, sp, Some(&cg_color(c, a)), &[]) else { return 0.0 };
        self.put(&l, f, x, y, h);
        line_width(&l) as f32
    }

    /// Texto con las letras de `marks` (posiciones en chars) resaltadas.
    #[allow(clippy::too_many_arguments)]
    pub fn marked(&self, s: &str, f: &Font, x: f32, y: f32, w: f32, h: f32, c: Rgb, mark: Rgb, marks: &[usize]) {
        let (col, mk) = (cg_color(c, 1.0), cg_color(mark, 1.0));
        let marks: Vec<_> = marks.iter().map(|m| (*m, &*mk)).collect();
        if let Some(l) = line(s, f, 0.0, Some(&col), &marks).and_then(|l| fit(l, f, w, &col)) {
            self.put(&l, f, x, y, h);
        }
    }

    pub fn clip(&self, r: Rect) {
        CGContext::save_g_state(self.ctx());
        CGContext::clip_to_rect(self.ctx(), r.cg());
    }

    pub fn unclip(&self) {
        CGContext::restore_g_state(self.ctx());
    }

    /// Una imagen de AppKit en el lienzo.
    fn draw(&self, img: &NSImage, dst: Rect, a: f32) {
        let ns = NSGraphicsContext::graphicsContextWithCGContext_flipped(&self.rt.ctx, true);
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&ns));
        let whole = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } };
        unsafe { img.drawInRect_fromRect_operation_fraction_respectFlipped_hints(dst.cg(), whole, NSCompositingOperation::SourceOver, a as CGFloat, true, None) };
        NSGraphicsContext::restoreGraphicsState_class();
    }

    /// La silueta de una imagen, de un color: se dibuja en una capa aparte y se tiñe lo pintado.
    fn tinted(&self, img: &NSImage, dst: Rect, c: Rgb, a: f32) {
        let around = rect(dst.left - 1.0, dst.top - 1.0, dst.right + 1.0, dst.bottom + 1.0).cg();
        CGContext::save_g_state(self.ctx());
        CGContext::set_alpha(self.ctx(), a as CGFloat);
        unsafe { CGContext::begin_transparency_layer_with_rect(self.ctx(), around, None) };
        self.draw(img, dst, 1.0);
        CGContext::set_blend_mode(self.ctx(), CGBlendMode::SourceIn);
        self.fill_color(c, 1.0);
        CGContext::fill_rect(self.ctx(), around);
        CGContext::end_transparency_layer(self.ctx());
        CGContext::restore_g_state(self.ctx());
    }

    pub fn image(&self, img: &Image, dst: Rect, a: f32) {
        self.draw(&img.0, dst, a);
    }

    /// La silueta de la imagen, de un color.
    pub fn mask(&self, img: &Image, dst: Rect, c: Rgb, a: f32) {
        self.tinted(&img.0, dst, c, a);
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

/// Un logo: PNG o SVG (AppKit abre los dos).
#[derive(Clone)]
pub struct Image(Retained<NSImage>);

impl Image {
    pub fn load(_: &Canvas, p: &Path) -> Option<Image> {
        let img = NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(p.to_str()?))?;
        let s = img.size();
        (s.width > 0.0 && s.height > 0.0).then_some(Image(img))
    }

    pub fn size(&self) -> (f32, f32) {
        let s = self.0.size();
        (s.width as f32, s.height as f32)
    }
}
