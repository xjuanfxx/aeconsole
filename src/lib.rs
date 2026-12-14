//! AeConsole: buscador rápido de efectos, presets y comandos para After Effects (Windows).
//!
//! Cómo está montado:
//! - Hilo principal de AE: un gancho de teclado (WH_KEYBOARD, solo de ese hilo) detecta el atajo
//!   (Ctrl+Space por defecto) y un "idle hook" ejecuta los trabajos que tocan el proyecto (ExtendScript).
//! - Hilo propio de la interfaz: la ventana de búsqueda (Direct2D/DirectWrite). Al tener su propia cola
//!   de mensajes, AE nunca ve lo que se escribe en ella (no se disparan atajos de AE al teclear).

mod ae;
mod capture;
mod gfx;
mod menu;
mod search;
mod settings;
mod settings_ui;
mod theme;
mod ui;
mod vendor;

use search::{Item, Kind};
use settings::Settings;
use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, GetForegroundWindow, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, WH_KEYBOARD};

pub fn log(msg: &str) {
    let d = settings::dir();
    let _ = std::fs::create_dir_all(&d);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(d.join("aeconsole.log")) {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "[{t}] {msg}");
    }
}

/// Lo que comparten el hilo principal y el de la interfaz.
pub struct Shared {
    pub settings: Settings,
    pub settings_mtime: Option<std::time::SystemTime>,
    pub items: Arc<Vec<Item>>,
    pub(crate) effects: Vec<(String, String, String)>,
    pub(crate) presets: Vec<(String, String, String)>,
    pub ctx: Context,
}

/// Estado de AE en el momento de abrir la consola.
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub comp: Option<String>,
    pub layers: u32,
}

pub static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(|| {
    Mutex::new(Shared {
        settings: Settings::default(),
        settings_mtime: None,
        items: Arc::new(vec![]),
        effects: vec![],
        presets: vec![],
        ctx: Context::default(),
    })
});

/// Trabajos para el hilo principal de AE.
#[derive(Debug)]
pub enum Job {
    Open,
    Apply { key: String, adjustment: bool },
    Capture(capture::Mode),
    Reload,
}

static JOBS: Mutex<VecDeque<(Job, std::time::Instant)>> = Mutex::new(VecDeque::new());

pub fn push_job(j: Job) {
    JOBS.lock().unwrap().push_back((j, std::time::Instant::now()));
    ae::wake_main_thread();
    // despierta el bucle de mensajes de AE para que llame a los idle hooks enseguida
    let h = ae::cached_main_hwnd();
    if !h.is_null() {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(Some(windows::Win32::Foundation::HWND(h)), 0 /* WM_NULL */, WPARAM(0), LPARAM(0));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Atajo de teclado (gancho del hilo principal de AE)

static HOOK: AtomicIsize = AtomicIsize::new(0);
static SWALLOW_UP: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Debug)]
enum Bind {
    Open,
    Frame,
    Apply(String),
}

/// atajos empaquetados (tecla | ctrl<<16 | shift<<17 | alt<<18) → acción
static BINDINGS: Mutex<Vec<(u32, Bind)>> = Mutex::new(Vec::new());

pub fn pack(hk: settings::Hotkey) -> u32 {
    hk.vk as u32 | (hk.ctrl as u32) << 16 | (hk.shift as u32) << 17 | (hk.alt as u32) << 18
}

fn pressed(vk: u32) -> u32 {
    let down = |k: u16| unsafe { GetKeyState(k as i32) } < 0;
    vk | (down(VK_CONTROL.0) as u32) << 16 | (down(VK_SHIFT.0) as u32) << 17 | (down(VK_MENU.0) as u32) << 18
}

/// Vuelve a leer los atajos de los ajustes (abrir consola, frame rápido y atajos por efecto).
pub fn apply_bindings(st: &Settings) {
    let mut v = vec![];
    let open = settings::parse_hotkey(&st.hotkey).or_else(|| settings::parse_hotkey("Ctrl+Space")).unwrap();
    v.push((pack(open), Bind::Open));
    if let Some(f) = settings::parse_hotkey(&st.frame_hotkey) {
        v.push((pack(f), Bind::Frame));
    }
    for (combo, key) in &st.shortcuts {
        if let Some(h) = settings::parse_hotkey(combo) {
            v.push((pack(h), Bind::Apply(key.clone())));
        }
    }
    *BINDINGS.lock().unwrap() = v;
}

