//! macOS: las ventanas son paneles de AppKit en el hilo principal de AE (no pueden estar en otro).
//! Mientras la consola tiene el foco, sus teclas se recogen antes de que AE las vea.

use super::{Area, Msg, Pt, Which};
use crate::gfx::{Canvas, Gfx};
use crate::keys::{self, Mods};
use crate::theme::{Rgb, Theme};
use crate::ui;
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_core_foundation::{CGFloat, CGPoint, CGSize};
use objc2_core_graphics::CGColor;
use objc2_foundation::{NSArray, NSAttributedString, NSAttributedStringKey, NSBundle, NSObjectProtocol, NSPoint, NSRange, NSRangePointer, NSRect, NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer, NSUInteger};
use objc2_uniform_type_identifiers::UTType;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

/// Texto del menú que abre la carpeta de un preset.
pub const REVEAL: &str = "Show in Finder";

/// Un pánico no puede salir por el código de AppKit (cerraría AE): se apunta y se sigue.
fn guard<R>(f: impl FnOnce() -> R) -> Option<R> {
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => Some(r),
        Err(e) => {
            let msg = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
            crate::log(&format!("pánico en la interfaz: {msg}"));
            None
        }
    }
}

fn app() -> Option<(Retained<NSApplication>, MainThreadMarker)> {
    let mtm = MainThreadMarker::new()?;
    Some((NSApplication::sharedApplication(mtm), mtm))
}

// ---------------------------------------------------------------------------------------------
// Coordenadas: AppKit cuenta desde abajo de la pantalla principal; la interfaz, desde arriba.

fn primary_h(mtm: MainThreadMarker) -> CGFloat {
    NSScreen::screens(mtm).firstObject().map(|s| s.frame().size.height).unwrap_or(0.0)
}

fn to_area(r: NSRect, h: CGFloat) -> Area {
    let round = |v: CGFloat| v.round() as i32;
    Area { left: round(r.origin.x), top: round(h - r.origin.y - r.size.height), right: round(r.origin.x + r.size.width), bottom: round(h - r.origin.y) }
}

/// Un punto de la pantalla, dentro de la vista de la consola (los menús salen con su aspecto).
pub fn in_console(x: i32, y: i32) -> Option<(Retained<NSView>, NSPoint)> {
    let (_, v) = CONSOLE.parts()?;
    let a = CONSOLE.area();
    Some((v.into_super(), NSPoint { x: (x - a.left) as f64, y: (y - a.top) as f64 }))
}

// ---------------------------------------------------------------------------------------------
// Ventanas

define_class!(
    /// Panel sin marco que puede tener el teclado sin activar otra aplicación.
    #[unsafe(super(NSPanel, NSWindow, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AeConsolePanel"]
    struct Panel;

    impl Panel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            !self.ignoresMouseEvents()
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            false
        }

        #[unsafe(method(resignKeyWindow))]
        fn resign_key(&self) {
            let _: () = unsafe { msg_send![super(self), resignKeyWindow] };
            // AppKit está a medias de cambiar de ventana: se mira después, si sigue sin el foco
            DispatchQueue::main().exec_async(|| {
                if CONSOLE.parts().is_some_and(|(p, _)| p.isVisible() && !p.isKeyWindow()) {
                    guard(ui::on_inactive);
                }
            });
        }
    }

    unsafe impl NSObjectProtocol for Panel {}
);

struct ViewState {
    which: Which,
    /// hay un acento a medio escribir (´ antes de la a)
    marked: Cell<usize>,
}

