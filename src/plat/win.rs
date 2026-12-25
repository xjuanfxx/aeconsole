//! Windows: ventanas de la interfaz en su propio hilo (así AE nunca ve lo que se escribe en ellas),
//! Direct2D, gancho de teclado en el hilo de AE, diálogos y portapapeles.

use super::{Area, Msg, Pt, Which};
use crate::gfx::{Canvas, Gfx};
use crate::keys::Mods;
use crate::theme::Theme;
use crate::ui;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Mutex;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Texto del menú que abre la carpeta de un preset.
pub const REVEAL: &str = "Show in Explorer";

const WM_MOUSELEAVE: u32 = 0x02A3;
/// Los `Msg` llegan como WM_APP + 1 + n.
const WM_MSG: u32 = WM_APP + 1;

static CONSOLE: AtomicIsize = AtomicIsize::new(0);
static THREAD: Mutex<bool> = Mutex::new(false);

// ---------------------------------------------------------------------------------------------
// Ventanas

/// Una ventana de la interfaz (la consola o el aviso). Por defecto, ninguna.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Win(HWND);

impl Win {
    pub fn is_none(&self) -> bool {
        self.0.is_invalid()
    }

    pub fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.0), None, false);
        }
    }

    /// Temporizador periódico; volver a ponerlo reinicia la cuenta.
    pub fn timer(&self, id: usize, ms: u32) {
        unsafe {
            SetTimer(Some(self.0), id, ms, None);
        }
    }

    pub fn kill_timer(&self, id: usize) {
        unsafe {
            let _ = KillTimer(Some(self.0), id);
        }
    }

    pub fn area(&self) -> Area {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.0, &mut r);
        }
        area(r)
    }

    fn pos(&self, after: Option<HWND>, x: i32, y: i32, w: i32, h: i32, f: SET_WINDOW_POS_FLAGS) {
        unsafe {
            let _ = SetWindowPos(self.0, after, x, y, w, h, f | SWP_NOACTIVATE);
        }
    }

    pub fn place(&self, x: i32, y: i32, w: i32, h: i32) {
        self.pos(None, x, y, w, h, SWP_NOZORDER);
    }

    /// Como `place`, y por encima de todo.
    pub fn place_top(&self, x: i32, y: i32, w: i32, h: i32) {
        self.pos(Some(HWND_TOPMOST), x, y, w, h, SET_WINDOW_POS_FLAGS(0));
    }

    pub fn resize(&self, w: i32, h: i32) {
        self.pos(None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER);
    }

    pub fn move_to(&self, x: i32, y: i32) {
        self.pos(None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER);
    }

    pub fn alpha(&self, a: u8) {
        unsafe {
            let _ = SetLayeredWindowAttributes(self.0, COLORREF(0), a, LWA_ALPHA);
        }
    }

    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.0, SW_SHOW);
        }
    }

    /// Mostrar sin quitarle el foco a nadie.
    pub fn show_inactive(&self) {
        unsafe {
            let _ = ShowWindow(self.0, SW_SHOWNOACTIVATE);
        }
    }

    pub fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.0, SW_HIDE);
        }
    }

    /// Al frente y con el teclado.
    pub fn focus(&self) {
        unsafe {
            let _ = SetForegroundWindow(self.0);
            let _ = SetFocus(Some(self.0));
        }
    }

    /// Esquinas redondeadas, color del borde y modo oscuro o claro.
    pub fn look(&self, t: &Theme) {
        unsafe {
            let round: u32 = 2; // DWMWCP_ROUND
            let _ = DwmSetWindowAttribute(self.0, DWMWINDOWATTRIBUTE(33), &round as *const _ as *const _, 4);
            let c: u32 = t.surface0.to_colorref();
            let _ = DwmSetWindowAttribute(self.0, DWMWINDOWATTRIBUTE(34), &c as *const _ as *const _, 4);
            let dark: u32 = (t.base.luma() < 0.5) as u32;
            let _ = DwmSetWindowAttribute(self.0, DWMWINDOWATTRIBUTE(20), &dark as *const _ as *const _, 4);
        }
    }
}

