//! Instalador de AeConsole con la misma estética que el plugin: copia el plugin a cada After Effects,
//! los logos de fabricante a %APPDATA%\AeConsole\vendors y, si se pide, aparta FXConsole. También desinstala.
#![windows_subsystem = "windows"]
#![allow(dead_code)]

mod apps;
#[path = "../../src/gfx.rs"]
mod gfx;
mod mark;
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

use gfx::{col, inside, on, rect, v2, Align, Font, Gfx, Painter};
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
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

include!(concat!(env!("OUT_DIR"), "/payload.rs"));

const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = "https://github.com/xjuanfxx/aeconsole";
const AUTHOR: &str = "https://github.com/xjuanfxx";
/// Ensayo (compilado con SETUP_PREVIEW=1): la misma ventana, sin tocar nada en el disco.
const REHEARSAL: bool = option_env!("SETUP_PREVIEW").is_some();
const W: f32 = 620.0;
const PAD: f32 = 36.0;
/// donde empieza el panel: arriba queda el nombre
const PANEL: f32 = 154.0;
const BAR: f32 = 48.0;
const ROW: f32 = 36.0;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER: usize = 1;

// ---------------------------------------------------------------------------------------------
// Datos del sistema

/// Cómo está el plugin en un After Effects.
#[derive(Clone, Copy, PartialEq)]
enum State {
    Absent,
    Current,
    Other,
}

struct Ae {
    ver: String,
    plug: PathBuf,
    state: State,
    chosen: bool,
    open: bool,
    /// cómo le fue en esta pasada
    result: Option<bool>,
    /// destello de la fila al terminar, de 1 a 0
    flash: f32,
}

impl Ae {
    fn new(ver: String, plug: PathBuf) -> Ae {
        let state = match fs::read(plug.join("AeConsole.aex")) {
            Ok(b) if b == AEX => State::Current,
            Ok(_) => State::Other,
            Err(_) => State::Absent,
        };
        Ae { ver, plug, state, chosen: true, open: false, result: None, flash: 0.0 }
    }
    fn here(&self) -> bool {
        self.state != State::Absent
    }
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
                    plug.is_dir().then(|| Ae::new(ver, plug))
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

/// Los After Effects abiertos: la carpeta de cada uno, o `None` si no se pudo saber cuál es.
fn ae_running() -> Vec<Option<PathBuf>> {
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return vec![] };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = vec![];
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let n = String::from_utf16_lossy(&e.szExeFile[..e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0)]);
                if n.eq_ignore_ascii_case("AfterFX.exe") {
                    found.push(exe_folder(e.th32ProcessID));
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

fn exe_folder(pid: u32) -> Option<PathBuf> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n as usize]))).and_then(|p| p.parent().map(Path::to_path_buf))
    }
}

/// Si el After Effects de esta carpeta Plug-ins está abierto (ante la duda, sí).
fn is_open(plug: &Path, running: &[Option<PathBuf>]) -> bool {
    let low = |p: &Path| p.to_string_lossy().to_lowercase();
    running.iter().any(|r| r.as_ref().map(|r| plug.parent().is_some_and(|d| low(d) == low(r))).unwrap_or(true))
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
    let t = v.get("theme").and_then(|x| x.as_str()).unwrap_or("aeconsole").to_string();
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

/// A qué fila pertenece el resultado de un paso.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Ae(usize),
    Fx,
    Logos,
    /// la entrada en las aplicaciones de Windows
    Apps,
}

#[derive(Default)]
struct Progress {
    done: f32,
    log: Vec<(Row, Result<(), String>)>,
    finished: bool,
}

struct Plan {
    action: Action,
    /// fila, versión y carpeta Plug-ins
    aes: Vec<(usize, String, PathBuf)>,
    fx: Vec<PathBuf>,
    backup: PathBuf,
    vendors: PathBuf,
    site: apps::Site,
    /// el setup que se guarda para desinstalar desde Windows
    setup: PathBuf,
}

type Step = Box<dyn FnOnce() -> Option<(Row, Result<(), String>)> + Send>;

fn steps(plan: Plan) -> Vec<Step> {
    let mut steps: Vec<Step> = vec![];
    let plugins: Vec<PathBuf> = plan.aes.iter().map(|(.., plug)| plug.join("AeConsole.aex")).collect();
    let (site, setup) = (plan.site, plan.setup);
    match plan.action {
        Action::Install => {
            for (i, ver, plug) in plan.aes.clone() {
                steps.push(Box::new(move || Some((Row::Ae(i), fs::write(plug.join("AeConsole.aex"), AEX).map_err(|e| format!("After Effects {ver}: {e}"))))));
            }
            for p in plan.fx {
                let Some((_, ver, _)) = plan.aes.iter().find(|(_, _, plug)| p.starts_with(plug)).cloned() else { continue };
                let to = plan.backup.join(&ver).join("FXConsole.aex");
                steps.push(Box::new(move || Some((Row::Fx, move_file(&p, &to).map_err(|e| format!("FXConsole ({ver}): {e}"))))));
            }
            // sin logos incluidos (compilado desde el repo): no se toca la carpeta de logos
            if !LOGOS.is_empty() {
                let vendors = plan.vendors;
                steps.push(Box::new(move || {
                    let r = fs::create_dir_all(&vendors).and_then(|_| LOGOS.iter().try_for_each(|(n, b)| fs::write(vendors.join(n), b)));
                    Some((Row::Logos, r.map_err(|e| format!("Vendor logos: {e}"))))
                }));
            }
            // solo si quedó instalado en alguna versión
            steps.push(Box::new(move || {
                let n = plugins.iter().filter(|p| p.exists()).count();
                (n > 0).then(|| (Row::Apps, site.register(&setup, VERSION, (n * AEX.len()) as u64).map_err(|e| format!("Windows apps list: {e}"))))
            }));
        }
        Action::Uninstall => {
            for (i, ver, plug) in plan.aes {
                let bk = plan.backup.join(&ver).join("FXConsole.aex");
                let (plug2, ver2) = (plug.clone(), ver.clone());
                steps.push(Box::new(move || {
                    let dst = plug.join("AeConsole.aex");
                    dst.exists().then(|| (Row::Ae(i), fs::remove_file(&dst).map_err(|e| format!("After Effects {ver}: {e}"))))
                }));
                steps.push(Box::new(move || {
                    bk.exists().then(|| (Row::Fx, move_file(&bk, &plug2.join("VideoCopilot").join("FXConsole.aex")).map_err(|e| format!("FXConsole ({ver2}): {e}"))))
                }));
            }
            // si el plugin sigue en alguna versión, la entrada también: hace falta para reintentar
            steps.push(Box::new(move || {
                (!plugins.iter().any(|p| p.exists())).then(|| (Row::Apps, site.unregister().map_err(|e| format!("Windows apps list: {e}"))))
            }));
        }
    }
    steps
}

