//! Ajustes (General, Apariencia, Alias, Atajos, Captura), al estilo de AeTint.
//! No tienen ventana propia: se dibujan dentro de la consola cuando está en modo ajustes
//! (hilo de la interfaz, modo inmediato con zonas de clic).

use crate::gfx::{inside, on, rect, Align, Gfx, Painter};
use crate::settings::{self, Settings};
use crate::theme::Theme;
use crate::ui::{self, gfx, resolve_theme, set_border, theme_list};
use crate::SHARED;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const W: f32 = 600.0;
pub const H: f32 = 490.0;
/// Temporizadores (en la ventana de la consola): aviso y animación de pestaña.
pub const TIMER_NOTE: usize = 11;
pub const TIMER_TAB: usize = 12;
const TITLE: f32 = 44.0;
const SIDE: f32 = 164.0;
const PADX: f32 = 24.0;
const ROWH: f32 = 50.0;
const LISTROW: f32 = 30.0;

const TABS: &[(&str, char)] = &[("General", '\u{E713}'), ("Appearance", '\u{E790}'), ("Favorites", '\u{E734}'), ("Aliases", '\u{E8AC}'), ("Shortcuts", '\u{E765}'), ("Frame export", '\u{E722}')];

#[derive(Clone, Copy, PartialEq)]
enum Rec {
    Open,
    Frame,
}

