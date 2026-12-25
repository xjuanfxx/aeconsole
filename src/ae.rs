//! Lo mínimo del SDK de After Effects (AE_GeneralPlug.h / SPBasic.h) para un plugin general:
//! registrarse, poner un comando en el menú Ventana, recibir el "idle" del hilo principal y
//! ejecutar ExtendScript. Todo lo que toca el proyecto se hace con scripts desde el hilo principal.

#![allow(non_snake_case, dead_code)]

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicPtr, AtomicI32, Ordering};

pub type AErr = i32;
pub type PluginId = i32;
pub type Command = i32;
pub type MemHandle = *mut c_void;
type Refcon = *mut c_void;

#[repr(C)]
pub struct SPBasicSuite {
    pub AcquireSuite: unsafe extern "C" fn(name: *const c_char, version: i32, suite: *mut *const c_void) -> i32,
    pub ReleaseSuite: unsafe extern "C" fn(name: *const c_char, version: i32) -> i32,
    // (el resto no se usa)
}

pub type CommandHook = unsafe extern "C" fn(Refcon, Refcon, Command, u32, u8, *mut u8) -> AErr;
pub type UpdateMenuHook = unsafe extern "C" fn(Refcon, Refcon, i32) -> AErr;
pub type DeathHook = unsafe extern "C" fn(Refcon, Refcon) -> AErr;
pub type IdleHook = unsafe extern "C" fn(Refcon, Refcon, *mut i32) -> AErr;

#[repr(C)]
pub struct RegisterSuite5 {
    pub RegisterCommandHook: unsafe extern "C" fn(PluginId, u32, Command, CommandHook, Refcon) -> AErr,
    pub RegisterUpdateMenuHook: unsafe extern "C" fn(PluginId, UpdateMenuHook, Refcon) -> AErr,
    pub RegisterDeathHook: unsafe extern "C" fn(PluginId, DeathHook, Refcon) -> AErr,
    _version: *const c_void,
    _about_string: *const c_void,
    _about: *const c_void,
    _artisan: *const c_void,
    _io: *const c_void,
    pub RegisterIdleHook: unsafe extern "C" fn(PluginId, IdleHook, Refcon) -> AErr,
}

#[repr(C)]
pub struct CommandSuite1 {
    pub GetUniqueCommand: unsafe extern "C" fn(*mut Command) -> AErr,
    pub InsertMenuCommand: unsafe extern "C" fn(Command, *const c_char, i32, i32) -> AErr,
    pub RemoveMenuCommand: unsafe extern "C" fn(Command) -> AErr,
    pub SetMenuCommandName: unsafe extern "C" fn(Command, *const c_char) -> AErr,
    pub EnableCommand: unsafe extern "C" fn(Command) -> AErr,
    pub DisableCommand: unsafe extern "C" fn(Command) -> AErr,
    pub CheckMarkMenuCommand: unsafe extern "C" fn(Command, u8) -> AErr,
    pub DoCommand: unsafe extern "C" fn(Command) -> AErr,
}

#[repr(C)]
pub struct UtilitySuite6 {
    _report_info: *const c_void,
    _report_info_unicode: *const c_void,
    _get_driver_plugin_init_func_version: *const c_void,
    _get_driver_impl_version: *const c_void,
    _start_quiet: *const c_void,
    _end_quiet: *const c_void,
    _get_last_error: *const c_void,
    pub StartUndoGroup: unsafe extern "C" fn(*const c_char) -> AErr,
    pub EndUndoGroup: unsafe extern "C" fn() -> AErr,
    _register_with_aegp: *const c_void,
    pub GetMainHWND: unsafe extern "C" fn(*mut c_void) -> AErr,
    _show_hide_floaters: *const c_void,
    _pp_get_fore: *const c_void,
    _pp_get_back: *const c_void,
    _pp_set_fore: *const c_void,
    _pp_set_back: *const c_void,
    _cp_get_fill: *const c_void,
    _cp_get_stroke: *const c_void,
    _cp_set_fill: *const c_void,
    _cp_set_stroke: *const c_void,
    _cp_is_fill_front: *const c_void,
    _fp_to_ratio: *const c_void,
    _ratio_to_fp: *const c_void,
    pub CauseIdleRoutinesToBeCalled: unsafe extern "C" fn() -> AErr,
    _get_suppress_ui: *const c_void,
    _write_os_console: *const c_void,
    _write_debug_log: *const c_void,
    _is_scripting_available: *const c_void,
    pub ExecuteScript: unsafe extern "C" fn(PluginId, *const c_char, u8, *mut MemHandle, *mut MemHandle) -> AErr,
}

