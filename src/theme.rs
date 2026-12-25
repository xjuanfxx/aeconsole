//! Temas. Cada tema son 12 colores con nombres de Catppuccin; los temas de usuario se escriben
//! igual en settings.json. El tema especial "aetint" sigue la paleta activa de AeTint
//! (%LOCALAPPDATA%\AeTint\config.json) y su modo claro/oscuro según el brillo de AE.

use serde::{Deserialize, Serialize};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub f32, pub f32, pub f32);

impl Rgb {
    pub fn hex(s: &str) -> Option<Rgb> {
        let s = s.trim().trim_start_matches('#');
        if s.len() < 6 {
            return None;
        }
        let v = u32::from_str_radix(&s[..6], 16).ok()?;
        Some(Rgb(((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0))
    }
    pub fn mix(self, o: Rgb, t: f32) -> Rgb {
        Rgb(self.0 + (o.0 - self.0) * t, self.1 + (o.1 - self.1) * t, self.2 + (o.2 - self.2) * t)
    }
    pub fn luma(self) -> f32 {
        0.2126 * self.0 + 0.7152 * self.1 + 0.0722 * self.2
    }
    pub fn to_colorref(self) -> u32 {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        c(self.0) | (c(self.1) << 8) | (c(self.2) << 16)
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub id: String,
    pub name: String,
    /// fondo de la ventana
    pub base: Rgb,
    /// pie y zonas secundarias
    pub mantle: Rgb,
    /// borde exterior
    pub crust: Rgb,
    /// fila seleccionada
    pub surface0: Rgb,
    /// separadores, chips
    pub surface1: Rgb,
    /// texto tenue (placeholder, atajos)
    pub overlay: Rgb,
    pub subtext: Rgb,
    pub text: Rgb,
    pub accent: Rgb,
    pub green: Rgb,
    pub peach: Rgb,
    pub yellow: Rgb,
    pub red: Rgb,
}

/// Forma de un tema en JSON (para temas de usuario).
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ThemeDef {
    pub id: String,
    pub name: String,
    pub base: String,
    pub mantle: String,
    pub crust: String,
    pub surface0: String,
    pub surface1: String,
    pub overlay: String,
    pub subtext: String,
    pub text: String,
    pub accent: String,
    pub green: String,
    pub peach: String,
    pub yellow: String,
    pub red: String,
}

impl ThemeDef {
    pub fn build(&self) -> Option<Theme> {
        Some(Theme {
            id: self.id.clone(),
            name: self.name.clone(),
            base: Rgb::hex(&self.base)?,
            mantle: Rgb::hex(&self.mantle)?,
            crust: Rgb::hex(&self.crust)?,
            surface0: Rgb::hex(&self.surface0)?,
            surface1: Rgb::hex(&self.surface1)?,
            overlay: Rgb::hex(&self.overlay)?,
            subtext: Rgb::hex(&self.subtext)?,
            text: Rgb::hex(&self.text)?,
            accent: Rgb::hex(&self.accent)?,
            green: Rgb::hex(&self.green)?,
            peach: Rgb::hex(&self.peach)?,
            yellow: Rgb::hex(&self.yellow)?,
            red: Rgb::hex(&self.red)?,
        })
    }
}

#[rustfmt::skip]
const BUILTIN: &[(&str, &str, [&str; 13])] = &[
    // id, nombre, [base, mantle, crust, surface0, surface1, overlay, subtext, text, accent, green, peach, yellow, red]
    // el primero es el predeterminado: el morado de AeTint, para quien no lo tenga
    ("aeconsole", "AeConsole", ["#1E1E2E","#181825","#11111B","#313244","#45475A","#7F849C","#A6ADC8","#CDD6F4","#7A80C2","#A6E3A1","#FAB387","#F9E2AF","#F38BA8"]),
    ("catppuccin-mocha", "Catppuccin Mocha", ["#1E1E2E","#181825","#11111B","#313244","#45475A","#7F849C","#A6ADC8","#CDD6F4","#CBA6F7","#A6E3A1","#FAB387","#F9E2AF","#F38BA8"]),
    ("catppuccin-macchiato", "Catppuccin Macchiato", ["#24273A","#1E2030","#181926","#363A4F","#494D64","#8087A2","#A5ADCB","#CAD3F5","#C6A0F6","#A6DA95","#F5A97F","#EED49F","#ED8796"]),
    ("catppuccin-frappe", "Catppuccin Frappé", ["#303446","#292C3C","#232634","#414559","#51576D","#838BA7","#A5ADCE","#C6D0F5","#CA9EE6","#A6D189","#EF9F76","#E5C890","#E78284"]),
    ("catppuccin-latte", "Catppuccin Latte", ["#EFF1F5","#E6E9EF","#DCE0E8","#CCD0DA","#BCC0CC","#8C8FA1","#6C6F85","#4C4F69","#8839EF","#40A02B","#FE640B","#DF8E1D","#D20F39"]),
    ("tokyo-night", "Tokyo Night", ["#1A1B26","#16161E","#101014","#292E42","#3B4261","#565F89","#A9B1D6","#C0CAF5","#7AA2F7","#9ECE6A","#FF9E64","#E0AF68","#F7768E"]),
    ("rose-pine", "Rosé Pine", ["#191724","#1F1D2E","#111019","#26233A","#403D52","#6E6A86","#908CAA","#E0DEF4","#C4A7E7","#9CCFD8","#EBBCBA","#F6C177","#EB6F92"]),
    ("nord", "Nord", ["#2E3440","#292E39","#242933","#3B4252","#434C5E","#616E88","#D8DEE9","#ECEFF4","#88C0D0","#A3BE8C","#D08770","#EBCB8B","#BF616A"]),
    ("dracula", "Dracula", ["#282A36","#21222C","#191A21","#343746","#44475A","#6272A4","#BFBFBF","#F8F8F2","#BD93F9","#50FA7B","#FFB86C","#F1FA8C","#FF5555"]),
    ("gruvbox", "Gruvbox Dark", ["#282828","#1D2021","#141617","#3C3836","#504945","#7C6F64","#BDAE93","#EBDBB2","#D3869B","#B8BB26","#FE8019","#FABD2F","#FB4934"]),
    ("one-dark", "One Dark", ["#282C34","#21252B","#1B1F24","#2C313C","#3E4451","#5C6370","#ABB2BF","#DCDFE4","#61AFEF","#98C379","#D19A66","#E5C07B","#E06C75"]),
    ("ae-native", "After Effects", ["#232323","#1D1D1D","#161616","#383838","#454545","#7A7A7A","#A8A8A8","#E0E0E0","#2D8CEB","#4CAF50","#E8912D","#E6C14C","#E5484D"]),
];

pub fn builtin() -> &'static [Theme] {
    static ALL: LazyLock<Vec<Theme>> = LazyLock::new(build_all);
    &ALL
}

fn build_all() -> Vec<Theme> {
    BUILTIN
        .iter()
        .map(|(id, name, c)| {
            ThemeDef {
                id: id.to_string(),
                name: name.to_string(),
                base: c[0].into(),
                mantle: c[1].into(),
                crust: c[2].into(),
                surface0: c[3].into(),
                surface1: c[4].into(),
                overlay: c[5].into(),
                subtext: c[6].into(),
                text: c[7].into(),
                accent: c[8].into(),
                green: c[9].into(),
                peach: c[10].into(),
                yellow: c[11].into(),
                red: c[12].into(),
            }
            .build()
            .unwrap()
        })
        .collect()
}

pub const AETINT_ID: &str = "aetint";

#[derive(Deserialize)]
struct AeTintPalette {
    base: String,
    panel: String,
    frame: String,
    raised: String,
    text: String,
    accent: String,
}

#[derive(Deserialize)]
struct AeTintConfig {
    palette: AeTintPalette,
    light: Option<AeTintPalette>,
}

#[cfg(target_os = "macos")]
pub fn aetint_config_path() -> Option<std::path::PathBuf> {
    std::env::home_dir().map(|h| h.join("Library/Application Support/AeTint/config.json"))
}

#[cfg(not(target_os = "macos"))]
pub fn aetint_config_path() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|b| std::path::PathBuf::from(b).join("AeTint").join("config.json"))
}