define_class!(
    #[unsafe(super(NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AeConsoleView"]
    #[ivars = ViewState]
    struct View;

    impl View {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_moves_window(&self) -> bool {
            false
        }

        // el dibujo se pone entero en la capa (`Surface::end`), no con drawRect
        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }

        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            guard(|| ui::on_paint(self.ivars().which));
        }

        #[unsafe(method(viewDidChangeBackingProperties))]
        fn backing_changed(&self) {
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, e: &NSEvent) {
            let (x, y) = self.at(e);
            guard(|| ui::on_move(x, y));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, e: &NSEvent) {
            let (x, y) = self.at(e);
            guard(|| ui::on_move(x, y));
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, e: &NSEvent) {
            let (x, y) = self.at(e);
            guard(|| ui::on_move(x, y));
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _e: &NSEvent) {
            guard(ui::on_leave);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) {
            let (x, y) = self.at(e);
            let m = set_mods(e.modifierFlags());
            // Ctrl+clic es el clic derecho de siempre en Mac
            guard(|| if m.ctrl { ui::on_right_click(x, y) } else { ui::on_click(x, y, m.shift) });
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, e: &NSEvent) {
            let (x, y) = self.at(e);
            guard(|| ui::on_right_click(x, y));
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, e: &NSEvent) {
            // el trackpad da puntos (3 filas de 24 por muesca); una rueda, muescas
            let d = e.scrollingDeltaY() as f32;
            let d = if e.hasPreciseScrollingDeltas() { d / 72.0 } else { d };
            if d != 0.0 {
                guard(|| ui::on_wheel(d));
            }
        }

        // las teclas llegan por `on_key_event`; esto evita el pitido si alguna se escapa
        #[unsafe(method(keyDown:))]
        fn key_down(&self, _e: &NSEvent) {}

        #[unsafe(method(doCommandBySelector:))]
        fn do_command(&self, _s: Sel) {}
    }

    unsafe impl NSObjectProtocol for View {}

    // Escribir con el sistema de entrada de macOS: acentos (´ + a), Option+tecla, etc.
    unsafe impl NSTextInputClient for View {
        #[unsafe(method(insertText:replacementRange:))]
        unsafe fn insert_text(&self, s: &AnyObject, _r: NSRange) {
            self.ivars().marked.set(0);
            if let Some(t) = text_of(s) {
                guard(|| ui::on_text(&t));
            }
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        unsafe fn set_marked_text(&self, s: &AnyObject, _sel: NSRange, _r: NSRange) {
            self.ivars().marked.set(text_of(s).map(|t| t.encode_utf16().count()).unwrap_or(0));
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            self.ivars().marked.set(0);
        }

        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            self.ivars().marked.get() > 0
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            match self.ivars().marked.get() {
                0 => NOWHERE,
                n => NSRange { location: 0, length: n },
            }
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            NSRange { location: self.ivars().marked.get(), length: 0 }
        }

        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        unsafe fn substring(&self, _r: NSRange, _a: NSRangePointer) -> Option<Retained<NSAttributedString>> {
            None
        }

        #[unsafe(method_id(validAttributesForMarkedText))]
        fn valid_attributes(&self) -> Retained<NSArray<NSAttributedStringKey>> {
            NSArray::new()
        }

        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        unsafe fn first_rect(&self, _r: NSRange, _a: NSRangePointer) -> NSRect {
            // donde salen las ventanitas de acentos y emojis: bajo la barra de búsqueda
            let f = self.window().map(|w| w.frame()).unwrap_or_default();
            NSRect { origin: CGPoint { x: f.origin.x + 36.0, y: f.origin.y + f.size.height - 38.0 }, size: CGSize { width: 1.0, height: 20.0 } }
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index(&self, _p: NSPoint) -> NSUInteger {
            0
        }
    }
);

const NOWHERE: NSRange = NSRange { location: isize::MAX as usize, length: 0 };

/// El texto de un NSString o NSAttributedString.
fn text_of(o: &AnyObject) -> Option<String> {
    o.downcast_ref::<NSString>().map(|s| s.to_string()).or_else(|| o.downcast_ref::<NSAttributedString>().map(|s| s.string().to_string()))
}

impl View {
    fn at(&self, e: &NSEvent) -> (f32, f32) {
        set_mods(e.modifierFlags());
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        (p.x as f32, p.y as f32)
    }
}

struct Windows {
    console: (Retained<Panel>, Retained<View>),
    toast: (Retained<Panel>, Retained<View>),
}

thread_local! {
    static WINDOWS: RefCell<Option<Windows>> = const { RefCell::new(None) };
    static TIMERS: RefCell<HashMap<(Win, usize), Retained<NSTimer>>> = RefCell::new(HashMap::new());
    static MONITOR: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
    static MODS: Cell<Mods> = const { Cell::new(Mods { ctrl: false, shift: false, alt: false, cmd: false }) };
}

/// Una ventana de la interfaz (la consola o el aviso). Por defecto, ninguna.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Win(u8);

const CONSOLE: Win = Win(1);
const TOAST: Win = Win(2);

