//! Menús emergentes propios (con el tema de AeConsole en vez de los menús blancos de Windows).
//! `popup` es modal como TrackPopupMenu: corre su propio bucle de mensajes y devuelve el id elegido.

use crate::gfx::{rect, Align, Gfx, Painter};
use crate::theme::Theme;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub enum MItem {
    Item { id: u32, label: String, hint: String, icon: Option<char>, checked: bool, enabled: bool },
    Sub { label: String, icon: Option<char>, items: Vec<MItem> },
    Header(String),
    Sep,
}

impl MItem {
    pub fn item(id: u32, label: &str) -> MItem {
        MItem::Item { id, label: label.into(), hint: String::new(), icon: None, checked: false, enabled: true }
    }
    pub fn hint(mut self, h: &str) -> MItem {
        if let MItem::Item { hint, .. } = &mut self {
            *hint = h.into();
        }
        self
    }
    pub fn icon(mut self, c: char) -> MItem {
        match &mut self {
            MItem::Item { icon, .. } | MItem::Sub { icon, .. } => *icon = Some(c),
            _ => {}
        }
        self
    }
    pub fn checked(mut self, v: bool) -> MItem {
        if let MItem::Item { checked, .. } = &mut self {
            *checked = v;
        }
        self
    }
    pub fn enabled(mut self, v: bool) -> MItem {
        if let MItem::Item { enabled, .. } = &mut self {
            *enabled = v;
        }
        self
    }
    pub fn sub(label: &str, items: Vec<MItem>) -> MItem {
        MItem::Sub { label: label.into(), icon: None, items }
    }
    fn selectable(&self) -> bool {
        matches!(self, MItem::Item { enabled: true, .. } | MItem::Sub { .. })
    }
    fn height(&self) -> f32 {
        match self {
            MItem::Sep => 9.0,
            MItem::Header(_) => 22.0,
            _ => 26.0,
        }
    }
}

const PAD: f32 = 5.0;

struct Level {
    hwnd: HWND,
    rt: ID2D1HwndRenderTarget,
    items: *const Vec<MItem>,
    pos: (i32, i32),
    size: (i32, i32),
    hover: Option<usize>,
}

impl Level {
    fn items(&self) -> &Vec<MItem> {
        unsafe { &*self.items }
    }
    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.pos.0 && x < self.pos.0 + self.size.0 && y >= self.pos.1 && y < self.pos.1 + self.size.1
    }
    /// Índice del elemento en la posición de pantalla (x, y).
    fn index_at(&self, y: i32, s: f32) -> Option<usize> {
        let mut yy = PAD;
        let ly = (y - self.pos.1) as f32 / s;
        for (i, it) in self.items().iter().enumerate() {
            let h = it.height();
            if ly >= yy && ly < yy + h {
                return it.selectable().then_some(i);
            }
            yy += h;
        }
        None
    }
    fn item_top(&self, idx: usize, s: f32) -> i32 {
        let y: f32 = PAD + self.items()[..idx].iter().map(|i| i.height()).sum::<f32>();
        self.pos.1 + (y * s) as i32
    }
}

unsafe extern "system" fn menu_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        _ => DefWindowProcW(h, m, wp, lp),
    }
}

fn register() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).map(|m| m.into()).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(menu_proc),
            hInstance: inst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("AeConsoleMenu"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

struct Menu<'a> {
    g: &'a Gfx,
    t: &'a Theme,
    s: f32,
    dpi: f32,
    levels: Vec<Level>,
}

impl<'a> Menu<'a> {
    fn measure(&self, items: &[MItem]) -> (f32, f32) {
        let mut w: f32 = 150.0;
        let mut h = PAD * 2.0;
        for it in items {
            h += it.height();
            let tw = match it {
                MItem::Item { label, hint, .. } => {
                    self.g.width(label, &self.g.f.row) + if hint.is_empty() { 0.0 } else { self.g.width(hint, &self.g.f.mono_sm) + 24.0 }
                }
                MItem::Sub { label, .. } => self.g.width(label, &self.g.f.row) + 20.0,
                MItem::Header(l) => self.g.width_sp(&l.to_uppercase(), &self.g.f.cap, 1.2),
                MItem::Sep => 0.0,
            };
            w = w.max(tw + 52.0);
        }
        (w.min(380.0), h)
    }