#[derive(Clone, PartialEq)]
enum Act {
    Tab(usize),
    Back,
    Close,
    Toggle(&'static str),
    Step(&'static str, i32),
    Record(Rec),
    ClearFrameKey,
    Theme(String),
    DelAlias(String),
    FavMove(usize, i32),
    FavDel(usize),
    DelShortcut(String),
    CaptureDefault(&'static str),
    CaptureRes(&'static str),
    Badges(&'static str),
    OpenVendors,
    ChangeFolder,
    OpenFolder,
    Import,
    Export,
    Reset,
}

struct SUi {
    hwnd: HWND,
    g: Rc<Gfx>,
    dpi: f32,
    tab: usize,
    st: Settings,
    theme: Theme,
    regions: Vec<(D2D_RECT_F, Act)>,
    mouse: (f32, f32),
    rec: Option<Rec>,
    scroll: f32,
    content_h: f32,
    note: Option<(String, bool)>,
    tab_anim: f32,
}

thread_local! {
    static SUI: RefCell<Option<SUi>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut SUi) -> R) -> Option<R> {
    SUI.with(|u| u.try_borrow_mut().ok().and_then(|mut u| u.as_mut().map(f)))
}

fn hwnd() -> Option<HWND> {
    with(|u| u.hwnd)
}

// ---------------------------------------------------------------------------------------------
// API (hilo de la interfaz; la consola llama a esto)

/// Entra en modo ajustes dentro de la ventana `hwnd` de la consola.
pub fn enter(hwnd: HWND, dpi: f32, tab: Option<usize>) {
    if with(|u| {
        u.hwnd = hwnd;
        u.dpi = dpi;
        if let Some(t) = tab {
            u.tab = t;
            u.tab_anim = t as f32;
        }
        u.reload();
    })
    .is_some()
    {
        return;
    }
    let st = SHARED.lock().unwrap().settings.clone();
    let theme = resolve_theme(&st.theme, &st);
    SUI.with(|u| *u.borrow_mut() = Some(SUi::new(hwnd, dpi, tab.unwrap_or(0), st, theme)));
}

pub fn leave() {
    SUI.with(|u| {
        if let Ok(mut u) = u.try_borrow_mut() {
            if let Some(x) = u.as_ref() {
                unsafe {
                    let _ = KillTimer(Some(x.hwnd), TIMER_NOTE);
                    let _ = KillTimer(Some(x.hwnd), TIMER_TAB);
                }
            }
            *u = None;
        }
    });
}

pub fn active() -> bool {
    with(|_| ()).is_some()
}

pub fn paint(rt: &ID2D1RenderTarget) {
    with(|u| u.paint_into(rt));
}

pub fn mouse_move(x: f32, y: f32) {
    with(|u| {
        u.mouse = (x, y);
        u.invalidate();
    });
}

pub fn mouse_leave() {
    mouse_move(-1.0, -1.0);
}

pub fn click(x: f32, y: f32) {
    match with(|u| u.act_at(x, y)).flatten() {
        Some(a) => perform(a),
        None => {
            with(|u| {
                if u.rec.take().is_some() {
                    u.invalidate();
                }
            });
        }
    }
}

pub fn wheel(d: f32) {
    with(|u| {
        let view = H - (TITLE + 66.0) - 8.0;
        let max = (u.content_h - view).max(0.0);
        u.scroll = (u.scroll - d / 120.0 * LISTROW * 2.0).clamp(0.0, max);
        u.invalidate();
    });
}

/// Tecla en modo ajustes; devuelve si la usó.
pub fn key(vk: u16) -> bool {
    if record_key(vk) {
        return true;
    }
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    match VIRTUAL_KEY(vk) {
        VK_ESCAPE | VK_BACK => perform(Act::Back),
        VK_TAB if down(VK_CONTROL) => {
            let t = with(|u| u.tab).unwrap_or(0);
            let n = TABS.len();
            perform(Act::Tab(if down(VK_SHIFT) { (t + n - 1) % n } else { (t + 1) % n }));
        }
        _ => return false,
    }
    true
}

pub fn timer(id: usize) {
    match id {
        TIMER_TAB => {
            let done = with(|u| {
                let d = u.tab as f32 - u.tab_anim;
                if d.abs() < 0.01 {
                    u.tab_anim = u.tab as f32;
                } else {
                    u.tab_anim += d * 0.35;
                }
                u.invalidate();
                d.abs() < 0.01
            })
            .unwrap_or(true);
            if done {
                with(|u| unsafe {
                    let _ = KillTimer(Some(u.hwnd), TIMER_TAB);
                });
            }
        }
        TIMER_NOTE => {
            with(|u| {
                unsafe {
                    let _ = KillTimer(Some(u.hwnd), TIMER_NOTE);
                }
                u.note = None;
                u.invalidate();
            });
        }
        _ => {}
    }
}

/// Mientras hay un diálogo abierto la consola no se cierra al perder el foco.
fn modal<R>(f: impl FnOnce() -> R) -> R {
    ui::MODAL.store(true, std::sync::atomic::Ordering::Relaxed);
    let r = f();
    ui::MODAL.store(false, std::sync::atomic::Ordering::Relaxed);
    if let Some(h) = hwnd() {
        unsafe {
            let _ = SetForegroundWindow(h);
        }
    }
    r
}

/// Los ajustes cambiaron desde la consola: volver a leerlos.
pub fn refresh() {
    with(|u| {
        u.reload();
        u.invalidate();
    });
}

impl SUi {
    fn new(hwnd: HWND, dpi: f32, tab: usize, st: Settings, theme: Theme) -> SUi {
        SUi {
            hwnd,
            g: gfx(),
            dpi,
            tab,
            st,
            theme,
            regions: vec![],
            mouse: (-1.0, -1.0),
            rec: None,
            scroll: 0.0,
            content_h: 0.0,
            note: None,
            tab_anim: tab as f32,
        }
    }

    fn reload(&mut self) {
        self.st = SHARED.lock().unwrap().settings.clone();
        self.theme = resolve_theme(&self.st.theme, &self.st);
        if !self.hwnd.0.is_null() {
            set_border(self.hwnd, &self.theme, 2);
        }
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Cambia los ajustes, los guarda y avisa al resto.
    fn change(&mut self, f: impl FnOnce(&mut Settings)) {
        {
            let mut sh = SHARED.lock().unwrap();
            f(&mut sh.settings);
            settings::save(&sh.settings);
            sh.settings_mtime = settings::mtime();
            crate::apply_bindings(&sh.settings);
            crate::rebuild_items(&mut sh);
        }
        self.reload();
        self.invalidate();
    }

    fn set_note(&mut self, m: impl Into<String>, err: bool) {
        self.note = Some((m.into(), err));
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_NOTE, 3000, None);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Acciones

fn perform(a: Act) {
    match a {
        Act::Tab(i) => {
            with(|u| {
                u.tab = i;
                u.scroll = 0.0;
                u.rec = None;
                unsafe {
                    SetTimer(Some(u.hwnd), TIMER_TAB, 8, None);
                }
            });
        }
        Act::Back => ui::settings_back(),
        Act::Close => ui::hide(),
        Act::Toggle(k) => {
            with(|u| {
                u.change(|s| match k {
                    "mouse" => s.open_at_mouse = !s.open_at_mouse,
                    "adj" => s.adjustment_layer_when_nothing_selected = !s.adjustment_layer_when_nothing_selected,
                    "obsolete" => s.show_obsolete = !s.show_obsolete,
                    "toast" => s.show_toast = !s.show_toast,
                    "native" => s.native_logo = !s.native_logo,
                    _ => {}
                })
            });
            if k == "obsolete" {
                crate::push_job(crate::Job::Reload);
            }
        }
        Act::Step(k, d) => {
            with(|u| {
                u.change(|s| match k {
                    "rows" => s.visible_rows = (s.visible_rows as i32 + d).clamp(4, 24) as usize,
                    "jpg" => s.jpg_quality = (s.jpg_quality as i32 + d * 5).clamp(40, 100) as u32,
                    _ => {}
                })
            });
        }
        Act::Record(r) => {
            with(|u| u.rec = if u.rec == Some(r) { None } else { Some(r) });
        }
        Act::ClearFrameKey => {
            with(|u| u.change(|s| s.frame_hotkey.clear()));
        }
        Act::Theme(id) => {
            with(|u| u.change(|s| s.theme = id.clone()));
        }
        Act::FavMove(i, d) => {
            with(|u| {
                u.change(|s| {
                    let j = i as i32 + d;
                    if j >= 0 && (j as usize) < s.favorites.len() && i < s.favorites.len() {
                        s.favorites.swap(i, j as usize);
                    }
                })
            });
        }
        Act::FavDel(i) => {
            with(|u| {
                u.change(|s| {
                    if i < s.favorites.len() {
                        s.favorites.remove(i);
                    }
                })
            });
        }
        Act::DelAlias(a) => {
            with(|u| u.change(|s| drop(s.aliases.remove(&a))));
        }
        Act::DelShortcut(c) => {
            with(|u| u.change(|s| drop(s.shortcuts.remove(&c))));
        }
        Act::CaptureDefault(m) => {
            with(|u| u.change(|s| s.capture_default = m.to_string()));
        }
        Act::CaptureRes(m) => {
            with(|u| u.change(|s| s.capture_resolution = m.to_string()));
        }
        Act::Badges(m) => {
            with(|u| u.change(|s| s.vendor_badges = m.to_string()));
        }
        Act::OpenVendors => {
            let d = crate::vendor::folder();
            let _ = std::fs::create_dir_all(&d);
            let fx = SHARED.lock().unwrap().effects.clone();
            crate::vendor::write_detected(&fx);
            let _ = std::process::Command::new("explorer").arg(&d).spawn();
        }
        Act::ChangeFolder => {
            if let Some(p) = modal(|| folder_dialog(hwnd())) {
                with(|u| u.change(|s| s.capture_folder = p.display().to_string()));
            }
        }
        Act::OpenFolder => crate::capture::open_folder(),
        Act::Export => {
            if let Some(p) = modal(|| save_dialog(hwnd(), "AeConsole settings.json", &[("Settings", "*.json")])) {
                let st = SHARED.lock().unwrap().settings.clone();
                let ok = serde_json::to_string_pretty(&st).ok().and_then(|j| std::fs::write(&p, j).ok()).is_some();
                with(|u| u.set_note(if ok { format!("Exported to {}", p.display()) } else { "Could not write the file".into() }, !ok));
            }
        }
        Act::Import => {
            if let Some(p) = modal(|| open_dialog(hwnd(), &[("Settings", "*.json")])) {
                match std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str::<Settings>(&t).ok()) {
                    Some(new) => {
                        with(|u| {
                            u.change(|s| *s = new);
                            u.set_note("Settings imported", false);
                        });
                    }
                    None => {
                        with(|u| u.set_note("That file is not an AeConsole settings file", true));
                    }
                }
            }
        }
        Act::Reset => {
            let yes = modal(|| unsafe {
                MessageBoxW(
                    hwnd(),
                    w!("Reset every AeConsole setting, alias, shortcut and favorite to the defaults?\n\nThis cannot be undone (export your settings first if you want a backup)."),
                    w!("Reset settings"),
                    MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                ) == IDYES
            });
            if yes {
                with(|u| {
                    u.change(|s| *s = Settings::default());
                    u.set_note("Settings reset", false);
                });
            }
        }
    }
    with(|u| u.invalidate());
}

fn record_key(vk: u16) -> bool {
    let Some(r) = with(|u| u.rec).flatten() else { return false };
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    let (ctrl, shift, alt) = (down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU));
    let mods = ctrl || shift || alt;
    match VIRTUAL_KEY(vk) {
        VK_ESCAPE if !mods => {
            with(|u| u.rec = None);
        }
        VK_BACK | VK_DELETE if !mods && r == Rec::Frame => {
            with(|u| {
                u.rec = None;
                u.change(|s| s.frame_hotkey.clear());
            });
        }
        VK_SHIFT | VK_CONTROL | VK_MENU | VK_LSHIFT | VK_RSHIFT | VK_LCONTROL | VK_RCONTROL | VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN => {}
        _ => {
            if settings::key_name(vk).is_none() {
                return true;
            }
            let combo = settings::format_hotkey(settings::Hotkey { ctrl, shift, alt, vk });
            let is_fkey = (0x70..=0x87).contains(&vk);
            if !mods && !is_fkey {
                with(|u| u.set_note("Use at least one of Ctrl, Shift or Alt (or an F key)", true));
                with(|u| u.invalidate());
                return true;
            }
            let other = with(|u| match r {
                Rec::Open => u.st.frame_hotkey.clone(),
                Rec::Frame => u.st.hotkey.clone(),
            })
            .unwrap_or_default();
            if settings::parse_hotkey(&other).map(crate::pack) == settings::parse_hotkey(&combo).map(crate::pack) {
                with(|u| u.set_note(format!("{combo} is already used by AeConsole"), true));
                with(|u| u.invalidate());
                return true;
            }
            with(|u| {
                u.rec = None;
                let c = combo.clone();
                u.change(|s| {
                    s.shortcuts.remove(&c);
                    match r {
                        Rec::Open => s.hotkey = c.clone(),
                        Rec::Frame => s.frame_hotkey = c.clone(),
                    }
                });
            });
        }
    }
    with(|u| u.invalidate());
    true
}

// ---------------------------------------------------------------------------------------------
// Dibujo

struct Ctx<'a> {
    p: Painter<'a>,
    t: Theme,
    mouse: (f32, f32),
    regions: Vec<(D2D_RECT_F, Act)>,
}

impl Ctx<'_> {
    fn hot(&self, r: &D2D_RECT_F) -> bool {
        inside(r, self.mouse.0, self.mouse.1)
    }

    fn region(&mut self, r: D2D_RECT_F, a: Act) {
        self.regions.push((r, a));
    }

    fn button(&mut self, r: D2D_RECT_F, label: &str, primary: bool, a: Act) {
        let hot = self.hot(&r);
        let t = &self.t;
        let f = &self.p.g.f;
        if primary {
            self.p.fill(r, 6.0, t.accent, if hot { 0.88 } else { 1.0 });
        } else {
            self.p.fill(r, 6.0, if hot { t.surface1 } else { t.surface0 }, 1.0);
        }
        let c = if primary { on(t.accent) } else { t.text };
        let w = self.p.g.width_sp(&label.to_uppercase(), &f.btn, 1.0);
        let x = (r.left + r.right - w) / 2.0;
        self.p.caps(label, &f.btn, x, r.top, r.bottom - r.top, c, 1.0, 1.0);
        self.region(r, a);
    }

    fn switch(&mut self, x: f32, y: f32, val: bool, a: Act) {
        let r = rect(x, y, x + 30.0, y + 18.0);
        let t = self.t.clone();
        if val {
            self.p.fill(r, 9.0, t.accent, 1.0);
            self.p.circle(x + 21.0, y + 9.0, 6.0, on(t.accent), 1.0);
        } else {
            self.p.fill(r, 9.0, t.surface1, 1.0);
            self.p.circle(x + 9.0, y + 9.0, 6.0, t.subtext, 1.0);
        }
        self.region(rect(x - 6.0, y - 6.0, x + 36.0, y + 24.0), a);
    }

    fn stepper(&mut self, right: f32, cy: f32, val: &str, k: &'static str) {
        let t = self.t.clone();
        let w = 96.0;
        let r = rect(right - w, cy - 14.0, right, cy + 14.0);
        self.p.fill(r, 6.0, t.mantle, 1.0);
        self.p.stroke(r, 6.0, t.surface0, 1.0, 1.0);
        let f = &self.p.g.f;
        for (i, (g, d)) in [("\u{E738}", -1), ("\u{E710}", 1)].into_iter().enumerate() {
            let br = if i == 0 { rect(r.left, r.top, r.left + 28.0, r.bottom) } else { rect(r.right - 28.0, r.top, r.right, r.bottom) };
            let hot = self.hot(&br);
            self.p.text(g, &f.icon_sm, br, if hot { t.accent } else { t.subtext }, 1.0, Align::Center);
            self.regions.push((br, Act::Step(k, d)));
        }
        self.p.text(val, &f.mono, r, t.text, 1.0, Align::Center);
    }

    fn keyfield(&mut self, r: D2D_RECT_F, value: &str, recording: bool, a: Act) {
        let t = self.t.clone();
        let f = &self.p.g.f;
        let hot = self.hot(&r);
        self.p.fill(r, 6.0, t.mantle, 1.0);
        self.p.stroke(r, 6.0, if recording { t.accent } else if hot { t.surface1 } else { t.surface0 }, 1.0, 1.0);
        let (txt, c, fm) = if recording {
            ("Press keys…", t.accent, &f.small_med)
        } else if value.is_empty() {
            ("Not set", t.overlay, &f.small)
        } else {
            (value, t.text, &f.mono)
        };
        self.p.text(txt, fm, r, c, 1.0, Align::Center);
        self.region(r, a);
    }

    /// Fila con título y descripción; devuelve el centro vertical para el control.
    fn row(&mut self, x: f32, right: f32, y: f32, title: &str, desc: &str, last: bool) -> f32 {
        let t = self.t.clone();
        let f = &self.p.g.f;
        let w = right - x - 150.0;
        if desc.is_empty() {
            self.p.text(title, &f.row_med, rect(x, y, x + w, y + ROWH), t.text, 1.0, Align::Left);
        } else {
            self.p.text(title, &f.row_med, rect(x, y + 8.0, x + w, y + 26.0), t.text, 1.0, Align::Left);
            self.p.text(desc, &f.small, rect(x, y + 25.0, x + w + 40.0, y + 41.0), t.overlay, 1.0, Align::Left);
        }
        if !last {
            self.p.line(x, y + ROWH - 0.5, right, y + ROWH - 0.5, t.surface0, 0.7, 1.0);
        }
        y + ROWH / 2.0
    }
}

impl SUi {
    fn paint_into(&mut self, rt: &ID2D1RenderTarget) {
        let g = self.g.clone();
        let f = &g.f;
        let t = self.theme.clone();
        let mut c = Ctx { p: Painter::new(rt, &g), t: t.clone(), mouse: self.mouse, regions: vec![] };
        c.p.clear(t.base);

        // ---- barra de título
        c.p.fill(rect(0.0, 0.0, W, TITLE), 0.0, t.mantle, 1.0);
        let br = rect(12.0, 10.0, 36.0, 34.0);
        let hot = c.hot(&br);
        if hot {
            c.p.fill(br, 6.0, t.surface0, 1.0);
        }
        c.p.text("\u{E72B}", &f.icon_sm, br, if hot { t.text } else { t.subtext }, 1.0, Align::Center);
        c.region(br, Act::Back);
        let w = c.p.caps("AeConsole", &f.cap_lg, 44.0, 0.0, TITLE, t.text, 1.0, 1.2);
        c.p.caps("Settings", &f.cap_lg, 44.0 + w + 8.0, 0.0, TITLE, t.overlay, 1.0, 1.2);
        let cr = rect(W - 40.0, 10.0, W - 14.0, 34.0);
        let hot = c.hot(&cr);
        if hot {
            c.p.fill(cr, 6.0, t.red, 0.85);
        }
        c.p.text("\u{E8BB}", &f.icon_sm, cr, if hot { on(t.red) } else { t.subtext }, 1.0, Align::Center);
        c.region(cr, Act::Close);

        // ---- barra lateral
        c.p.fill(rect(0.0, TITLE, SIDE, H), 0.0, t.mantle, 1.0);
        c.p.line(SIDE - 0.5, TITLE, SIDE - 0.5, H, t.surface0, 1.0, 1.0);
        c.p.line(0.0, TITLE - 0.5, W, TITLE - 0.5, t.surface0, 1.0, 1.0);
        let hy = TITLE + 12.0 + self.tab_anim * 34.0;
        c.p.fill(rect(10.0, hy, SIDE - 10.0, hy + 30.0), 6.0, t.accent, 0.16);
        for (i, (name, icon)) in TABS.iter().enumerate() {
            let y = TITLE + 12.0 + i as f32 * 34.0;
            let r = rect(10.0, y, SIDE - 10.0, y + 30.0);
            let sel = i == self.tab;
            let hot = c.hot(&r);
            if !sel && hot {
                c.p.fill(r, 6.0, t.surface0, 0.7);
            }
            let col = if sel { t.accent } else if hot { t.text } else { t.subtext };
            c.p.text(&icon.to_string(), &f.icon_sm, rect(r.left + 8.0, y, r.left + 28.0, y + 30.0), col, 1.0, Align::Center);
            c.p.text(name, if sel { &f.row_med } else { &f.row }, rect(r.left + 36.0, y, r.right, y + 30.0), if sel { t.text } else { col }, 1.0, Align::Left);
            c.region(r, Act::Tab(i));
        }
        c.p.text(concat!("v", env!("CARGO_PKG_VERSION")), &f.mono_sm, rect(20.0, H - 30.0, SIDE, H - 10.0), t.overlay, 0.7, Align::Left);

        // ---- contenido
        let x = SIDE + PADX;
        let right = W - PADX;
        let (title, desc) = match self.tab {
            0 => ("General", "How the console opens and behaves."),
            1 => ("Appearance", "Pick a theme. AeTint follows your AeTint palette and AE's brightness."),
            2 => ("Favorites", "Shown first when the console opens. Add one in the console with Ctrl+F."),
            3 => ("Aliases", "Jump straight to an item. Add one in the console with Ctrl+Enter."),
            4 => ("Shortcuts", "Apply an item without opening the console. Add one with Ctrl+K."),
            _ => ("Frame export", "Export the current comp frame with the camera button or a key."),
        };
        c.p.caps(title, &f.cap_lg, x, TITLE + 18.0, 18.0, t.text, 1.0, 1.2);
        c.p.text(desc, &f.small, rect(x, TITLE + 38.0, right, TITLE + 54.0), t.overlay, 1.0, Align::Left);
        let top = TITLE + 66.0;
        let st = self.st.clone();
        match self.tab {
            0 => {
                let mut y = top;
                let cy = c.row(x, right, y, "Open console", "Shortcut inside After Effects", false);
                c.keyfield(rect(right - 130.0, cy - 14.0, right, cy + 14.0), &st.hotkey, self.rec == Some(Rec::Open), Act::Record(Rec::Open));
                y += ROWH;
                let cy = c.row(x, right, y, "Open at the mouse", "Off: centered over the AE window", false);
                c.switch(right - 30.0, cy - 9.0, st.open_at_mouse, Act::Toggle("mouse"));
                y += ROWH;
                let cy = c.row(x, right, y, "Adjustment layer if nothing is selected", "Otherwise effects need a selected layer", false);
                c.switch(right - 30.0, cy - 9.0, st.adjustment_layer_when_nothing_selected, Act::Toggle("adj"));
                y += ROWH;
                let cy = c.row(x, right, y, "Show obsolete effects", "Includes the Obsolete category", false);
                c.switch(right - 30.0, cy - 9.0, st.show_obsolete, Act::Toggle("obsolete"));
                y += ROWH;
                let cy = c.row(x, right, y, "Confirmation popup", "Shown by the cursor after applying", false);
                c.switch(right - 30.0, cy - 9.0, st.show_toast, Act::Toggle("toast"));
                y += ROWH;
                let cy = c.row(x, right, y, "Visible rows", "Height of the result list", false);
                c.stepper(right, cy, &st.visible_rows.to_string(), "rows");
                y += ROWH;
                let cy = c.row(x, right, y, "Settings file", "", true);
                let bw = 72.0;
                c.button(rect(right - bw, cy - 14.0, right, cy + 14.0), "Reset", false, Act::Reset);
                c.button(rect(right - bw * 2.0 - 6.0, cy - 14.0, right - bw - 6.0, cy + 14.0), "Export", false, Act::Export);
                c.button(rect(right - bw * 3.0 - 12.0, cy - 14.0, right - bw * 2.0 - 12.0, cy + 14.0), "Import", false, Act::Import);
            }
            1 => {
                let cy = c.row(x, right, top - 8.0, "Vendor badges", "Third-party effects", false);
                let opts = [("off", "Off"), ("letters", "Letters"), ("logos", "Logos")];
                let sw = 72.0;
                let sr = rect(right - 64.0 - sw * 3.0 - 4.0, cy - 14.0, right - 64.0, cy + 14.0);
                c.p.fill(sr, 7.0, t.mantle, 1.0);
                c.p.stroke(sr, 7.0, t.surface0, 1.0, 1.0);
                for (i, (id, label)) in opts.iter().enumerate() {
                    let r = rect(sr.left + 2.0 + i as f32 * sw, sr.top + 2.0, sr.left + 2.0 + (i + 1) as f32 * sw, sr.bottom - 2.0);
                    let sel = st.vendor_badges == *id;
                    if sel {
                        c.p.fill(r, 5.0, t.accent, 1.0);
                    } else if c.hot(&r) {
                        c.p.fill(r, 5.0, t.surface0, 1.0);
                    }
                    let w = g.width_sp(&label.to_uppercase(), &f.btn, 1.0);
                    c.p.caps(label, &f.btn, (r.left + r.right - w) / 2.0, r.top, r.bottom - r.top, if sel { on(t.accent) } else { t.subtext }, 1.0, 1.0);
                    c.region(r, Act::Badges(id));
                }
                c.button(rect(right - 56.0, cy - 14.0, right, cy + 14.0), "Folder", false, Act::OpenVendors);
                let cy = c.row(x, right, top - 8.0 + ROWH, "After Effects logo", "On effects that come with AE", false);
                c.switch(right - 30.0, cy - 9.0, st.native_logo, Act::Toggle("native"));
                let top = top + ROWH * 2.0;
                let themes = theme_list(&st);
                let cols = 3;
                let gap = 10.0;
                let cw = (right - x - gap * (cols as f32 - 1.0)) / cols as f32;
                let ch = 58.0;
                c.p.clip(rect(SIDE + 1.0, top - 4.0, W, H));
                for (i, (id, name)) in themes.iter().enumerate() {
                    let th = resolve_theme(id, &st);
                    let cx = x + (i % cols) as f32 * (cw + gap);
                    let cy = top + (i / cols) as f32 * (ch + gap) - self.scroll;
                    let r = rect(cx, cy, cx + cw, cy + ch);
                    let sel = *id == st.theme;
                    c.p.fill(r, 8.0, th.base, 1.0);
                    c.p.fill(rect(cx, cy + ch - 24.0, cx + cw, cy + ch), 8.0, th.mantle, 1.0);
                    c.p.fill(rect(cx, cy + ch - 24.0, cx + cw, cy + ch - 12.0), 0.0, th.mantle, 1.0);
                    for (k, sw) in [th.accent, th.green, th.peach, th.yellow, th.red].iter().enumerate() {
                        c.p.circle(cx + 14.0 + k as f32 * 13.0, cy + 17.0, 5.0, *sw, 1.0);
                    }
                    c.p.fill(rect(cx + cw - 46.0, cy + 12.0, cx + cw - 12.0, cy + 15.0), 1.5, th.text, 0.85);
                    c.p.fill(rect(cx + cw - 46.0, cy + 19.0, cx + cw - 24.0, cy + 22.0), 1.5, th.overlay, 0.85);
                    let label = if id == crate::theme::AETINT_ID { "AeTint (live)" } else { name.as_str() };
                    c.p.text(label, &f.small_med, rect(cx + 10.0, cy + ch - 24.0, cx + cw - 22.0, cy + ch), th.text, 1.0, Align::Left);
                    c.p.stroke(r, 8.0, if sel { t.accent } else if c.hot(&r) { t.surface1 } else { th.surface0 }, 1.0, if sel { 2.0 } else { 1.0 });
                    if sel {
                        c.p.text("\u{E73E}", &f.icon_sm, rect(cx + cw - 24.0, cy + ch - 24.0, cx + cw - 6.0, cy + ch), th.accent, 1.0, Align::Center);
                    }
                    c.region(r, Act::Theme(id.clone()));
                }
                c.p.unclip();
                self.content_h = ((themes.len() + cols - 1) / cols) as f32 * (ch + gap);
            }
            2 => {
                let items = SHARED.lock().unwrap().items.clone();
                if st.favorites.is_empty() {
                    c.p.text("No favorites yet. Select an item in the console and press Ctrl+F.", &f.row, rect(x, top, right, top + 40.0), t.overlay, 1.0, Align::Left);
                }
                let view = rect(SIDE + 1.0, top - 2.0, W, H - 8.0);
                c.p.clip(view);
                let n = st.favorites.len();
                for (i, k) in st.favorites.iter().enumerate() {
                    let y = top + i as f32 * LISTROW - self.scroll;
                    if y + LISTROW < view.top || y > view.bottom {
                        continue;
                    }
                    let it = items.iter().find(|it| &it.key == k);
                    let name = it.map(|i| i.name.clone()).unwrap_or_else(|| k.split_once(':').map(|x| x.1).unwrap_or(k).to_string());
                    let detail = it.map(|i| i.detail.clone()).unwrap_or_else(|| "Not found".into());
                    let r = rect(x - 8.0, y, right + 8.0, y + LISTROW);
                    let hot = c.hot(&r) && inside(&view, c.mouse.0, c.mouse.1);
                    if hot {
                        c.p.fill(r, 6.0, t.surface0, 0.6);
                    }
                    let (glyph, col) = if k.starts_with("preset:") {
                        ("\u{E8F1}", t.green)
                    } else if k.starts_with("cmd:") {
                        ("\u{E713}", t.peach)
                    } else {
                        ("\u{E735}", t.yellow)
                    };
                    c.p.text(&format!("{}", i + 1), &f.mono_sm, rect(x - 4.0, y, x + 14.0, y + LISTROW), t.overlay, 0.7, Align::Center);
                    c.p.text(glyph, &f.icon_sm, rect(x + 18.0, y, x + 36.0, y + LISTROW), col, 1.0, Align::Center);
                    c.p.text(&name, &f.row, rect(x + 44.0, y, right - 170.0, y + LISTROW), if it.is_some() { t.text } else { t.overlay }, 1.0, Align::Left);
                    let btns = [("\u{E70E}", Act::FavMove(i, -1), i > 0), ("\u{E70D}", Act::FavMove(i, 1), i + 1 < n), ("\u{E711}", Act::FavDel(i), true)];
                    let bx0 = right - 24.0 * 3.0 - 4.0;
                    let dw = g.width(&detail, &f.small).min(150.0);
                    if !hot {
                        c.p.text(&detail, &f.small, rect(right - dw, y, right, y + LISTROW), t.overlay, 1.0, Align::Right);
                    } else {
                        c.p.text(&detail, &f.small, rect(bx0 - 8.0 - dw, y, bx0 - 8.0, y + LISTROW), t.overlay, 1.0, Align::Right);
                    }
                    for (bi, (gl, act, en)) in btns.into_iter().enumerate() {
                        let br = rect(bx0 + bi as f32 * 26.0, y + 4.0, bx0 + bi as f32 * 26.0 + 24.0, y + LISTROW - 4.0);
                        if !hot || !en {
                            continue;
                        }
                        let bhot = c.hot(&br);
                        let del = bi == 2;
                        if bhot {
                            c.p.fill(br, 5.0, if del { t.red } else { t.surface1 }, if del { 0.18 } else { 1.0 });
                        }
                        c.p.text(gl, &f.icon_sm, br, if bhot && del { t.red } else if bhot { t.text } else { t.subtext }, 1.0, Align::Center);
                        c.region(br, act);
                    }
                }
                c.p.unclip();
                self.content_h = n as f32 * LISTROW;
            }
            3 | 4 => {
                let items = SHARED.lock().unwrap().items.clone();
                let name_of = |k: &str| items.iter().find(|i| i.key == k).map(|i| i.name.clone()).unwrap_or_else(|| k.split_once(':').map(|x| x.1).unwrap_or(k).to_string());
                let rows: Vec<(String, String, Act)> = if self.tab == 3 {
                    st.aliases.iter().map(|(a, k)| (a.clone(), name_of(k), Act::DelAlias(a.clone()))).collect()
                } else {
                    st.shortcuts.iter().map(|(cb, k)| (cb.clone(), name_of(k), Act::DelShortcut(cb.clone()))).collect()
                };
                if rows.is_empty() {
                    let msg = if self.tab == 3 { "No aliases yet." } else { "No shortcuts yet." };
                    c.p.text(msg, &f.row, rect(x, top, right, top + 40.0), t.overlay, 1.0, Align::Left);
                }
                let view = rect(SIDE + 1.0, top - 2.0, W, H - 8.0);
                c.p.clip(view);
                let chipw = if self.tab == 3 { 56.0 } else { 120.0 };
                for (i, (k, name, act)) in rows.into_iter().enumerate() {
                    let y = top + i as f32 * LISTROW - self.scroll;
                    if y + LISTROW < view.top || y > view.bottom {
                        continue;
                    }
                    let r = rect(x - 8.0, y, right + 8.0, y + LISTROW);
                    let hot = c.hot(&r) && inside(&view, c.mouse.0, c.mouse.1);
                    if hot {
                        c.p.fill(r, 6.0, t.surface0, 0.6);
                    }
                    let kw = (g.width(&k, &f.mono_sm) + 12.0).min(chipw);
                    c.p.fill(rect(x, y + 6.0, x + kw, y + LISTROW - 6.0), 4.0, t.surface0, 1.0);
                    c.p.text(&k, &f.mono_sm, rect(x, y, x + kw, y + LISTROW), t.text, 1.0, Align::Center);
                    c.p.text("\u{E72A}", &f.icon_sm, rect(x + chipw + 6.0, y, x + chipw + 24.0, y + LISTROW), t.overlay, 1.0, Align::Center);
                    c.p.text(&name, &f.row, rect(x + chipw + 32.0, y, right - 30.0, y + LISTROW), t.text, 1.0, Align::Left);
                    let dr = rect(right - 24.0, y + 4.0, right, y + LISTROW - 4.0);
                    let dhot = c.hot(&dr);
                    if hot || dhot {
                        if dhot {
                            c.p.fill(dr, 5.0, t.red, 0.18);
                        }
                        c.p.text("\u{E711}", &f.icon_sm, dr, if dhot { t.red } else { t.subtext }, 1.0, Align::Center);
                    }
                    c.region(dr, act);
                }
                c.p.unclip();
                self.content_h = if self.tab == 3 { st.aliases.len() } else { st.shortcuts.len() } as f32 * LISTROW;
            }
            _ => {
                let mut y = top;
                let cy = c.row(x, right, y, "Camera button / shortcut", "What a quick export does", false);
                let opts = [("png", "PNG"), ("jpg", "JPG"), ("clipboard", "Copy")];
                let sw = 54.0;
                let sr = rect(right - sw * 3.0 - 4.0, cy - 14.0, right, cy + 14.0);
                c.p.fill(sr, 7.0, t.mantle, 1.0);
                c.p.stroke(sr, 7.0, t.surface0, 1.0, 1.0);
                for (i, (id, label)) in opts.iter().enumerate() {
                    let r = rect(sr.left + 2.0 + i as f32 * sw, sr.top + 2.0, sr.left + 2.0 + (i + 1) as f32 * sw, sr.bottom - 2.0);
                    let sel = st.capture_default == *id;
                    if sel {
                        c.p.fill(r, 5.0, t.accent, 1.0);
                    } else if c.hot(&r) {
                        c.p.fill(r, 5.0, t.surface0, 1.0);
                    }
                    let w = g.width_sp(label, &f.btn, 1.0);
                    c.p.caps(label, &f.btn, (r.left + r.right - w) / 2.0, r.top, r.bottom - r.top, if sel { on(t.accent) } else { t.subtext }, 1.0, 1.0);
                    c.region(r, Act::CaptureDefault(id));
                }
                y += ROWH;
                let cy = c.row(x, right, y, "Resolution", "Comp: the comp's Full, Half, Third… setting", false);
                let opts = [("comp", "Comp"), ("full", "Full")];
                let sw = 64.0;
                let sr = rect(right - sw * 2.0 - 4.0, cy - 14.0, right, cy + 14.0);
                c.p.fill(sr, 7.0, t.mantle, 1.0);
                c.p.stroke(sr, 7.0, t.surface0, 1.0, 1.0);
                for (i, (id, label)) in opts.iter().enumerate() {
                    let r = rect(sr.left + 2.0 + i as f32 * sw, sr.top + 2.0, sr.left + 2.0 + (i + 1) as f32 * sw, sr.bottom - 2.0);
                    let sel = st.capture_resolution == *id || (*id == "comp" && st.capture_resolution != "full");
                    if sel {
                        c.p.fill(r, 5.0, t.accent, 1.0);
                    } else if c.hot(&r) {
                        c.p.fill(r, 5.0, t.surface0, 1.0);
                    }
                    let w = g.width_sp(label, &f.btn, 1.0);
                    c.p.caps(label, &f.btn, (r.left + r.right - w) / 2.0, r.top, r.bottom - r.top, if sel { on(t.accent) } else { t.subtext }, 1.0, 1.0);
                    c.region(r, Act::CaptureRes(id));
                }
                y += ROWH;
                let cy = c.row(x, right, y, "Quick export shortcut", "Works without opening the console", false);
                let kr = rect(right - 160.0, cy - 14.0, right - 30.0, cy + 14.0);
                c.keyfield(kr, &st.frame_hotkey, self.rec == Some(Rec::Frame), Act::Record(Rec::Frame));
                if !st.frame_hotkey.is_empty() {
                    let xr = rect(right - 24.0, cy - 12.0, right, cy + 12.0);
                    let hot = c.hot(&xr);
                    c.p.text("\u{E711}", &f.icon_sm, xr, if hot { t.red } else { t.overlay }, 1.0, Align::Center);
                    c.region(xr, Act::ClearFrameKey);
                }
                y += ROWH;
                let folder = crate::capture::folder().display().to_string();
                let cy = c.row(x, right, y, "Save location", "", false);
                c.p.fill(rect(x, y + ROWH - 1.0, right, y + ROWH), 0.0, t.base, 1.0);
                let _ = cy;
                y += ROWH - 10.0;
                let pr = rect(x, y, right - 160.0, y + 28.0);
                c.p.fill(pr, 6.0, t.mantle, 1.0);
                c.p.stroke(pr, 6.0, t.surface0, 1.0, 1.0);
                c.p.text(&folder, &f.small, rect(pr.left + 10.0, pr.top, pr.right - 8.0, pr.bottom), t.subtext, 1.0, Align::Left);
                c.button(rect(right - 152.0, y, right - 76.0, y + 28.0), "Change", false, Act::ChangeFolder);
                c.button(rect(right - 70.0, y, right, y + 28.0), "Open", true, Act::OpenFolder);
                y += 28.0 + 10.0;
                c.p.line(x, y - 0.5, right, y - 0.5, t.surface0, 0.7, 1.0);
                let cy = c.row(x, right, y, "JPG quality", "", true);
                c.stepper(right, cy, &st.jpg_quality.to_string(), "jpg");
            }
        }

        // ---- aviso
        if let Some((m, err)) = &self.note {
            let w = g.width(m, &f.small_med) + 28.0;
            let r = rect((SIDE + W - w) / 2.0, H - 42.0, (SIDE + W + w) / 2.0, H - 14.0);
            c.p.fill(r, 7.0, t.mantle, 1.0);
            c.p.stroke(r, 7.0, if *err { t.red } else { t.surface1 }, 1.0, 1.0);
            c.p.text(m, &f.small_med, r, if *err { t.red } else { t.text }, 1.0, Align::Center);
        }
        self.regions = c.regions;
    }

    fn act_at(&self, x: f32, y: f32) -> Option<Act> {
        self.regions.iter().rev().find(|(r, _)| inside(r, x, y)).map(|(_, a)| a.clone())
    }
}

// ---------------------------------------------------------------------------------------------
// Diálogos de archivos (hilo de la interfaz, COM STA)

fn filters(f: &[(&str, &str)]) -> (Vec<HSTRING>, Vec<COMDLG_FILTERSPEC>) {
    let hs: Vec<HSTRING> = f.iter().flat_map(|(a, b)| [HSTRING::from(*a), HSTRING::from(*b)]).collect();
    let specs = hs.chunks(2).map(|c| COMDLG_FILTERSPEC { pszName: PCWSTR(c[0].as_ptr()), pszSpec: PCWSTR(c[1].as_ptr()) }).collect();
    (hs, specs)
}

unsafe fn result_path(item: IShellItem) -> Option<PathBuf> {
    let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as *const _));
    s.map(PathBuf::from)
}