fn area(r: RECT) -> Area {
    Area { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

fn client_size(h: HWND) -> D2D_SIZE_U {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(h, &mut rc);
    }
    D2D_SIZE_U { width: (rc.right - rc.left).max(1) as u32, height: (rc.bottom - rc.top).max(1) as u32 }
}

/// Donde se dibuja una ventana. Se crea al primer dibujo y se tira cuando cambian los dpi.
#[derive(Default)]
pub struct Surface(Option<ID2D1HwndRenderTarget>);

impl Surface {
    pub fn reset(&mut self) {
        self.0 = None;
    }

    /// Empieza a dibujar. El `bool` avisa de que es nueva: las imágenes de la anterior ya no valen.
    pub fn begin(&mut self, g: &Gfx, w: Win, dpi: f32) -> Option<(Canvas, bool)> {
        let fresh = self.0.is_none();
        let size = client_size(w.0);
        unsafe {
            if fresh {
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                    dpiX: dpi,
                    dpiY: dpi,
                    ..Default::default()
                };
                let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd: w.0, pixelSize: size, presentOptions: D2D1_PRESENT_OPTIONS_NONE };
                self.0 = g.d2d.CreateHwndRenderTarget(&props, &hp).ok();
            }
            let rt = self.0.as_ref()?;
            let cur = rt.GetPixelSize();
            if (cur.width, cur.height) != (size.width, size.height) {
                let _ = rt.Resize(&size);
            }
            rt.BeginDraw();
            Some((rt.clone().into(), fresh))
        }
    }

    pub fn end(&mut self) {
        let lost = self.0.as_ref().is_some_and(|rt| unsafe { rt.EndDraw(None, None) }.is_err_and(|e| e.code() == D2DERR_RECREATE_TARGET));
        if lost {
            self.0 = None;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Hilo de la interfaz

/// Avisa a la interfaz; `Hide`, `Back` y `Quit` no la arrancan si no existía.
pub fn post(m: Msg) {
    if matches!(m, Msg::Show | Msg::Toast | Msg::Settings) {
        ensure_thread();
    }
    let h = CONSOLE.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), WM_MSG + m as u32, WPARAM(0), LPARAM(0));
        }
    }
}

/// Reintenta algo dentro de `ms` con un temporizador de la consola, aunque la interfaz esté ocupada.
pub fn retry(id: usize, ms: u32) {
    Win(HWND(CONSOLE.load(Ordering::Relaxed) as *mut _)).timer(id, ms);
}

pub fn stop_retry(id: usize) {
    Win(HWND(CONSOLE.load(Ordering::Relaxed) as *mut _)).kill_timer(id);
}

fn msg_from(n: u32) -> Option<Msg> {
    [Msg::Show, Msg::Hide, Msg::Toast, Msg::Settings, Msg::Back, Msg::Quit].into_iter().find(|m| WM_MSG + *m as u32 == n)
}

fn ensure_thread() {
    let mut started = THREAD.lock().unwrap();
    if *started {
        return;
    }
    *started = true;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("AeConsole UI".into())
        .spawn(move || {
            if std::panic::catch_unwind(move || ui_thread(tx)).is_err() {
                crate::log("pánico en el hilo de la interfaz");
            }
        })
        .unwrap();
    let _ = rx.recv_timeout(std::time::Duration::from_secs(3));
}