/// ¿Esta tecla (con los modificadores pulsados ahora) es el atajo de abrir la consola?
pub fn hotkey_matches(vk: u32) -> bool {
    let p = pressed(vk);
    BINDINGS.lock().map(|b| b.iter().any(|(k, a)| *k == p && matches!(a, Bind::Open))).unwrap_or(false)
}

/// Otro atajo ya usa esta combinación (para avisar en los ajustes).
pub fn binding_owner(combo: &str) -> Option<String> {
    let p = pack(settings::parse_hotkey(combo)?);
    let b = BINDINGS.lock().ok()?;
    let (_, a) = b.iter().find(|(k, _)| *k == p)?;
    Some(match a {
        Bind::Open => "Open console".into(),
        Bind::Frame => "Quick frame export".into(),
        Bind::Apply(k) => SHARED.lock().ok()?.items.iter().find(|i| &i.key == k).map(|i| i.name.clone()).unwrap_or_else(|| k.clone()),
    })
}

unsafe extern "system" fn keyboard_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == 0 {
        let vk = wp.0 as u32;
        let up = (lp.0 >> 31) & 1 == 1;
        let repeat = (lp.0 >> 30) & 1 == 1;
        if up {
            if SWALLOW_UP.load(Ordering::Relaxed) == vk && vk != 0 {
                SWALLOW_UP.store(0, Ordering::Relaxed);
                return LRESULT(1);
            }
        } else if !matches!(vk, 0x10 | 0x11 | 0x12) {
            let p = pressed(vk);
            let act = BINDINGS.lock().ok().and_then(|b| b.iter().find(|(k, _)| *k == p).map(|(_, a)| a.clone()));
            if let Some(a) = act {
                if !repeat {
                    match a {
                        Bind::Open => {
                            ui::remember_foreground(GetForegroundWindow());
                            push_job(Job::Open);
                        }
                        Bind::Frame => push_job(Job::Capture(capture::Mode::Default)),
                        Bind::Apply(key) => push_job(Job::Apply { key, adjustment: false }),
                    }
                }
                SWALLOW_UP.store(vk, Ordering::Relaxed);
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

// ---------------------------------------------------------------------------------------------
// Trabajos en el hilo principal

/// Recarga settings.json si cambió en disco.
pub fn refresh_settings(sh: &mut Shared) {
    let m = settings::mtime();
    if m.is_none() || m != sh.settings_mtime {
        sh.settings = settings::load();
        sh.settings_mtime = settings::mtime();
        apply_bindings(&sh.settings);
        sh.items = Arc::new(build_items(&sh.effects, &sh.presets, &sh.settings));
    }
}

fn load_effects() -> Vec<(String, String, String)> {
    let script = r#"(function(){var e=app.effects,o=[];for(var i=0;i<e.length;i++){o.push(e[i].displayName+"\u0001"+e[i].matchName+"\u0001"+e[i].category);}return o.join("\u0002");})()"#;
    match ae::run_script(script) {
        Ok(s) => s
            .split('\u{2}')
            .filter_map(|r| {
                let mut p = r.split('\u{1}');
                let (n, m, c) = (p.next()?, p.next()?, p.next()?);
                // sin categoría = efectos internos que AE no enseña en el menú
                (!n.is_empty() && !c.is_empty()).then(|| (n.to_string(), m.to_string(), c.to_string()))
            })
            .collect(),
        Err(e) => {
            log(&format!("no se pudo leer la lista de efectos: {e}"));
            vec![]
        }
    }
}

fn load_presets(extra: &[String]) -> Vec<(String, String, String)> {
    let mut roots: Vec<(std::path::PathBuf, &str)> = vec![];
    if let Ok(s) = ae::run_script(r#"Folder.appPackage.fsName+"\u0001"+Folder.myDocuments.fsName"#) {
        let mut p = s.split('\u{1}');
        if let (Some(app), Some(docs)) = (p.next(), p.next()) {
            let app = std::path::PathBuf::from(app);
            roots.push((app.join("Presets"), "Presets"));
            // "Adobe After Effects 2027" → Documentos\Adobe\After Effects 2027\User Presets
            if let Some(year) = app.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str()).and_then(|n| n.rsplit(' ').next()) {
                roots.push((std::path::PathBuf::from(docs).join("Adobe").join(format!("After Effects {year}")).join("User Presets"), "User Presets"));
            }
        }
    }
    for e in extra {
        roots.push((std::path::PathBuf::from(e), "Presets"));
    }
    let mut out = vec![];
    for (root, label) in roots {
        walk(&root, &root, label, &mut out, 0);
    }
    out.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    out
}

fn walk(root: &std::path::Path, dir: &std::path::Path, label: &str, out: &mut Vec<(String, String, String)>, depth: u32) {
    if depth > 8 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(root, &p, label, out, depth + 1);
        } else if p.extension().map(|x| x.eq_ignore_ascii_case("ffx")).unwrap_or(false) {
            let name = p.file_stem().unwrap().to_string_lossy().into_owned();
            let rel = p.parent().and_then(|d| d.strip_prefix(root).ok()).map(|r| r.display().to_string()).unwrap_or_default();
            let detail = if rel.is_empty() { label.to_string() } else { rel.replace('\\', " › ") };
            out.push((name, p.display().to_string(), detail));
        }
    }
}