impl Win {
    pub fn is_none(&self) -> bool {
        self.0 == 0
    }

    fn parts(&self) -> Option<(Retained<Panel>, Retained<View>)> {
        WINDOWS.with(|w| {
            let w = w.borrow();
            let w = w.as_ref()?;
            match *self {
                CONSOLE => Some(w.console.clone()),
                TOAST => Some(w.toast.clone()),
                _ => None,
            }
        })
    }

    pub fn invalidate(&self) {
        if let Some((_, v)) = self.parts() {
            v.setNeedsDisplay(true);
        }
    }

    /// Temporizador periódico; volver a ponerlo reinicia la cuenta.
    pub fn timer(&self, id: usize, ms: u32) {
        self.kill_timer(id);
        let which = if *self == TOAST { Which::Toast } else { Which::Console };
        let tick = RcBlock::new(move |_: NonNull<NSTimer>| {
            guard(|| ui::on_timer(which, id));
        });
        unsafe {
            let t = NSTimer::timerWithTimeInterval_repeats_block(ms as f64 / 1000.0, true, &tick);
            // en los modos comunes sigue contando con un menú abierto
            NSRunLoop::mainRunLoop().addTimer_forMode(&t, NSRunLoopCommonModes);
            TIMERS.with(|m| m.borrow_mut().insert((*self, id), t));
        }
    }

    pub fn kill_timer(&self, id: usize) {
        if let Some(t) = TIMERS.with(|m| m.borrow_mut().remove(&(*self, id))) {
            t.invalidate();
        }
    }

    pub fn area(&self) -> Area {
        self.parts().map(|(p, _)| to_area(p.frame(), primary_h(p.mtm()))).unwrap_or_default()
    }

    pub fn place(&self, x: i32, y: i32, w: i32, h: i32) {
        let Some((p, v)) = self.parts() else { return };
        let old = p.frame().size;
        let r = NSRect { origin: CGPoint { x: x as f64, y: primary_h(p.mtm()) - y as f64 - h as f64 }, size: CGSize { width: w as f64, height: h as f64 } };
        p.setFrame_display(r, false);
        if (old.width, old.height) != (r.size.width, r.size.height) {
            v.setNeedsDisplay(true);
        }
    }

    /// Como `place`; los paneles ya están por encima de las ventanas de AE.
    pub fn place_top(&self, x: i32, y: i32, w: i32, h: i32) {
        self.place(x, y, w, h);
    }

    pub fn resize(&self, w: i32, h: i32) {
        let a = self.area();
        self.place(a.left, a.top, w, h);
    }

    pub fn move_to(&self, x: i32, y: i32) {
        let a = self.area();
        self.place(x, y, a.w(), a.h());
    }

    pub fn alpha(&self, a: u8) {
        if let Some((p, _)) = self.parts() {
            p.setAlphaValue(a as CGFloat / 255.0);
        }
    }

    pub fn show(&self) {
        self.focus();
    }

    /// Mostrar sin quitarle el foco a nadie.
    pub fn show_inactive(&self) {
        if let Some((p, _)) = self.parts() {
            p.orderFrontRegardless();
        }
    }

    pub fn hide(&self) {
        if let Some((p, _)) = self.parts() {
            p.orderOut(None);
        }
    }

    /// Al frente y con el teclado.
    pub fn focus(&self) {
        if let Some((p, v)) = self.parts() {
            p.makeKeyAndOrderFront(None);
            p.makeFirstResponder(Some(&v));
        }
    }

    /// Color del borde y modo oscuro o claro (lo usan los diálogos y la sombra).
    pub fn look(&self, t: &Theme) {
        let Some((p, v)) = self.parts() else { return };
        if let Some(l) = v.layer() {
            let Rgb(r, g, b) = t.surface0;
            l.setBorderColor(Some(&CGColor::new_srgb(r as CGFloat, g as CGFloat, b as CGFloat, 1.0)));
        }
        let name = unsafe { if t.base.luma() < 0.5 { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua } };
        p.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    }
}