fn ui_thread(tx: std::sync::mpsc::Sender<()>) {
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        init_thread();
        let inst: HINSTANCE = GetModuleHandleW(None).map(|m| m.into()).unwrap_or_default();
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        type Proc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;
        for (name, p) in [(w!("AeConsoleWindow"), console_proc as Proc), (w!("AeConsoleToast"), toast_proc as Proc)] {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(p),
                hInstance: inst,
                hCursor: cursor,
                lpszClassName: name,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let console = CreateWindowExW(ex | WS_EX_LAYERED, w!("AeConsoleWindow"), w!("AeConsole"), WS_POPUP, 0, 0, 10, 10, None, None, Some(inst), None).unwrap();
        let toastw = CreateWindowExW(ex | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT, w!("AeConsoleToast"), w!("AeConsole"), WS_POPUP, 0, 0, 10, 10, None, None, Some(inst), None).unwrap();
        ui::start(Win(console), Win(toastw));
        CONSOLE.store(console.0 as isize, Ordering::Relaxed);
        let _ = tx.send(());

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// COM para el hilo actual (diálogos de archivos e imágenes).
pub fn init_thread() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

fn hi(lp: LPARAM) -> i32 {
    ((lp.0 >> 16) & 0xFFFF) as i16 as i32
}
fn lo(lp: LPARAM) -> i32 {
    (lp.0 & 0xFFFF) as i16 as i32
}

unsafe extern "system" fn console_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    std::panic::catch_unwind(|| console_msg(hwnd, msg, wp, lp)).ok().flatten().unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
}

/// None = tratamiento normal de Windows.
unsafe fn console_msg(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let (x, y) = (lo(lp) as f32, hi(lp) as f32);
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            ui::on_paint(Which::Console);
            let _ = EndPaint(hwnd, &ps);
        }
        WM_ERASEBKGND => return Some(LRESULT(1)),
        // Alt+F4: ocultar. Si se destruyera la ventana, la consola no volvería hasta reiniciar AE
        WM_CLOSE => ui::on_msg(Msg::Hide),
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                ui::on_inactive();
            }
        }
        WM_MOUSEACTIVATE => return Some(LRESULT(MA_ACTIVATE as isize)),
        WM_TIMER => ui::on_timer(Which::Console, wp.0),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if !ui::on_key(wp.0 as u16) {
                return None;
            }
        }
        WM_CHAR => {
            if let Some(c) = char::from_u32(wp.0 as u32) {
                ui::on_text(c.encode_utf8(&mut [0; 4]));
            }
        }
        WM_SYSCHAR => {}
        WM_MOUSEMOVE => {
            ui::on_move(x, y);
            let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut tme);
        }
        WM_MOUSELEAVE => ui::on_leave(),
        WM_LBUTTONDOWN => ui::on_click(x, y, (wp.0 & 0x0004) != 0),
        WM_RBUTTONUP => ui::on_right_click(x, y),
        WM_MOUSEWHEEL => ui::on_wheel(((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0),
        WM_DPICHANGED => {}
        _ => {
            let m = msg_from(msg)?;
            ui::on_msg(m);
            if m == Msg::Quit {
                PostQuitMessage(0);
            }
        }
    }
    Some(LRESULT(0))
}

unsafe extern "system" fn toast_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            let _ = std::panic::catch_unwind(|| ui::on_paint(Which::Toast));
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_TIMER => {
            let _ = std::panic::catch_unwind(|| ui::on_timer(Which::Toast, wp.0));
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(-1), // HTTRANSPARENT: los clics pasan a AE
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------------------------------------------------------------------------------------------
// Pantalla, ratón y teclado

pub fn cursor() -> Pt {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    Pt { x: p.x, y: p.y }
}

/// Dpi y área de trabajo del monitor donde está el punto.
pub fn monitor(p: Pt) -> (f32, Area) {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: p.x, y: p.y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (dx as f32, area(mi.rcWork))
    }
}

/// Cada cuánto parpadea el cursor de texto.
pub fn caret_ms() -> u32 {
    unsafe { GetCaretBlinkTime() }.max(300)
}

pub fn mods() -> Mods {
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    Mods { ctrl: down(VK_CONTROL), shift: down(VK_SHIFT), alt: down(VK_MENU), cmd: false }
}