pub fn rebuild_items(sh: &mut Shared) {
    sh.items = Arc::new(build_items(&sh.effects, &sh.presets, &sh.settings));
}

pub fn build_items(effects: &[(String, String, String)], presets: &[(String, String, String)], st: &Settings) -> Vec<Item> {
    let mut v = Vec::with_capacity(effects.len() + presets.len() + 40);
    vendor::learn(effects);
    for (n, m, c) in effects {
        if !st.show_obsolete && c.trim_start_matches('_').eq_ignore_ascii_case("Obsolete") {
            continue;
        }
        let cat = vendor::display_category(m, c).unwrap_or_else(|| c.clone());
        v.push(Item::new(Kind::Effect { match_name: m.clone() }, n.clone(), cat));
    }
    for (n, p, d) in presets {
        v.push(Item::new(Kind::Preset { path: p.clone() }, n.clone(), d.clone()));
    }
    let cmd = |id: &str, name: &str, detail: &str| Item::new(Kind::Command { id: id.into() }, name.into(), detail.into());
    v.push(cmd("frame-default", "Quick frame export", "Frame"));
    v.push(cmd("frame-clipboard", "Copy frame to clipboard", "Frame"));
    v.push(cmd("frame-png", "Export frame as PNG", "Frame"));
    v.push(cmd("frame-jpg", "Export frame as JPG", "Frame"));
    v.push(cmd("frame-saveas", "Export frame as…", "Frame"));
    v.push(cmd("frame-folder", "Open frames folder", "Frame"));
    v.push(cmd("settings", "Settings", "AeConsole"));
    v.push(cmd("reload", "Reload effects & presets", "AeConsole"));
    v.push(cmd(&format!("theme:{}", theme::AETINT_ID), "Theme: AeTint (follow live palette)", "Theme"));
    for t in theme::builtin() {
        v.push(cmd(&format!("theme:{}", t.id), &format!("Theme: {}", t.name), "Theme"));
    }
    for t in &st.custom_themes {
        v.push(cmd(&format!("theme:{}", t.id), &format!("Theme: {}", t.name), "Theme (custom)"));
    }
    v
}

fn ensure_loaded(force: bool) {
    let need = force || SHARED.lock().unwrap().effects.is_empty();
    if !need {
        return;
    }
    let effects = load_effects();
    let extra = SHARED.lock().unwrap().settings.extra_preset_folders.clone();
    let presets = load_presets(&extra);
    log(&format!("{} efectos, {} presets", effects.len(), presets.len()));
    let mut sh = SHARED.lock().unwrap();
    sh.effects = effects;
    sh.presets = presets;
    sh.items = Arc::new(build_items(&sh.effects, &sh.presets, &sh.settings));
}

