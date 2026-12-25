//! Consola (barra de búsqueda compacta), avisos y menús, en su propio hilo con Direct2D/DirectWrite.
//! La ventana de ajustes vive en el mismo hilo (settings_ui.rs).

use crate::capture::{self, Mode as Cap};
use crate::gfx::{inside, rect, v2, Align, Gfx, Painter};
use crate::menu::{self, MItem};
use crate::search::{self, Hit, Item, Kind};
use crate::theme::{self, Theme};
use crate::{change_settings, push_job, settings, settings_ui, shared, Job};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_APP_SHOW: u32 = WM_APP + 1;
const WM_APP_HIDE: u32 = WM_APP + 2;
const WM_APP_TOAST: u32 = WM_APP + 3;
const WM_APP_QUIT: u32 = WM_APP + 4;
const WM_APP_SETTINGS: u32 = WM_APP + 5;
const WM_APP_BACK: u32 = WM_APP + 6;
const TIMER_CARET: usize = 1;
const TIMER_TOAST: usize = 2;
const TIMER_FLASH: usize = 3;
const TIMER_FADE: usize = 4;
const TIMER_ANIM: usize = 5;
const TIMER_RETRY_TOAST: usize = 6;
const TOAST_H: f32 = 34.0;

// medidas en DIPs
pub const WIDTH: f32 = 380.0;
const SEARCH_H: f32 = 38.0;
const ROW: f32 = 24.0;
const HEAD: f32 = 22.0;
const FOOT: f32 = 24.0;
const LIST_PAD: f32 = 4.0;

static CONSOLE: AtomicIsize = AtomicIsize::new(0);
static VISIBLE: AtomicBool = AtomicBool::new(false);
static PREV_FG: AtomicIsize = AtomicIsize::new(0);
pub static OWNER: AtomicIsize = AtomicIsize::new(0);
/// Hay un diálogo abierto (archivos, confirmación): no ocultar la consola al perder el foco.
pub static MODAL: AtomicBool = AtomicBool::new(false);
static PENDING_TOAST: Mutex<Option<(String, bool)>> = Mutex::new(None);
static THREAD: Mutex<bool> = Mutex::new(false);

// ---------------------------------------------------------------------------------------------
// API para el resto del plugin (cualquier hilo)

pub fn is_visible() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}

pub fn remember_foreground(h: HWND) {
    PREV_FG.store(h.0 as isize, Ordering::Relaxed);
}

fn post(msg: u32) {
    let h = CONSOLE.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), msg, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn show(owner: isize) {
    OWNER.store(owner, Ordering::Relaxed);
    ensure_thread();
    post(WM_APP_SHOW);
}

pub fn hide() {
    post(WM_APP_HIDE);
}

pub fn open_settings() {
    ensure_thread();
    post(WM_APP_SETTINGS);
}

/// Volver de los ajustes a la búsqueda.
pub fn settings_back() {
    post(WM_APP_BACK);
}

pub fn toast(msg: &str, error: bool) {
    *PENDING_TOAST.lock().unwrap() = Some((msg.to_string(), error));
    ensure_thread();
    post(WM_APP_TOAST);
}

pub fn shutdown() {
    post(WM_APP_QUIT);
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

// ---------------------------------------------------------------------------------------------
// Hilo de la interfaz

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    static GFX: RefCell<Option<Rc<Gfx>>> = const { RefCell::new(None) };
}

pub fn gfx() -> Rc<Gfx> {
    GFX.with(|g| g.borrow_mut().get_or_insert_with(|| Rc::new(Gfx::new())).clone())
}

fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|u| u.try_borrow_mut().ok().and_then(|mut u| u.as_mut().map(f)))
}

pub fn resolve_theme(id: &str, st: &settings::Settings) -> Theme {
    if id == theme::AETINT_ID {
        if let Some(t) = theme::aetint() {
            return t;
        }
    }
    let all = theme::builtin();
    if let Some(t) = all.iter().find(|t| t.id == id) {
        return t.clone();
    }
    if let Some(t) = st.custom_themes.iter().find(|t| t.id == id).and_then(|d| d.build()) {
        return t;
    }
    all[0].clone()
}

/// Todos los temas que se pueden elegir: (id, nombre).
pub fn theme_list(st: &settings::Settings) -> Vec<(String, String)> {
    let mut v = vec![(theme::AETINT_ID.to_string(), "AeTint (live palette)".to_string())];
    v.extend(theme::builtin().iter().map(|t| (t.id.clone(), t.name.clone())));
    v.extend(st.custom_themes.iter().map(|t| (t.id.clone(), t.name.clone())));
    v
}

pub fn set_border(hwnd: HWND, t: &Theme, round: u32) {
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), &round as *const _ as *const _, 4);
        let c: u32 = t.surface0.to_colorref();
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(34), &c as *const _ as *const _, 4);
        let dark: u32 = (t.base.luma() < 0.5) as u32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(20), &dark as *const _ as *const _, 4);
    }
}

pub fn make_rt(g: &Gfx, hwnd: HWND, dpi: f32) -> Option<ID2D1HwndRenderTarget> {
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let size = D2D_SIZE_U { width: (rc.right - rc.left).max(1) as u32, height: (rc.bottom - rc.top).max(1) as u32 };
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
            dpiX: dpi,
            dpiY: dpi,
            ..Default::default()
        };
        let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd, pixelSize: size, presentOptions: D2D1_PRESENT_OPTIONS_NONE };
        g.d2d.CreateHwndRenderTarget(&props, &hp).ok()
    }
}

/// Ajusta el tamaño del render target al de la ventana.
pub fn fit_rt(rt: &ID2D1HwndRenderTarget, hwnd: HWND) {
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let size = D2D_SIZE_U { width: (rc.right - rc.left).max(1) as u32, height: (rc.bottom - rc.top).max(1) as u32 };
        let cur = rt.GetPixelSize();
        if cur.width != size.width || cur.height != size.height {
            let _ = rt.Resize(&size);
        }
    }
}

pub fn monitor_dpi(pt: POINT) -> (f32, RECT) {
    unsafe {
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (dx as f32, mi.rcWork)
    }
}

