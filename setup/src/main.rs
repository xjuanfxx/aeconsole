//! Instalador de AeConsole con la misma estética que el plugin: copia el plugin a cada After Effects,
//! los logos de fabricante a %APPDATA%\AeConsole\vendors y, si se pide, aparta FXConsole. También desinstala.
#![windows_subsystem = "windows"]
#![allow(dead_code)]

#[path = "../../src/gfx.rs"]
mod gfx;
#[path = "../../src/theme.rs"]
mod theme;
#[path = "../../src/vendor.rs"]
mod vendor;

/// Lo que los módulos compartidos esperan del plugin.
mod settings {
    pub fn dir() -> std::path::PathBuf {
        std::env::temp_dir().join("AeConsoleSetup")
    }
}
fn log(_: &str) {}

use gfx::{inside, on, rect, Align, Gfx, Painter};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use theme::Theme;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

include!(concat!(env!("OUT_DIR"), "/payload.rs"));

const VERSION: &str = env!("CARGO_PKG_VERSION");
const W: f32 = 500.0;
const H: f32 = 450.0;
const TITLE: f32 = 44.0;
const PAD: f32 = 28.0;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_ANIM: usize = 1;
const TIMER_POLL: usize = 2;

// ---------------------------------------------------------------------------------------------
// Datos del sistema

struct Ae {
    ver: String,
    plug: PathBuf,
}

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

fn find_ae() -> Vec<Ae> {
    let pf = std::env::var("ProgramW6432").or_else(|_| std::env::var("ProgramFiles")).unwrap_or_else(|_| r"C:\Program Files".into());
    let mut v: Vec<Ae> = fs::read_dir(Path::new(&pf).join("Adobe"))
        .map(|d| {
            d.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    let ver = name.strip_prefix("Adobe After Effects ")?.to_string();
                    let plug = e.path().join("Support Files").join("Plug-ins");
                    plug.is_dir().then_some(Ae { ver, plug })
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| a.ver.cmp(&b.ver));
    v
}

fn find_named(dir: &Path, name: &str, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 {
                find_named(&p, name, depth - 1, out);
            }
        } else if e.file_name().to_string_lossy().eq_ignore_ascii_case(name) {
            out.push(p);
        }
    }
}

fn ae_running() -> bool {
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let n = String::from_utf16_lossy(&e.szExeFile[..e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0)]);
                if n.eq_ignore_ascii_case("AfterFX.exe") {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(d) = to.parent() {
        fs::create_dir_all(d)?;
    }
    if fs::rename(from, to).is_err() {
        fs::copy(from, to)?;
        fs::remove_file(from)?;
    }
    Ok(())
}