fn query_context() -> Context {
    let r = ae::run_script(r#"(function(){var c=app.project.activeItem;if(!c||!(c instanceof CompItem))return "";return c.selectedLayers.length+"\u0001"+c.name;})()"#);
    match r {
        Ok(s) if !s.is_empty() => {
            let mut p = s.splitn(2, '\u{1}');
            let layers = p.next().and_then(|n| n.parse().ok()).unwrap_or(0);
            Context { comp: p.next().map(String::from), layers }
        }
        _ => Context::default(),
    }
}

const JS_HELPERS: &str = r#"
function aecAdj(c, name, above){
  var l = c.layers.addSolid([1,1,1], name, c.width, c.height, c.pixelAspect, c.duration);
  l.adjustmentLayer = true; l.label = 5;
  if (above) { l.moveBefore(above); l.inPoint = above.inPoint; l.outPoint = above.outPoint; }
  return l;
}
function aecTop(L){ var t = L[0]; for (var i=1;i<L.length;i++) if (L[i].index < t.index) t = L[i]; return t; }
"#;

fn apply(key: &str, adjustment: bool) -> Result<String, String> {
    let (item_name, body) = {
        let sh = SHARED.lock().unwrap();
        let it = sh.items.iter().find(|i| i.key == key).cloned().ok_or("item not found")?;
        let adj_empty = sh.settings.adjustment_layer_when_nothing_selected;
        let body = match &it.kind {
            Kind::Effect { match_name } => format!(
                r#"
var mn={mn}, nm={nm}, forceAdj={fa}, adjEmpty={ae};
var c=app.project.activeItem;
if(!c||!(c instanceof CompItem)) return "ERR:Open a composition first";
var L=c.selectedLayers, out=[], n=0;
app.beginUndoGroup("AeConsole: "+nm);
try {{
  if (forceAdj) L=[aecAdj(c, nm, L.length?aecTop(L):null)];
  else if (L.length==0) {{ if(!adjEmpty) return "ERR:Select a layer first"; L=[aecAdj(c, nm, null)]; }}
  for (var i=0;i<L.length;i++) {{
    var fx=L[i].property("ADBE Effect Parade");
    if (fx && fx.canAddProperty(mn)) {{ fx.addProperty(mn); n++; }}
  }}
}} finally {{ app.endUndoGroup(); }}
if (n==0) return "ERR:"+nm+" can't be applied to this layer";
return "OK:"+nm+" → "+(n==1?L[0].name:n+" layers");
"#,
                mn = ae::js_str(match_name),
                nm = ae::js_str(&it.name),
                fa = adjustment,
                ae = adj_empty
            ),
            Kind::Preset { path } => format!(
                r#"
var f=new File({p}), nm={nm}, forceAdj={fa}, adjEmpty={ae};
if(!f.exists) return "ERR:Preset file not found";
var c=app.project.activeItem;
if(!c||!(c instanceof CompItem)) return "ERR:Open a composition first";
var L=c.selectedLayers, n=0, keep=[];
for (var i=0;i<L.length;i++) keep.push(L[i]);
app.beginUndoGroup("AeConsole: "+nm);
try {{
  if (forceAdj) L=[aecAdj(c, nm, L.length?aecTop(L):null)];
  else if (L.length==0) {{ if(!adjEmpty) return "ERR:Select a layer first"; L=[aecAdj(c, nm, null)]; }}
  for (var i=0;i<L.length;i++) {{
    for (var j=1;j<=c.numLayers;j++) c.layer(j).selected=false;
    L[i].selected=true;
    L[i].applyPreset(f); n++;
  }}
  for (var j=1;j<=c.numLayers;j++) c.layer(j).selected=false;
  for (var i=0;i<keep.length;i++) try{{keep[i].selected=true;}}catch(e){{}}
}} finally {{ app.endUndoGroup(); }}
return "OK:"+nm+" → "+(n==1?L[0].name:n+" layers");
"#,
                p = ae::js_str(path),
                nm = ae::js_str(&it.name),
                fa = adjustment,
                ae = adj_empty
            ),
            Kind::Command { .. } => return Err("not an effect".into()),
        };
        (it.name, body)
    };
    let script = format!("(function(){{{JS_HELPERS}\n{body}}})()");
    let r = ae::run_script(&script).map_err(|e| format!("{item_name}: {e}"))?;
    if let Some(m) = r.strip_prefix("ERR:") {
        Err(m.to_string())
    } else {
        let mut sh = SHARED.lock().unwrap();
        sh.settings.bump(key);
        settings::save(&sh.settings);
        sh.settings_mtime = settings::mtime();
        Ok(r.trim_start_matches("OK:").to_string())
    }
}

fn run_jobs() {
    loop {
        let job = JOBS.lock().unwrap().pop_front();
        let Some((job, queued)) = job else { break };
        let wait = queued.elapsed().as_millis();
        let start = std::time::Instant::now();
        let label = match &job {
            Job::Open => "open".to_string(),
            Job::Apply { key, .. } => format!("apply {key}"),
            Job::Capture(_) => "capture".into(),
            Job::Reload => "reload".into(),
        };
        match job {
            Job::Open => {
                if ui::is_visible() {
                    ui::hide();
                    continue;
                }
                {
                    let mut sh = SHARED.lock().unwrap();
                    refresh_settings(&mut sh);
                }
                ensure_loaded(false);
                let ctx = query_context();
                SHARED.lock().unwrap().ctx = ctx;
                ui::show(ae::main_hwnd() as isize);
            }
            Job::Apply { key, adjustment } => match apply(&key, adjustment) {
                Ok(m) => ui::toast(&m, false),
                Err(e) => ui::toast(&e, true),
            },
            Job::Capture(m) => capture::run(m),
            Job::Reload => {
                ensure_loaded(true);
                let n = SHARED.lock().unwrap().items.len();
                ui::toast(&format!("Reloaded · {n} items"), false);
            }
        }
        if !label.starts_with("open") || wait > 150 {
            log(&format!("{label}: espera {wait} ms, ejecución {} ms", start.elapsed().as_millis()));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Entrada del plugin

static MENU_CMD: AtomicU32 = AtomicU32::new(0);
static MENU_SETTINGS: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" fn idle_hook(_: *mut core::ffi::c_void, _: *mut core::ffi::c_void, max_sleep: *mut i32) -> ae::AErr {
    if ae::cached_main_hwnd().is_null() {
        ae::main_hwnd();
    }
    let _ = std::panic::catch_unwind(run_jobs);
    if !max_sleep.is_null() {
        // como mucho 40 ms entre llamadas, para que los atajos respondan rápido
        let busy = !JOBS.lock().map(|j| j.is_empty()).unwrap_or(true);
        *max_sleep = if busy { 0 } else { (*max_sleep).clamp(0, 40) };
    }
    0
}

unsafe extern "C" fn command_hook(_: *mut core::ffi::c_void, _: *mut core::ffi::c_void, cmd: ae::Command, _: u32, _: u8, handled: *mut u8) -> ae::AErr {
    if cmd as u32 == MENU_CMD.load(Ordering::Relaxed) && cmd != 0 {
        ui::remember_foreground(GetForegroundWindow());
        push_job(Job::Open);
        if !handled.is_null() {
            *handled = 1;
        }
    } else if cmd as u32 == MENU_SETTINGS.load(Ordering::Relaxed) && cmd != 0 {
        ui::open_settings();
        if !handled.is_null() {
            *handled = 1;
        }
    }
    0
}

static COMMAND_SUITE: AtomicIsize = AtomicIsize::new(0);

unsafe extern "C" fn update_menu_hook(_: *mut core::ffi::c_void, _: *mut core::ffi::c_void, _: i32) -> ae::AErr {
    let p = COMMAND_SUITE.load(Ordering::Relaxed) as *const ae::CommandSuite1;
    let cmd = MENU_CMD.load(Ordering::Relaxed) as i32;
    if !p.is_null() && cmd != 0 {
        ((*p).EnableCommand)(cmd);
        let c2 = MENU_SETTINGS.load(Ordering::Relaxed) as i32;
        if c2 != 0 {
            ((*p).EnableCommand)(c2);
        }
    }
    0
}

unsafe extern "C" fn death_hook(_: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> ae::AErr {
    let h = HOOK.swap(0, Ordering::Relaxed);
    if h != 0 {
        let _ = UnhookWindowsHookEx(HHOOK(h as *mut _));
    }
    ui::shutdown();
    0
}

/// `A_Err EntryPointFunc(SPBasicSuite*, A_long major, A_long minor, AEGP_PluginID, AEGP_GlobalRefcon*)`
#[no_mangle]
pub unsafe extern "C" fn EntryPointFunc(basic: *const ae::SPBasicSuite, major: i32, minor: i32, id: i32, _refcon: *mut *mut core::ffi::c_void) -> i32 {
    log(&format!("EntryPointFunc(basic={basic:p}, major={major}, minor={minor}, id={id})"));
    // AE 2027 puede llamar a la entrada con argumentos que no son los de un AEGP: no tocar nada que no sea válido
    if !readable(basic as *const u8, std::mem::size_of::<ae::SPBasicSuite>()) || !executable((*basic).AcquireSuite as *const u8) {
        log("argumentos no válidos: se ignora esta llamada");
        return 0;
    }
    if INITED.swap(true, Ordering::SeqCst) {
        return 0;
    }
    let r = std::panic::catch_unwind(|| init(basic, id));
    match r {
        Ok(Ok(())) => log("AeConsole listo"),
        Ok(Err(e)) => log(&format!("no se pudo iniciar: {e}")),
        Err(_) => log("pánico al iniciar"),
    }
    0
}

static INITED: AtomicBool = AtomicBool::new(false);

fn query(p: *const u8) -> Option<windows::Win32::System::Memory::MEMORY_BASIC_INFORMATION> {
    use windows::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT};
    if (p as usize) < 0x10000 {
        return None;
    }
    let mut mbi = MEMORY_BASIC_INFORMATION::default();
    let n = unsafe { VirtualQuery(Some(p as *const _), &mut mbi, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
    (n != 0 && mbi.State == MEM_COMMIT).then_some(mbi)
}

/// La memoria [p, p+len) existe y se puede leer.
fn readable(p: *const u8, len: usize) -> bool {
    use windows::Win32::System::Memory::{PAGE_GUARD, PAGE_NOACCESS};
    match query(p) {
        Some(m) => m.Protect.0 & (PAGE_NOACCESS.0 | PAGE_GUARD.0) == 0 && (p as usize + len) <= m.BaseAddress as usize + m.RegionSize,
        None => false,
    }
}

fn executable(p: *const u8) -> bool {
    use windows::Win32::System::Memory::{PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY};
    query(p).map(|m| m.Protect.0 & (PAGE_EXECUTE.0 | PAGE_EXECUTE_READ.0 | PAGE_EXECUTE_READWRITE.0 | PAGE_EXECUTE_WRITECOPY.0) != 0).unwrap_or(false)
}

unsafe fn init(basic: *const ae::SPBasicSuite, id: i32) -> Result<(), String> {
    let reg: &ae::RegisterSuite5 = ae::acquire(basic, c"AEGP Register Suite", 6).ok_or("Register suite")?;
    let cmd: &ae::CommandSuite1 = ae::acquire(basic, c"AEGP Command Suite", 1).ok_or("Command suite")?;
    let util: &ae::UtilitySuite6 = ae::acquire(basic, c"AEGP Utility Suite", 13).ok_or("Utility suite")?;
    let mem: &ae::MemorySuite1 = ae::acquire(basic, c"AEGP Memory Suite", 1).ok_or("Memory suite")?;
    ae::init(util, mem, id);
    if !ae::init_render(basic) {
        log("sin suites de render: la captura de frames no estará disponible");
    }
    COMMAND_SUITE.store(cmd as *const _ as isize, Ordering::Relaxed);

    {
        let mut sh = SHARED.lock().unwrap();
        refresh_settings(&mut sh);
    }

    let mut c: ae::Command = 0;
    if (cmd.GetUniqueCommand)(&mut c) == 0 {
        MENU_CMD.store(c as u32, Ordering::Relaxed);
        (cmd.InsertMenuCommand)(c, c"AeConsole".as_ptr(), ae::MENU_WINDOW, ae::MENU_INSERT_SORTED);
        (reg.RegisterCommandHook)(id, ae::HP_BEFORE_AE, c, command_hook, std::ptr::null_mut());
        (reg.RegisterUpdateMenuHook)(id, update_menu_hook, std::ptr::null_mut());
    }
    let mut c2: ae::Command = 0;
    if (cmd.GetUniqueCommand)(&mut c2) == 0 {
        MENU_SETTINGS.store(c2 as u32, Ordering::Relaxed);
        (cmd.InsertMenuCommand)(c2, c"AeConsole Settings...".as_ptr(), ae::MENU_WINDOW, ae::MENU_INSERT_SORTED);
        (reg.RegisterCommandHook)(id, ae::HP_BEFORE_AE, c2, command_hook, std::ptr::null_mut());
    }
    (reg.RegisterIdleHook)(id, idle_hook, std::ptr::null_mut());
    (reg.RegisterDeathHook)(id, death_hook, std::ptr::null_mut());

    let h = SetWindowsHookExW(WH_KEYBOARD, Some(keyboard_hook), None, GetCurrentThreadId()).map_err(|e| format!("gancho de teclado: {e}"))?;
    HOOK.store(h.0 as isize, Ordering::Relaxed);
    Ok(())
}
