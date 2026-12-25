//! Teclas y modificadores, iguales en los dos sistemas. Los números son los códigos virtuales de
//! Windows (es lo que guarda settings.json); en macOS se traducen al llegar (plat/mac.rs).

pub const BACK: u16 = 0x08;
pub const TAB: u16 = 0x09;
pub const RETURN: u16 = 0x0D;
pub const SHIFT: u16 = 0x10;
pub const CONTROL: u16 = 0x11;
pub const MENU: u16 = 0x12;
pub const ESCAPE: u16 = 0x1B;
pub const PRIOR: u16 = 0x21;
pub const NEXT: u16 = 0x22;
pub const END: u16 = 0x23;
pub const HOME: u16 = 0x24;
pub const LEFT: u16 = 0x25;
pub const UP: u16 = 0x26;
pub const RIGHT: u16 = 0x27;
pub const DOWN: u16 = 0x28;
pub const DELETE: u16 = 0x2E;
pub const LWIN: u16 = 0x5B;
pub const RWIN: u16 = 0x5C;
pub const APPS: u16 = 0x5D;
pub const F10: u16 = 0x79;
pub const LSHIFT: u16 = 0xA0;
pub const RMENU: u16 = 0xA5;
pub const COMMA: u16 = 0xBC;

/// ¿Es una tecla modificadora sola?
pub fn is_modifier(vk: u16) -> bool {
    matches!(vk, SHIFT | CONTROL | MENU | LWIN | RWIN) || (LSHIFT..=RMENU).contains(&vk)
}

/// Modificadores pulsados. `cmd` solo existe en macOS.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub cmd: bool,
}

impl Mods {
    pub fn any(&self) -> bool {
        self.ctrl || self.shift || self.alt || self.cmd
    }

    /// El modificador de los atajos de la consola: Ctrl en Windows; Cmd (o Ctrl) en macOS.
    /// Ctrl+Alt es AltGr: escribe un carácter (@, #, […), no es un atajo.
    pub fn main(&self) -> bool {
        self.cmd || (self.ctrl && !self.alt)
    }

    /// Moverse y borrar por palabras: Ctrl en Windows, Option en macOS.
    pub fn word(&self) -> bool {
        if cfg!(target_os = "macos") {
            self.alt || self.ctrl
        } else {
            self.main()
        }
    }
}

/// Nombre de un atajo de la consola: `ctrl!("F")` es "Ctrl+F" en Windows y "Cmd+F" en macOS.
#[cfg(not(target_os = "macos"))]
macro_rules! ctrl {
    ($k:literal) => {
        concat!("Ctrl+", $k)
    };
}
#[cfg(target_os = "macos")]
macro_rules! ctrl {
    ($k:literal) => {
        concat!("Cmd+", $k)
    };
}