fn ui_thread(tx: std::sync::mpsc::Sender<()>) {
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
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
        let ui = Ui::new(console, toastw);
        UI.with(|u| *u.borrow_mut() = Some(ui));
        CONSOLE.store(console.0 as isize, Ordering::Relaxed);
        let _ = tx.send(());

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

// ---------------------------------------------------------------------------------------------

#[derive(Clone, PartialEq)]
enum Mode {
    Search,
    /// escribir el alias de un elemento
    Alias { key: String, name: String },
    /// pulsar la combinación de un atajo
    Shortcut { key: String, name: String, combo: Option<String> },
}

enum Line {
    Header { label: &'static str, count: usize, y: f32 },
    Item { flat: usize, y: f32 },
}

struct Ui {
    hwnd: HWND,
    toast_hwnd: HWND,
    g: Rc<Gfx>,
    rt: Option<ID2D1HwndRenderTarget>,
    toast_rt: Option<ID2D1HwndRenderTarget>,
    query: Vec<char>,
    cursor: usize,
    select_all: bool,
    mode: Mode,
    items: Arc<Vec<Item>>,
    flat: Vec<Hit>,
    lines: Vec<Line>,
    content_h: f32,
    sel: usize,
    scroll: f32,
    theme: Theme,
    theme_id: String,
    max_rows: usize,
    dpi: f32,
    caret_on: bool,
    last_mouse: (i32, i32),
    mouse: (f32, f32),
    flash: Option<(String, bool)>,
    toast_msg: (String, bool),
    toast_dpi: f32,
    toast_alpha: i32,
    toast_out: bool,
    shown_at: Instant,
    btn_frame: D2D_RECT_F,
    btn_menu: D2D_RECT_F,
    in_menu: bool,
    /// scroll que se ve (persigue a `scroll`)
    view_scroll: f32,
    /// posición animada de la barra de selección
    sel_anim: f32,
    /// animación de apertura: inicio, x, y final
    open_at: Option<(Instant, i32, i32)>,
    logos: crate::vendor::Logos,
    /// La consola muestra los ajustes en vez de la búsqueda.
    in_settings: bool,
    /// Dónde se abrió: x, y deseadas (bajo el cursor) y área de trabajo del monitor.
    place: Option<(i32, i32, RECT)>,
    /// Centro de los ajustes (ventana de AE o monitor) y área de trabajo.
    center: Option<(POINT, RECT)>,
}

impl Ui {
    fn new(hwnd: HWND, toast_hwnd: HWND) -> Ui {
        let st = shared().settings.clone();
        Ui {
            hwnd,
            toast_hwnd,
            g: gfx(),
            rt: None,
            toast_rt: None,
            query: vec![],
            cursor: 0,
            select_all: false,
            mode: Mode::Search,
            items: Arc::new(vec![]),
            flat: vec![],
            lines: vec![],
            content_h: 0.0,
            sel: 0,
            scroll: 0.0,
            theme: resolve_theme(&st.theme, &st),
            theme_id: st.theme.clone(),
            max_rows: st.visible_rows.clamp(4, 24),
            dpi: 96.0,
            caret_on: true,
            last_mouse: (-1, -1),
            mouse: (-1.0, -1.0),
            flash: None,
            toast_msg: (String::new(), false),
            toast_dpi: 96.0,
            toast_alpha: 0,
            toast_out: false,
            shown_at: Instant::now(),
            btn_frame: rect(0.0, 0.0, 0.0, 0.0),
            btn_menu: rect(0.0, 0.0, 0.0, 0.0),
            in_menu: false,
            view_scroll: 0.0,
            sel_anim: 0.0,
            open_at: None,
            logos: Default::default(),
            in_settings: false,
            place: None,
            center: None,
        }
    }

    fn s(&self) -> f32 {
        self.dpi / 96.0
    }

    fn list_h(&self) -> f32 {
        let max = self.max_rows as f32 * ROW;
        if self.lines.is_empty() {
            30.0
        } else {
            self.content_h.min(max) + LIST_PAD * 2.0
        }
    }

    fn height(&self) -> f32 {
        SEARCH_H + 1.0 + self.list_h() + FOOT
    }

    fn query_string(&self) -> String {
        self.query.iter().collect()
    }

    fn selected_item(&self) -> Option<&Item> {
        self.flat.get(self.sel).map(|h| &self.items[h.index])
    }

    /// Recalcula resultados y líneas (apartados + elementos).
    fn refilter(&mut self) {
        let q = self.query_string();
        let groups = {
            let sh = shared();
            self.items = sh.items.clone();
            match &self.mode {
                Mode::Search => search::grouped(&self.items, &q, &sh.settings),
                Mode::Alias { key, .. } | Mode::Shortcut { key, .. } => {
                    let idx = self.items.iter().position(|i| &i.key == key);
                    vec![search::Group { label: "Item", hits: idx.map(|index| vec![Hit { index, score: 0, marks: vec![] }]).unwrap_or_default() }]
                }
            }
        };
        self.flat.clear();
        self.lines.clear();
        let mut y = 0.0;
        let show_headers = matches!(self.mode, Mode::Search);
        for g in groups {
            if show_headers {
                self.lines.push(Line::Header { label: g.label, count: g.hits.len(), y });
                y += HEAD;
            }
            for h in g.hits {
                self.lines.push(Line::Item { flat: self.flat.len(), y });
                self.flat.push(h);
                y += ROW;
            }
        }
        self.content_h = y;
        self.sel = 0;
        self.scroll = 0.0;
        // al cambiar los resultados no se anima: todo salta a su sitio
        self.view_scroll = 0.0;
        self.sel_anim = self.item_y(0);
        self.fit_height();
        self.invalidate();
    }

    fn item_y(&self, flat: usize) -> f32 {
        self.lines
            .iter()
            .find_map(|l| match l {
                Line::Item { flat: f, y } if *f == flat => Some(*y),
                _ => None,
            })
            .unwrap_or(0.0)
    }

    fn ensure_visible(&mut self) {
        let view = self.list_h() - LIST_PAD * 2.0;
        let iy = self.item_y(self.sel);
        // si es el primero de su apartado, que se vea también el título
        let mut y = iy;
        if self.lines.iter().any(|l| matches!(l, Line::Header { y: hy, .. } if (*hy + HEAD - iy).abs() < 0.5)) {
            y -= HEAD;
        }
        if y < self.scroll {
            self.scroll = y.max(0.0);
        } else if iy + ROW > self.scroll + view {
            self.scroll = iy + ROW - view;
        }
    }

    fn fit_height(&mut self) {
        if VISIBLE.load(Ordering::Relaxed) {
            self.place_window();
        }
    }

    /// Tamaño y posición según el contenido. La barra de búsqueda se queda bajo el cursor;
    /// solo sube lo justo si la ventana no cabe por debajo, y vuelve en cuanto cabe.
    fn place_window(&mut self) {
        let s = self.s();
        let (wd, hd) = if self.in_settings { (settings_ui::W, settings_ui::H) } else { (WIDTH, self.height()) };
        let (w, h) = ((wd * s).round() as i32, (hd * s).ceil() as i32);
        // los ajustes siempre centrados; la búsqueda, bajo el cursor
        let (ax, ay, wa) = match (self.in_settings, self.center, self.place) {
            (true, Some((c, wa)), _) => (c.x - w / 2, c.y - h / 2, wa),
            (_, _, Some(p)) => p,
            _ => return,
        };
        let x = ax.clamp(wa.left + 4, (wa.right - w - 4).max(wa.left + 4));
        let y = ay.clamp(wa.top + 4, (wa.bottom - h - 4).max(wa.top + 4));
        unsafe {
            let mut r = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut r);
            if let Some((t0, _, _)) = self.open_at {
                // durante la animación de apertura la posición la pone tick()
                self.open_at = Some((t0, x, y));
                if r.right - r.left != w || r.bottom - r.top != h {
                    let _ = SetWindowPos(self.hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
            } else if (r.left, r.top, r.right - r.left, r.bottom - r.top) != (x, y, w, h) {
                let _ = SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }

    // ---- ajustes dentro de la consola

    fn enter_settings(&mut self, tab: Option<usize>) {
        if !VISIBLE.load(Ordering::Relaxed) {
            self.show();
        }
        self.in_settings = true;
        self.flash = None;
        self.mode = Mode::Search;
        if self.open_at.take().is_some() {
            unsafe {
                let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), 255, LWA_ALPHA);
            }
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
            // centro: la ventana de AE si se conoce, si no el monitor del cursor
            let owner = HWND(OWNER.load(Ordering::Relaxed) as *mut _);
            let mut r = RECT::default();
            let c = if !owner.0.is_null() && IsWindowVisible(owner).as_bool() && GetWindowRect(owner, &mut r).is_ok() {
                POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 }
            } else {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let (_, wa) = monitor_dpi(pt);
                POINT { x: (wa.left + wa.right) / 2, y: (wa.top + wa.bottom) / 2 }
            };
            let (dpi, wa) = monitor_dpi(c);
            if dpi != self.dpi {
                self.dpi = dpi;
                self.rt = None;
            }
            self.center = Some((c, wa));
        }
        settings_ui::enter(self.hwnd, self.dpi, tab);
        self.place_window();
        self.invalidate();
    }

    fn leave_settings(&mut self) {
        if !self.in_settings {
            return;
        }
        self.in_settings = false;
        settings_ui::leave();
        // los ajustes pudieron cambiar (tema, filas, alias…)
        let st = shared().settings.clone();
        self.max_rows = st.visible_rows.clamp(4, 24);
        self.theme_id = st.theme.clone();
        self.theme = resolve_theme(&st.theme, &st);
        set_border(self.hwnd, &self.theme, 2);
        self.refilter();
        self.place_window();
        unsafe {
            self.caret_on = true;
            SetTimer(Some(self.hwnd), TIMER_CARET, GetCaretBlinkTime().max(300), None);
            let _ = SetFocus(Some(self.hwnd));
        }
        self.invalidate();
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    // ---- mostrar / ocultar

    fn show(&mut self) {
        let st = {
            let mut sh = shared();
            crate::refresh_settings(&mut sh);
            sh.settings.clone()
        };
        self.max_rows = st.visible_rows.clamp(4, 24);
        self.theme_id = st.theme.clone();
        self.theme = resolve_theme(&st.theme, &st);
        self.query.clear();
        self.cursor = 0;
        self.select_all = false;
        self.flash = None;
        self.mode = Mode::Search;
        if self.in_settings {
            self.in_settings = false;
            settings_ui::leave();
        }
        self.refilter();
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let owner = HWND(OWNER.load(Ordering::Relaxed) as *mut _);
            let mut anchor = pt;
            let mut orect = RECT::default();
            let centered = !st.open_at_mouse && !owner.0.is_null() && GetWindowRect(owner, &mut orect).is_ok();
            if centered {
                anchor = POINT { x: (orect.left + orect.right) / 2, y: orect.top + (orect.bottom - orect.top) / 4 };
            }
            let (dpi, wa) = monitor_dpi(anchor);
            if dpi != self.dpi {
                self.rt = None;
            }
            self.dpi = dpi;
            let s = self.s();
            let w = (WIDTH * s).round() as i32;
            let h = (self.height() * s).ceil() as i32;
            // como FXConsole: la barra de búsqueda aparece justo bajo el cursor (el puntero queda sobre la lupa)
            let (mut x, mut y) = if centered {
                (anchor.x - w / 2, anchor.y)
            } else {
                (anchor.x - (20.0 * s) as i32, anchor.y - (SEARCH_H * s / 2.0) as i32)
            };
            self.place = Some((x, y, wa));
            x = x.clamp(wa.left + 4, (wa.right - w - 4).max(wa.left + 4));
            y = y.clamp(wa.top + 4, (wa.bottom - h - 4).max(wa.top + 4));
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), 0, LWA_ALPHA);
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y - (8.0 * s) as i32, w, h, SWP_NOACTIVATE);
            self.open_at = Some((Instant::now(), x, y));
            self.start_anim();
            set_border(self.hwnd, &self.theme, 2);
            VISIBLE.store(true, Ordering::Relaxed);
            self.shown_at = Instant::now();
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
            self.caret_on = true;
            SetTimer(Some(self.hwnd), TIMER_CARET, GetCaretBlinkTime().max(300), None);
            let _ = GetCursorPos(&mut pt);
            self.last_mouse = (pt.x, pt.y);
        }
        self.invalidate();
    }

    fn hide(&mut self, restore_focus: bool) {
        if !VISIBLE.swap(false, Ordering::Relaxed) {
            return;
        }
        self.open_at = None;
        if self.in_settings {
            self.in_settings = false;
            settings_ui::leave();
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
            let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            if restore_focus {
                let prev = HWND(PREV_FG.load(Ordering::Relaxed) as *mut _);
                let target = if !prev.0.is_null() && IsWindow(Some(prev)).as_bool() { prev } else { HWND(OWNER.load(Ordering::Relaxed) as *mut _) };
                if !target.0.is_null() {
                    let _ = SetForegroundWindow(target);
                }
            }
        }
    }

    fn flash(&mut self, msg: impl Into<String>, error: bool) {
        self.flash = Some((msg.into(), error));
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_FLASH, 2600, None);
        }
        self.invalidate();
    }

    // ---- acciones

    fn activate(&mut self, shift: bool) {
        let Some(it) = self.selected_item().cloned() else { return };
        match &it.kind {
            Kind::Effect { .. } | Kind::Preset { .. } => {
                self.hide(true);
                push_job(Job::Apply { key: it.key.clone(), adjustment: shift });
            }
            Kind::Command { id } => self.command(&id.clone()),
        }
    }

    fn frame(&mut self, m: Cap) {
        self.hide(true);
        push_job(Job::Capture(m));
    }

    fn command(&mut self, id: &str) {
        if let Some(t) = id.strip_prefix("theme:") {
            self.set_theme(t);
            return;
        }
        match id {
            "frame-default" => self.frame(Cap::Default),
            "frame-clipboard" => self.frame(Cap::Clipboard),
            "frame-png" => self.frame(Cap::Png),
            "frame-jpg" => self.frame(Cap::Jpg),
            "frame-saveas" => {
                self.hide(false);
                if let Some(p) = settings_ui::save_dialog(None, "frame.png", &[("PNG image", "*.png"), ("JPEG image", "*.jpg")]) {
                    push_job(Job::Capture(Cap::SaveAs(p)));
                }
            }
            "frame-folder" => {
                self.hide(false);
                capture::open_folder();
            }
            "frame-change-folder" => {
                self.hide(false);
                if let Some(p) = settings_ui::folder_dialog(None) {
                    self.with_settings(|s| s.capture_folder = p.display().to_string());
                    toast(&format!("Frames folder: {}", p.display()), false);
                }
            }
            "settings" => self.enter_settings(None),
            "reload" => {
                self.hide(true);
                push_job(Job::Reload);
            }
            _ => {}
        }
    }

    fn set_theme(&mut self, id: &str) {
        self.with_settings(|s| s.theme = id.to_string());
        self.theme = resolve_theme(id, &shared().settings);
        self.theme_id = id.to_string();
        set_border(self.hwnd, &self.theme, 2);
        self.flash(format!("Theme · {}", self.theme.name), false);
    }

    fn with_settings<R>(&self, f: impl FnOnce(&mut settings::Settings) -> R) -> R {
        let r = change_settings(f);
        settings_ui::refresh();
        r
    }

    fn toggle_favorite(&mut self) {
        let Some(it) = self.selected_item().cloned() else { return };
        let on = self.with_settings(|s| s.toggle_favorite(&it.key));
        self.flash(if on { format!("★ {} added to favorites", it.name) } else { format!("{} removed from favorites", it.name) }, false);
    }

    fn start_alias(&mut self) {
        let Some(it) = self.selected_item().cloned() else { return };
        let cur = shared().settings.alias_of(&it.key).map(String::from).unwrap_or_default();
        self.mode = Mode::Alias { key: it.key.clone(), name: it.name.clone() };
        self.query = cur.chars().collect();
        self.cursor = self.query.len();
        self.select_all = !self.query.is_empty();
        self.refilter();
    }

    fn start_shortcut(&mut self) {
        let Some(it) = self.selected_item().cloned() else { return };
        if matches!(it.kind, Kind::Command { .. }) {
            self.flash("Shortcuts are for effects and presets", true);
            return;
        }
        let cur = shared().settings.shortcut_of(&it.key).map(String::from);
        self.mode = Mode::Shortcut { key: it.key.clone(), name: it.name.clone(), combo: cur };
        self.query.clear();
        self.cursor = 0;
        self.refilter();
    }

    fn end_mode(&mut self) {
        self.mode = Mode::Search;
        self.query.clear();
        self.cursor = 0;
        self.select_all = false;
        self.refilter();
    }

    fn commit_alias(&mut self) {
        let Mode::Alias { key, name } = self.mode.clone() else { return };
        let alias = self.query_string().trim().to_lowercase();
        self.with_settings(|s| {
            s.aliases.retain(|_, k| *k != key);
            if !alias.is_empty() {
                s.aliases.insert(alias.clone(), key.clone());
            }
        });
        self.end_mode();
        if alias.is_empty() {
            self.flash(format!("Alias cleared · {name}"), false);
        } else {
            self.flash(format!("Alias “{alias}” → {name}"), false);
        }
    }

    fn commit_shortcut(&mut self) {
        let Mode::Shortcut { key, name, combo } = self.mode.clone() else { return };
        if let Some(c) = &combo {
            let st = shared().settings.clone();
            let p = settings::parse_hotkey(c).map(crate::pack);
            let global = settings::parse_hotkey(&st.hotkey).map(crate::pack) == p || settings::parse_hotkey(&st.frame_hotkey).map(crate::pack) == p;
            if global {
                self.flash(format!("{c} is already used by AeConsole"), true);
                return;
            }
        }
        self.with_settings(|s| {
            s.shortcuts.retain(|c2, k| *k != key && Some(c2.as_str()) != combo.as_deref());
            if let Some(c) = &combo {
                s.shortcuts.insert(c.clone(), key.clone());
            }
        });
        self.end_mode();
        match combo {
            Some(c) => self.flash(format!("{c} → {name}"), false),
            None => self.flash(format!("Shortcut cleared · {name}"), false),
        }
    }

    // ---- menús

    fn screen_of(&self, x: f32, y: f32) -> (i32, i32) {
        unsafe {
            let mut r = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut r);
            (r.left + (x * self.s()) as i32, r.top + (y * self.s()) as i32)
        }
    }

    fn run_menu(&mut self, items: Vec<MItem>, x: i32, y: i32) -> Option<u32> {
        self.in_menu = true;
        let t = self.theme.clone();
        let g = self.g.clone();
        let r = menu::popup(&g, &t, self.dpi, items, x, y);
        self.in_menu = false;
        unsafe {
            if VISIBLE.load(Ordering::Relaxed) {
                let _ = SetForegroundWindow(self.hwnd);
                let _ = SetFocus(Some(self.hwnd));
            }
        }
        r
    }

    fn main_menu_items(&self, st: &settings::Settings) -> (Vec<MItem>, Vec<(String, String)>) {
        let favs: Vec<MItem> = if st.favorites.is_empty() {
            vec![
                MItem::item(0, "No favorites yet").enabled(false),
                MItem::item(0, "Select an item and press Ctrl+F").icon('\u{E734}').enabled(false),
            ]
        } else {
            st.favorites
                .iter()
                .enumerate()
                .filter_map(|(i, k)| self.items.iter().find(|it| &it.key == k).map(|it| MItem::item(1000 + i as u32, &it.name)))
                .collect()
        };
        let themes = theme_list(st);
        let theme_items = themes.iter().enumerate().map(|(i, (id, n))| MItem::item(2000 + i as u32, n).checked(*id == st.theme)).collect();
        let items = vec![
            MItem::sub(
                "Export frame",
                vec![
                    MItem::item(10, "Quick export").hint(&st.frame_hotkey).icon('\u{E722}'),
                    MItem::Sep,
                    MItem::item(11, "Copy to clipboard").icon('\u{E8C8}'),
                    MItem::item(12, "Save as PNG").icon('\u{E74E}'),
                    MItem::item(13, "Save as JPG").icon('\u{E74E}'),
                    MItem::item(14, "Save as…").icon('\u{E792}'),
                    MItem::Sep,
                    MItem::item(15, "Open frames folder").icon('\u{E838}'),
                    MItem::item(16, "Change frames folder…").icon('\u{E8DA}'),
                ],
            )
            .icon('\u{E722}'),
            MItem::sub("Favorites", favs).icon('\u{E734}'),
            MItem::sub("Theme", theme_items).icon('\u{E790}'),
            MItem::sub(
                "Keyboard shortcuts",
                vec![
                    MItem::item(0, "Apply").hint("Enter"),
                    MItem::item(0, "Apply on adjustment layer").hint("Shift+Enter"),
                    MItem::item(0, "Add to favorites").hint("Ctrl+F"),
                    MItem::item(0, "Add alias").hint("Ctrl+Enter"),
                    MItem::item(0, "Assign shortcut").hint("Ctrl+K"),
                    MItem::item(0, "More options").hint("Right click"),
                    MItem::Sep,
                    MItem::item(0, "Settings").hint("Ctrl+,"),
                    MItem::item(0, "Close").hint("Esc"),
                ],
            )
            .icon('\u{E765}'),
            MItem::Sep,
            MItem::item(20, "Reload effects & presets").icon('\u{E72C}'),
            MItem::item(21, "Settings…").icon('\u{E713}').hint("Ctrl+,"),
        ];
        (items, themes)
    }

    fn main_menu(&mut self) {
        let st = shared().settings.clone();
        let (items, themes) = self.main_menu_items(&st);
        let (x, y) = self.screen_of(self.btn_menu.left, self.btn_menu.bottom + 4.0);
        let Some(id) = self.run_menu(items, x, y) else { return };
        match id {
            10 => self.frame(Cap::Default),
            11 => self.frame(Cap::Clipboard),
            12 => self.frame(Cap::Png),
            13 => self.frame(Cap::Jpg),
            14 => self.command("frame-saveas"),
            15 => self.command("frame-folder"),
            16 => self.command("frame-change-folder"),
            20 => self.command("reload"),
            21 => self.command("settings"),
            1000..=1999 => {
                if let Some(k) = st.favorites.get((id - 1000) as usize) {
                    self.hide(true);
                    push_job(Job::Apply { key: k.clone(), adjustment: false });
                }
            }
            2000..=2999 => {
                if let Some((tid, _)) = themes.get((id - 2000) as usize) {
                    self.set_theme(tid);
                }
            }
            _ => {}
        }
    }

    fn item_menu(&mut self, at: Option<(i32, i32)>) {
        let Some(it) = self.selected_item().cloned() else { return };
        let st = shared().settings.clone();
        let fav = st.is_favorite(&it.key);
        let alias = st.alias_of(&it.key).map(String::from);
        let sc = st.shortcut_of(&it.key).map(String::from);
        let is_cmd = matches!(it.kind, Kind::Command { .. });
        let mut items = vec![MItem::Header(it.name.clone())];
        if is_cmd {
            items.push(MItem::item(1, "Run").hint("Enter").icon('\u{E768}'));
        } else {
            items.push(MItem::item(1, "Apply").hint("Enter").icon('\u{E768}'));
            items.push(MItem::item(2, "Apply on adjustment layer").hint("Shift+Enter").icon('\u{E81E}'));
        }
        items.push(MItem::Sep);
        items.push(MItem::item(3, if fav { "Remove from favorites" } else { "Add to favorites" }).hint("Ctrl+F").icon(if fav { '\u{E735}' } else { '\u{E734}' }));
        items.push(MItem::item(4, if alias.is_some() { "Edit alias…" } else { "Add alias…" }).hint(alias.as_deref().unwrap_or("Ctrl+Enter")).icon('\u{E8AC}'));
        if alias.is_some() {
            items.push(MItem::item(5, "Clear alias").icon('\u{E894}'));
        }
        if !is_cmd {
            items.push(MItem::item(6, if sc.is_some() { "Change shortcut…" } else { "Set shortcut…" }).hint(sc.as_deref().unwrap_or("Ctrl+K")).icon('\u{E765}'));
            if sc.is_some() {
                items.push(MItem::item(7, "Clear shortcut").icon('\u{E894}'));
            }
        }
        if let Kind::Preset { .. } = it.kind {
            items.push(MItem::Sep);
            items.push(MItem::item(8, "Show in Explorer").icon('\u{E838}'));
        }
        let (x, y) = at.unwrap_or_else(|| {
            let y = SEARCH_H + 1.0 + LIST_PAD + self.item_y(self.sel) - self.scroll + ROW;
            self.screen_of(40.0, y)
        });
        let Some(id) = self.run_menu(items, x, y) else { return };
        match id {
            1 => self.activate(false),
            2 => self.activate(true),
            3 => self.toggle_favorite(),
            4 => self.start_alias(),
            5 => {
                let k = it.key.clone();
                self.with_settings(|s| s.aliases.retain(|_, v| *v != k));
                self.flash(format!("Alias cleared · {}", it.name), false);
            }
            6 => self.start_shortcut(),
            7 => {
                let k = it.key.clone();
                self.with_settings(|s| s.shortcuts.retain(|_, v| *v != k));
                self.flash(format!("Shortcut cleared · {}", it.name), false);
            }
            8 => {
                if let Kind::Preset { path } = &it.kind {
                    self.hide(false);
                    let _ = std::process::Command::new("explorer").arg(format!("/select,{path}")).spawn();
                }
            }
            _ => {}
        }
        self.invalidate();
    }

    // ---- edición del texto

    fn edit_start(&mut self) {
        if self.select_all {
            self.query.clear();
            self.cursor = 0;
            self.select_all = false;
        }
    }

    fn after_edit(&mut self) {
        if matches!(self.mode, Mode::Search) {
            self.refilter();
        } else {
            self.invalidate();
        }
    }

    fn insert(&mut self, s: &str) {
        if matches!(self.mode, Mode::Shortcut { .. }) {
            return;
        }
        self.edit_start();
        for c in s.chars().filter(|c| !c.is_control()) {
            self.query.insert(self.cursor, c);
            self.cursor += 1;
        }
        self.after_edit();
    }

    fn word_left(&self) -> usize {
        let mut i = self.cursor;
        while i > 0 && self.query[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !self.query[i - 1].is_whitespace() {
            i -= 1;
        }
        i
    }

    fn word_right(&self) -> usize {
        let mut i = self.cursor;
        let n = self.query.len();
        while i < n && self.query[i].is_whitespace() {
            i += 1;
        }
        while i < n && !self.query[i].is_whitespace() {
            i += 1;
        }
        i
    }

    fn move_sel(&mut self, d: i32) {
        if self.flat.is_empty() {
            return;
        }
        let n = self.flat.len() as i32;
        self.sel = ((self.sel as i32 + d).rem_euclid(n)) as usize;
        self.ensure_visible();
        self.start_anim();
    }

    /// Tab: saltar al primer elemento del apartado siguiente.
    fn next_group(&mut self, back: bool) {
        let starts: Vec<usize> = self
            .lines
            .windows(2)
            .filter_map(|w| match (&w[0], &w[1]) {
                (Line::Header { .. }, Line::Item { flat, .. }) => Some(*flat),
                _ => None,
            })
            .collect();
        if starts.len() < 2 {
            self.move_sel(if back { -1 } else { 1 });
            return;
        }
        let cur = starts.iter().rposition(|&s| s <= self.sel).unwrap_or(0);
        let next = if back { (cur + starts.len() - 1) % starts.len() } else { (cur + 1) % starts.len() };
        self.sel = starts[next];
        self.ensure_visible();
        self.start_anim();
    }

    fn shortcut_key(&mut self, vk: u16) {
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        let alt = unsafe { GetKeyState(VK_MENU.0 as i32) } < 0;
        let mods = ctrl || shift || alt;
        match VIRTUAL_KEY(vk) {
            VK_ESCAPE if !mods => self.end_mode(),
            VK_RETURN if !mods => self.commit_shortcut(),
            VK_BACK | VK_DELETE if !mods => {
                if let Mode::Shortcut { combo, .. } = &mut self.mode {
                    *combo = None;
                }
            }
            VK_SHIFT | VK_CONTROL | VK_MENU | VK_LSHIFT | VK_RSHIFT | VK_LCONTROL | VK_RCONTROL | VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN => {}
            _ => {
                let hk = settings::Hotkey { ctrl, shift, alt, vk };
                if settings::key_name(vk).is_some() && !hk.usable() {
                    self.flash("Add Ctrl or Alt to that key (or use an F key)", true);
                } else if settings::key_name(vk).is_some() {
                    self.flash = None;
                    if let Mode::Shortcut { combo, .. } = &mut self.mode {
                        *combo = Some(settings::format_hotkey(hk));
                    }
                }
            }
        }
        self.invalidate();
    }

    fn key_down(&mut self, vk: u16) -> bool {
        if matches!(self.mode, Mode::Shortcut { .. }) {
            self.shortcut_key(vk);
            return true;
        }
        // Ctrl+Alt es AltGr: escribe un carácter (@, #, […), no es un atajo de la consola
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 && GetKeyState(VK_MENU.0 as i32) >= 0 };
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        if matches!(self.mode, Mode::Search) && crate::hotkey_matches(vk as u32) {
            self.hide(true);
            return true;
        }
        self.caret_on = true;
        let alias_mode = matches!(self.mode, Mode::Alias { .. });
        match VIRTUAL_KEY(vk) {
            VK_ESCAPE if alias_mode => self.end_mode(),
            VK_ESCAPE => self.hide(true),
            VK_RETURN if alias_mode => self.commit_alias(),
            VK_RETURN if ctrl => self.start_alias(),
            VK_RETURN => self.activate(shift),
            VK_UP if !alias_mode => self.move_sel(-1),
            VK_DOWN if !alias_mode => self.move_sel(1),
            VK_TAB if !alias_mode => self.next_group(shift),
            VK_PRIOR => self.move_sel(-(self.max_rows as i32 - 1)),
            VK_NEXT => self.move_sel(self.max_rows as i32 - 1),
            VK_APPS => self.item_menu(None),
            VK_F10 if shift => self.item_menu(None),
            VK_HOME => {
                self.select_all = false;
                self.cursor = 0;
            }
            VK_END => {
                self.select_all = false;
                self.cursor = self.query.len();
            }
            VK_LEFT => {
                self.select_all = false;
                self.cursor = if ctrl { self.word_left() } else { self.cursor.saturating_sub(1) };
            }
            VK_RIGHT => {
                self.select_all = false;
                self.cursor = if ctrl { self.word_right() } else { (self.cursor + 1).min(self.query.len()) };
            }
            VK_BACK => {
                if self.select_all {
                    self.edit_start();
                } else if ctrl {
                    let from = self.word_left();
                    self.query.drain(from..self.cursor);
                    self.cursor = from;
                } else if self.cursor > 0 {
                    self.cursor -= 1;
                    self.query.remove(self.cursor);
                }
                self.after_edit();
            }
            VK_DELETE => {
                if self.select_all {
                    self.edit_start();
                } else if self.cursor < self.query.len() {
                    self.query.remove(self.cursor);
                }
                self.after_edit();
            }
            k if ctrl && k == VIRTUAL_KEY(b'A' as u16) => self.select_all = !self.query.is_empty(),
            k if ctrl && !alias_mode && k == VIRTUAL_KEY(b'F' as u16) => self.toggle_favorite(),
            k if ctrl && !alias_mode && k == VIRTUAL_KEY(b'K' as u16) => self.start_shortcut(),
            k if ctrl && k == VIRTUAL_KEY(0xBC) => self.command("settings"),
            k if ctrl && k == VIRTUAL_KEY(b'V' as u16) => {
                if let Some(t) = clipboard_text() {
                    self.insert(t.lines().next().unwrap_or(""));
                }
            }
            _ => return false,
        }
        self.invalidate();
        true
    }

    // ---- ratón

    fn flat_at(&self, x: f32, y: f32) -> Option<usize> {
        let top = SEARCH_H + 1.0 + LIST_PAD;
        if x < 0.0 || x > WIDTH || y < top || y > top + self.list_h() - LIST_PAD * 2.0 {
            return None;
        }
        let ly = y - top + self.view_scroll;
        self.lines.iter().find_map(|l| match l {
            Line::Item { flat, y } if ly >= *y && ly < *y + ROW => Some(*flat),
            _ => None,
        })
    }

    // ---- animaciones

    fn start_anim(&mut self) {
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_ANIM, 8, None);
        }
        self.invalidate();
    }

    /// Un paso de animación; devuelve si queda algo por animar.
    fn tick(&mut self) -> bool {
        let mut busy = false;
        let target = self.item_y(self.sel);
        let d = target - self.sel_anim;
        if d.abs() > 0.3 {
            self.sel_anim += d * 0.4;
            busy = true;
        } else {
            self.sel_anim = target;
        }
        let d = self.scroll - self.view_scroll;
        if d.abs() > 0.3 {
            self.view_scroll += d * 0.35;
            busy = true;
        } else {
            self.view_scroll = self.scroll;
        }
        if let Some((t0, x, y)) = self.open_at {
            let p = (t0.elapsed().as_secs_f32() / 0.14).min(1.0);
            let e = 1.0 - (1.0 - p).powi(3);
            unsafe {
                let off = ((1.0 - e) * 8.0 * self.s()) as i32;
                let _ = SetWindowPos(self.hwnd, None, x, y - off, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), (e * 255.0) as u8, LWA_ALPHA);
            }
            if p >= 1.0 {
                self.open_at = None;
            } else {
                busy = true;
            }
        }
        self.invalidate();
        busy
    }

    // ---- dibujo

    fn draw_theme(&self) -> Theme {
        // vista previa del tema seleccionado en la lista
        if let Some(Kind::Command { id }) = self.selected_item().map(|i| &i.kind) {
            if let Some(t) = id.strip_prefix("theme:") {
                if t != self.theme_id {
                    return resolve_theme(t, &shared().settings);
                }
            }
        }
        self.theme.clone()
    }

    fn paint(&mut self) {
        if self.rt.is_none() {
            self.rt = make_rt(&self.g, self.hwnd, self.dpi);
            self.logos.clear();
        }
        let Some(rt) = self.rt.clone() else { return };
        fit_rt(&rt, self.hwnd);
        unsafe {
            rt.BeginDraw();
        }
        self.paint_into(&rt);
        unsafe {
            if let Err(e) = rt.EndDraw(None, None) {
                if e.code() == D2DERR_RECREATE_TARGET {
                    self.rt = None;
                }
            }
        }
    }

    fn paint_into(&mut self, rt: &ID2D1RenderTarget) {
        if self.in_settings {
            settings_ui::paint(rt);
            return;
        }
        let t = self.draw_theme();
        let g = self.g.clone();
        let f = &g.f;
        let p = Painter::new(rt, &g);
        p.clear(t.base);
        let (mx, my) = self.mouse;

        // ---- barra de búsqueda
        let cy = SEARCH_H / 2.0;
        let mode_label = match &self.mode {
            Mode::Search => None,
            Mode::Alias { .. } => Some("Alias"),
            Mode::Shortcut { .. } => Some("Shortcut"),
        };
        let mut qx = 36.0;
        match mode_label {
            None => p.text("\u{E721}", &f.icon, rect(10.0, 0.0, 30.0, SEARCH_H), t.overlay, 1.0, Align::Center),
            Some(l) => {
                let w = g.width_sp(&l.to_uppercase(), &f.cap, 1.0) + 14.0;
                p.fill(rect(10.0, cy - 9.0, 10.0 + w, cy + 9.0), 4.0, t.accent, 1.0);
                p.caps(l, &f.cap, 17.0, cy - 9.0, 18.0, crate::gfx::on(t.accent), 1.0, 1.0);
                qx = 10.0 + w + 8.0;
            }
        }
        // botones a la derecha (frame y menú); en los modos no se muestran
        let bw = 26.0;
        self.btn_menu = rect(WIDTH - 8.0 - bw, cy - 13.0, WIDTH - 8.0, cy + 13.0);
        self.btn_frame = rect(self.btn_menu.left - 2.0 - bw, cy - 13.0, self.btn_menu.left - 2.0, cy + 13.0);
        let qmax = if mode_label.is_none() { self.btn_frame.left - 6.0 } else { WIDTH - 12.0 };
        if mode_label.is_none() {
            for (r, glyph) in [(self.btn_frame, "\u{E722}"), (self.btn_menu, "\u{E712}")] {
                let hov = inside(&r, mx, my);
                if hov {
                    p.fill(r, 5.0, t.surface0, 1.0);
                }
                p.text(glyph, &f.icon, r, if hov { t.text } else { t.overlay }, 1.0, Align::Center);
            }
        }
        let q = self.query_string();
        match &self.mode {
            Mode::Shortcut { combo, name, .. } => match combo {
                Some(c) => {
                    let w = g.width(c, &f.mono) + 14.0;
                    p.fill(rect(qx, cy - 11.0, qx + w, cy + 11.0), 5.0, t.surface0, 1.0);
                    p.stroke(rect(qx, cy - 11.0, qx + w, cy + 11.0), 5.0, t.accent, 1.0, 1.0);
                    p.text(c, &f.mono, rect(qx, 0.0, qx + w, SEARCH_H), t.text, 1.0, Align::Center);
                }
                None => p.text(&format!("Press the keys for {name}…"), &f.query, rect(qx, 0.0, qmax, SEARCH_H), t.overlay, 1.0, Align::Left),
            },
            _ => {
                if q.is_empty() {
                    let ph = match &self.mode {
                        Mode::Alias { name, .. } => format!("Alias for {name}"),
                        _ => "Search effects and presets…".into(),
                    };
                    p.text(&ph, &f.query, rect(qx + 3.0, 0.0, qmax, SEARCH_H), t.overlay, 1.0, Align::Left);
                }
                if let Some(l) = g.layout(&q, &f.query, qmax - qx, SEARCH_H) {
                    unsafe {
                        let (mut cx, mut cyy) = (0f32, 0f32);
                        let mut hm = windows::Win32::Graphics::DirectWrite::DWRITE_HIT_TEST_METRICS::default();
                        let _ = l.HitTestTextPosition(self.cursor as u32, false, &mut cx, &mut cyy, &mut hm);
                        if self.select_all && !q.is_empty() {
                            let mut m = windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
                            let _ = l.GetMetrics(&mut m);
                            p.fill(rect(qx - 1.0, cy - 10.0, qx + m.width + 1.0, cy + 10.0), 3.0, t.accent, 0.35);
                        }
                        rt.DrawTextLayout(v2(qx, 0.0), &l, p.brush(t.text, 1.0), D2D1_DRAW_TEXT_OPTIONS_NONE);
                        if self.caret_on && !self.select_all {
                            p.line(qx + cx + 0.5, cy - 9.0, qx + cx + 0.5, cy + 9.0, t.accent, 1.0, 1.5);
                        }
                    }
                }
            }
        }
        p.line(0.0, SEARCH_H + 0.5, WIDTH, SEARCH_H + 0.5, t.surface0, 1.0, 1.0);

        // ---- lista
        let top = SEARCH_H + 1.0;
        let lh = self.list_h();
        let st = shared().settings.clone();
        if self.lines.is_empty() {
            let msg = if self.items.is_empty() { "Loading effects…".to_string() } else { format!("No results for “{}”", q.trim()) };
            p.text(&msg, &f.small, rect(0.0, top, WIDTH, top + lh), t.overlay, 1.0, Align::Center);
        }
        p.clip(rect(0.0, top, WIDTH, top + lh));
        let y0 = top + LIST_PAD - self.view_scroll;
        let badges = st.vendor_badges.as_str();
        let mut logos = std::mem::take(&mut self.logos);
        let palette = [t.accent, t.green, t.peach, t.yellow, t.red, t.accent.mix(t.green, 0.5), t.peach.mix(t.red, 0.5)];
        if !self.flat.is_empty() {
            let hy = y0 + self.sel_anim;
            p.fill(rect(6.0, hy, WIDTH - 6.0, hy + ROW), 5.0, t.accent, 0.18);
        }
        for l in &self.lines {
            match l {
                Line::Header { label, count, y } => {
                    let y = y0 + y;
                    if y + HEAD < top || y > top + lh {
                        continue;
                    }
                    let w = p.caps(label, &f.cap, 14.0, y + 3.0, HEAD - 3.0, t.overlay, 1.0, 1.2);
                    p.text(&count.to_string(), &f.mono_sm, rect(14.0 + w + 4.0, y + 3.0, 14.0 + w + 40.0, y + HEAD), t.overlay, 0.6, Align::Left);
                }
                Line::Item { flat, y } => {
                    let y = y0 + y;
                    if y + ROW < top || y > top + lh {
                        continue;
                    }
                    let hit = &self.flat[*flat];
                    let it = &self.items[hit.index];
                    let selected = *flat == self.sel;
                    // tipo
                    let a = if selected { 1.0 } else { 0.75 };
                    match &it.kind {
                        Kind::Effect { match_name } => match crate::vendor::detect(match_name, &it.detail)
                            .or_else(|| (st.native_logo && crate::vendor::is_native(match_name, &it.detail)).then(crate::vendor::after_effects))
                            .filter(|_| badges != "off")
                        {
                            Some(v) => {
                                let c = crate::vendor::color(&v.slug, &palette);
                                let lg = if badges == "logos" { Some(&mut logos) } else { None };
                                crate::vendor::draw(&p, &g, lg, &v, rect(10.0, y, 32.0, y + ROW), c, t.text, a);
                            }
                            None => p.text("fx", &f.fx, rect(12.0, y, 30.0, y + ROW), t.accent, a, Align::Center),
                        },
                        Kind::Preset { .. } => p.text("\u{E8F1}", &f.icon_sm, rect(12.0, y, 30.0, y + ROW), t.green, a, Align::Center),
                        Kind::Command { id } => {
                            let gl = if id.starts_with("theme:") {
                                "\u{E790}"
                            } else if id.starts_with("frame") {
                                "\u{E722}"
                            } else if id == "reload" {
                                "\u{E72C}"
                            } else {
                                "\u{E713}"
                            };
                            p.text(gl, &f.icon_sm, rect(12.0, y, 30.0, y + ROW), t.peach, a, Align::Center)
                        }
                    }
                    // derecha: estrella, atajo, alias, categoría
                    let mut right = WIDTH - 14.0;
                    if st.is_favorite(&it.key) {
                        p.text("\u{E735}", &f.icon_sm, rect(right - 12.0, y, right, y + ROW), t.yellow, 1.0, Align::Center);
                        right -= 18.0;
                    }
                    for chip in [st.shortcut_of(&it.key), st.alias_of(&it.key)].into_iter().flatten() {
                        let w = g.width(chip, &f.mono_sm) + 10.0;
                        p.fill(rect(right - w, y + 5.0, right, y + ROW - 5.0), 3.0, t.surface0, 1.0);
                        p.text(chip, &f.mono_sm, rect(right - w, y, right, y + ROW), t.subtext, 1.0, Align::Center);
                        right -= w + 5.0;
                    }
                    if !it.detail.is_empty() && matches!(self.mode, Mode::Search) {
                        let w = g.width(&it.detail, &f.small).min(130.0);
                        p.text(&it.detail, &f.small, rect(right - w, y, right, y + ROW), t.overlay, if selected { 1.0 } else { 0.85 }, Align::Right);
                        right -= w + 10.0;
                    }
                    p.marked(&it.name, if selected { &f.row_med } else { &f.row }, 36.0, y, right - 36.0, ROW, t.text, t.accent, &hit.marks);
                }
            }
        }
        p.unclip();
        self.logos = logos;
        let view = lh - LIST_PAD * 2.0;
        if self.content_h > view + 0.5 {
            let th = (view * view / self.content_h).max(16.0);
            let ty = top + LIST_PAD + (view - th) * self.view_scroll / (self.content_h - view);
            p.fill(rect(WIDTH - 4.5, ty, WIDTH - 2.0, ty + th), 1.25, t.surface1, 1.0);
        }

        // ---- pie
        let fy = top + lh;
        let h = fy + FOOT;
        p.fill(rect(0.0, fy, WIDTH, h), 0.0, t.mantle, 1.0);
        p.line(0.0, fy + 0.5, WIDTH, fy + 0.5, t.surface0, 1.0, 1.0);
        if let Some((m, err)) = &self.flash {
            p.text(m, &f.small_med, rect(12.0, fy, WIDTH - 12.0, h), if *err { t.red } else { t.green }, 1.0, Align::Left);
            return;
        }
        let hints: Vec<(&str, &str)> = match &self.mode {
            Mode::Alias { .. } => vec![("Enter", "save"), ("Esc", "cancel")],
            Mode::Shortcut { .. } => vec![("Enter", "save"), ("Bksp", "clear"), ("Esc", "cancel")],
            Mode::Search => {
                let fav = self.selected_item().map(|i| st.is_favorite(&i.key)).unwrap_or(false);
                let fav = ("Ctrl+F", if fav { "unfav" } else { "fav" });
                match self.selected_item().map(|i| &i.kind) {
                    None => vec![],
                    Some(Kind::Command { .. }) => vec![("Enter", "run"), fav],
                    _ => vec![("Enter", "apply"), ("Shift", "adj."), fav],
                }
            }
        };
        // izquierda: composición, o aviso si el atajo ya está en uso
        let ctx = shared().ctx.clone();
        let (left, warn) = match &self.mode {
            Mode::Shortcut { combo: Some(c), key, .. } => match crate::binding_owner(c) {
                Some(o) if st.shortcuts.get(c) != Some(key) => (format!("In use: {o}"), true),
                _ => (String::new(), false),
            },
            _ => match &ctx.comp {
                None => ("No active composition".into(), true),
                Some(c) => (
                    match ctx.layers {
                        0 => format!("{c} · no layer selected"),
                        1 => format!("{c} · 1 layer"),
                        n => format!("{c} · {n} layers"),
                    },
                    false,
                ),
            },
        };
        let mut x = WIDTH - 12.0;
        for (k, label) in hints.iter().rev() {
            let lw = g.width(label, &f.tiny);
            p.text(label, &f.tiny, rect(x - lw, fy, x, h), t.overlay, 1.0, Align::Right);
            x -= lw + 4.0;
            let kw = g.width(k, &f.mono_sm) + 8.0;
            p.fill(rect(x - kw, fy + 5.0, x, h - 5.0), 3.0, t.surface0, 1.0);
            p.text(k, &f.mono_sm, rect(x - kw, fy, x, h), t.subtext, 1.0, Align::Center);
            x -= kw + 10.0;
        }
        p.text(&left, &f.tiny, rect(12.0, fy, x - 6.0, h), if warn { t.red } else { t.overlay }, 1.0, Align::Left);
    }

    // ---- aviso flotante junto al cursor (cuando la consola está cerrada)

    /// "Efecto → Capa" se parte en título y destino.
    fn toast_parts(msg: &str) -> (String, Option<String>) {
        match msg.split_once(" → ") {
            Some((a, b)) => (a.to_string(), Some(b.to_string())),
            None => (msg.to_string(), None),
        }
    }

    fn toast_width(&self) -> f32 {
        let f = &self.g.f;
        let (title, sub) = Self::toast_parts(&self.toast_msg.0);
        let mut w = 38.0 + self.g.width(&title, &f.row_med).min(300.0);
        if let Some(s) = sub {
            w += 26.0 + self.g.width(&s, &f.small).min(220.0);
        }
        w + 14.0
    }

    fn show_toast(&mut self, msg: String, error: bool) {
        if VISIBLE.load(Ordering::Relaxed) {
            self.flash(msg, error);
            return;
        }
        let show = {
            let sh = shared();
            self.theme = resolve_theme(&sh.settings.theme, &sh.settings);
            self.theme_id = sh.settings.theme.clone();
            sh.settings.show_toast
        };
        if !show && !error {
            return;
        }
        self.toast_msg = (msg, error);
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let (dpi, wa) = monitor_dpi(pt);
            if dpi != self.toast_dpi {
                self.toast_rt = None;
            }
            self.toast_dpi = dpi;
            let s = dpi / 96.0;
            let w = (self.toast_width() * s).ceil() as i32;
            let h = (TOAST_H * s).ceil() as i32;
            // como un tooltip: abajo a la derecha del puntero
            let mut x = pt.x + (14.0 * s) as i32;
            let mut y = pt.y + (20.0 * s) as i32;
            if x + w > wa.right - 4 {
                x = pt.x - w - (8.0 * s) as i32;
            }
            if y + h > wa.bottom - 4 {
                y = pt.y - h - (12.0 * s) as i32;
            }
            x = x.clamp(wa.left + 4, (wa.right - w - 4).max(wa.left + 4));
            y = y.clamp(wa.top + 4, (wa.bottom - h - 4).max(wa.top + 4));
            self.toast_alpha = 0;
            self.toast_out = false;
            let _ = SetLayeredWindowAttributes(self.toast_hwnd, COLORREF(0), 0, LWA_ALPHA);
            let _ = SetWindowPos(self.toast_hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
            set_border(self.toast_hwnd, &self.theme, 2);
            let _ = ShowWindow(self.toast_hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(self.toast_hwnd), None, false);
            let _ = KillTimer(Some(self.toast_hwnd), TIMER_TOAST);
            SetTimer(Some(self.toast_hwnd), TIMER_FADE, 15, None);
        }
    }

    fn fade_step(&mut self) {
        unsafe {
            if self.toast_out {
                self.toast_alpha -= 22;
            } else {
                self.toast_alpha += 40;
            }
            if self.toast_alpha >= 255 {
                self.toast_alpha = 255;
                let _ = KillTimer(Some(self.toast_hwnd), TIMER_FADE);
                SetTimer(Some(self.toast_hwnd), TIMER_TOAST, if self.toast_msg.1 { 3200 } else { 1500 }, None);
            }
            if self.toast_alpha <= 0 {
                self.toast_alpha = 0;
                let _ = KillTimer(Some(self.toast_hwnd), TIMER_FADE);
                let _ = ShowWindow(self.toast_hwnd, SW_HIDE);
            }
            let _ = SetLayeredWindowAttributes(self.toast_hwnd, COLORREF(0), self.toast_alpha as u8, LWA_ALPHA);
        }
    }

    fn fade_out(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.toast_hwnd), TIMER_TOAST);
            self.toast_out = true;
            SetTimer(Some(self.toast_hwnd), TIMER_FADE, 15, None);
        }
    }

    fn paint_toast(&mut self) {
        if self.toast_rt.is_none() {
            self.toast_rt = make_rt(&self.g, self.toast_hwnd, self.toast_dpi);
        }
        let Some(rt) = self.toast_rt.clone() else { return };
        fit_rt(&rt, self.toast_hwnd);
        unsafe { rt.BeginDraw() };
        self.paint_toast_into(&rt);
        unsafe {
            if let Err(e) = rt.EndDraw(None, None) {
                if e.code() == D2DERR_RECREATE_TARGET {
                    self.toast_rt = None;
                }
            }
        }
    }

    fn paint_toast_into(&self, rt: &ID2D1RenderTarget) {
        let t = &self.theme;
        let g = &self.g;
        let f = &g.f;
        let p = Painter::new(rt, g);
        p.clear(t.mantle);
        let h = TOAST_H;
        let w = self.toast_width();
        let (msg, err) = &self.toast_msg;
        let kc = if *err { t.red } else { t.green };
        p.circle(19.0, h / 2.0, 9.0, kc, 0.16);
        p.text(if *err { "\u{E711}" } else { "\u{E73E}" }, &f.icon_sm, rect(10.0, 0.0, 28.0, h), kc, 1.0, Align::Center);
        let (title, sub) = Self::toast_parts(msg);
        let tw = g.width(&title, &f.row_med).min(300.0);
        p.text(&title, &f.row_med, rect(38.0, 0.0, 38.0 + tw + 1.0, h), t.text, 1.0, Align::Left);
        if let Some(s) = sub {
            let x = 38.0 + tw + 6.0;
            p.text("\u{E72A}", &f.icon_sm, rect(x, 0.0, x + 16.0, h), t.overlay, 1.0, Align::Center);
            p.text(&s, &f.small, rect(x + 20.0, 0.0, w - 12.0, h), t.subtext, 1.0, Align::Left);
        }
    }
}