/// El tema de AeTint según el brillo actual de AE. Se pide en cada dibujo, así que solo se releen
/// los dos archivos una vez por segundo.
pub fn aetint() -> Option<Theme> {
    static LAST: Mutex<Option<(Instant, Option<Theme>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, t)) = &*last {
        if at.elapsed() < Duration::from_secs(1) {
            return t.clone();
        }
    }
    let t = from_aetint(ae_is_light());
    *last = Some((Instant::now(), t.clone()));
    t
}

/// Tema construido desde la paleta de AeTint (6 colores) → los 13 de AeConsole.
fn from_aetint(light_mode: bool) -> Option<Theme> {
    let s = std::fs::read_to_string(aetint_config_path()?).ok()?;
    let cfg: AeTintConfig = serde_json::from_str(&s).ok()?;
    let p = if light_mode { cfg.light.as_ref().unwrap_or(&cfg.palette) } else { &cfg.palette };
    let base = Rgb::hex(&p.base)?;
    let panel = Rgb::hex(&p.panel)?;
    let frame = Rgb::hex(&p.frame)?;
    let raised = Rgb::hex(&p.raised)?;
    let text = Rgb::hex(&p.text)?;
    let accent = Rgb::hex(&p.accent)?;
    let light = panel.luma() > 0.5;
    // colores semánticos: los de Mocha/Latte, acercados un poco al acento para que casen con la paleta
    let sem = |dark: &str, lt: &str| Rgb::hex(if light { lt } else { dark }).unwrap().mix(accent, 0.12);
    Some(Theme {
        id: AETINT_ID.into(),
        name: "AeTint (live)".into(),
        base: panel,
        mantle: raised,
        crust: base,
        surface0: frame,
        surface1: frame.mix(text, 0.12),
        overlay: text.mix(panel, 0.5),
        subtext: text.mix(panel, 0.25),
        text,
        accent,
        green: sem("#A6E3A1", "#40A02B"),
        peach: sem("#FAB387", "#FE640B"),
        yellow: sem("#F9E2AF", "#DF8E1D"),
        red: sem("#F38BA8", "#D20F39"),
    })
}