#[repr(C)]
pub struct MemorySuite1 {
    _new: *const c_void,
    pub FreeMemHandle: unsafe extern "C" fn(MemHandle) -> AErr,
    pub LockMemHandle: unsafe extern "C" fn(MemHandle, *mut *mut c_void) -> AErr,
    pub UnlockMemHandle: unsafe extern "C" fn(MemHandle) -> AErr,
}

pub const MENU_WINDOW: i32 = 7;
pub const MENU_INSERT_SORTED: i32 = -2;
pub const HP_BEFORE_AE: u32 = 1;

static UTIL: AtomicPtr<UtilitySuite6> = AtomicPtr::new(std::ptr::null_mut());
static MEM: AtomicPtr<MemorySuite1> = AtomicPtr::new(std::ptr::null_mut());
static PLUGIN_ID: AtomicI32 = AtomicI32::new(0);

pub unsafe fn acquire<T>(basic: *const SPBasicSuite, name: &CStr, version: i32) -> Option<&'static T> {
    let mut p: *const c_void = std::ptr::null();
    let err = ((*basic).AcquireSuite)(name.as_ptr(), version, &mut p);
    if err != 0 || p.is_null() || (p as usize) < 0x10000 {
        None
    } else {
        Some(&*(p as *const T))
    }
}

pub fn init(util: &'static UtilitySuite6, mem: &'static MemorySuite1, id: PluginId) {
    UTIL.store(util as *const _ as *mut _, Ordering::Release);
    MEM.store(mem as *const _ as *mut _, Ordering::Release);
    PLUGIN_ID.store(id, Ordering::Release);
}

/// Pide a AE que llame pronto a los "idle hooks". Según el SDK se puede llamar desde cualquier hilo.
pub fn wake_main_thread() {
    let u = UTIL.load(Ordering::Acquire);
    if !u.is_null() {
        unsafe {
            ((*u).CauseIdleRoutinesToBeCalled)();
        }
    }
}

static MAIN_HWND: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// Ventana principal de AE. Solo en el hilo principal (la guarda para `cached_main_hwnd`).
pub fn main_hwnd() -> *mut c_void {
    let u = UTIL.load(Ordering::Acquire);
    let mut h: *mut c_void = std::ptr::null_mut();
    if !u.is_null() {
        unsafe {
            ((*u).GetMainHWND)(&mut h as *mut _ as *mut c_void);
        }
    }
    if !h.is_null() {
        MAIN_HWND.store(h, Ordering::Release);
    }
    h
}

/// La última ventana principal conocida (se puede usar desde cualquier hilo).
pub fn cached_main_hwnd() -> *mut c_void {
    MAIN_HWND.load(Ordering::Acquire)
}

unsafe fn take_handle(h: MemHandle) -> Option<String> {
    let m = MEM.load(Ordering::Acquire);
    if h.is_null() || m.is_null() {
        return None;
    }
    let mut p: *mut c_void = std::ptr::null_mut();
    ((*m).LockMemHandle)(h, &mut p);
    let s = if p.is_null() { String::new() } else { CStr::from_ptr(p as *const c_char).to_string_lossy().into_owned() };
    ((*m).UnlockMemHandle)(h);
    ((*m).FreeMemHandle)(h);
    Some(s)
}

/// Ejecuta ExtendScript (UTF-8). SOLO desde el hilo principal de AE.
pub fn run_script(src: &str) -> Result<String, String> {
    let u = UTIL.load(Ordering::Acquire);
    if u.is_null() {
        return Err("AE no está listo".into());
    }
    let code = CString::new(src.replace('\0', "")).unwrap();
    let mut res: MemHandle = std::ptr::null_mut();
    let mut err: MemHandle = std::ptr::null_mut();
    unsafe {
        let e = ((*u).ExecuteScript)(PLUGIN_ID.load(Ordering::Acquire), code.as_ptr(), 0, &mut res, &mut err);
        let r = take_handle(res).unwrap_or_default();
        let es = take_handle(err).unwrap_or_default();
        if e != 0 || !es.is_empty() {
            Err(if es.is_empty() { format!("error {e}") } else { es })
        } else {
            Ok(r)
        }
    }
}