fn make_window(mtm: MainThreadMarker, which: Which) -> (Retained<Panel>, Retained<View>) {
    let r = NSRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 10.0, height: 10.0 } };
    let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
    let p = Panel::alloc(mtm).set_ivars(());
    let p: Retained<Panel> = unsafe { msg_send![super(p), initWithContentRect: r, styleMask: style, backing: NSBackingStoreType::Buffered, defer: false] };
    unsafe { p.setReleasedWhenClosed(false) };
    p.setLevel(NSFloatingWindowLevel);
    p.setHidesOnDeactivate(false);
    p.setBecomesKeyOnlyIfNeeded(false);
    p.setCollectionBehavior(NSWindowCollectionBehavior::MoveToActiveSpace | NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::IgnoresCycle);
    p.setAnimationBehavior(NSWindowAnimationBehavior::None);
    p.setOpaque(false);
    p.setBackgroundColor(Some(&NSColor::clearColor()));
    p.setHasShadow(true);
    p.setMovable(false);

    let v = View::alloc(mtm).set_ivars(ViewState { which, marked: Cell::new(0) });
    let v: Retained<View> = unsafe { msg_send![super(v), initWithFrame: r] };
    v.setWantsLayer(true);
    v.setLayerContentsRedrawPolicy(NSViewLayerContentsRedrawPolicy::OnSetNeedsDisplay);
    // al cambiar de tamaño, lo ya dibujado no se estira
    v.setLayerContentsPlacement(NSViewLayerContentsPlacement::TopLeft);
    if let Some(l) = v.layer() {
        l.setCornerRadius(if which == Which::Console { 10.0 } else { 9.0 });
        l.setMasksToBounds(true);
        l.setBorderWidth(1.0);
    }
    match which {
        Which::Console => {
            p.setAcceptsMouseMovedEvents(true);
            let opts = NSTrackingAreaOptions::MouseMoved | NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveAlways | NSTrackingAreaOptions::InVisibleRect;
            let t = unsafe { NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), r, opts, Some(&v), None) };
            v.addTrackingArea(&t);
        }
        // los clics pasan a AE
        Which::Toast => p.setIgnoresMouseEvents(true),
    }
    p.setContentView(Some(&v));
    (p, v)
}

/// Donde se dibuja una ventana: una imagen que al acabar se pone en su capa.
#[derive(Default)]
pub struct Surface {
    canvas: Option<std::rc::Rc<Canvas>>,
    win: Win,
    /// cambió el tamaño: la sombra hay que recalcularla con el dibujo nuevo
    resized: bool,
}

impl Surface {
    pub fn reset(&mut self) {
        self.canvas = None;
    }

    /// Empieza a dibujar. El `bool` avisa de que las imágenes cargadas ya no valen (aquí, nunca).
    pub fn begin(&mut self, _g: &Gfx, w: Win, _dpi: f32) -> Option<(std::rc::Rc<Canvas>, bool)> {
        let (p, v) = w.parts()?;
        let size = v.bounds().size;
        let (cw, ch, scale) = (size.width as f32, size.height as f32, p.backingScaleFactor() as f32);
        if !self.canvas.as_ref().is_some_and(|c| c.fits(cw, ch, scale)) {
            self.canvas = Canvas::new(cw, ch, scale).map(std::rc::Rc::new);
            self.resized = true;
        }
        self.win = w;
        self.canvas.clone().map(|c| (c, false))
    }