/// Brillo de la interfaz de AE (0 Darkest … 1 Light), desde su archivo de preferencias.
fn ae_is_light() -> bool {
    static PREFS: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    PREFS
        .get_or_init(ae_prefs_path)
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| {
            let line = s.lines().find(|l| l.contains("User Interface Brightness"))?.to_string();
            line.rsplit('=').next()?.trim().trim_matches('"').parse::<f32>().ok()
        })
        .map(|b| b > 0.5)
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn ae_prefs_path() -> Option<std::path::PathBuf> {
    let ver = crate::plat::app_version()?;
    let prefs = std::env::home_dir()?.join("Library/Preferences/Adobe/After Effects").join(&ver);
    Some(prefs.join(format!("Adobe After Effects {ver} Prefs-indep-general.txt")))
}

#[cfg(windows)]
fn ae_prefs_path() -> Option<std::path::PathBuf> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};
    use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
    unsafe {
        let mut buf = [0u16; 1024];
        let n = GetModuleFileNameW(None, &mut buf) as usize;
        let exe: Vec<u16> = buf[..n].iter().copied().chain(Some(0)).collect();
        let size = GetFileVersionInfoSizeW(PCWSTR(exe.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(exe.as_ptr()), None, size, data.as_mut_ptr() as *mut _).ok()?;
        let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let root: Vec<u16> = "\\\0".encode_utf16().collect();
        if !VerQueryValueW(data.as_ptr() as *const _, PCWSTR(root.as_ptr()), &mut p, &mut len).as_bool() || p.is_null() {
            return None;
        }
        let fi = &*(p as *const VS_FIXEDFILEINFO);
        let ver = format!("{}.{}", fi.dwFileVersionMS >> 16, fi.dwFileVersionMS & 0xffff);
        let appdata = std::env::var_os("APPDATA")?;
        Some(std::path::PathBuf::from(appdata).join("Adobe").join("After Effects").join(&ver).join(format!("Adobe After Effects {ver} Prefs-indep-general.txt")))
    }
}