/// Texto JS literal y seguro para meter en un script.
pub fn js_str(s: &str) -> String {
    // JSON deja pasar estos dos separadores, pero en ExtendScript cortan la línea
    serde_json::to_string(s).unwrap().replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

// ---------------------------------------------------------------------------------------------
// Render nativo de un frame (AEGP Render Suite). Más seguro que saveFrameToPng: AE muestra su
// propio progreso con Cancelar si tarda, en vez de quedarse congelado.

type H = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ATime {
    pub value: i32,
    pub scale: u32,
}

/// AEGP_ItemSuite9 (solo hasta GetItemCurrentTime; el orden es el del SDK).
#[repr(C)]
pub struct ItemSuite9 {
    GetFirstProjItem: usize,
    GetNextProjItem: usize,
    pub GetActiveItem: unsafe extern "C" fn(item: *mut H) -> AErr,
    IsItemSelected: usize,
    SelectItem: usize,
    pub GetItemType: unsafe extern "C" fn(item: H, typ: *mut i32) -> AErr,
    GetTypeName: usize,
    GetItemName: usize,
    SetItemName: usize,
    GetItemID: usize,
    GetItemFlags: usize,
    SetItemUseProxy: usize,
    GetItemParentFolder: usize,
    SetItemParentFolder: usize,
    GetItemDuration: usize,
    pub GetItemCurrentTime: unsafe extern "C" fn(item: H, t: *mut ATime) -> AErr,
}

/// AEGP_RenderOptionsSuite4 (hasta SetDownsampleFactor).
#[repr(C)]
pub struct RenderOptionsSuite4 {
    pub NewFromItem: unsafe extern "C" fn(plugin: PluginId, item: H, opts: *mut H) -> AErr,
    Duplicate: usize,
    pub Dispose: unsafe extern "C" fn(opts: H) -> AErr,
    pub SetTime: unsafe extern "C" fn(opts: H, t: ATime) -> AErr,
    GetTime: usize,
    SetTimeStep: usize,
    GetTimeStep: usize,
    SetFieldRender: usize,
    GetFieldRender: usize,
    pub SetWorldType: unsafe extern "C" fn(opts: H, typ: i32) -> AErr,
    GetWorldType: usize,
    pub SetDownsampleFactor: unsafe extern "C" fn(opts: H, x: i16, y: i16) -> AErr,
}

/// AEGP_RenderSuite5 (versión 8; hasta GetReceiptWorld).
#[repr(C)]
pub struct RenderSuite5 {
    pub RenderAndCheckoutFrame: unsafe extern "C" fn(opts: H, cancel: *const c_void, refcon: *mut c_void, receipt: *mut H) -> AErr,
    RenderAndCheckoutLayerFrame: usize,
    RenderAndCheckoutLayerFrame_Async: usize,
    CancelAsyncRequest: usize,
    pub CheckinFrame: unsafe extern "C" fn(receipt: H) -> AErr,
    pub GetReceiptWorld: unsafe extern "C" fn(receipt: H, world: *mut H) -> AErr,
}

/// AEGP_WorldSuite3 (hasta GetBaseAddr8).
#[repr(C)]
pub struct WorldSuite3 {
    New: usize,
    Dispose: usize,
    GetType: usize,
    pub GetSize: unsafe extern "C" fn(world: H, w: *mut i32, h: *mut i32) -> AErr,
    pub GetRowBytes: unsafe extern "C" fn(world: H, rb: *mut u32) -> AErr,
    pub GetBaseAddr8: unsafe extern "C" fn(world: H, base: *mut *mut u8) -> AErr,
}

struct RenderSuites {
    item: &'static ItemSuite9,
    opts: &'static RenderOptionsSuite4,
    render: &'static RenderSuite5,
    world: &'static WorldSuite3,
}

static RENDER: std::sync::OnceLock<RenderSuites> = std::sync::OnceLock::new();

pub unsafe fn init_render(basic: *const SPBasicSuite) -> bool {
    let (Some(item), Some(opts), Some(render), Some(world)) = (
        acquire::<ItemSuite9>(basic, c"AEGP Item Suite", 14),
        acquire::<RenderOptionsSuite4>(basic, c"AEGP Render Options Suite", 4),
        acquire::<RenderSuite5>(basic, c"AEGP Render Suite", 8),
        acquire::<WorldSuite3>(basic, c"AEGP World Suite", 3),
    ) else {
        return false;
    };
    let _ = RENDER.set(RenderSuites { item, opts, render, world });
    true
}

/// Frame en BGRA sin premultiplicar.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    /// color de fondo de la comp (B, G, R), para los formatos sin transparencia
    pub bg: [u8; 3],
}