    pub fn end(&mut self) {
        let Some((p, v)) = self.win.parts() else { return };
        let Some(img) = self.canvas.as_ref().and_then(|c| c.image()) else { return };
        if let Some(l) = v.layer() {
            l.setContentsScale(p.backingScaleFactor());
            unsafe { l.setContents(Some(img.as_ref())) };
        }
        if std::mem::take(&mut self.resized) {
            p.invalidateShadow();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Avisos y arranque

/// Avisa a la interfaz desde cualquier hilo; `Hide`, `Back` y `Quit` no la arrancan si no existía.
pub fn post(m: Msg) {
    if m == Msg::Quit && MainThreadMarker::new().is_some() {
        // AE se está cerrando: puede que no quede otra vuelta del bucle
        guard(|| handle(m));
        return;
    }
    DispatchQueue::main().exec_async(move || {
        guard(|| handle(m));
    });
}

fn handle(m: Msg) {
    let started = WINDOWS.with(|w| w.borrow().is_some());
    if !started {
        if !matches!(m, Msg::Show | Msg::Toast | Msg::Settings) {
            return;
        }
        let Some(mtm) = MainThreadMarker::new() else { return };
        let w = Windows { console: make_window(mtm, Which::Console), toast: make_window(mtm, Which::Toast) };
        WINDOWS.with(|x| *x.borrow_mut() = Some(w));
        ui::start(CONSOLE, TOAST);
    }
    ui::on_msg(m);
    if m == Msg::Quit {
        for (_, t) in TIMERS.with(|t| std::mem::take(&mut *t.borrow_mut())) {
            t.invalidate();
        }
        for w in [CONSOLE, TOAST] {
            w.hide();
        }
    }
}

/// Reintenta algo dentro de `ms` con un temporizador de la consola, aunque la interfaz esté ocupada.
pub fn retry(id: usize, ms: u32) {
    CONSOLE.timer(id, ms);
}

pub fn stop_retry(id: usize) {
    CONSOLE.kill_timer(id);
}

/// Nada que preparar en este hilo.
pub fn init_thread() {}

// ---------------------------------------------------------------------------------------------
// Pantalla, ratón y teclado

pub fn cursor() -> Pt {
    let Some(mtm) = MainThreadMarker::new() else { return Pt::default() };
    let p = NSEvent::mouseLocation();
    Pt { x: p.x.floor() as i32, y: (primary_h(mtm) - p.y).floor() as i32 }
}

/// Área de trabajo de la pantalla donde está el punto. Todo va en puntos: los dpi son siempre 96 y
/// de los píxeles se ocupa `Surface`.
pub fn monitor(p: Pt) -> (f32, Area) {
    let Some(mtm) = MainThreadMarker::new() else { return (96.0, Area::default()) };
    let h = primary_h(mtm);
    let screens = NSScreen::screens(mtm);
    let has = |s: &NSScreen| {
        let a = to_area(s.frame(), h);
        p.x >= a.left && p.x < a.right && p.y >= a.top && p.y < a.bottom
    };
    let s = screens.iter().find(|s| has(s)).or_else(|| NSScreen::mainScreen(mtm)).or_else(|| screens.firstObject());
    (96.0, s.map(|s| to_area(s.visibleFrame(), h)).unwrap_or_default())
}

/// Cada cuánto parpadea el cursor de texto.
pub fn caret_ms() -> u32 {
    530
}

fn set_mods(f: NSEventModifierFlags) -> Mods {
    let m = Mods {
        ctrl: f.contains(NSEventModifierFlags::Control),
        shift: f.contains(NSEventModifierFlags::Shift),
        alt: f.contains(NSEventModifierFlags::Option),
        cmd: f.contains(NSEventModifierFlags::Command),
    };
    MODS.with(|c| c.set(m));
    m
}

/// Los modificadores del último evento.
pub fn mods() -> Mods {
    MODS.with(|c| c.get())
}

/// Código virtual de Windows para una tecla. Las letras y los signos, por lo que escriben con el
/// teclado actual; el resto (y los teclados no latinos), por su posición.
fn vk_of(code: u16, ch: Option<char>) -> u16 {
    if !matches!(code, 65 | 67 | 69 | 71 | 75..=78 | 81..=92) {
        match ch {
            Some(c) if c.is_ascii_alphabetic() => return c.to_ascii_uppercase() as u16,
            Some(c) => {
                if let Some((_, vk)) = SIGNS.iter().find(|(s, _)| *s == c) {
                    return *vk;
                }
            }
            None => {}
        }
    }
    KEYCODES.iter().find(|(c, _)| *c == code).map(|(_, v)| *v).unwrap_or(0)
}

const SIGNS: &[(char, u16)] = &[(';', 0xBA), ('=', 0xBB), (',', keys::COMMA), ('-', 0xBD), ('.', 0xBE), ('/', 0xBF), ('`', 0xC0), ('[', 0xDB), ('\\', 0xDC), (']', 0xDD), ('\'', 0xDE)];

/// Teclas de un teclado Apple (kVK_*) → código virtual de Windows.
#[rustfmt::skip]
const KEYCODES: &[(u16, u16)] = &[
    (0, b'A' as u16), (1, b'S' as u16), (2, b'D' as u16), (3, b'F' as u16), (4, b'H' as u16), (5, b'G' as u16), (6, b'Z' as u16), (7, b'X' as u16),
    (8, b'C' as u16), (9, b'V' as u16), (11, b'B' as u16), (12, b'Q' as u16), (13, b'W' as u16), (14, b'E' as u16), (15, b'R' as u16), (16, b'Y' as u16),
    (17, b'T' as u16), (31, b'O' as u16), (32, b'U' as u16), (34, b'I' as u16), (35, b'P' as u16), (37, b'L' as u16), (38, b'J' as u16), (40, b'K' as u16),
    (45, b'N' as u16), (46, b'M' as u16),
    (18, b'1' as u16), (19, b'2' as u16), (20, b'3' as u16), (21, b'4' as u16), (23, b'5' as u16), (22, b'6' as u16), (26, b'7' as u16), (28, b'8' as u16),
    (25, b'9' as u16), (29, b'0' as u16),
    (24, 0xBB), (27, 0xBD), (30, 0xDD), (33, 0xDB), (39, 0xDE), (41, 0xBA), (42, 0xDC), (43, keys::COMMA), (44, 0xBF), (47, 0xBE), (50, 0xC0),
    (36, keys::RETURN), (76, keys::RETURN), (48, keys::TAB), (49, 0x20), (51, keys::BACK), (53, keys::ESCAPE), (117, keys::DELETE), (114, 0x2D),
    (115, keys::HOME), (119, keys::END), (116, keys::PRIOR), (121, keys::NEXT), (123, keys::LEFT), (124, keys::RIGHT), (125, keys::DOWN), (126, keys::UP), (110, keys::APPS),
    (122, 0x70), (120, 0x71), (99, 0x72), (118, 0x73), (96, 0x74), (97, 0x75), (98, 0x76), (100, 0x77), (101, 0x78), (109, 0x79), (103, 0x7A), (111, 0x7B),
    (105, 0x7C), (107, 0x7D), (113, 0x7E), (106, 0x7F), (64, 0x80), (79, 0x81), (80, 0x82), (90, 0x83),
    (82, 0x60), (83, 0x61), (84, 0x62), (85, 0x63), (86, 0x64), (87, 0x65), (88, 0x66), (89, 0x67), (91, 0x68), (92, 0x69),
];

/// Una tecla de cualquier ventana de AE, antes de que AE la vea. Devuelve si es nuestra.
fn on_key_event(e: &NSEvent) -> bool {
    let up = e.r#type() == NSEventType::KeyUp;
    let m = set_mods(e.modifierFlags());
    let ch = e.charactersIgnoringModifiers().and_then(|s| s.to_string().chars().next());
    let vk = vk_of(e.keyCode(), ch);
    if let Some((_, view)) = CONSOLE.parts().filter(|(p, _)| p.isKeyWindow()) {
        // Cmd+Q sigue siendo de AE; lo demás no debe disparar sus atajos
        if m.cmd && vk == b'Q' as u16 {
            return false;
        }
        // a medio acento, la tecla es del sistema de entrada (´ y luego a, Retroceso…)
        if !up && (view.ivars().marked.get() > 0 || !ui::on_key(vk)) {
            view.interpretKeyEvents(&NSArray::from_slice(&[e]));
        }
        return true;
    }
    // con un diálogo delante (nuestro o de AE) no hay atajos
    if ui::MODAL.load(std::sync::atomic::Ordering::Relaxed) || app().is_some_and(|(a, _)| a.modalWindow().is_some()) {
        return false;
    }
    vk != 0 && crate::on_ae_key(vk, m, up, !up && e.isARepeat())
}

/// Empieza a mirar las teclas de AE.
pub fn hook_keys() -> Result<(), String> {
    let block = RcBlock::new(|e: NonNull<NSEvent>| -> *mut NSEvent {
        if guard(|| on_key_event(unsafe { e.as_ref() })).unwrap_or(false) {
            std::ptr::null_mut()
        } else {
            e.as_ptr()
        }
    });
    let mask = NSEventMask::KeyDown | NSEventMask::KeyUp;
    let m = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) }.ok_or("no se pudieron vigilar las teclas")?;
    MONITOR.with(|x| *x.borrow_mut() = Some(m));
    Ok(())
}

pub fn unhook_keys() {
    if let Some(m) = MONITOR.with(|x| x.borrow_mut().take()) {
        unsafe { NSEvent::removeMonitor(&m) };
    }
}

pub fn clipboard_text() -> Option<String> {
    NSPasteboard::generalPasteboard().stringForType(unsafe { NSPasteboardTypeString }).map(|s| s.to_string())
}

// ---------------------------------------------------------------------------------------------
// After Effects

fn number(w: Option<Retained<NSWindow>>) -> isize {
    w.map(|w| w.windowNumber()).unwrap_or(0)
}

fn window(n: isize) -> Option<Retained<NSWindow>> {
    (n > 0).then(|| app()?.0.windowWithWindowNumber(n)).flatten().filter(|w| w.isVisible())
}

/// La ventana con el foco, para devolvérselo al cerrar la consola.
pub fn foreground() -> isize {
    app().map(|(a, _)| number(a.keyWindow())).unwrap_or(0)
}

/// La ventana principal de AE. Solo en su hilo principal.
pub fn main_window() -> isize {
    app().map(|(a, _)| number(a.mainWindow().or_else(|| a.keyWindow()))).unwrap_or(0)
}

/// Dónde está una ventana de AE, si sigue a la vista.
pub fn window_area(n: isize) -> Option<Area> {
    let w = window(n)?;
    Some(to_area(w.frame(), primary_h(w.mtm())))
}

/// Devuelve el foco a la primera ventana que siga existiendo.
pub fn give_focus(wins: [isize; 2]) {
    if let Some(w) = wins.into_iter().find_map(window) {
        w.makeKeyWindow();
    }
}

/// Con pedirle a AE sus idle hooks ya se despierta (`ae::wake_main_thread`).
pub fn wake_ae() {}

pub fn on_idle() {}

extern "C" {
    static mach_task_self_: u32;
    fn vm_read_overwrite(task: u32, addr: usize, size: usize, data: usize, out: *mut usize) -> c_int;
    fn dladdr(p: *const c_void, info: *mut DlInfo) -> c_int;
}

#[repr(C)]
struct DlInfo {
    file: *const c_char,
    base: *mut c_void,
    name: *const c_char,
    addr: *mut c_void,
}

/// El archivo (ejecutable o biblioteca) al que pertenece una dirección.
fn image_of(p: *const c_void) -> Option<PathBuf> {
    let mut i = DlInfo { file: std::ptr::null(), base: std::ptr::null_mut(), name: std::ptr::null(), addr: std::ptr::null_mut() };
    unsafe {
        if p.is_null() || dladdr(p, &mut i) == 0 || i.file.is_null() {
            return None;
        }
        Some(PathBuf::from(CStr::from_ptr(i.file).to_string_lossy().into_owned()))
    }
}

/// La memoria [p, p+len) existe y se puede leer: la copia el núcleo, que avisa en vez de fallar.
pub fn readable(p: *const u8, len: usize) -> bool {
    let mut buf = vec![0u8; len];
    let mut n = 0usize;
    !p.is_null() && unsafe { vm_read_overwrite(mach_task_self_, p as usize, len, buf.as_mut_ptr() as usize, &mut n) } == 0 && n == len
}

pub fn executable(p: *const u8) -> bool {
    image_of(p as *const c_void).is_some()
}

// ---------------------------------------------------------------------------------------------
// Carpetas

fn home() -> Option<PathBuf> {
    std::env::home_dir()
}

pub fn pictures() -> Option<PathBuf> {
    home().map(|h| h.join("Pictures"))
}

pub fn documents() -> Option<PathBuf> {
    home().map(|h| h.join("Documents"))
}

/// Los recursos del plugin: …/AeConsole.plugin/Contents/Resources.
pub fn resources() -> Option<PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| Some(image_of(resources as *const c_void)?.parent()?.parent()?.join("Resources"))).clone()
}

