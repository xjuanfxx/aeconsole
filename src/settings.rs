//! Ajustes en %APPDATA%\AeConsole\settings.json (en macOS, ~/Library/Application Support/AeConsole). Se pueden editar a mano (comando
//! "Edit settings file"): AeConsole los vuelve a leer cada vez que se abre si cambiaron.

use crate::keys::Mods;
use crate::theme::ThemeDef;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Atajo para abrir la consola: "Ctrl+Space", "Shift+Space", "Ctrl+Alt+F"…
    pub hotkey: String,
    /// id del tema: "catppuccin-mocha", "aetint" (sigue a AeTint), o el id de un tema de `custom_themes`.
    pub theme: String,
    /// Sin capas seleccionadas, crear una capa de ajuste para el efecto.
    pub adjustment_layer_when_nothing_selected: bool,
    /// Al aplicar un efecto, traer al frente el panel Effect Controls con ese efecto seleccionado.
    pub open_effect_controls: bool,
    /// Abrir junto al ratón (si no, centrada en la ventana de AE).
    pub open_at_mouse: bool,
    /// Filas visibles.
    pub visible_rows: usize,
    /// Mostrar efectos de la categoría "Obsolete".
    pub show_obsolete: bool,
    /// Mostrar el aviso de confirmación junto al cursor (los errores se muestran siempre).
    pub show_toast: bool,
    /// Distintivo de fabricante en los efectos de terceros: "off", "letters" o "logos" (PNG propios, si no letras).
    pub vendor_badges: String,
    /// Logo de After Effects en los efectos nativos (Adobe y CycoreFX).
    pub native_logo: bool,
    /// Carpeta para "Save frame". Vacío = Imágenes\AeConsole.
    pub capture_folder: String,
    /// Qué hace la exportación rápida de frame: "png", "jpg" o "clipboard".
    pub capture_default: String,
    /// Resolución de la captura: "comp" (la de la composición: Full, Half…) o "full".
    pub capture_resolution: String,
    /// Calidad JPG (50–100).
    pub jpg_quality: u32,
    /// Atajo de la exportación rápida de frame (vacío = sin atajo).
    pub frame_hotkey: String,
    /// Atajos propios: combinación → clave del efecto/preset ("Ctrl+Alt+G" → "effect:ADBE Gaussian Blur 2").
    pub shortcuts: BTreeMap<String, String>,
    /// Carpetas extra con presets (.ffx).
    pub extra_preset_folders: Vec<String>,
    /// Claves de favoritos, en orden ("effect:<matchName>", "preset:<ruta>", "cmd:<id>").
    pub favorites: Vec<String>,
    /// alias → clave
    pub aliases: BTreeMap<String, String>,
    /// clave → nº de usos (para ordenar resultados)
    pub usage: BTreeMap<String, u32>,
    /// Últimos usados (más reciente primero).
    pub recent: Vec<String>,
    pub custom_themes: Vec<ThemeDef>,
}

impl Default for Settings {
    fn default() -> Self {
        let mut aliases = BTreeMap::new();
        for (a, k) in [
            ("gb", "effect:ADBE Gaussian Blur 2"),
            ("fb", "effect:ADBE Box Blur2"),
            ("cc", "effect:ADBE CurvesCustom"),
            ("lv", "effect:ADBE Easy Levels2"),
            ("gl", "effect:ADBE Glo2"),
            ("tint", "effect:ADBE Tint"),
            ("fill", "effect:ADBE Fill"),
            ("ds", "effect:ADBE Drop Shadow"),
            ("tr", "effect:ADBE Geometry2"),
        ] {
            aliases.insert(a.to_string(), k.to_string());
        }
        Settings {
            hotkey: "Ctrl+Space".into(),
            theme: "catppuccin-mocha".into(),
            adjustment_layer_when_nothing_selected: true,
            open_effect_controls: true,
            open_at_mouse: true,
            visible_rows: 12,
            show_obsolete: false,
            show_toast: true,
            vendor_badges: "logos".into(),
            native_logo: true,
            capture_folder: String::new(),
            capture_default: "png".into(),
            capture_resolution: "comp".into(),
            jpg_quality: 92,
            frame_hotkey: String::new(),
            shortcuts: BTreeMap::new(),
            extra_preset_folders: vec![],
            favorites: vec![],
            aliases,
            usage: BTreeMap::new(),
            recent: vec![],
            custom_themes: vec![],
        }
    }
}