/// Ajustes que ya tenga el usuario: tema y atajo para abrir.
fn user_prefs(appdata: &Path) -> (String, String) {
    let v: serde_json::Value = fs::read_to_string(appdata.join("AeConsole").join("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let t = v.get("theme").and_then(|x| x.as_str()).unwrap_or("catppuccin-mocha").to_string();
    let h = v.get("hotkey").and_then(|x| x.as_str()).unwrap_or("Ctrl+Space").to_string();
    (t, h)
}

fn resolve_theme(id: &str) -> Theme {
    if id == theme::AETINT_ID {
        if let Some(t) = theme::aetint() {
            return t;
        }
    }
    let all = theme::builtin();
    all.iter().find(|t| t.id == id).cloned().unwrap_or_else(|| all[0].clone())
}

// ---------------------------------------------------------------------------------------------
// Trabajo (en otro hilo, para que la barra de progreso se anime)

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Install,
    Uninstall,
}

#[derive(Default)]
struct Progress {
    done: f32,
    step: String,
    log: Vec<(bool, String)>,
    finished: bool,
}

struct Plan {
    action: Action,
    aes: Vec<(String, PathBuf)>,
    fx: Vec<PathBuf>,
    disable_fx: bool,
    backup: PathBuf,
    vendors: PathBuf,
}

fn run(plan: Plan, prog: Arc<Mutex<Progress>>) {
    let mut steps: Vec<Box<dyn FnOnce() -> Option<(bool, String)> + Send>> = vec![];
    match plan.action {
        Action::Install => {
            for (ver, plug) in plan.aes.clone() {
                steps.push(Box::new(move || {
                    Some(match fs::write(plug.join("AeConsole.aex"), AEX) {
                        Ok(_) => (true, format!("After Effects {ver}")),
                        Err(e) => (false, format!("After Effects {ver}: {e}")),
                    })
                }));
            }
            if plan.disable_fx {
                for p in plan.fx.clone() {
                    let ver = plan.aes.iter().find(|(_, plug)| p.starts_with(plug)).map(|a| a.0.clone()).unwrap_or_default();
                    let to = plan.backup.join(&ver).join("FXConsole.aex");
                    steps.push(Box::new(move || {
                        Some(match move_file(&p, &to) {
                            Ok(_) => (true, format!("FXConsole set aside ({ver})")),
                            Err(e) => (false, format!("FXConsole ({ver}): {e}")),
                        })
                    }));
                }
            }
            let vendors = plan.vendors.clone();
            // sin logos incluidos (compilado desde el repo): no se toca la carpeta de logos
            if !LOGOS.is_empty() { steps.push(Box::new(move || {
                let ok = fs::create_dir_all(&vendors).is_ok() && LOGOS.iter().all(|(n, b)| fs::write(vendors.join(n), b).is_ok());
                Some((ok, format!("{} vendor logos", LOGOS.len())))
            })); }
        }
        Action::Uninstall => {
            for (ver, plug) in plan.aes.clone() {
                let bk = plan.backup.join(&ver).join("FXConsole.aex");
                let plug2 = plug.clone();
                let ver2 = ver.clone();
                steps.push(Box::new(move || {
                    let dst = plug.join("AeConsole.aex");
                    if !dst.exists() {
                        return None;
                    }
                    Some(match fs::remove_file(&dst) {
                        Ok(_) => (true, format!("Removed from After Effects {ver}")),
                        Err(e) => (false, format!("After Effects {ver}: {e}")),
                    })
                }));
                steps.push(Box::new(move || {
                    if !bk.exists() {
                        return None;
                    }
                    Some(match move_file(&bk, &plug2.join("VideoCopilot").join("FXConsole.aex")) {
                        Ok(_) => (true, format!("FXConsole restored ({ver2})")),
                        Err(e) => (false, format!("FXConsole ({ver2}): {e}")),
                    })
                }));
            }
        }
    }
    let n = steps.len().max(1) as f32;
    for (i, s) in steps.into_iter().enumerate() {
        let r = s();
        if let Some((ok, msg)) = r {
            let mut p = prog.lock().unwrap();
            p.step = msg.clone();
            p.log.push((ok, msg));
        }
        prog.lock().unwrap().done = (i + 1) as f32 / n;
        // que se vea avanzar (copiar es instantáneo)
        std::thread::sleep(Duration::from_millis(220));
    }
    std::thread::sleep(Duration::from_millis(250));
    prog.lock().unwrap().finished = true;
}

// ---------------------------------------------------------------------------------------------
// Interfaz

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Home,
    Working,
    Done,
}

#[derive(Clone, PartialEq)]
enum Act {
    Close,
    Install,
    Uninstall,
    ToggleFx,
}