/// "26.5", de la aplicación en la que estamos.
pub fn app_version() -> Option<String> {
    let v = NSBundle::mainBundle().objectForInfoDictionaryKey(&NSString::from_str("CFBundleShortVersionString"))?;
    let v = v.downcast_ref::<NSString>()?.to_string();
    let mut p = v.split('.');
    Some(format!("{}.{}", p.next()?, p.next().unwrap_or("0")))
}

/// Carpeta de esta versión de AE, donde están Presets y Plug-ins: /Applications/Adobe After Effects 2026.
pub fn support_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let app = exe.ancestors().find(|p| p.extension().is_some_and(|x| x == "app"));
    app.unwrap_or(&exe).parent().map(|d| d.to_path_buf())
}

/// "2026", de …/Adobe After Effects 2026.
pub fn ae_year() -> Option<String> {
    support_dir()?.file_name()?.to_str()?.rsplit(' ').next().map(String::from)
}

/// Archivos que cambian con la versión o el idioma de AE.
pub fn ae_files(app: &Path) -> Vec<PathBuf> {
    let mut v = vec![app.join("AMT/application.xml")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(contents) = exe.parent().and_then(|d| d.parent()) {
            v.push(contents.join("Info.plist"));
            v.push(contents.join("Resources/AMT/application.xml"));
        }
        v.push(exe);
    }
    v
}