pub fn dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    let base = std::env::home_dir().map(|h| h.join("Library/Application Support"));
    #[cfg(not(target_os = "macos"))]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    base.unwrap_or_else(std::env::temp_dir).join("AeConsole")
}

pub fn path() -> PathBuf {
    dir().join("settings.json")
}

pub fn mtime() -> Option<SystemTime> {
    std::fs::metadata(path()).and_then(|m| m.modified()).ok()
}

/// Ajustes desde JSON. El Bloc de notas y otros editores pueden dejar un BOM al principio.
pub fn from_json(bytes: &[u8]) -> Result<Settings, String> {
    let s = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    serde_json::from_str(s.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())
}

/// Lee los ajustes (y crea el archivo si no existe). Si no se entiende, lo copia a
/// settings.invalid.json para que lo escrito a mano no se pierda en el siguiente guardado.
pub fn load() -> Result<Settings, String> {
    let mut last = String::new();
    for i in 0..3 {
        if i > 0 {
            // otro programa lo tiene abierto un momento
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        match std::fs::read(path()) {
            Ok(b) => {
                return from_json(&b).inspect_err(|_| {
                    let _ = std::fs::copy(path(), dir().join("settings.invalid.json"));
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let s = Settings::default();
                save(&s);
                return Ok(s);
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

pub fn save(s: &Settings) {
    let _ = std::fs::create_dir_all(dir());
    // un temporal por proceso: puede haber dos versiones de AE abiertas
    let tmp = dir().join(format!("settings.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, serde_json::to_vec_pretty(s).unwrap()).is_ok() {
        let _ = std::fs::rename(&tmp, path());
    }
}

impl Settings {
    pub fn bump(&mut self, key: &str) {
        *self.usage.entry(key.to_string()).or_insert(0) += 1;
        self.recent.retain(|k| k != key);
        self.recent.insert(0, key.to_string());
        self.recent.truncate(12);
    }
    pub fn is_favorite(&self, key: &str) -> bool {
        self.favorites.iter().any(|k| k == key)
    }
    pub fn toggle_favorite(&mut self, key: &str) -> bool {
        if self.is_favorite(key) {
            self.favorites.retain(|k| k != key);
            false
        } else {
            self.favorites.push(key.to_string());
            true
        }
    }
    pub fn shortcut_of(&self, key: &str) -> Option<&str> {
        self.shortcuts.iter().find(|(_, k)| *k == key).map(|(c, _)| c.as_str())
    }
    pub fn alias_of(&self, key: &str) -> Option<&str> {
        self.aliases.iter().find(|(_, k)| *k == key).map(|(a, _)| a.as_str())
    }
}

/// Aviso al grabar una tecla que no sirve como atajo.
pub const NEEDS_MOD: &str = if cfg!(target_os = "macos") { "Add Cmd, Ctrl or Opt to that key (or use an F key)" } else { "Add Ctrl or Alt to that key (or use an F key)" };

/// Atajo leído de texto: modificadores y tecla virtual. Cmd solo existe en macOS, donde Alt se
/// escribe "Opt" (se entienden los dos nombres en los dos sistemas).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub cmd: bool,
    pub vk: u16,
}

impl Hotkey {
    pub fn new(m: Mods, vk: u16) -> Hotkey {
        Hotkey { ctrl: m.ctrl, shift: m.shift, alt: m.alt, cmd: m.cmd, vk }
    }

    /// ¿Se puede usar como atajo en todo AE? Una letra sola (o con Shift) dejaría de escribirse
    /// en las capas de texto y los campos.
    pub fn usable(&self) -> bool {
        let fkey = (0x70..=0x87).contains(&self.vk);
        let types = matches!(self.vk, 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x69 | 0xBA..=0xC0 | 0xDB..=0xDE);
        self.ctrl || self.alt || self.cmd || fkey || (self.shift && !types)
    }
}

const NAMED: &[(&str, u16)] = &[
    ("Space", 0x20), ("Tab", 0x09), ("Enter", 0x0D), ("`", 0xC0), ("-", 0xBD), ("=", 0xBB), ("[", 0xDB), ("]", 0xDD),
    (";", 0xBA), ("'", 0xDE), (",", 0xBC), (".", 0xBE), ("/", 0xBF), ("\\", 0xDC), ("Insert", 0x2D), ("Home", 0x24),
    ("End", 0x23), ("PageUp", 0x21), ("PageDown", 0x22), ("Up", 0x26), ("Down", 0x28), ("Left", 0x25), ("Right", 0x27),
];

pub fn key_name(vk: u16) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some((vk as u8 as char).to_string()),
        0x60..=0x69 => Some(format!("Num{}", vk - 0x60)),
        0x70..=0x87 => Some(format!("F{}", vk - 0x6F)),
        _ => NAMED.iter().find(|(_, v)| *v == vk).map(|(n, _)| n.to_string()),
    }
}

pub fn format_hotkey(hk: Hotkey) -> String {
    let mut s = String::new();
    if hk.ctrl {
        s += "Ctrl+";
    }
    if hk.alt {
        s += if cfg!(target_os = "macos") { "Opt+" } else { "Alt+" };
    }
    if hk.shift {
        s += "Shift+";
    }
    if hk.cmd {
        s += "Cmd+";
    }
    s + &key_name(hk.vk).unwrap_or_else(|| format!("0x{:02X}", hk.vk))
}

pub fn parse_hotkey(s: &str) -> Option<Hotkey> {
    if s.trim().is_empty() {
        return None;
    }
    let mut hk = Hotkey::new(Mods::default(), 0);
    let parts: Vec<&str> = s.split('+').map(|p| p.trim()).collect();
    // "Ctrl++" → la tecla es "+"... no se usa; la última parte es la tecla
    for (i, part) in parts.iter().enumerate() {
        let lower = part.to_ascii_lowercase();
        let last = i == parts.len() - 1;
        match lower.as_str() {
            "ctrl" | "control" if !last => hk.ctrl = true,
            "shift" if !last => hk.shift = true,
            "alt" | "opt" | "option" if !last => hk.alt = true,
            "cmd" | "command" if !last => hk.cmd = true,
            _ if last => {
                hk.vk = if part.len() == 1 && part.as_bytes()[0].is_ascii_alphanumeric() {
                    part.as_bytes()[0].to_ascii_uppercase() as u16
                } else if let Some(n) = lower.strip_prefix("num").and_then(|n| n.parse::<u16>().ok()).filter(|n| *n <= 9) {
                    0x60 + n
                } else if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()).filter(|n| (1..=24).contains(n)) {
                    0x6F + n
                } else {
                    NAMED.iter().find(|(n, _)| n.eq_ignore_ascii_case(part)).map(|(_, v)| *v)?
                }
            }
            _ => return None,
        }
    }
    (hk.vk != 0).then_some(hk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_with_bom_and_missing_fields() {
        let s = from_json("\u{feff}{\"theme\":\"nord\"}".as_bytes()).unwrap();
        assert_eq!(s.theme, "nord");
        assert!(s.open_effect_controls);
        assert!(from_json(b"{ \"theme\": ").is_err());
    }

    #[test]
    fn mac_shortcuts_round_trip() {
        let h = parse_hotkey("Opt+Shift+Cmd+G").unwrap();
        assert_eq!((h.ctrl, h.alt, h.shift, h.cmd, h.vk), (false, true, true, true, b'G' as u16));
        assert_eq!(parse_hotkey(&format_hotkey(h)), Some(h));
        assert_eq!(parse_hotkey("Alt+G"), parse_hotkey("Option+G"));
        assert!(parse_hotkey("Cmd+G").unwrap().usable());
    }

    #[test]
    fn plain_keys_are_not_shortcuts() {
        let ok = |s: &str| parse_hotkey(s).unwrap().usable();
        for s in ["Ctrl+Space", "Shift+Space", "Ctrl+Alt+G", "Alt+1", "F8", "Shift+F8"] {
            assert!(ok(s), "{s}");
        }
        for s in ["G", "Shift+G", "Shift+1", "Num5", "Shift+,", "Space"] {
            assert!(!ok(s), "{s}");
        }
    }
}