fn run(steps: Vec<Step>, prog: Arc<Mutex<Progress>>) {
    std::thread::sleep(Duration::from_millis(350));
    let n = steps.len().max(1) as f32;
    for (i, s) in steps.into_iter().enumerate() {
        let r = s();
        let shown = r.is_some();
        {
            let mut p = prog.lock().unwrap();
            p.log.extend(r);
            p.done = (i + 1) as f32 / n;
        }
        // que se vea avanzar (copiar es instantáneo)
        if shown {
            std::thread::sleep(Duration::from_millis(320));
        }
    }
    std::thread::sleep(Duration::from_millis(250));
    prog.lock().unwrap().finished = true;
}

// ---------------------------------------------------------------------------------------------
// Interfaz: la ventana es la consola del plugin. La barra escribe lo que va a hacer y cada
// After Effects es un resultado.

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Home,
    Confirm,
    Working,
    Done,
    Failed,
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Close,
    Minimize,
    Toggle(usize),
    ToggleFx,
    Install,
    AskUninstall,
    Uninstall,
    Back,
    Open(&'static str),
}

struct App {
    hwnd: HWND,
    rt: Option<ID2D1HwndRenderTarget>,
    g: Gfx,
    big: Font,
    line: Font,
    t: Theme,
    dpi: f32,
    /// alto de la ventana (según cuántos After Effects haya)
    h: f32,
    screen: Screen,
    action: Action,
    aes: Vec<Ae>,
    fx: Vec<PathBuf>,
    disable_fx: bool,
    fx_result: Option<bool>,
    hotkey: String,
    backup: PathBuf,
    vendors_dir: PathBuf,
    site: apps::Site,
    registered: bool,
    /// abierto desde las aplicaciones de Windows: solo desinstala
    only_uninstall: bool,
    prog: Arc<Mutex<Progress>>,
    /// cuántos resultados del trabajo ya se mostraron
    seen: usize,
    problem: String,
    regions: Vec<(D2D_RECT_F, Act)>,
    mouse: (f32, f32),
    /// control con el teclado: posición en `regions`
    focus: Option<usize>,
    motion: bool,
    // animación
    clock: f32,
    name: f32,
    typed: Vec<char>,
    next_key: f32,
    typed_at: f32,
    bar: f32,
    morph: f32,
    push: f32,
    push_speed: f32,
    blink: bool,
    polled: f32,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

/// "2024, 2026 and 2027"
fn listed(v: &[&str]) -> String {
    match v {
        [] => String::new(),
        [a] => a.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

const NAME: &str = "AECONSOLE";

impl App {
    fn new(dpi: f32) -> App {
        let docs = known_folder(&FOLDERID_Documents).unwrap_or_else(|| PathBuf::from("."));
        let appdata = known_folder(&FOLDERID_RoamingAppData).unwrap_or_else(|| PathBuf::from("."));
        let (theme_id, hotkey) = user_prefs(&appdata);
        let mut fx = vec![];
        let aes = if REHEARSAL {
            fx.push(PathBuf::from("rehearsal"));
            ["2025", "2026", "2027"].iter().map(|v| Ae::new(v.to_string(), PathBuf::from("rehearsal").join(v))).collect()
        } else {
            find_ae()
        };
        if !REHEARSAL {
            for a in &aes {
                find_named(&a.plug, "FXConsole.aex", 3, &mut fx);
            }
        }
        let mut motion = windows::core::BOOL(1);
        unsafe {
            let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut motion as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        }
        let site = apps::Site::machine(&known_folder(&FOLDERID_ProgramFiles).unwrap_or_else(|| PathBuf::from(r"C:\Program Files")));
        let g = Gfx::new();
        let rows = aes.len().max(1) as f32;
        let mut app = App {
            hwnd: HWND::default(),
            rt: None,
            big: g.font(gfx::Fam::Archivo, 800, 56.0),
            line: g.font(gfx::Fam::Inter, 500, 16.0),
            g,
            t: resolve_theme(if REHEARSAL { "aeconsole" } else { &theme_id }),
            dpi,
            h: PANEL + BAR + 32.0 + rows * ROW + if fx.is_empty() { 0.0 } else { 30.0 + 44.0 } + 8.0 + 112.0,
            screen: Screen::Home,
            action: Action::Install,
            aes,
            disable_fx: !fx.is_empty(),
            fx,
            fx_result: None,
            hotkey: if REHEARSAL { "Ctrl+Space".into() } else { hotkey },
            backup: docs.join("FXConsole-backup"),
            vendors_dir: appdata.join("AeConsole").join("vendors"),
            registered: !REHEARSAL && site.exists(),
            site,
            only_uninstall: false,
            prog: Default::default(),
            seen: 0,
            problem: String::new(),
            regions: vec![],
            mouse: (-1.0, -1.0),
            focus: None,
            motion: motion.as_bool(),
            clock: 0.0,
            name: 0.0,
            typed: vec![],
            next_key: 0.75,
            typed_at: 0.0,
            bar: 0.0,
            morph: 0.0,
            push: 0.0,
            push_speed: 0.0,
            blink: true,
            polled: 0.0,
        };
        app.poll();
        app
    }

    fn s(&self) -> f32 {
        self.dpi / 96.0
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    // ---- datos

    fn installed(&self) -> bool {
        self.registered || self.aes.iter().any(|a| a.here())
    }

    /// Abre directamente en la confirmación (Configuración > Aplicaciones > Desinstalar).
    fn ask_uninstall(&mut self) {
        if REHEARSAL {
            self.aes.iter_mut().for_each(|a| a.state = State::Current);
        }
        if self.installed() {
            self.screen = Screen::Confirm;
            self.only_uninstall = true;
        }
    }

    /// Lo que hay que hacer, o `None` si no hay nada o After Effects estorba.
    fn plan(&self, action: Action, fx: Vec<PathBuf>) -> Option<Plan> {
        let aes: Vec<_> = self
            .aes
            .iter()
            .enumerate()
            .filter(|(_, a)| if action == Action::Install { a.chosen } else { a.here() })
            .map(|(i, a)| (i, a.ver.clone(), a.plug.clone()))
            .collect();
        // puede quedar solo la entrada de Windows, si se quitó After Effects
        let nothing = aes.is_empty() && !(action == Action::Uninstall && self.registered);
        if nothing || !self.blocked(action).is_empty() {
            return None;
        }
        let setup = std::env::current_exe().unwrap_or_default();
        Some(Plan { action, aes, fx, backup: self.backup.clone(), vendors: self.vendors_dir.clone(), site: self.site.clone(), setup })
    }

    /// Las versiones abiertas que estorban para `action`.
    fn blocked(&self, action: Action) -> Vec<&str> {
        self.aes.iter().filter(|a| a.open && if action == Action::Install { a.chosen } else { a.here() }).map(|a| a.ver.as_str()).collect()
    }

    /// Mira qué After Effects están abiertos; devuelve si algo cambió.
    fn poll(&mut self) -> bool {
        let running = if REHEARSAL { vec![] } else { ae_running() };
        let mut changed = false;
        for a in &mut self.aes {
            let open = is_open(&a.plug, &running);
            changed |= open != a.open;
            a.open = open;
        }
        changed
    }

    /// Lo que hará el botón principal al instalar.
    fn verb(&self) -> &'static str {
        let chosen = || self.aes.iter().filter(|a| a.chosen);
        if chosen().count() == 0 || chosen().any(|a| !a.here()) {
            "Install"
        } else if chosen().all(|a| a.state == State::Current) {
            "Reinstall"
        } else {
            "Update"
        }
    }

    /// Lo que escribe la barra.
    fn command(&self) -> String {
        match (self.screen, self.action) {
            (Screen::Home, _) if self.aes.is_empty() => "After Effects was not found".into(),
            (Screen::Home, _) if !self.aes.iter().any(|a| a.chosen) => "Pick a version of After Effects".into(),
            (Screen::Home, _) => format!("{} AeConsole", self.verb()),
            (Screen::Confirm, _) => "Uninstall AeConsole?".into(),
            (Screen::Working, Action::Install) => "Installing AeConsole".into(),
            (Screen::Working, Action::Uninstall) => "Uninstalling AeConsole".into(),
            (Screen::Done, Action::Install) => "AeConsole is installed".into(),
            (Screen::Done, Action::Uninstall) => "AeConsole is uninstalled".into(),
            (Screen::Failed, _) => "Something went wrong".into(),
        }
    }

    fn status(&self, a: &Ae) -> (&'static str, theme::Rgb) {
        let t = &self.t;
        match (a.result, self.action) {
            (Some(false), _) => return ("Not changed", t.red),
            (Some(true), Action::Install) => return ("Installed", t.green),
            (Some(true), Action::Uninstall) => return ("Removed", t.subtext),
            _ => {}
        }
        let part = if self.screen == Screen::Home || self.action == Action::Install && self.screen != Screen::Confirm { a.chosen } else { a.here() };
        match self.screen {
            Screen::Working if part => ("Waiting", t.overlay),
            Screen::Home | Screen::Confirm if a.open && part => ("Open now", t.peach),
            _ if !part && a.here() => ("Left as it is", t.overlay),
            Screen::Home if !part => ("Skipped", t.overlay),
            Screen::Home if a.state == State::Other => ("Will be updated", t.subtext),
            Screen::Home if a.state == State::Current => ("Up to date", t.subtext),
            _ if a.here() => ("Installed", t.subtext),
            _ => ("Not installed", t.overlay),
        }
    }

    // ---- acciones

    fn start(&mut self, action: Action) {
        self.poll();
        let fx = if self.disable_fx { self.fx.clone() } else { vec![] };
        let Some(plan) = self.plan(action, fx) else { return };
        self.begin(action);
        let steps: Vec<Step> = if REHEARSAL {
            let mut v: Vec<Step> = plan.aes.into_iter().map(|(i, ..)| Box::new(move || Some((Row::Ae(i), Ok(())))) as Step).collect();
            v.push(Box::new(|| Some((Row::Fx, Ok(())))));
            v
        } else {
            steps(plan)
        };
        let prog = self.prog.clone();
        std::thread::spawn(move || run(steps, prog));
    }

    fn begin(&mut self, action: Action) {
        self.action = action;
        self.screen = Screen::Working;
        self.prog = Default::default();
        self.seen = 0;
        self.bar = 0.0;
        self.fx_result = None;
        self.problem.clear();
        self.focus = None;
        for a in &mut self.aes {
            a.result = None;
        }
    }

    /// Avanza la animación `dt` segundos; devuelve si hay que volver a dibujar.
    fn tick(&mut self, dt: f32) -> bool {
        let mut moved = false;
        self.clock += dt;
        // el nombre se escribe al abrir y después lo hace la barra
        let full = NAME.len() as f32;
        if self.name < full {
            self.name = if self.motion { ((self.clock - 0.12).max(0.0) / 0.055).min(full) } else { full };
            moved = true;
        }
        let want: Vec<char> = self.command().chars().collect();
        while self.typed != want && (!self.motion || self.clock >= self.next_key) {
            if want.starts_with(&self.typed) {
                self.typed.push(want[self.typed.len()]);
                self.next_key = self.clock.max(self.next_key) + 0.022;
            } else {
                self.typed.pop();
                self.next_key = self.clock.max(self.next_key) + 0.010;
            }
            self.typed_at = self.clock;
            moved = true;
        }
        let blink = ((self.clock - self.typed_at) / 0.53) as u32 % 2 == 0;
        moved |= blink != self.blink;
        self.blink = blink;

        if self.screen == Screen::Working {
            let (target, finished, news) = {
                let p = self.prog.lock().unwrap();
                (p.done, p.finished, p.log[self.seen..].to_vec())
            };
            self.seen += news.len();
            for (row, r) in news {
                let ok = r.is_ok();
                match row {
                    Row::Ae(i) => {
                        self.aes[i].result = Some(ok);
                        if ok {
                            self.aes[i].flash = 1.0;
                            self.aes[i].state = if self.action == Action::Install { State::Current } else { State::Absent };
                        }
                    }
                    Row::Fx => self.fx_result = Some(ok && self.fx_result != Some(false)),
                    Row::Logos => {}
                    Row::Apps => self.registered = if ok { self.action == Action::Install } else { self.registered },
                }
                if let (Err(e), true) = (r, self.problem.is_empty()) {
                    self.problem = e;
                }
                // cada paso empuja el `>` del logo
                self.push_speed += if self.motion { 16.0 } else { 0.0 };
            }
            self.bar += (target - self.bar) * (dt * 14.0).min(1.0);
            if finished && target - self.bar < 0.01 {
                self.bar = 1.0;
                self.screen = if self.problem.is_empty() { Screen::Done } else { Screen::Failed };
            }
            moved = true;
        }
        let ease = |v: &mut f32, to: f32, k: f32| {
            if *v == to {
                return false;
            }
            *v += (to - *v) * (dt * k).min(1.0);
            if (to - *v).abs() < 0.004 {
                *v = to;
            }
            true
        };
        moved |= ease(&mut self.morph, (self.screen == Screen::Done) as u32 as f32, if self.motion { 11.0 } else { 1e6 });
        for a in &mut self.aes {
            moved |= ease(&mut a.flash, 0.0, 4.0);
        }
        if self.push != 0.0 || self.push_speed != 0.0 {
            for _ in 0..4 {
                self.push_speed += (-self.push * 380.0 - self.push_speed * 17.0) * dt / 4.0;
                self.push += self.push_speed * dt / 4.0;
            }
            if self.push.abs() < 0.004 && self.push_speed.abs() < 0.05 {
                (self.push, self.push_speed) = (0.0, 0.0);
            }
            moved = true;
        }
        if self.clock - self.polled > 0.5 {
            self.polled = self.clock;
            if self.screen != Screen::Working {
                moved |= self.poll();
            }
        }
        moved
    }

    fn act(&mut self, a: Act) {
        match a {
            Act::Close => unsafe {
                if self.screen != Screen::Working {
                    let _ = DestroyWindow(self.hwnd);
                }
            },
            Act::Minimize => unsafe {
                let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
            },
            Act::Toggle(i) => self.aes[i].chosen = !self.aes[i].chosen,
            Act::ToggleFx => self.disable_fx = !self.disable_fx,
            Act::Install => self.start(Action::Install),
            Act::Uninstall => self.start(Action::Uninstall),
            Act::AskUninstall => {
                self.screen = Screen::Confirm;
                self.focus = None;
            }
            Act::Back if self.only_uninstall => self.act(Act::Close),
            Act::Back => {
                self.screen = Screen::Home;
                self.focus = None;
            }
            // el explorador abre el navegador sin los permisos de administrador del setup
            Act::Open(url) => {
                let _ = std::process::Command::new("explorer").arg(url).spawn();
            }
        }
        self.invalidate();
    }

    fn key(&mut self, k: VIRTUAL_KEY, shift: bool) {
        let n = self.regions.len();
        let focused = self.focus.and_then(|i| self.regions.get(i)).map(|r| r.1);
        match k {
            VK_ESCAPE => self.act(if self.screen == Screen::Confirm { Act::Back } else { Act::Close }),
            VK_TAB | VK_DOWN | VK_UP if n > 0 => {
                let back = k == VK_UP || shift;
                self.focus = Some(match self.focus {
                    None => if back { n - 1 } else { 0 },
                    Some(i) => (i + if back { n - 1 } else { 1 }) % n,
                });
                self.invalidate();
            }
            VK_SPACE => {
                if let Some(a) = focused {
                    self.act(a);
                }
            }
            VK_RETURN => match (focused, self.screen) {
                // en una fila, Enter instala, como en la consola
                (Some(a), _) if !matches!(a, Act::Toggle(_) | Act::ToggleFx) => self.act(a),
                (_, Screen::Home) => self.act(Act::Install),
                (_, Screen::Done) => self.act(Act::Close),
                _ => {}
            },
            _ => {}
        }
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

    /// Apunta una zona que se puede pulsar; dice si el ratón o el teclado están en ella.
    fn region(&mut self, p: &Painter, r: D2D_RECT_F, rad: f32, a: Act) -> bool {
        self.regions.push((r, a));
        let focused = self.focus == Some(self.regions.len() - 1);
        if focused {
            p.stroke(rect(r.left - 3.0, r.top - 3.0, r.right + 3.0, r.bottom + 3.0), rad + 3.0, self.t.accent, 0.9, 1.5);
        }
        focused || inside(&r, self.mouse.0, self.mouse.1)
    }

    /// Botón pegado a la derecha en `right`; devuelve dónde empieza.
    fn button(&mut self, p: &Painter, right: f32, top: f32, label: &str, primary: bool, enabled: bool, a: Act) -> f32 {
        let w = self.g.width_sp(&label.to_uppercase(), &self.g.f.btn, 1.0);
        let r = rect(right - (w + 44.0).max(if primary { 124.0 } else { 0.0 }), top, right, top + 36.0);
        let hot = enabled && self.region(p, r, 9.0, a);
        let t = &self.t;
        let alpha = if enabled { 1.0 } else { 0.4 };
        if primary && enabled {
            p.fill(r, 9.0, t.accent.mix(t.text, if hot { 0.25 } else { 0.0 }), 1.0);
        } else if primary || hot {
            p.fill(r, 9.0, t.surface0, if primary { 0.7 } else { 1.0 });
        }
        let c = if primary && enabled { on(t.accent) } else { t.text };
        p.caps(label, &self.g.f.btn, (r.left + r.right - w) / 2.0, r.top, r.bottom - r.top, c, alpha, 1.0);
        r.left
    }

    /// Casilla de una fila.
    fn check(&self, p: &Painter, right: f32, cy: f32, on_: bool) {
        let t = &self.t;
        let r = rect(right - 16.0, cy - 8.0, right, cy + 8.0);
        if on_ {
            p.fill(r, 5.0, t.accent, 1.0);
            p.text("\u{E73E}", &self.g.f.icon_sm, r, on(t.accent), 1.0, Align::Center);
        } else {
            p.stroke(r, 5.0, t.overlay, 0.8, 1.2);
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
        let (x, right, h) = (PAD, W - PAD, self.h);
        p.clear(t.crust);
        self.glow(&p);

        // ---- el nombre
        let done = self.screen == Screen::Done;
        let cy = 98.0;
        mark::draw(&p, x + 37.0, cy, 74.0, &t, self.morph, self.push);
        let nx = x + 90.0;
        let k = self.name as usize;
        // el espacio entre letras del nombre
        let sp = -0.4;
        p.caps(&NAME[..k], &self.big, nx, cy - 36.0, 72.0, t.text, 1.0, sp);
        let full = NAME.len();
        let cx = nx + if k == 0 { 0.0 } else { g.width_sp(&NAME[..k], &self.big, sp) + 7.0 };
        if self.name < full as f32 {
            p.fill(rect(cx, cy - 21.0, cx + 13.0, cy + 21.0), 3.0, t.accent, 1.0);
        }

        // ---- la consola
        let panel = rect(x, PANEL, right, h - 104.0);
        for i in 0..5 {
            let e = 3.0 * (i + 1) as f32;
            p.fill(rect(panel.left - e, panel.top - e + 7.0, panel.right + e, panel.bottom + e + 7.0), 13.0 + e, t.crust.mix(theme::Rgb(0.0, 0.0, 0.0), 0.7), if t.base.luma() < 0.5 { 0.10 } else { 0.022 });
        }
        p.fill(panel, 13.0, t.base, 1.0);
        let bar = rect(x, PANEL, right, PANEL + BAR);
        let line: String = self.typed.iter().collect();
        let lc = if self.screen == Screen::Failed { t.red } else { t.text };
        let glyph = if done { "\u{E73E}" } else if self.screen == Screen::Failed { "\u{E7BA}" } else { "\u{E76C}" };
        p.text(glyph, &f.icon, rect(x + 14.0, bar.top, x + 34.0, bar.bottom), if done { t.green } else if self.screen == Screen::Failed { t.red } else { t.accent }, 1.0, Align::Center);
        p.text(&line, &self.line, rect(x + 42.0, bar.top, right - 90.0, bar.bottom), lc, 1.0, Align::Left);
        let blocked = !self.blocked(if self.screen == Screen::Confirm { Action::Uninstall } else { Action::Install }).is_empty();
        let ready = self.screen == Screen::Home && !blocked && self.aes.iter().any(|a| a.chosen);
        if self.blink && !done && self.name >= full as f32 {
            let c = x + 42.0 + g.width(&line, &self.line) + 2.0;
            p.fill(rect(c, bar.top + 14.0, c + 2.0, bar.bottom - 14.0), 1.0, t.accent, 1.0);
        }
        if self.screen == Screen::Working {
            p.text(&format!("{}%", (self.bar * 100.0).round()), &f.mono, rect(right - 90.0, bar.top, right - 18.0, bar.bottom), t.subtext, 1.0, Align::Right);
        } else if ready {
            let kr = rect(right - 60.0, bar.top + 14.0, right - 14.0, bar.bottom - 14.0);
            p.fill(kr, 5.0, t.surface0, 1.0);
            p.text("Enter", &f.mono_sm, kr, t.subtext, 1.0, Align::Center);
        }
        p.line(x + 1.0, bar.bottom, right - 1.0, bar.bottom, t.surface0, 1.0, 1.0);
        if matches!(self.screen, Screen::Working | Screen::Done | Screen::Failed) {
            let c = if self.screen == Screen::Failed { t.red } else { t.accent.mix(t.green, self.morph) };
            p.fill(rect(x + 1.0, bar.bottom - 1.0, x + 1.0 + (right - x - 2.0) * self.bar.clamp(0.0, 1.0), bar.bottom + 1.0), 1.0, c, 1.0);
        }

        // ---- cada After Effects
        let mut y = bar.bottom + 8.0;
        let w = p.caps("After Effects", &f.cap, x + 14.0, y, 20.0, t.overlay, 1.0, 1.2);
        if !self.aes.is_empty() {
            p.text(&self.aes.len().to_string(), &f.mono_sm, rect(x + w + 19.0, y, x + w + 50.0, y + 20.0), t.overlay, 0.7, Align::Left);
        } else {
            p.text("Install After Effects first, then open this setup again.", &f.row, rect(x + 14.0, y + 24.0, right - 14.0, y + 24.0 + ROW), t.subtext, 1.0, Align::Left);
        }
        y += 24.0;
        let home = self.screen == Screen::Home;
        for i in 0..self.aes.len() {
            let r = rect(x + 6.0, y + 1.0, right - 6.0, y + ROW - 1.0);
            let hot = home && self.region(&p, r, 7.0, Act::Toggle(i));
            let a = &self.aes[i];
            if hot {
                p.fill(r, 7.0, t.accent, 0.14);
            }
            if a.flash > 0.0 {
                p.fill(r, 7.0, if self.action == Action::Install { t.green } else { t.subtext }, 0.22 * a.flash);
            }
            let (word, tone) = self.status(a);
            let quiet = home && !a.chosen || matches!(self.screen, Screen::Working | Screen::Done | Screen::Failed) && a.result.is_none() && word != "Waiting";
            let alpha = if quiet { 0.5 } else { 1.0 };
            let badge = vendor::Vendor { slug: "aftereffects".into(), mono: String::new(), name: String::new() };
            vendor::draw(&p, g, None, &badge, rect(r.left + 8.0, r.top, r.left + 28.0, r.bottom), t.accent, t.text, alpha);
            p.text(&format!("After Effects {}", a.ver), &f.query, rect(r.left + 38.0, r.top, r.right - 160.0, r.bottom), t.text, alpha, Align::Left);
            let mut rx = r.right - 10.0;
            let mid = (r.top + r.bottom) / 2.0;
            if home {
                self.check(&p, rx, mid, a.chosen);
                rx -= 26.0;
            } else if let Some(ok) = a.result {
                p.text(if ok { "\u{E73E}" } else { "\u{E711}" }, &f.icon, rect(rx - 16.0, r.top, rx, r.bottom), if ok { t.green } else { t.red }, 1.0, Align::Center);
                rx -= 26.0;
            }
            p.text(word, &f.row, rect(rx - 160.0, r.top, rx, r.bottom), tone, 1.0, Align::Right);
            y += ROW;
        }
        if self.aes.is_empty() {
            y += ROW;
        }

        // ---- FXConsole
        if !self.fx.is_empty() {
            y += 6.0;
            p.caps("FXConsole", &f.cap, x + 14.0, y, 20.0, t.overlay, 1.0, 1.2);
            y += 24.0;
            let r = rect(x + 6.0, y, right - 6.0, y + 42.0);
            if home && self.region(&p, r, 7.0, Act::ToggleFx) {
                p.fill(r, 7.0, t.accent, 0.14);
            }
            let removing = self.screen == Screen::Confirm || !home && self.action == Action::Uninstall;
            let alpha = if self.disable_fx || removing { 1.0 } else { 0.6 };
            let badge = vendor::Vendor { slug: "videocopilot".into(), mono: "FX".into(), name: String::new() };
            vendor::draw(&p, g, None, &badge, rect(r.left + 8.0, r.top, r.left + 28.0, r.bottom), t.peach, t.text, alpha);
            let (a, b) = if removing {
                ("Bring FXConsole back", "If this setup set it aside")
            } else {
                ("Set FXConsole aside", "Kept in Documents. Uninstalling AeConsole brings it back")
            };
            p.text(a, &f.query, rect(r.left + 38.0, r.top + 3.0, r.right - 60.0, r.top + 22.0), t.text, alpha, Align::Left);
            p.text(b, &f.small, rect(r.left + 38.0, r.top + 21.0, r.right - 60.0, r.bottom - 4.0), t.overlay, 1.0, Align::Left);
            let mid = (r.top + r.bottom) / 2.0;
            if home {
                self.check(&p, r.right - 10.0, mid, self.disable_fx);
            } else if let Some(ok) = self.fx_result {
                p.text(if ok { "\u{E73E}" } else { "\u{E711}" }, &f.icon, rect(r.right - 26.0, r.top, r.right - 10.0, r.bottom), if ok { t.green } else { t.red }, 1.0, Align::Center);
            }
        }
        p.stroke(panel, 13.0, t.surface1, 0.8, 1.0);

        // ---- qué pasa, en una línea
        let my = panel.bottom + 14.0;
        let mr = rect(x + 2.0, my, right, my + 20.0);
        let open = listed(&self.blocked(if self.screen == Screen::Confirm { Action::Uninstall } else { Action::Install }));
        match self.screen {
            Screen::Home | Screen::Confirm if blocked => p.text(&format!("Save your work and close After Effects {open} to continue."), &f.row_med, mr, t.peach, 1.0, Align::Left),
            Screen::Home if self.aes.is_empty() => {}
            Screen::Home if !self.aes.iter().any(|a| a.chosen) => p.text("Click a version to choose it.", &f.row, mr, t.subtext, 1.0, Align::Left),
            Screen::Home if self.verb() == "Reinstall" => p.text("This version is already installed. Reinstall it if something is wrong.", &f.row, mr, t.subtext, 1.0, Align::Left),
            Screen::Home if self.aes.len() > 1 => p.text("Click a version to leave it out.", &f.row, mr, t.subtext, 1.0, Align::Left),
            Screen::Confirm => p.text("Your settings, favorites and aliases stay on this computer.", &f.row, mr, t.subtext, 1.0, Align::Left),
            Screen::Done if self.action == Action::Install => {
                let s = "Open After Effects and press";
                p.text(s, &f.row, mr, t.subtext, 1.0, Align::Left);
                let kx = mr.left + g.width(s, &f.row) + 8.0;
                let kw = g.width(&self.hotkey, &f.mono) + 14.0;
                p.fill(rect(kx, my, kx + kw, my + 20.0), 5.0, t.surface0, 1.0);
                p.text(&self.hotkey, &f.mono, rect(kx, my, kx + kw, my + 20.0), t.text, 1.0, Align::Center);
            }
            Screen::Failed => p.text(&self.problem.clone(), &f.row, mr, t.red, 1.0, Align::Left),
            _ => {}
        }

        // ---- botones
        let top = h - 24.0 - 36.0;
        match self.screen {
            Screen::Home if self.aes.is_empty() => {
                let l = self.button(&p, right, top, "Close", true, true, Act::Close);
                if self.installed() {
                    self.button(&p, l - 8.0, top, "Uninstall", false, true, Act::AskUninstall);
                }
            }
            Screen::Home => {
                let l = self.button(&p, right, top, self.verb(), true, ready, Act::Install);
                if self.installed() {
                    self.button(&p, l - 8.0, top, "Uninstall", false, true, Act::AskUninstall);
                }
            }
            Screen::Confirm => {
                let l = self.button(&p, right, top, "Uninstall", true, !blocked, Act::Uninstall);
                self.button(&p, l - 8.0, top, if self.only_uninstall { "Cancel" } else { "Back" }, false, true, Act::Back);
            }
            Screen::Working => {}
            Screen::Done => {
                self.button(&p, right, top, "Close", true, true, Act::Close);
            }
            Screen::Failed => {
                let again = if self.action == Action::Install { Act::Install } else { Act::Uninstall };
                let l = self.button(&p, right, top, "Try again", true, true, again);
                self.button(&p, l - 8.0, top, "Close", false, true, Act::Close);
            }
        }

        // ---- autor y controles de la ventana
        let aw = g.width("xjuanfxx", &f.small);
        let ar = rect(x - 4.0, top + 6.0, x + aw + 8.0, top + 30.0);
        let hot = self.region(&p, ar, 6.0, Act::Open(AUTHOR));
        p.text("xjuanfxx", &f.small, rect(x + 2.0, ar.top, x + aw + 12.0, ar.bottom), if hot { t.text } else { t.overlay }, 1.0, Align::Left);
        p.text(&format!("Setup {VERSION}"), &f.mono_sm, rect(x + 2.0, 14.0, x + 160.0, 38.0), t.overlay, 1.0, Align::Left);
        let gr = rect(W - 146.0, 14.0, W - 88.0, 38.0);
        let hot = self.region(&p, gr, 7.0, Act::Open(REPO));
        p.fill(gr, 7.0, if hot { t.surface1 } else { t.surface0 }, 0.9);
        p.text("GitHub", &f.small, gr, if hot { t.text } else { t.subtext }, 1.0, Align::Center);
        for (a, l, icon) in [(Act::Minimize, W - 76.0, "\u{E921}"), (Act::Close, W - 44.0, "\u{E8BB}")] {
            if a == Act::Close && self.screen == Screen::Working {
                continue;
            }
            let r = rect(l, 12.0, l + 28.0, 40.0);
            let hot = self.region(&p, r, 7.0, a);
            if hot {
                p.fill(r, 7.0, if a == Act::Close { t.red } else { t.surface0 }, if a == Act::Close { 0.9 } else { 1.0 });
            }
            p.text(icon, &f.icon_sm, r, if hot && a == Act::Close { on(t.red) } else { t.subtext }, 1.0, Align::Center);
        }
    }

    /// Luz del color del tema detrás del nombre.
    fn glow(&self, p: &Painter) {
        let c = self.t.accent.mix(self.t.green, self.morph);
        // más viva que el color del tema: tan tenue se vería gris
        let l = c.luma();
        let c = theme::Rgb(l, l, l).mix(c, 1.5);
        let stops: Vec<_> = (0..=8)
            .map(|i| {
                let u = i as f32 / 8.0;
                D2D1_GRADIENT_STOP { position: u, color: col(c, 0.30 * (1.0 - u * u * (3.0 - 2.0 * u))) }
            })
            .collect();
        let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES { center: v2(W * 0.42, 84.0), gradientOriginOffset: v2(0.0, 0.0), radiusX: 400.0, radiusY: 210.0 };
        unsafe {
            if let Ok(b) = p.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).and_then(|s| p.rt.CreateRadialGradientBrush(&props, None, &s)) {
                p.rt.FillRectangle(&rect(0.0, 0.0, W, self.h), &b);
            }
        }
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
        // la ventana se arrastra desde arriba, menos donde hay botones
        WM_NCHITTEST => {
            let mut pt = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
            let _ = ScreenToClient(hwnd, &mut pt);
            let (x, y) = (pt.x as f32 / s, pt.y as f32 / s);
            let free = with(|a| !a.regions.iter().any(|(r, _)| inside(r, x, y))).unwrap_or(false);
            LRESULT(if free && y < PANEL { HTCAPTION } else { HTCLIENT } as isize)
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
            with(|a| {
                a.focus = None;
                if let Some(x) = a.regions.iter().rev().find(|(r, _)| inside(r, lo, hi)).map(|r| r.1) {
                    a.act(x)
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            with(|a| a.key(VIRTUAL_KEY(wp.0 as u16), shift));
            LRESULT(0)
        }
        WM_TIMER => {
            LAST.with(|l| {
                let dt = l.replace(Instant::now()).elapsed().as_secs_f32().min(0.05);
                with(|a| {
                    // fundido de entrada
                    if a.clock < 0.3 {
                        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), ((a.clock / 0.18).min(1.0) * 255.0) as u8, LWA_ALPHA);
                    }
                    if a.tick(dt) {
                        a.invalidate();
                    }
                });
            });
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

thread_local! {
    static LAST: std::cell::Cell<Instant> = std::cell::Cell::new(Instant::now());
}

fn set_chrome(hwnd: HWND, t: &Theme) {
    unsafe {
        let round: u32 = 2;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), &round as *const _ as *const _, 4);
        let c: u32 = t.surface1.to_colorref();
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(34), &c as *const _ as *const _, 4);
        let dark: u32 = (t.crust.luma() < 0.5) as u32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(20), &dark as *const _ as *const _, 4);
    }
}

/// `AeConsole-Setup.exe --render <png> <estado> [tema]`: imagen de la ventana (para revisar el diseño).
/// Con el estado `film`, `<png>` es una carpeta: la instalación entera, 30 imágenes por segundo.
fn render(out: &str, screen: &str, theme_id: Option<&String>) {
    let mut app = App::new(192.0);
    if let Some(id) = theme_id {
        app.t = resolve_theme(id);
    }
    let settle = |a: &mut App, secs: f32| (0..(secs * 60.0) as u32).for_each(|_| _ = a.tick(1.0 / 60.0));
    if screen == "film" {
        app.motion = true;
        let _ = fs::create_dir_all(out);
        let n = app.aes.len();
        for i in 0..(7.6 * 30.0) as usize {
            let at = i as f32 / 30.0;
            if at >= 2.0 && app.screen == Screen::Home {
                app.begin(Action::Install);
            }
            let k = ((at - 2.35) / 0.42).floor();
            if app.screen == Screen::Working && k >= 0.0 {
                let mut p = app.prog.lock().unwrap();
                while p.log.len() <= (k as usize).min(n) {
                    let row = if p.log.len() < n { Row::Ae(p.log.len()) } else { Row::Fx };
                    p.log.push((row, Ok(())));
                }
                p.done = p.log.len() as f32 / (n + 1) as f32;
                p.finished = k as usize > n;
            }
            app.tick(1.0 / 60.0);
            app.tick(1.0 / 60.0);
            save(&mut app, &format!("{out}/{i:04}.png"));
        }
        return;
    }
    match screen {
        "update" | "confirm" => app.aes.iter_mut().for_each(|a| a.state = State::Other),
        "current" => app.aes.iter_mut().for_each(|a| a.state = State::Current),
        "aeopen" => app.aes.iter_mut().take(1).for_each(|a| a.open = true),
        "skip" => app.aes.iter_mut().take(1).for_each(|a| a.chosen = false),
        "none" => app.aes.clear(),
        _ => {}
    }
    match screen {
        "confirm" => app.screen = Screen::Confirm,
        "apps" => app.ask_uninstall(),
        "working" | "done" | "failed" => {
            app.begin(Action::Install);
            let mut p = app.prog.lock().unwrap();
            p.log.push((Row::Ae(0), Ok(())));
            p.done = 0.5;
            if screen != "working" {
                p.log.push((Row::Ae(1), if screen == "done" { Ok(()) } else { Err("After Effects 2026: Access is denied. (os error 5)".into()) }));
                p.log.push((Row::Ae(2), Ok(())));
                p.log.push((Row::Fx, Ok(())));
                p.done = 1.0;
                p.finished = true;
            }
        }
        "focus" => app.focus = Some(1),
        _ => {}
    }
    app.polled = f32::MAX;
    settle(&mut app, 3.0);
    app.blink = true;
    save(&mut app, out);
}

fn save(app: &mut App, out: &str) {
    use windows::Win32::Graphics::Imaging::*;
    unsafe {
        let (pw, ph) = ((W * 2.0) as u32, (app.h * 2.0) as u32);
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

/// `--silent`: sin ventana. Devuelve 0 si salió bien, 1 si algo falló, 2 si no hay nada que hacer
/// y 3 si hay que cerrar After Effects. No aparta FXConsole: eso se elige en la ventana.
fn silent(action: Action) -> i32 {
    let app = App::new(96.0);
    if !app.blocked(action).is_empty() {
        return 3;
    }
    let Some(plan) = app.plan(action, vec![]) else { return 2 };
    if REHEARSAL {
        return 0;
    }
    // todos los pasos, aunque alguno falle
    let bad = steps(plan).into_iter().filter_map(|s| s()).filter(|(_, r)| r.is_err()).count();
    (bad > 0) as i32
}

fn main() {
    let code = open();
    if code != 0 {
        std::process::exit(code);
    }
}

fn open() -> i32 {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let args: Vec<String> = std::env::args().collect();
        if args.len() >= 4 && args[1] == "--render" {
            render(&args[2], &args[3], args.get(4));
            return 0;
        }
        let has = |x: &str| args.iter().skip(1).any(|a| a == x);
        if has("--silent") {
            let code = silent(if has("--uninstall") { Action::Uninstall } else { Action::Install });
            let _ = fs::remove_dir_all(settings::dir());
            return code;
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
        let mut app = App::new(dpi);
        if has("--uninstall") {
            app.ask_uninstall();
        }
        let (w, h) = ((W * s) as i32, (app.h * s) as i32);
        let wa = mi.rcWork;
        let x = wa.left + (wa.right - wa.left - w) / 2;
        let y = wa.top + (wa.bottom - wa.top - h) / 2;
        let hwnd = CreateWindowExW(WS_EX_APPWINDOW | WS_EX_LAYERED, w!("AeConsoleSetup"), w!("AeConsole Setup"), WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU, x, y, w, h, None, None, Some(inst), None).unwrap();
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        app.hwnd = hwnd;
        set_chrome(hwnd, &app.t);
        APP.with(|a| *a.borrow_mut() = Some(app));
        LAST.with(|l| l.set(Instant::now()));
        SetTimer(Some(hwnd), TIMER, 16, None);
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
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Una clave del usuario y una carpeta temporal: las pruebas no tocan las aplicaciones de Windows.
    fn site(dir: &Path, name: &str) -> apps::Site {
        apps::Site::new(windows::Win32::System::Registry::HKEY_CURRENT_USER, &format!(r"Software\AeConsoleSetupTest-{}-{name}", std::process::id()), dir.join("AeConsole"))
    }

    fn play(plan: Plan) -> Vec<(Row, Result<(), String>)> {
        steps(plan).into_iter().filter_map(|s| s()).collect()
    }

    /// Instalar en una de dos versiones, y desinstalar: cada archivo queda donde estaba.
    #[test]
    fn installs_and_puts_everything_back() {
        let dir = std::env::temp_dir().join(format!("aeconsole-setup-test-{}", std::process::id()));
        let plug = |v: &str| dir.join(v).join("Plug-ins");
        for v in ["2025", "2026"] {
            fs::create_dir_all(plug(v).join("VideoCopilot")).unwrap();
            fs::write(plug(v).join("VideoCopilot/FXConsole.aex"), v).unwrap();
        }
        let fx: Vec<_> = ["2025", "2026"].iter().map(|v| plug(v).join("VideoCopilot").join("FXConsole.aex")).collect();
        let site = site(&dir, "all");
        let setup = dir.join("descarga.exe");
        fs::write(&setup, "setup").unwrap();
        let plan = |action| Plan { action, aes: vec![(1, "2026".into(), plug("2026"))], fx: fx.clone(), backup: dir.join("backup"), vendors: dir.join("vendors"), site: site.clone(), setup: setup.clone() };

        let log = play(plan(Action::Install));
        assert!(log.iter().all(|l| l.1.is_ok()), "{log:?}");
        assert_eq!(log[0].0, Row::Ae(1));
        assert!(Ae::new("2026".into(), plug("2026")).state == State::Current);
        assert!(Ae::new("2025".into(), plug("2025")).state == State::Absent);
        // solo se aparta el FXConsole de la versión elegida
        assert!(!fx[1].exists() && fx[0].exists());
        assert_eq!(fs::read_to_string(dir.join("backup/2026/FXConsole.aex")).unwrap(), "2026");
        assert_eq!(fs::read_dir(dir.join("vendors")).map(|d| d.count()).unwrap_or(0), LOGOS.len());
        // queda en las aplicaciones de Windows, con su propia copia del setup
        assert!(site.exists());
        assert_eq!(fs::read_to_string(site.copy()).unwrap(), "setup");

        let log = play(plan(Action::Uninstall));
        assert!(log.iter().all(|l| l.1.is_ok()) && log.len() == 3, "{log:?}");
        assert!(!site.exists() && !site.copy().parent().unwrap().exists());
        assert!(!plug("2026").join("AeConsole.aex").exists());
        assert_eq!(fs::read_to_string(&fx[1]).unwrap(), "2026");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_copy_is_reported() {
        let site = site(&std::env::temp_dir().join("aeconsole-setup-test-v"), "failed");
        let log = play(Plan { action: Action::Install, aes: vec![(0, "2026".into(), PathBuf::from(r"Z:\no\existe"))], fx: vec![], backup: PathBuf::new(), vendors: std::env::temp_dir().join("aeconsole-setup-test-v"), site: site.clone(), setup: PathBuf::new() });
        // sin instalar en ninguna versión, no aparece en Windows
        assert!(!site.exists());
        assert!(log[0].1.as_ref().unwrap_err().starts_with("After Effects 2026:"));
        let _ = fs::remove_dir_all(std::env::temp_dir().join("aeconsole-setup-test-v"));
    }

    /// Desinstalar desde Windows: el setup que se borra es el que está abierto.
    #[test]
    fn the_open_copy_goes_away() {
        let dir = std::env::temp_dir().join(format!("aeconsole-setup-test-open-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let site = site(&dir, "open");
        let ping = PathBuf::from(std::env::var("SystemRoot").unwrap()).join(r"System32\PING.EXE");
        site.register(&ping, "1.2.3", 2048).unwrap();
        // otra vez, desde la propia copia
        site.register(&site.copy(), "1.2.4", 2048).unwrap();
        let mut open = std::process::Command::new(site.copy()).args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let r = site.unregister();
        let left = site.copy().exists() || site.copy().parent().unwrap().exists() || site.exists();
        let _ = open.kill();
        let _ = open.wait();
        let _ = fs::remove_file(std::env::temp_dir().join(format!("AeConsole-Setup-{}.old", std::process::id())));
        assert!(r.is_ok() && !left);
        // y repetirlo no es un error
        assert!(site.unregister().is_ok());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_the_open_version_blocks() {
        let plug = |v: &str| PathBuf::from(format!(r"C:\Program Files\Adobe\Adobe After Effects {v}\Support Files\Plug-ins"));
        let running = [Some(PathBuf::from(r"c:\program files\adobe\Adobe After Effects 2026\Support Files"))];
        assert!(is_open(&plug("2026"), &running) && !is_open(&plug("2025"), &running));
        // si no se sabe cuál está abierto, estorban todos
        assert!(is_open(&plug("2025"), &[None]));
        assert_eq!(listed(&["2024", "2026", "2027"]), "2024, 2026 and 2027");
    }
}