pub fn save_dialog(owner: Option<HWND>, name: &str, f: &[(&str, &str)]) -> Option<PathBuf> {
    unsafe {
        let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let (_keep, specs) = filters(f);
        let _ = d.SetFileTypes(&specs);
        let ext = f.first().map(|x| x.1.trim_start_matches("*.")).unwrap_or("");
        let _ = d.SetDefaultExtension(&HSTRING::from(ext));
        let _ = d.SetFileName(&HSTRING::from(name));
        let _ = d.SetOptions(d.GetOptions().unwrap_or_default() | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM);
        d.Show(owner).ok()?;
        result_path(d.GetResult().ok()?)
    }
}

pub fn open_dialog(owner: Option<HWND>, f: &[(&str, &str)]) -> Option<PathBuf> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let (_keep, specs) = filters(f);
        let _ = d.SetFileTypes(&specs);
        let _ = d.SetOptions(d.GetOptions().unwrap_or_default() | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM);
        d.Show(owner).ok()?;
        result_path(d.GetResult().ok()?)
    }
}

pub fn folder_dialog(owner: Option<HWND>) -> Option<PathBuf> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = d.SetOptions(d.GetOptions().unwrap_or_default() | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
        d.Show(owner).ok()?;
        result_path(d.GetResult().ok()?)
    }
}

// ---------------------------------------------------------------------------------------------

pub fn demo(out: &str, tab: &str) {
    let tab = TABS.iter().position(|(n, _)| n.to_lowercase().starts_with(&tab.to_lowercase())).unwrap_or(0);
    let st = SHARED.lock().unwrap().settings.clone();
    let theme = resolve_theme(&st.theme, &st);
    let mut u = SUi::new(HWND::default(), 192.0, tab, st, theme);
    let g = u.g.clone();
    ui::save_png(|rt| u.paint_into(rt), &g, W, H, 192.0, out);
}