impl Frame {
    /// El frame opaco sobre el fondo de la comp, como se ve en el visor de AE.
    pub fn flattened(&self) -> Vec<u8> {
        let mut out = self.bgra.clone();
        for px in out.chunks_exact_mut(4).filter(|p| p[3] != 255) {
            let a = px[3] as u32;
            for (c, bg) in px.iter_mut().zip(self.bg) {
                *c = ((*c as u32 * a + bg as u32 * (255 - a) + 127) / 255) as u8;
            }
            px[3] = 255;
        }
        out
    }
}

/// Renderiza el frame actual de la composición activa. SOLO desde el hilo principal de AE.
pub fn render_active_frame(factor: (i16, i16)) -> Result<Frame, String> {
    let s = RENDER.get().ok_or("render suites not available")?;
    unsafe {
        let mut item: H = std::ptr::null_mut();
        if (s.item.GetActiveItem)(&mut item) != 0 || item.is_null() {
            return Err("Open a composition first".into());
        }
        let mut typ = 0;
        if (s.item.GetItemType)(item, &mut typ) != 0 || typ != 2 {
            return Err("Open a composition first".into());
        }
        let mut t = ATime::default();
        if (s.item.GetItemCurrentTime)(item, &mut t) != 0 {
            return Err("couldn't read the comp time".into());
        }
        let mut opts: H = std::ptr::null_mut();
        if (s.opts.NewFromItem)(PLUGIN_ID.load(Ordering::Acquire), item, &mut opts) != 0 || opts.is_null() {
            return Err("couldn't prepare the render".into());
        }
        let _ = (s.opts.SetTime)(opts, t);
        let _ = (s.opts.SetWorldType)(opts, 1); // 8 bits
        let _ = (s.opts.SetDownsampleFactor)(opts, factor.0, factor.1);
        let mut receipt: H = std::ptr::null_mut();
        let e = (s.render.RenderAndCheckoutFrame)(opts, std::ptr::null(), std::ptr::null_mut(), &mut receipt);
        let _ = (s.opts.Dispose)(opts);
        if e != 0 || receipt.is_null() {
            return Err(if e != 0 { format!("render canceled or failed ({e})") } else { "render failed".into() });
        }
        let out = (|| {
            let mut world: H = std::ptr::null_mut();
            if (s.render.GetReceiptWorld)(receipt, &mut world) != 0 || world.is_null() {
                return Err("no rendered image".to_string());
            }
            let (mut w, mut h) = (0i32, 0i32);
            let mut rb = 0u32;
            let mut base: *mut u8 = std::ptr::null_mut();
            (s.world.GetSize)(world, &mut w, &mut h);
            (s.world.GetRowBytes)(world, &mut rb);
            (s.world.GetBaseAddr8)(world, &mut base);
            if base.is_null() || w <= 0 || h <= 0 || (rb as usize) < w as usize * 4 {
                return Err("unexpected image format".to_string());
            }
            let (w, h) = (w as usize, h as usize);
            let mut bgra = vec![0u8; w * h * 4];
            for y in 0..h {
                let row = std::slice::from_raw_parts(base.add(y * rb as usize), w * 4);
                let dst = &mut bgra[y * w * 4..(y + 1) * w * 4];
                for x in 0..w {
                    // PF_Pixel8: alfa, rojo, verde, azul (premultiplicado)
                    let (a, r, g, b) = (row[x * 4], row[x * 4 + 1], row[x * 4 + 2], row[x * 4 + 3]);
                    let un = |c: u8| if a == 0 { 0 } else if a == 255 { c } else { ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
                    dst[x * 4] = un(b);
                    dst[x * 4 + 1] = un(g);
                    dst[x * 4 + 2] = un(r);
                    dst[x * 4 + 3] = a;
                }
            }
            Ok(Frame { width: w as u32, height: h as u32, bgra, bg: [0; 3] })
        })();
        let _ = (s.render.CheckinFrame)(receipt);
        out
    }
}