/// Carpetas con plugins: la de AE, la que trae dentro de la aplicación y la compartida con Premiere.
pub fn plugin_dirs(app: &Path) -> Vec<PathBuf> {
    let mut v = vec![app.join("Plug-ins"), PathBuf::from("/Library/Application Support/Adobe/Common/Plug-ins")];
    if let Some(contents) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.parent()?.to_path_buf())) {
        v.push(contents.join("Plug-ins"));
    }
    v
}

/// Abre una carpeta en el Finder.
pub fn open_path(p: &Path) {
    let _ = std::process::Command::new("/usr/bin/open").arg(p).spawn();
}

/// Enseña un archivo seleccionado en su carpeta.
pub fn reveal(path: &str) {
    let _ = std::process::Command::new("/usr/bin/open").arg("-R").arg(path).spawn();
}

// ---------------------------------------------------------------------------------------------
// Diálogos. `f` son pares (nombre, extensión).

/// Pregunta de sí o no con aspecto de advertencia. Intro cancela.
pub fn confirm(_owner: Win, title: &str, text: &str) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let a = NSAlert::new(mtm);
    a.setAlertStyle(NSAlertStyle::Warning);
    a.setMessageText(&NSString::from_str(title));
    a.setInformativeText(&NSString::from_str(text));
    a.addButtonWithTitle(&NSString::from_str("Cancel"));
    a.addButtonWithTitle(&NSString::from_str(title));
    a.runModal() == NSAlertSecondButtonReturn
}