fn clipboard_text() -> Option<String> {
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

pub fn hi(lp: LPARAM) -> i32 {
    ((lp.0 >> 16) & 0xFFFF) as i16 as i32
}
pub fn lo(lp: LPARAM) -> i32 {
    (lp.0 & 0xFFFF) as i16 as i32
}

unsafe extern "system" fn console_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    std::panic::catch_unwind(|| console_msg(hwnd, msg, wp, lp)).unwrap_or_else(|_| DefWindowProcW(hwnd, msg, wp, lp))
}

unsafe fn console_msg(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if settings_ui::active() {
        if let Some(r) = settings_msg(hwnd, msg, wp, lp) {
            return r;
        }
    }
    match msg {
        WM_APP_SHOW => {
            with_ui(|u| u.show());
            LRESULT(0)
        }
        WM_APP_HIDE => {
            with_ui(|u| u.hide(true));
            LRESULT(0)
        }
        WM_APP_TOAST => {
            // con un menú o un diálogo abierto la interfaz está ocupada: el aviso espera, no se pierde
            let shown = with_ui(|u| {
                let next = PENDING_TOAST.lock().unwrap().take();
                if let Some((m, e)) = next {
                    u.show_toast(m, e);
                }
            });
            if shown.is_none() {
                SetTimer(Some(hwnd), TIMER_RETRY_TOAST, 150, None);
            }
            LRESULT(0)
        }
        WM_APP_SETTINGS => {
            with_ui(|u| u.enter_settings(None));
            LRESULT(0)
        }
        WM_APP_BACK => {
            with_ui(|u| u.leave_settings());
            LRESULT(0)
        }
        WM_APP_QUIT => {
            settings_ui::leave();
            PostQuitMessage(0);
            LRESULT(0)
        }
        // Alt+F4: ocultar. Si se destruyera la ventana, la consola no volvería hasta reiniciar AE
        WM_CLOSE => {
            with_ui(|u| u.hide(true));
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            with_ui(|u| u.paint());
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                with_ui(|u| {
                    if u.in_menu || MODAL.load(Ordering::Relaxed) {
                        return;
                    }
                    if u.shown_at.elapsed().as_millis() > 150 {
                        u.hide(false)
                    } else {
                        let _ = SetForegroundWindow(u.hwnd);
                    }
                });
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        WM_TIMER => {
            match wp.0 {
                TIMER_CARET => {
                    with_ui(|u| {
                        u.caret_on = !u.caret_on;
                        u.invalidate();
                    });
                }
                TIMER_ANIM => {
                    if !with_ui(|u| u.tick()).unwrap_or(false) {
                        let _ = KillTimer(Some(hwnd), TIMER_ANIM);
                    }
                }
                TIMER_RETRY_TOAST => {
                    let _ = KillTimer(Some(hwnd), TIMER_RETRY_TOAST);
                    post(WM_APP_TOAST);
                }
                TIMER_FLASH => {
                    let _ = KillTimer(Some(hwnd), TIMER_FLASH);
                    with_ui(|u| {
                        u.flash = None;
                        u.invalidate();
                    });
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if with_ui(|u| u.key_down(wp.0 as u16)).unwrap_or(false) {
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_CHAR => {
            let c = wp.0 as u32;
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0 && GetKeyState(VK_MENU.0 as i32) >= 0;
            if c >= 0x20 && c != 0x7F && !ctrl {
                if let Some(ch) = char::from_u32(c) {
                    with_ui(|u| u.insert(&ch.to_string()));
                }
            }
            LRESULT(0)
        }
        WM_SYSCHAR => LRESULT(0),
        WM_MOUSEMOVE => {
            with_ui(|u| {
                let s = u.s();
                let over = |u: &Ui| [u.btn_frame, u.btn_menu].map(|r| inside(&r, u.mouse.0, u.mouse.1));
                let before = over(u);
                u.mouse = (lo(lp) as f32 / s, hi(lp) as f32 / s);
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                if (pt.x, pt.y) != u.last_mouse {
                    u.last_mouse = (pt.x, pt.y);
                    if let Some(i) = u.flat_at(u.mouse.0, u.mouse.1) {
                        if u.sel != i {
                            u.sel = i;
                            u.start_anim();
                        }
                    }
                }
                // el ratón solo cambia el dibujo al entrar o salir de un botón (o de fila, arriba)
                if over(u) != before {
                    u.invalidate();
                }
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut tme);
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_ui(|u| {
                u.mouse = (-1.0, -1.0);
                u.invalidate();
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            with_ui(|u| {
                let s = u.s();
                let (x, y) = (lo(lp) as f32 / s, hi(lp) as f32 / s);
                let search = matches!(u.mode, Mode::Search);
                if search && inside(&u.btn_menu, x, y) {
                    u.main_menu();
                } else if search && inside(&u.btn_frame, x, y) {
                    u.frame(Cap::Default);
                } else if let Some(i) = u.flat_at(x, y) {
                    u.sel = i;
                    if search {
                        u.activate((wp.0 & 0x0004) != 0);
                    }
                }
            });
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            with_ui(|u| {
                let s = u.s();
                let (x, y) = (lo(lp) as f32 / s, hi(lp) as f32 / s);
                if !matches!(u.mode, Mode::Search) {
                    return;
                }
                if inside(&u.btn_frame, x, y) || inside(&u.btn_menu, x, y) {
                    u.main_menu();
                } else if let Some(i) = u.flat_at(x, y) {
                    u.sel = i;
                    u.invalidate();
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    u.item_menu(Some((pt.x, pt.y)));
                }
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32;
            with_ui(|u| {
                let view = u.list_h() - LIST_PAD * 2.0;
                let max = (u.content_h - view).max(0.0);
                u.scroll = (u.scroll - delta / 120.0 * ROW * 3.0).clamp(0.0, max);
                u.start_anim();
            });
            LRESULT(0)
        }
        WM_DPICHANGED => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Mensajes de la consola mientras muestra los ajustes; None = tratamiento normal.
unsafe fn settings_msg(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let s = with_ui(|u| u.s()).unwrap_or(1.0);
    let (x, y) = (lo(lp) as f32 / s, hi(lp) as f32 / s);
    match msg {
        WM_MOUSEMOVE => {
            settings_ui::mouse_move(x, y);
            let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut tme);
        }
        WM_MOUSELEAVE => settings_ui::mouse_leave(),
        WM_LBUTTONDOWN => settings_ui::click(x, y),
        WM_RBUTTONUP | WM_CHAR | WM_SYSCHAR => {}
        WM_MOUSEWHEEL => settings_ui::wheel(((wp.0 >> 16) & 0xFFFF) as i16 as f32),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if !settings_ui::key(wp.0 as u16) {
                return Some(DefWindowProcW(hwnd, msg, wp, lp));
            }
        }
        WM_TIMER if wp.0 == settings_ui::TIMER_NOTE || wp.0 == settings_ui::TIMER_TAB => settings_ui::timer(wp.0),
        _ => return None,
    }
    Some(LRESULT(0))
}

unsafe extern "system" fn toast_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            let _ = std::panic::catch_unwind(|| with_ui(|u| u.paint_toast()));
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_TOAST => {
            with_ui(|u| u.fade_out());
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_FADE => {
            with_ui(|u| u.fade_step());
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(-1), // HTTRANSPARENT: los clics pasan a AE
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------------------------------------------------------------------------------------------
// Demo para ver el aspecto sin After Effects:
// `rundll32 aeconsole.dll,AeConsoleRenderDemo <png> <tema> <vista> [consulta]`
// vista: console | alias | shortcut | settings:<pestaña>

#[no_mangle]
pub unsafe extern "system" fn AeConsoleRenderDemo(_h: HWND, _i: HINSTANCE, cmd: *const u8, _show: i32) {
    let line = std::ffi::CStr::from_ptr(cmd as *const _).to_string_lossy().into_owned();
    let mut parts = line.splitn(4, ' ');
    let out = parts.next().unwrap_or("demo.png").to_string();
    let theme_id = parts.next().unwrap_or("catppuccin-mocha").to_string();
    let view = parts.next().unwrap_or("console").to_string();
    let query = parts.next().unwrap_or("").to_string();
    std::panic::set_hook(Box::new(|i| crate::log(&format!("demo: {i}"))));
    let _ = std::panic::catch_unwind(|| render_demo(&out, &theme_id, &view, &query));
}

fn demo_data(theme_id: &str) {
    let fx: &[(&str, &str, &str)] = &[
        ("Gaussian Blur", "ADBE Gaussian Blur 2", "Blur & Sharpen"), ("Fast Box Blur", "ADBE Box Blur2", "Blur & Sharpen"),
        ("Directional Blur", "ADBE Motion Blur", "Blur & Sharpen"), ("Camera Lens Blur", "ADBE Camera Lens Blur", "Blur & Sharpen"),
        ("Radial Blur", "ADBE Radial Blur", "Blur & Sharpen"), ("Glow", "ADBE Glo2", "Stylize"), ("Curves", "ADBE CurvesCustom", "Color Correction"),
        ("Levels", "ADBE Easy Levels2", "Color Correction"), ("Hue/Saturation", "ADBE HUE SATURATION", "Color Correction"),
        ("Lumetri Color", "ADBE Lumetri", "Color Correction"), ("Exposure", "ADBE Exposure2", "Color Correction"), ("Fill", "ADBE Fill", "Generate"),
        ("Drop Shadow", "ADBE Drop Shadow", "Perspective"), ("Tint", "ADBE Tint", "Color Correction"), ("Transform", "ADBE Geometry2", "Distort"),
        ("Fractal Noise", "ADBE Fractal Noise", "Noise & Grain"), ("Turbulent Displace", "ADBE Turbulent Displace", "Distort"),
        ("Wave Warp", "ADBE Wave Warp", "Distort"), ("Echo", "ADBE Echo", "Time"), ("Gradient Ramp", "ADBE Ramp", "Generate"),
        ("Bilateral Blur", "ADBE Bilateral", "Blur & Sharpen"), ("Compound Blur", "ADBE Compound Blur", "Blur & Sharpen"),
        ("S_Blur", "S_Blur", "Sapphire Blur+Sharpen"), ("BCC Lens Blur", "BCC Lens Blur", "BCC Blur"), ("Shine", "tc Shine", "RG Trapcode"),
        ("Optical Flares", "VIDEOCOPILOT OpticalFlares", "Video Copilot"),
        ("S_BlurOld", "S_BlurOld", "Obsolete"), ("Old Glow", "VIDEOCOPILOT OldGlow", "_Obsolete"),
    ];
    let mut sh = shared();
    sh.effects = fx.iter().map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string())).collect();
    sh.presets = vec![
        ("Blur Fade In".into(), "x.ffx".into(), "Transitions - Dissolves".into()),
        ("Blur Out Soft".into(), "z.ffx".into(), "User Presets".into()),
        ("Glow Pulse".into(), "y.ffx".into(), "User Presets".into()),
    ];
    let mut st = settings::Settings::default();
    st.theme = theme_id.to_string();
    st.favorites = vec!["effect:ADBE Glo2".into(), "effect:ADBE Gaussian Blur 2".into()];
    st.recent = vec!["effect:ADBE CurvesCustom".into(), "effect:ADBE Fill".into(), "effect:ADBE Drop Shadow".into()];
    st.shortcuts.insert("Ctrl+Alt+G".into(), "effect:ADBE Gaussian Blur 2".into());
    st.frame_hotkey = "Ctrl+Shift+F12".into();
    st.show_obsolete = true;
    sh.settings = Arc::new(st);
    crate::rebuild_items(&mut sh);
    sh.ctx = crate::Context { comp: Some("Main Comp".into()), layers: 2 };
}

pub fn save_png(draw: impl FnOnce(&ID2D1RenderTarget), g: &Gfx, w: f32, h: f32, dpi: f32, out: &str) {
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::*;
    unsafe {
        let s = dpi / 96.0;
        let (pw, ph) = ((w * s).ceil() as u32, (h * s).ceil() as u32);
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
        let bmp = wic.CreateBitmap(pw, ph, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).unwrap();
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: dpi,
            dpiY: dpi,
            ..Default::default()
        };
        let rt = g.d2d.CreateWicBitmapRenderTarget(&bmp, &props).unwrap();
        rt.BeginDraw();
        draw(&rt);
        let _ = rt.EndDraw(None, None);
        let stream = wic.CreateStream().unwrap();
        let wout: Vec<u16> = out.encode_utf16().chain(Some(0)).collect();
        stream.InitializeFromFilename(PCWSTR(wout.as_ptr()), GENERIC_WRITE.0).unwrap();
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

fn render_demo(out: &str, theme_id: &str, view: &str, query: &str) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    demo_data(theme_id);
    if view == "apply-script" {
        // el script que se ejecutaría en AE para la clave `consulta` (para probarlo en AE a mano)
        let it = shared().items.iter().find(|i| i.key == query).cloned();
        let _ = std::fs::write(out, it.and_then(|i| crate::apply_script(&i, theme_id == "adj", true, true)).unwrap_or_default());
        return;
    }
    if view == "capture-test" {
        crate::capture::self_test(out);
        return;
    }
    if let Some(tab) = view.strip_prefix("settings") {
        settings_ui::demo(out, tab.trim_start_matches(':'));
        return;
    }
    let mut ui = Ui::new(HWND::default(), HWND::default());
    ui.dpi = 192.0;
    if view == "toast" || view == "toast-err" {
        ui.toast_msg = if view == "toast" { ("S_Shake → Adjustment Layer 1".into(), false) } else { ("Select a layer first".into(), true) };
        let g = ui.g.clone();
        let w = ui.toast_width();
        save_png(|rt| ui.paint_toast_into(rt), &g, w, TOAST_H, 192.0, out);
        return;
    }
    ui.query = query.chars().collect();
    ui.cursor = ui.query.len();
    ui.refilter();
    if view == "alias" {
        ui.start_alias();
        ui.query = "gb".chars().collect();
        ui.cursor = 2;
        ui.select_all = false;
    } else if view == "shortcut" {
        ui.start_shortcut();
        if let Mode::Shortcut { combo, .. } = &mut ui.mode {
            *combo = Some("Ctrl+Alt+B".into());
        }
    }
    ui.mouse = (-1.0, -1.0);
    let g = ui.g.clone();
    let h = ui.height();
    save_png(|rt| ui.paint_into(rt), &g, WIDTH, h, 192.0, out);
}