struct App {
    hwnd: HWND,
    rt: Option<ID2D1HwndRenderTarget>,
    g: Gfx,
    t: Theme,
    dpi: f32,
    screen: Screen,
    action: Action,
    aes: Vec<Ae>,
    installed: bool,
    fx: Vec<PathBuf>,
    disable_fx: bool,
    ae_open: bool,
    hotkey: String,
    backup: PathBuf,
    vendors_dir: PathBuf,
    logos: vendor::Logos,
    shown: Vec<vendor::Vendor>,
    prog: Arc<Mutex<Progress>>,
    bar: f32,
    regions: Vec<(D2D_RECT_F, Act)>,
    mouse: (f32, f32),
    opened: Instant,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

impl App {
    fn new(hwnd: HWND, dpi: f32) -> App {
        let aes = find_ae();
        let installed = aes.iter().any(|a| a.plug.join("AeConsole.aex").exists());
        let mut fx = vec![];
        for a in &aes {
            find_named(&a.plug, "FXConsole.aex", 3, &mut fx);
        }
        let docs = known_folder(&FOLDERID_Documents).unwrap_or_else(|| PathBuf::from("."));
        let appdata = known_folder(&FOLDERID_RoamingAppData).unwrap_or_else(|| PathBuf::from("."));
        let (theme_id, hotkey) = user_prefs(&appdata);
        // los logos se sacan a una carpeta temporal para dibujarlos con el mismo código del plugin
        let tmp = vendor::folder();
        let _ = fs::create_dir_all(&tmp);
        let mut shown = vec![];
        for (name, bytes) in LOGOS {
            let _ = fs::write(tmp.join(name), bytes);
            let stem = name.trim_end_matches(".png").trim_end_matches(".svg").trim_end_matches(".mono");
            if !shown.iter().any(|v: &vendor::Vendor| v.slug == stem) {
                shown.push(vendor::Vendor { slug: stem.to_string(), mono: stem[..2.min(stem.len())].to_uppercase(), name: String::new() });
            }
        }
        App {
            hwnd,
            rt: None,
            g: Gfx::new(),
            t: resolve_theme(&theme_id),
            dpi,
            screen: Screen::Home,
            action: Action::Install,
            aes,
            installed,
            disable_fx: !fx.is_empty(),
            fx,
            ae_open: ae_running(),
            hotkey,
            backup: docs.join("FXConsole-backup"),
            vendors_dir: appdata.join("AeConsole").join("vendors"),
            logos: Default::default(),
            shown,
            prog: Default::default(),
            bar: 0.0,
            regions: vec![],
            mouse: (-1.0, -1.0),
            opened: Instant::now(),
        }
    }

    fn s(&self) -> f32 {
        self.dpi / 96.0
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn start(&mut self, action: Action) {
        if self.ae_open || self.aes.is_empty() {
            return;
        }
        self.action = action;
        self.screen = Screen::Working;
        self.bar = 0.0;
        self.prog = Default::default();
        let plan = Plan {
            action,
            aes: self.aes.iter().map(|a| (a.ver.clone(), a.plug.clone())).collect(),
            fx: self.fx.clone(),
            disable_fx: self.disable_fx,
            backup: self.backup.clone(),
            vendors: self.vendors_dir.clone(),
        };
        let prog = self.prog.clone();
        std::thread::spawn(move || run(plan, prog));
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_ANIM, 12, None);
        }
        self.invalidate();
    }

    /// Animación de la barra; devuelve si sigue.
    fn tick(&mut self) -> bool {
        let (target, finished) = {
            let p = self.prog.lock().unwrap();
            (p.done, p.finished)
        };
        self.bar += (target - self.bar) * 0.22;
        if finished && (target - self.bar).abs() < 0.01 {
            self.bar = 1.0;
            self.screen = Screen::Done;
            self.invalidate();
            return false;
        }
        self.invalidate();
        true
    }

    // ---- dibujo