    fn open(&mut self, items: *const Vec<MItem>, x: i32, y: i32, align_right_of: Option<i32>) {
        unsafe {
            let (w, h) = self.measure(&*items);
            let (pw, ph) = ((w * self.s).ceil() as i32, (h * self.s).ceil() as i32);
            let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let wa = mi.rcWork;
            let mut px = x;
            let mut py = y;
            if px + pw > wa.right {
                px = match align_right_of {
                    Some(left) => left - pw + (4.0 * self.s) as i32,
                    None => wa.right - pw,
                };
            }
            if py + ph > wa.bottom {
                py = (wa.bottom - ph).max(wa.top);
            }
            px = px.max(wa.left);
            let inst: HINSTANCE = GetModuleHandleW(None).map(|m| m.into()).unwrap_or_default();
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("AeConsoleMenu"),
                w!(""),
                WS_POPUP,
                px,
                py,
                pw,
                ph,
                None,
                None,
                Some(inst),
                None,
            )
            .unwrap();
            let round: u32 = 3; // DWMWCP_ROUNDSMALL
            let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), &round as *const _ as *const _, 4);
            let border = self.t.surface1.to_colorref();
            let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(34), &border as *const _ as *const _, 4);
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: self.dpi,
                dpiY: self.dpi,
                ..Default::default()
            };
            let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd, pixelSize: D2D_SIZE_U { width: pw as u32, height: ph as u32 }, presentOptions: D2D1_PRESENT_OPTIONS_NONE };
            let rt = self.g.d2d.CreateHwndRenderTarget(&props, &hp).unwrap();
            self.levels.push(Level { hwnd, rt, items, pos: (px, py), size: (pw, ph), hover: None });
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            self.paint(self.levels.len() - 1);
        }
    }

    fn close_from(&mut self, lvl: usize) {
        while self.levels.len() > lvl {
            let l = self.levels.pop().unwrap();
            unsafe {
                let _ = DestroyWindow(l.hwnd);
            }
        }
    }

    fn paint(&self, i: usize) {
        let l = &self.levels[i];
        let t = self.t;
        unsafe {
            l.rt.BeginDraw();
            let p = Painter::new(&l.rt, self.g);
            p.clear(t.mantle);
            let w = l.size.0 as f32 / self.s;
            let mut y = PAD;
            for (idx, it) in l.items().iter().enumerate() {
                let h = it.height();
                match it {
                    MItem::Sep => p.line(10.0, y + 4.5, w - 10.0, y + 4.5, t.surface0, 1.0, 1.0),
                    MItem::Header(s) => {
                        p.caps(s, &self.g.f.cap, 12.0, y + 2.0, h - 2.0, t.overlay, 1.0, 1.2);
                    }
                    MItem::Item { label, hint, icon, checked, enabled, .. } => {
                        let hov = l.hover == Some(idx);
                        if hov {
                            p.fill(rect(PAD, y + 1.0, w - PAD, y + h - 1.0), 5.0, t.accent, 0.20);
                        }
                        let tc = if *enabled { t.text } else { t.overlay };
                        if *checked {
                            p.text("\u{E73E}", &self.g.f.icon_sm, rect(PAD + 2.0, y, PAD + 24.0, y + h), t.accent, 1.0, Align::Center);
                        } else if let Some(c) = icon {
                            p.text(&c.to_string(), &self.g.f.icon, rect(PAD + 2.0, y, PAD + 24.0, y + h), if hov { t.accent } else { t.subtext }, if *enabled { 1.0 } else { 0.5 }, Align::Center);
                        }
                        p.text(label, &self.g.f.row, rect(PAD + 28.0, y, w - 12.0, y + h), tc, 1.0, Align::Left);
                        if !hint.is_empty() {
                            p.text(hint, &self.g.f.mono_sm, rect(PAD + 28.0, y, w - 12.0, y + h), t.overlay, 1.0, Align::Right);
                        }
                    }
                    MItem::Sub { label, icon, .. } => {
                        let hov = l.hover == Some(idx) || self.levels.get(i + 1).map(|n| n.items == sub_ptr(it)).unwrap_or(false);
                        if hov {
                            p.fill(rect(PAD, y + 1.0, w - PAD, y + h - 1.0), 5.0, t.accent, 0.20);
                        }
                        if let Some(c) = icon {
                            p.text(&c.to_string(), &self.g.f.icon, rect(PAD + 2.0, y, PAD + 24.0, y + h), if hov { t.accent } else { t.subtext }, 1.0, Align::Center);
                        }
                        p.text(label, &self.g.f.row, rect(PAD + 28.0, y, w - 12.0, y + h), t.text, 1.0, Align::Left);
                        p.text("\u{E76C}", &self.g.f.icon_sm, rect(w - 26.0, y, w - 10.0, y + h), t.overlay, 1.0, Align::Right);
                    }
                }
                y += h;
            }
            let _ = l.rt.EndDraw(None, None);
            let _ = ValidateRect(Some(l.hwnd), None);
        }
    }

    fn set_hover(&mut self, lvl: usize, idx: Option<usize>) {
        if self.levels[lvl].hover != idx {
            self.levels[lvl].hover = idx;
            self.paint(lvl);
        }
    }

    fn open_sub(&mut self, lvl: usize, idx: usize, select_first: bool) {
        let ptr = sub_ptr(&self.levels[lvl].items()[idx]);
        if ptr.is_null() {
            return;
        }
        if self.levels.get(lvl + 1).map(|l| l.items == ptr).unwrap_or(false) {
            return;
        }
        self.close_from(lvl + 1);
        let l = &self.levels[lvl];
        let x = l.pos.0 + l.size.0 - (4.0 * self.s) as i32;
        let y = l.item_top(idx, self.s) - (PAD * self.s) as i32;
        let left = l.pos.0;
        self.open(ptr, x, y, Some(left));
        if select_first {
            let first = self.levels[lvl + 1].items().iter().position(|i| i.selectable());
            self.set_hover(lvl + 1, first);
        }
        self.paint(lvl);
    }

    fn step(&mut self, d: i32) {
        let lvl = self.levels.len() - 1;
        let items = self.levels[lvl].items();
        let n = items.len() as i32;
        let sel: Vec<i32> = (0..n).filter(|&i| items[i as usize].selectable()).collect();
        if sel.is_empty() {
            return;
        }
        let cur = self.levels[lvl].hover.map(|h| h as i32);
        let next = match cur.and_then(|c| sel.iter().position(|&s| s == c)) {
            Some(p) => sel[((p as i32 + d).rem_euclid(sel.len() as i32)) as usize],
            None => if d > 0 { sel[0] } else { *sel.last().unwrap() },
        };
        self.set_hover(lvl, Some(next as usize));
    }
}