pub fn clipboard_text() -> Option<String> {
    unsafe {
        OpenClipboard(None).ok()?;
        let r = (|| {
            let h = GetClipboardData(13 /* CF_UNICODETEXT */).ok()?;
            let p = GlobalLock(HGLOBAL(h.0)) as *const u16;
            if p.is_null() {
                return None;
            }
            let mut n = 0;
            while *p.add(n) != 0 && n < 4096 {
                n += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(HGLOBAL(h.0));
            Some(s)
        })();
        let _ = CloseClipboard();
        r
    }
}

// ---------------------------------------------------------------------------------------------
// After Effects

/// La ventana con el foco, para devolvérselo al cerrar la consola.
pub fn foreground() -> isize {
    unsafe { GetForegroundWindow() }.0 as isize
}

/// La ventana principal de AE. Solo en su hilo principal.
pub fn main_window() -> isize {
    crate::ae::main_hwnd() as isize
}

/// Dónde está una ventana de AE, si sigue a la vista.
pub fn window_area(h: isize) -> Option<Area> {
    let h = HWND(h as *mut _);
    let mut r = RECT::default();
    unsafe { (!h.is_invalid() && IsWindowVisible(h).as_bool() && GetWindowRect(h, &mut r).is_ok()).then(|| area(r)) }
}

/// Devuelve el foco a la primera ventana que siga existiendo.
pub fn give_focus(wins: [isize; 2]) {
    unsafe {
        if let Some(h) = wins.into_iter().map(|h| HWND(h as *mut _)).find(|h| !h.is_invalid() && IsWindow(Some(*h)).as_bool()) {
            let _ = SetForegroundWindow(h);
        }
    }
}

/// Despierta el bucle de mensajes de AE para que llame a los idle hooks enseguida.
pub fn wake_ae() {
    let h = crate::ae::cached_main_hwnd();
    if !h.is_null() {
        unsafe {
            let _ = PostMessageW(Some(HWND(h)), WM_NULL, WPARAM(0), LPARAM(0));
        }
    }
}

/// En cada idle: guarda la ventana de AE para `wake_ae`.
pub fn on_idle() {
    if crate::ae::cached_main_hwnd().is_null() {
        crate::ae::main_hwnd();
    }
}

static HOOK: AtomicIsize = AtomicIsize::new(0);

/// Empieza a mirar las teclas del hilo principal de AE.
pub fn hook_keys() -> Result<(), String> {
    let h = unsafe { SetWindowsHookExW(WH_KEYBOARD, Some(keyboard_hook), None, GetCurrentThreadId()) }.map_err(|e| format!("gancho de teclado: {e}"))?;
    HOOK.store(h.0 as isize, Ordering::Relaxed);
    Ok(())
}

pub fn unhook_keys() {
    let h = HOOK.swap(0, Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = UnhookWindowsHookEx(HHOOK(h as *mut _));
        }
    }
}

/// Hay un menú de AE desplegado. Windows no deja cambiar el foco mientras tanto: la consola se vería,
/// pero las teclas seguirían yendo a AE.
fn in_menu() -> bool {
    let mut i = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    unsafe { GetGUIThreadInfo(GetCurrentThreadId(), &mut i) }.is_ok() && i.flags.0 & (GUI_INMENUMODE.0 | GUI_POPUPMENUMODE.0) != 0
}

unsafe extern "system" fn keyboard_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (up, repeat) = ((lp.0 >> 31) & 1 == 1, (lp.0 >> 30) & 1 == 1);
    if code == 0 && (up || !in_menu()) && crate::on_ae_key(wp.0 as u16, mods(), up, repeat) {
        return LRESULT(1);
    }
    CallNextHookEx(None, code, wp, lp)
}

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
pub fn readable(p: *const u8, len: usize) -> bool {
    use windows::Win32::System::Memory::{PAGE_GUARD, PAGE_NOACCESS};
    match query(p) {
        Some(m) => m.Protect.0 & (PAGE_NOACCESS.0 | PAGE_GUARD.0) == 0 && (p as usize + len) <= m.BaseAddress as usize + m.RegionSize,
        None => false,
    }
}

pub fn executable(p: *const u8) -> bool {
    use windows::Win32::System::Memory::{PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY};
    query(p).map(|m| m.Protect.0 & (PAGE_EXECUTE.0 | PAGE_EXECUTE_READ.0 | PAGE_EXECUTE_READWRITE.0 | PAGE_EXECUTE_WRITECOPY.0) != 0).unwrap_or(false)
}

// ---------------------------------------------------------------------------------------------
// Carpetas

fn known(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok().and_then(|p| p.to_string().ok()) }.map(PathBuf::from)
}

pub fn pictures() -> Option<PathBuf> {
    known(&FOLDERID_Pictures)
}

pub fn documents() -> Option<PathBuf> {
    known(&FOLDERID_Documents)
}

/// Carpeta de esta versión de AE: donde están Presets y Plug-ins (…\Support Files).
pub fn support_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(|d| d.to_path_buf())
}

/// "2027", de …\Adobe After Effects 2027\Support Files.
pub fn ae_year() -> Option<String> {
    support_dir()?.parent()?.file_name()?.to_str()?.rsplit(' ').next().map(String::from)
}