fn types(f: &[(&str, &str)]) -> Retained<NSArray<UTType>> {
    let v: Vec<_> = f.iter().filter_map(|(_, x)| UTType::typeWithFilenameExtension(&NSString::from_str(x))).collect();
    NSArray::from_retained_slice(&v)
}

fn run(p: &NSSavePanel) -> Option<PathBuf> {
    if p.runModal() != NSModalResponseOK {
        return None;
    }
    p.URL()?.path().map(|s| PathBuf::from(s.to_string()))
}

pub fn save_dialog(_owner: Option<Win>, name: &str, f: &[(&str, &str)]) -> Option<PathBuf> {
    let p = NSSavePanel::savePanel(MainThreadMarker::new()?);
    p.setAllowedContentTypes(&types(f));
    p.setNameFieldStringValue(&NSString::from_str(name));
    p.setCanCreateDirectories(true);
    // con varios formatos, el nombre completo deja elegirlo escribiendo la extensión
    p.setExtensionHidden(false);
    run(&p)
}

pub fn open_dialog(_owner: Option<Win>, f: &[(&str, &str)]) -> Option<PathBuf> {
    let p = NSOpenPanel::openPanel(MainThreadMarker::new()?);
    p.setAllowedContentTypes(&types(f));
    run(&p)
}

pub fn folder_dialog(_owner: Option<Win>) -> Option<PathBuf> {
    let p = NSOpenPanel::openPanel(MainThreadMarker::new()?);
    p.setCanChooseFiles(false);
    p.setCanChooseDirectories(true);
    p.setCanCreateDirectories(true);
    run(&p)
}

/// Demo sin After Effects (la llama el programa de pruebas): "<png> <tema> <vista> [consulta]".
///
/// # Safety
/// `cmd` debe ser un texto C válido.
#[no_mangle]
pub unsafe extern "C" fn AeConsoleRenderDemo(cmd: *const c_char) {
    let line = CStr::from_ptr(cmd).to_string_lossy().into_owned();
    guard(|| ui::demo(&line));
}