fn sub_ptr(it: &MItem) -> *const Vec<MItem> {
    match it {
        MItem::Sub { items, .. } => items as *const _,
        _ => std::ptr::null(),
    }
}

enum Outcome {
    Pick(u32),
    Cancel,
}

/// Muestra el menú en (x, y) de pantalla. Bloquea (con su propio bucle) hasta elegir o cancelar.
pub fn popup(g: &Gfx, t: &Theme, dpi: f32, items: Vec<MItem>, x: i32, y: i32) -> Option<u32> {
    register();
    let mut m = Menu { g, t, s: dpi / 96.0, dpi, levels: vec![] };
    m.open(&items as *const _, x, y, None);
    let capture = m.levels[0].hwnd;
    unsafe {
        SetCapture(capture);
    }
    let mut pressed_at = std::time::Instant::now();
    let out = unsafe {
        let mut msg = MSG::default();
        loop {
            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                PostQuitMessage(msg.wParam.0 as i32);
                break Outcome::Cancel;
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let hit = m.levels.iter().rposition(|l| l.contains(pt.x, pt.y));
            match msg.message {
                WM_MOUSEMOVE => {
                    if let Some(lvl) = hit {
                        let idx = m.levels[lvl].index_at(pt.y, m.s);
                        m.set_hover(lvl, idx);
                        match idx {
                            Some(i) if matches!(m.levels[lvl].items()[i], MItem::Sub { .. }) => m.open_sub(lvl, i, false),
                            Some(_) => m.close_from(lvl + 1),
                            None => {}
                        }
                    }
                    if GetCapture() != capture {
                        SetCapture(capture);
                    }
                    continue;
                }
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                    pressed_at = std::time::Instant::now();
                    match hit {
                        None => break Outcome::Cancel,
                        Some(lvl) => {
                            if let Some(i) = m.levels[lvl].index_at(pt.y, m.s) {
                                match &m.levels[lvl].items()[i] {
                                    MItem::Item { id, .. } => break Outcome::Pick(*id),
                                    MItem::Sub { .. } => m.open_sub(lvl, i, false),
                                    _ => {}
                                }
                            }
                        }
                    }
                    continue;
                }
                WM_LBUTTONUP | WM_RBUTTONUP => {
                    // pulsar y arrastrar hasta un elemento también vale
                    if pressed_at.elapsed().as_millis() > 250 {
                        if let Some(lvl) = hit {
                            if let Some(i) = m.levels[lvl].index_at(pt.y, m.s) {
                                if let MItem::Item { id, .. } = &m.levels[lvl].items()[i] {
                                    break Outcome::Pick(*id);
                                }
                            }
                        }
                    }
                    continue;
                }
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    let lvl = m.levels.len() - 1;
                    match VIRTUAL_KEY(msg.wParam.0 as u16) {
                        VK_ESCAPE | VK_MENU => {
                            if lvl == 0 {
                                break Outcome::Cancel;
                            }
                            m.close_from(lvl);
                            m.paint(lvl - 1);
                        }
                        VK_UP => m.step(-1),
                        VK_DOWN | VK_TAB => m.step(1),
                        VK_LEFT => {
                            if lvl > 0 {
                                m.close_from(lvl);
                                m.paint(lvl - 1);
                            }
                        }
                        VK_RIGHT | VK_RETURN | VK_SPACE => {
                            if let Some(i) = m.levels[lvl].hover {
                                match &m.levels[lvl].items()[i] {
                                    MItem::Item { id, .. } if msg.wParam.0 as u16 != VK_RIGHT.0 => break Outcome::Pick(*id),
                                    MItem::Sub { .. } => m.open_sub(lvl, i, true),
                                    _ => {}
                                }
                            } else if msg.wParam.0 as u16 == VK_RETURN.0 {
                                break Outcome::Cancel;
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                WM_CHAR | WM_SYSCHAR | WM_KEYUP | WM_SYSKEYUP | WM_MOUSEWHEEL => continue,
                WM_PAINT => {
                    if let Some(i) = m.levels.iter().position(|l| l.hwnd == msg.hwnd) {
                        m.paint(i);
                        continue;
                    }
                }
                WM_CANCELMODE | WM_ACTIVATEAPP => break Outcome::Cancel,
                _ => {}
            }
            if msg.message == WM_CAPTURECHANGED && msg.hwnd == capture {
                break Outcome::Cancel;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if GetForegroundWindow().0.is_null() {
                break Outcome::Cancel;
            }
        }
    };
    unsafe {
        let _ = ReleaseCapture();
    }
    m.close_from(0);
    drop(items);
    match out {
        Outcome::Pick(id) => Some(id),
        Outcome::Cancel => None,
    }
}