/// Archivos que cambian con la versión o el idioma de AE.
pub fn ae_files(app: &Path) -> Vec<PathBuf> {
    vec![app.join("AfterFX.exe"), app.join(r"AMT\application.xml")]
}

/// Carpetas con plugins: las de AE y la compartida con Premiere.
pub fn plugin_dirs(app: &Path) -> Vec<PathBuf> {
    let mut v = vec![app.join("Plug-ins")];
    // C:\Program Files\Common Files → C:\Program Files\Adobe\Common\Plug-ins
    if let Some(pf) = std::env::var_os("CommonProgramW6432").or_else(|| std::env::var_os("ProgramFiles")) {
        let pf = PathBuf::from(pf);
        let root = if pf.ends_with("Common Files") { pf.parent().map(|p| p.to_path_buf()).unwrap_or(pf) } else { pf };
        v.push(root.join(r"Adobe\Common\Plug-ins"));
    }
    v
}

/// Abre una carpeta en el Explorador.
pub fn open_path(p: &Path) {
    let _ = std::process::Command::new("explorer").arg(p).spawn();
}

/// Enseña un archivo seleccionado en su carpeta.
pub fn reveal(path: &str) {
    let _ = std::process::Command::new("explorer").arg(format!("/select,{path}")).spawn();
}

// ---------------------------------------------------------------------------------------------
// Diálogos (hilo de la interfaz, COM STA). `f` son pares (nombre, extensión).

/// Pregunta de sí o no con aspecto de advertencia.
pub fn confirm(owner: Win, title: &str, text: &str) -> bool {
    let o = (!owner.is_none()).then_some(owner.0);
    unsafe { MessageBoxW(o, &HSTRING::from(text), &HSTRING::from(title), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES }
}

fn filters(f: &[(&str, &str)]) -> (Vec<HSTRING>, Vec<COMDLG_FILTERSPEC>) {
    let hs: Vec<HSTRING> = f.iter().flat_map(|(a, b)| [HSTRING::from(*a), HSTRING::from(format!("*.{b}"))]).collect();
    let specs = hs.chunks(2).map(|c| COMDLG_FILTERSPEC { pszName: PCWSTR(c[0].as_ptr()), pszSpec: PCWSTR(c[1].as_ptr()) }).collect();
    (hs, specs)
}

unsafe fn result_path(item: IShellItem) -> Option<PathBuf> {
    let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as *const _));
    s.map(PathBuf::from)
}

pub fn save_dialog(owner: Option<Win>, name: &str, f: &[(&str, &str)]) -> Option<PathBuf> {
    unsafe {
        let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let (_keep, specs) = filters(f);
        let _ = d.SetFileTypes(&specs);
        let _ = d.SetDefaultExtension(&HSTRING::from(f.first().map(|x| x.1).unwrap_or("")));
        let _ = d.SetFileName(&HSTRING::from(name));
        let _ = d.SetOptions(d.GetOptions().unwrap_or_default() | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM);
        d.Show(owner.map(|w| w.0)).ok()?;
        result_path(d.GetResult().ok()?)
    }
}

pub fn open_dialog(owner: Option<Win>, f: &[(&str, &str)]) -> Option<PathBuf> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let (_keep, specs) = filters(f);
        let _ = d.SetFileTypes(&specs);
        let _ = d.SetOptions(d.GetOptions().unwrap_or_default() | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM);
        d.Show(owner.map(|w| w.0)).ok()?;
        result_path(d.GetResult().ok()?)
    }
}

pub fn folder_dialog(owner: Option<Win>) -> Option<PathBuf> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = d.SetOptions(d.GetOptions().unwrap_or_default() | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
        d.Show(owner.map(|w| w.0)).ok()?;
        result_path(d.GetResult().ok()?)
    }
}

/// Demo sin After Effects: `rundll32 aeconsole.dll,AeConsoleRenderDemo <png> <tema> <vista> [consulta]`
#[no_mangle]
pub unsafe extern "system" fn AeConsoleRenderDemo(_h: HWND, _i: HINSTANCE, cmd: *const u8, _show: i32) {
    ui::demo(&std::ffi::CStr::from_ptr(cmd as *const _).to_string_lossy());
}