    fn paint(&mut self) {
        if self.rt.is_none() {
            unsafe {
                let mut rc = RECT::default();
                let _ = GetClientRect(self.hwnd, &mut rc);
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                    dpiX: self.dpi,
                    dpiY: self.dpi,
                    ..Default::default()
                };
                let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: self.hwnd,
                    pixelSize: D2D_SIZE_U { width: (rc.right - rc.left).max(1) as u32, height: (rc.bottom - rc.top).max(1) as u32 },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                self.rt = self.g.d2d.CreateHwndRenderTarget(&props, &hp).ok();
            }
            self.logos.clear();
        }
        let Some(rt) = self.rt.clone() else { return };
        unsafe { rt.BeginDraw() };
        self.paint_into(&rt);
        unsafe {
            if let Err(e) = rt.EndDraw(None, None) {
                if e.code() == D2DERR_RECREATE_TARGET {
                    self.rt = None;
                }
            }
        }
    }

    fn button(&mut self, p: &Painter, r: D2D_RECT_F, label: &str, primary: bool, enabled: bool, a: Act) {
        let t = &self.t;
        let f = &self.g.f;
        let hot = enabled && inside(&r, self.mouse.0, self.mouse.1);
        let alpha = if enabled { 1.0 } else { 0.4 };
        if primary {
            p.fill(r, 8.0, t.accent, if hot { 0.88 * alpha } else { alpha });
        } else {
            p.fill(r, 8.0, if hot { t.surface1 } else { t.surface0 }, alpha);
        }
        let c = if primary { on(t.accent) } else { t.text };
        let w = self.g.width_sp(&label.to_uppercase(), &f.btn, 1.0);
        p.caps(label, &f.btn, (r.left + r.right - w) / 2.0, r.top, r.bottom - r.top, c, alpha, 1.0);
        if enabled {
            self.regions.push((r, a));
        }
    }

    fn paint_into(&mut self, rt: &ID2D1RenderTarget) {
        self.regions.clear();
        let t = self.t.clone();
        let g = &self.g as *const Gfx;
        // SAFETY: `g` vive tanto como `self`; se usa solo dentro de esta función
        let g = unsafe { &*g };
        let f = &g.f;
        let p = Painter::new(rt, g);
        p.clear(t.base);

        // ---- barra de título
        p.fill(rect(0.0, 0.0, W, TITLE), 0.0, t.mantle, 1.0);
        p.line(0.0, TITLE - 0.5, W, TITLE - 0.5, t.surface0, 1.0, 1.0);
        p.fill(rect(18.0, 15.0, 32.0, 29.0), 4.0, t.accent, 1.0);
        p.text(">", &f.mono_sm, rect(18.0, 15.0, 32.0, 29.0), on(t.accent), 1.0, Align::Center);
        let w = p.caps("AeConsole", &f.cap_lg, 42.0, 0.0, TITLE, t.text, 1.0, 1.2);
        p.caps("Setup", &f.cap_lg, 42.0 + w + 8.0, 0.0, TITLE, t.overlay, 1.0, 1.2);
        p.text(&format!("v{VERSION}"), &f.mono_sm, rect(W - 110.0, 0.0, W - 48.0, TITLE), t.overlay, 1.0, Align::Right);
        let cr = rect(W - 40.0, 10.0, W - 14.0, 34.0);
        let hot = inside(&cr, self.mouse.0, self.mouse.1);
        if self.screen != Screen::Working {
            if hot {
                p.fill(cr, 6.0, t.red, 0.85);
            }
            p.text("\u{E8BB}", &f.icon_sm, cr, if hot { on(t.red) } else { t.subtext }, 1.0, Align::Center);
            self.regions.push((cr, Act::Close));
        }

        let x = PAD;
        let right = W - PAD;
        let mut y = TITLE + 24.0;
        let foot = H - PAD - 34.0;

        match self.screen {
            Screen::Home => {
                let (title, sub) = if self.aes.is_empty() {
                    ("After Effects not found", "No After Effects version was found in Program Files\\Adobe.")
                } else if self.installed {
                    ("Update AeConsole", if LOGOS.is_empty() { "Replaces the plugin in every After Effects version." } else { "Replaces the plugin in every After Effects version and refreshes the logos." })
                } else {
                    ("Install AeConsole", "Search effects, presets and commands, and export frames, from one bar.")
                };
                p.caps(title, &f.title, x, y, 26.0, t.text, 1.0, 1.0);
                y += 28.0;
                p.text(sub, &f.small, rect(x, y, right, y + 18.0), t.subtext, 1.0, Align::Left);
                y += 34.0;

                // versiones de AE
                let w = p.caps("After Effects", &f.cap, x, y, 14.0, t.overlay, 1.0, 1.2);
                p.text(&self.aes.len().to_string(), &f.mono_sm, rect(x + w + 4.0, y, x + w + 30.0, y + 14.0), t.overlay, 0.6, Align::Left);
                y += 20.0;
                let mut cx = x;
                for a in &self.aes {
                    let has = a.plug.join("AeConsole.aex").exists();
                    let label = a.ver.clone();
                    let tw = g.width(&label, &f.mono) + 34.0;
                    let r = rect(cx, y, cx + tw, y + 28.0);
                    p.fill(r, 7.0, t.mantle, 1.0);
                    p.stroke(r, 7.0, t.surface0, 1.0, 1.0);
                    p.text(if has { "\u{E73E}" } else { "\u{E710}" }, &f.icon_sm, rect(cx + 8.0, y, cx + 22.0, y + 28.0), if has { t.green } else { t.accent }, 1.0, Align::Center);
                    p.text(&label, &f.mono, rect(cx + 24.0, y, r.right - 6.0, y + 28.0), t.text, 1.0, Align::Left);
                    cx += tw + 8.0;
                }
                y += 42.0;

                // logos incluidos (ninguno si se compiló sin la carpeta vendors)
                if !LOGOS.is_empty() {
                let w = p.caps("Vendor logos", &f.cap, x, y, 14.0, t.overlay, 1.0, 1.2);
                p.text(&LOGOS.len().to_string(), &f.mono_sm, rect(x + w + 4.0, y, x + w + 30.0, y + 14.0), t.overlay, 0.6, Align::Left);
                y += 20.0;
                let palette = [t.accent, t.green, t.peach, t.yellow, t.red];
                let mut lx = x;
                for v in &self.shown {
                    if lx + 30.0 > right + 0.5 {
                        lx = x;
                        y += 36.0;
                    }
                    let r = rect(lx, y, lx + 30.0, y + 30.0);
                    p.fill(r, 7.0, t.mantle, 1.0);
                    p.stroke(r, 7.0, t.surface0, 1.0, 1.0);
                    let c = vendor::color(&v.slug, &palette);
                    vendor::draw(&p, g, Some(&mut self.logos), v, r, c, t.text, 1.0);
                    lx += 36.0;
                }
                y += 46.0;
                }

                // FXConsole
                if !self.fx.is_empty() {
                    let sw = rect(x, y + 3.0, x + 30.0, y + 21.0);
                    if self.disable_fx {
                        p.fill(sw, 9.0, t.accent, 1.0);
                        p.circle(x + 21.0, y + 12.0, 6.0, on(t.accent), 1.0);
                    } else {
                        p.fill(sw, 9.0, t.surface1, 1.0);
                        p.circle(x + 9.0, y + 12.0, 6.0, t.subtext, 1.0);
                    }
                    p.text("Disable FXConsole", &f.row_med, rect(x + 42.0, y - 2.0, right, y + 14.0), t.text, 1.0, Align::Left);
                    p.text("Moved to Documents\\FXConsole-backup. Uninstalling puts it back.", &f.small, rect(x + 42.0, y + 13.0, right, y + 29.0), t.overlay, 1.0, Align::Left);
                    self.regions.push((rect(x - 4.0, y - 4.0, right, y + 30.0), Act::ToggleFx));
                }

                // aviso de AE abierto
                if self.ae_open {
                    let r = rect(x, foot - 48.0, right, foot - 12.0);
                    p.fill(r, 8.0, t.peach, 0.14);
                    p.stroke(r, 8.0, t.peach, 0.5, 1.0);
                    p.text("\u{E7BA}", &f.icon, rect(r.left + 8.0, r.top, r.left + 32.0, r.bottom), t.peach, 1.0, Align::Center);
                    p.text("After Effects is open. Save your work and close it to continue.", &f.small_med, rect(r.left + 36.0, r.top, r.right - 8.0, r.bottom), t.text, 1.0, Align::Left);
                }

                // botones
                let can = !self.ae_open && !self.aes.is_empty();
                let main = rect(right - 120.0, foot, right, foot + 34.0);
                self.button(&p, main, if self.installed { "Update" } else { "Install" }, true, can, Act::Install);
                if self.installed {
                    self.button(&p, rect(main.left - 128.0, foot, main.left - 8.0, foot + 34.0), "Uninstall", false, can, Act::Uninstall);
                }
                self.button(&p, rect(x, foot, x + 96.0, foot + 34.0), "Cancel", false, true, Act::Close);
            }
            Screen::Working | Screen::Done => {
                let prog = self.prog.lock().unwrap();
                let errors = prog.log.iter().filter(|l| !l.0).count();
                let done = self.screen == Screen::Done;
                let title = match (done, self.action, errors) {
                    (false, Action::Install, _) => if self.installed { "Updating…" } else { "Installing…" },
                    (false, Action::Uninstall, _) => "Uninstalling…",
                    (true, _, e) if e > 0 => "Finished with problems",
                    (true, Action::Install, _) => if self.installed { "AeConsole is up to date" } else { "AeConsole is installed" },
                    (true, Action::Uninstall, _) => "AeConsole was removed",
                };
                if done {
                    let (c, glyph) = if errors > 0 { (t.red, "\u{E711}") } else { (t.green, "\u{E73E}") };
                    p.circle(x + 22.0, y + 22.0, 22.0, c, 0.16);
                    p.text(glyph, &f.icon_xl, rect(x, y, x + 44.0, y + 44.0), c, 1.0, Align::Center);
                    p.caps(title, &f.title, x + 60.0, y + 2.0, 24.0, t.text, 1.0, 1.0);
                    let sub = if errors > 0 {
                        format!("{errors} step(s) failed. Close After Effects and run the setup again.")
                    } else if self.action == Action::Install {
                        String::new()
                    } else {
                        "Your settings stay in %APPDATA%\\AeConsole.".into()
                    };
                    if self.action == Action::Install && errors == 0 {
                        // "Open After Effects and press [Ctrl+Space]"
                        let a = "Open After Effects and press";
                        let aw = g.width(a, &f.small);
                        p.text(a, &f.small, rect(x + 60.0, y + 26.0, x + 60.0 + aw + 2.0, y + 44.0), t.subtext, 1.0, Align::Left);
                        let kw = g.width(&self.hotkey, &f.mono_sm) + 12.0;
                        let kx = x + 60.0 + aw + 6.0;
                        p.fill(rect(kx, y + 27.0, kx + kw, y + 43.0), 4.0, t.surface0, 1.0);
                        p.text(&self.hotkey, &f.mono_sm, rect(kx, y + 27.0, kx + kw, y + 43.0), t.text, 1.0, Align::Center);
                    } else {
                        p.text(&sub, &f.small, rect(x + 60.0, y + 26.0, right, y + 44.0), t.subtext, 1.0, Align::Left);
                    }
                    y += 62.0;
                } else {
                    p.caps(title, &f.title, x, y, 26.0, t.text, 1.0, 1.0);
                    y += 36.0;
                    let track = rect(x, y, right, y + 6.0);
                    p.fill(track, 3.0, t.surface0, 1.0);
                    let fw = (right - x) * self.bar.clamp(0.0, 1.0);
                    if fw > 1.0 {
                        p.fill(rect(x, y, x + fw.max(6.0), y + 6.0), 3.0, t.accent, 1.0);
                    }
                    y += 14.0;
                    p.text(&prog.step, &f.small, rect(x, y, right, y + 18.0), t.overlay, 1.0, Align::Left);
                    y += 30.0;
                }
                // lista de pasos
                let list = rect(x, y, right, foot - 12.0);
                p.fill(list, 8.0, t.mantle, 1.0);
                p.stroke(list, 8.0, t.surface0, 1.0, 1.0);
                p.clip(rect(list.left + 1.0, list.top + 1.0, list.right - 1.0, list.bottom - 1.0));
                let rows = ((list.bottom - list.top - 12.0) / 22.0).floor().max(1.0) as usize;
                let start = prog.log.len().saturating_sub(rows);
                let mut ly = list.top + 6.0;
                for (ok, msg) in &prog.log[start..] {
                    let c = if *ok { t.green } else { t.red };
                    p.text(if *ok { "\u{E73E}" } else { "\u{E711}" }, &f.icon_sm, rect(list.left + 10.0, ly, list.left + 26.0, ly + 22.0), c, 1.0, Align::Center);
                    p.text(msg, &f.row, rect(list.left + 34.0, ly, list.right - 10.0, ly + 22.0), if *ok { t.text } else { t.red }, 1.0, Align::Left);
                    ly += 22.0;
                }
                p.unclip();
                drop(prog);
                if done {
                    self.button(&p, rect(right - 120.0, foot, right, foot + 34.0), "Finish", true, true, Act::Close);
                    if self.action == Action::Install && errors == 0 && !LOGOS.is_empty() {
                        self.button(&p, rect(right - 248.0, foot, right - 128.0, foot + 34.0), "Logos folder", false, true, Act::Uninstall);
                    }
                }
            }
        }
    }

    fn act(&mut self, a: Act) {
        match a {
            Act::Close => unsafe {
                let _ = DestroyWindow(self.hwnd);
            },
            Act::ToggleFx => self.disable_fx = !self.disable_fx,
            Act::Install => self.start(Action::Install),
            Act::Uninstall if self.screen == Screen::Done => {
                let _ = std::process::Command::new("explorer").arg(&self.vendors_dir).spawn();
            }
            Act::Uninstall => self.start(Action::Uninstall),
        }
        self.invalidate();
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let s = with(|a| a.s()).unwrap_or(1.0);
    let lo = (lp.0 & 0xFFFF) as i16 as f32 / s;
    let hi = ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / s;
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            with(|a| a.paint());
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let mut pt = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
            let _ = ScreenToClient(hwnd, &mut pt);
            if (pt.y as f32 / s) < TITLE && (pt.x as f32 / s) < W - 48.0 {
                LRESULT(HTCAPTION as isize)
            } else {
                LRESULT(HTCLIENT as isize)
            }
        }
        WM_MOUSEMOVE => {
            with(|a| {
                a.mouse = (lo, hi);
                a.invalidate();
            });
            let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut tme);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with(|a| {
                a.mouse = (-1.0, -1.0);
                a.invalidate();
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let act = with(|a| a.regions.iter().rev().find(|(r, _)| inside(r, lo, hi)).map(|(_, x)| x.clone())).flatten();
            if let Some(x) = act {
                with(|a| a.act(x));
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            match VIRTUAL_KEY(wp.0 as u16) {
                VK_ESCAPE => {
                    with(|a| {
                        if a.screen != Screen::Working {
                            a.act(Act::Close)
                        }
                    });
                }
                VK_RETURN => {
                    with(|a| match a.screen {
                        Screen::Home => a.act(Act::Install),
                        Screen::Done => a.act(Act::Close),
                        _ => {}
                    });
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER => {
            match wp.0 {
                TIMER_ANIM => {
                    if !with(|a| a.tick()).unwrap_or(false) {
                        let _ = KillTimer(Some(hwnd), TIMER_ANIM);
                    }
                }
                TIMER_POLL => {
                    with(|a| {
                        // fundido de entrada
                        let k = (a.opened.elapsed().as_secs_f32() / 0.18).min(1.0);
                        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), (k * 255.0) as u8, LWA_ALPHA);
                        if a.screen == Screen::Home {
                            let open = ae_running();
                            if open != a.ae_open {
                                a.ae_open = open;
                                a.invalidate();
                            }
                        }
                    });
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let r = &*(lp.0 as *const RECT);
            with(|a| {
                a.dpi = (wp.0 & 0xFFFF) as f32;
                a.rt = None;
            });
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            LRESULT(0)
        }
        WM_CLOSE => {
            if with(|a| a.screen != Screen::Working).unwrap_or(true) {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn set_chrome(hwnd: HWND, t: &Theme) {
    unsafe {
        let round: u32 = 2;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), &round as *const _ as *const _, 4);
        let c: u32 = t.surface0.to_colorref();
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(34), &c as *const _ as *const _, 4);
        let dark: u32 = (t.base.luma() < 0.5) as u32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(20), &dark as *const _ as *const _, 4);
    }
}

/// `AeConsole-Setup.exe --render <png> <home|working|done>`: imagen de la ventana (para revisar el diseño).
fn render(out: &str, screen: &str) {
    use windows::Win32::Graphics::Imaging::*;
    unsafe {
        let mut app = App::new(HWND::default(), 192.0);
        match screen {
            "working" | "done" => {
                app.screen = if screen == "done" { Screen::Done } else { Screen::Working };
                let mut p = app.prog.lock().unwrap();
                for a in &app.aes {
                    p.log.push((true, format!("After Effects {}", a.ver)));
                }
                p.log.push((true, format!("{} vendor logos", LOGOS.len())));
                p.step = format!("{} vendor logos", LOGOS.len());
                drop(p);
                app.bar = 0.62;
            }
            "aeopen" => app.ae_open = true,
            _ => app.ae_open = false,
        }
        let (pw, ph) = ((W * 2.0) as u32, (H * 2.0) as u32);
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
        let bmp = wic.CreateBitmap(pw, ph, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).unwrap();
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 192.0,
            dpiY: 192.0,
            ..Default::default()
        };
        let rt = app.g.d2d.CreateWicBitmapRenderTarget(&bmp, &props).unwrap();
        rt.BeginDraw();
        app.paint_into(&rt);
        let _ = rt.EndDraw(None, None);
        let stream = wic.CreateStream().unwrap();
        stream.InitializeFromFilename(&windows::core::HSTRING::from(out), GENERIC_WRITE.0).unwrap();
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

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let args: Vec<String> = std::env::args().collect();
        if args.len() >= 4 && args[1] == "--render" {
            render(&args[2], &args[3]);
            return;
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst: HINSTANCE = GetModuleHandleW(None).map(|m| m.into()).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(wndproc),
            hInstance: inst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(inst), PCWSTR(1 as _)).unwrap_or_default(),
            hIconSm: LoadImageW(Some(inst), PCWSTR(1 as _), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR).map(|h| HICON(h.0)).unwrap_or_default(),
            lpszClassName: w!("AeConsoleSetup"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        // centrada en el monitor del ratón
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let dpi = dx as f32;
        let s = dpi / 96.0;
        let (w, h) = ((W * s) as i32, (H * s) as i32);
        let wa = mi.rcWork;
        let x = wa.left + (wa.right - wa.left - w) / 2;
        let y = wa.top + (wa.bottom - wa.top - h) / 2;
        let hwnd = CreateWindowExW(WS_EX_APPWINDOW | WS_EX_LAYERED, w!("AeConsoleSetup"), w!("AeConsole Setup"), WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU, x, y, w, h, None, None, Some(inst), None).unwrap();
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        let app = App::new(hwnd, dpi);
        set_chrome(hwnd, &app.t);
        APP.with(|a| *a.borrow_mut() = Some(app));
        SetTimer(Some(hwnd), TIMER_POLL, 16, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Direct2D falla si se libera cuando el proceso ya se está cerrando
        APP.with(|a| a.borrow_mut().take());
        let _ = fs::remove_dir_all(settings::dir());
    }
}
