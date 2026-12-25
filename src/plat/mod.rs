//! Todo lo que depende del sistema: ventanas, temporizadores, ratón, teclado, portapapeles,
//! diálogos, carpetas e imágenes. Windows y macOS ofrecen exactamente lo mismo; la interfaz
//! (ui.rs, settings_ui.rs) y el resto del plugin no saben en cuál están.

#[cfg(windows)]
mod win;
#[cfg(windows)]
mod win_frame;
#[cfg(windows)]
pub use win::*;
#[cfg(windows)]
pub use win_frame::*;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod mac_frame;
#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(target_os = "macos")]
pub use mac_frame::*;

/// Punto de la pantalla, con el origen arriba a la izquierda (píxeles en Windows, puntos en macOS).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pt {
    pub x: i32,
    pub y: i32,
}

/// Rectángulo de la pantalla.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Area {
    pub fn w(&self) -> i32 {
        self.right - self.left
    }
    pub fn h(&self) -> i32 {
        self.bottom - self.top
    }
    pub fn center(&self) -> Pt {
        Pt { x: (self.left + self.right) / 2, y: (self.top + self.bottom) / 2 }
    }
}

/// Avisos a la interfaz desde cualquier hilo.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(u32)]
pub enum Msg {
    Show,
    Hide,
    Toast,
    Settings,
    Back,
    Quit,
}

/// Las dos ventanas de la interfaz.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Which {
    Console,
    Toast,
}
