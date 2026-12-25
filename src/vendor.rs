//! Fabricante de cada efecto (por su match name y su categoría), para dibujar un distintivo.
//! No se incluyen logos de terceros: se dibujan iniciales, o el PNG que el usuario ponga en
//! %APPDATA%\AeConsole\vendors\<slug>.png.

use crate::gfx::{Canvas, Gfx, Image, Rect};
use crate::theme::Rgb;
use std::collections::HashMap;
use std::path::PathBuf;

pub struct Vendor {
    /// nombre de archivo (sin .png) para un logo propio
    pub slug: String,
    /// iniciales del distintivo
    pub mono: String,
    /// nombre para mostrar ("Sapphire", "BCC"…)
    pub name: String,
}

fn known_name(slug: &str) -> &'static str {
    match slug {
        "sapphire" => "Sapphire",
        "bcc" => "BCC",
        "redgiant" => "Red Giant",
        "videocopilot" => "Video Copilot",
        "filmimpact" => "FilmImpact",
        "neatvideo" => "Neat Video",
        "revision" => "RE:Vision",
        "frischluft" => "Frischluft",
        "rowbyte" => "Rowbyte",
        "maxon" => "Maxon",
        "deepglow" => "Deep Glow",
        "anvil" => "AnvilFx",
        _ => "",
    }
}

/// Distintivo de los efectos que trae After Effects.
pub fn after_effects() -> Vendor {
    Vendor { slug: "aftereffects".into(), mono: "Ae".into(), name: "After Effects".into() }
}

/// Efecto de Adobe o de CycoreFX (vienen con AE).
pub fn is_native(match_name: &str, category: &str) -> bool {
    match_name.starts_with("ADBE ") || match_name.starts_with("CC ") || (!is_obsolete(category) && BUILTIN.iter().any(|b| b.eq_ignore_ascii_case(category)))
}

fn known(slug: &str, mono: &str) -> Vendor {
    Vendor { slug: slug.to_string(), mono: mono.to_string(), name: known_name(slug).to_string() }
}

/// Categorías que trae After Effects (sus efectos se quedan con "fx").
const BUILTIN: &[&str] = &[
    "3D Channel", "Audio", "Blur & Sharpen", "Channel", "CINEMA 4D", "Color Correction", "Distort", "Expression Controls", "Generate",
    "Immersive Video", "Keying", "Matte", "Noise & Grain", "Obsolete", "Perspective", "Simulation", "Stylize", "Text", "Time", "Transition",
    "Utility", "Boris FX Mocha", "_Obsolete",
];

/// (prefijo del match name o de la categoría, slug, iniciales)
const KNOWN: &[(&str, &str, &str)] = &[
    ("S_", "sapphire", "S"),
    ("Sapphire", "sapphire", "S"),
    ("BCC", "bcc", "BCC"),
    ("RG ", "redgiant", "RG"),
    ("tc ", "redgiant", "RG"),
    ("Red Giant", "redgiant", "RG"),
    ("Plugin Everything", "deepglow", "DG"),
    ("Trapcode", "redgiant", "RG"),
    ("Magic Bullet", "redgiant", "RG"),
    ("Universe", "redgiant", "RG"),
    ("VIDEOCOPILOT", "videocopilot", "VC"),
    ("Video Copilot", "videocopilot", "VC"),
    ("FilmImpact", "filmimpact", "FI"),
    ("Neat Video", "neatvideo", "NV"),
    ("RE:Vision", "revision", "RE"),
    ("REVisionFX", "revision", "RE"),
    ("Frischluft", "frischluft", "FL"),
    ("Rowbyte", "rowbyte", "RB"),
    ("Plexus", "rowbyte", "RB"),
    ("Maxon", "maxon", "MX"),
    ("Deep Glow", "deepglow", "DG"),
    ("AnvilFx", "anvil", "AN"),
    ("aescripts", "aescripts", "ae"),
];

/// Plugins que se venden en aescripts + aeplugins: sin logo propio usan el de aescripts.
const AESCRIPTS: &[&str] = &[
    "aibow", "analog", "buena", "cinema", "crosstalk", "gabgren", "loophouse", "mist", "reception", "satori", "smear",
    "spherelab", "tremor", "vivid", "wunk",
];

fn is_obsolete(category: &str) -> bool {
    category.trim_start_matches('_').eq_ignore_ascii_case("Obsolete")
}

/// Prefijo del match name hasta el primer separador incluido ("S_Blur" → "S_", "tc Shine" → "tc ").
fn prefix(match_name: &str) -> Option<String> {
    let i = match_name.find([' ', '_', '.', '-'])?;
    (i > 0).then(|| match_name[..=i].to_string())
}

/// prefijo del match name → fabricante, aprendido de los efectos normales (None = ambiguo)
static LEARNED: std::sync::Mutex<Option<HashMap<String, Option<(String, String, String)>>>> = std::sync::Mutex::new(None);

/// Aprende qué prefijo de match name usa cada fabricante, para reconocer sus efectos de "Obsolete".
pub fn learn(effects: &[(String, String, String)]) {
    let mut map: HashMap<String, Option<(String, String, String)>> = HashMap::new();
    for (_, m, c) in effects {
        if is_obsolete(c) {
            continue;
        }
        let (Some(v), Some(p)) = (detect_direct(m, c), prefix(m)) else { continue };
        let val = (v.slug, v.mono, v.name);
        match map.get(&p) {
            None => {
                map.insert(p, Some(val));
            }
            Some(Some(old)) if *old != val => {
                map.insert(p, None);
            }
            _ => {}
        }
    }
    *LEARNED.lock().unwrap() = Some(map);
}

pub fn detect(match_name: &str, category: &str) -> Option<Vendor> {
    if match_name.starts_with("ADBE ") || match_name.starts_with("CC ") {
        return None;
    }
    if !is_obsolete(category) {
        return detect_direct(match_name, category);
    }
    // obsoletos: solo el match name dice de quién son
    for (pre, slug, mono) in KNOWN {
        if match_name.starts_with(pre) {
            return Some(known(slug, mono));
        }
    }
    let p = prefix(match_name)?;
    let (slug, mono, name) = LEARNED.lock().ok()?.as_ref()?.get(&p)?.clone()?;
    Some(Vendor { slug, mono, name })
}

fn detect_direct(match_name: &str, category: &str) -> Option<Vendor> {
    // efectos de Adobe y los de CycoreFX que vienen con AE
    if match_name.starts_with("ADBE ") || match_name.starts_with("CC ") || BUILTIN.iter().any(|b| b.eq_ignore_ascii_case(category)) {
        return None;
    }
    for (pre, slug, mono) in KNOWN {
        if match_name.starts_with(pre) || category.starts_with(pre) {
            return Some(known(slug, mono));
        }
    }
    // desconocido: la primera palabra de la categoría
    let word = category.split_whitespace().next().filter(|w| w.chars().any(|c| c.is_alphanumeric()))?;
    let slug: String = word.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let caps: String = word.chars().filter(|c| c.is_uppercase() || c.is_ascii_digit()).take(3).collect();
    let mono = if caps.len() >= 2 { caps } else { word.chars().filter(|c| c.is_alphanumeric()).take(2).collect::<String>() };
    let mono = mono.chars().enumerate().map(|(i, c)| if i == 0 { c.to_ascii_uppercase() } else { c }).collect();
    Some(Vendor { slug, mono, name: word.to_string() })
}

/// Color estable por fabricante, tomado de la paleta del tema.
pub fn color(slug: &str, palette: &[Rgb]) -> Rgb {
    let h = slug.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    palette[(h as usize) % palette.len()]
}

pub fn folder() -> PathBuf {
    crate::settings::dir().join("vendors")
}

#[derive(Clone)]
pub enum Logo {
    Img(Image),
    /// silueta (<slug>.mono.png): se pinta con el color del texto del tema
    Mask(Image),
}

/// Logos propios ya cargados.
#[derive(Default)]
pub struct Logos {
    map: HashMap<String, Option<Logo>>,
}

/// El archivo de un logo: el de la carpeta del usuario o, en macOS, el que viene en el plugin.
fn find(name: &str) -> Option<PathBuf> {
    let own = folder().join(name);
    if own.exists() {
        return Some(own);
    }
    #[cfg(target_os = "macos")]
    if let Some(p) = crate::plat::resources().map(|r| r.join("vendors").join(name)).filter(|p| p.exists()) {
        return Some(p);
    }
    None
}

impl Logos {
    pub fn clear(&mut self) {
        self.map.clear();
    }

    pub fn get(&mut self, canvas: &Canvas, slug: &str) -> Option<Logo> {
        if let Some(b) = self.map.get(slug) {
            return b.clone();
        }
        let b = if let Some(p) = find(&format!("{slug}.mono.png")) {
            Image::load(canvas, &p).map(Logo::Mask)
        } else if let Some(p) = find(&format!("{slug}.png")).or_else(|| find(&format!("{slug}.svg"))) {
            Image::load(canvas, &p).map(Logo::Img)
        } else if AESCRIPTS.contains(&slug) {
            self.get(canvas, "aescripts")
        } else {
            None
        };
        self.map.insert(slug.to_string(), b.clone());
        b
    }
}

/// Categoría para mostrar: los obsoletos de terceros llevan el fabricante ("Sapphire Obsolete").
pub fn display_category(match_name: &str, category: &str) -> Option<String> {
    if !is_obsolete(category) {
        return None;
    }
    let v = detect(match_name, category)?;
    Some(format!("{} Obsolete", v.name))
}

/// Lista de fabricantes detectados y el archivo que espera cada uno (vendors\_detected.txt).
pub fn write_detected(effects: &[(String, String, String)]) {
    let mut seen: std::collections::BTreeMap<String, (String, std::collections::BTreeSet<String>)> = Default::default();
    for (_, m, c) in effects {
        if let Some(v) = detect(m, c) {
            let e = seen.entry(v.slug.clone()).or_insert_with(|| (v.mono.clone(), Default::default()));
            e.1.insert(c.clone());
        }
    }
    let mut out = String::from("AeConsole — vendor logos\r\nPut <file name>.png or <file name>.svg in this folder (square images look best).\r\nSingle-color logos: <file name>.mono.png (white shape on transparent) is tinted with the theme's text color.\r\n\r\n");
    for (slug, (mono, cats)) in &seen {
        let c: Vec<&str> = cats.iter().map(|s| s.as_str()).take(4).collect();
        out += &format!("{slug:<18} [{mono}]  {}\r\n", c.join(", "));
    }
    let _ = std::fs::create_dir_all(folder());
    let _ = std::fs::write(folder().join("_detected.txt"), out);
}

/// Dibuja el distintivo centrado en `r` (logo propio si hay y se pidió, si no las iniciales).
pub fn draw(p: &crate::gfx::Painter, g: &Gfx, logos: Option<&mut Logos>, v: &Vendor, r: Rect, c: Rgb, fg: Rgb, alpha: f32) {
    let cx = (r.left + r.right) / 2.0;
    let cy = (r.top + r.bottom) / 2.0;
    if let Some(logos) = logos {
        if let Some(logo) = logos.get(p.rt, &v.slug) {
            let (Logo::Img(img) | Logo::Mask(img)) = &logo;
            let (w, h) = img.size();
            let k = 16.0 / w.max(h).max(1.0);
            let (w, h) = (w * k, h * k);
            let dst = crate::gfx::rect(cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0);
            match &logo {
                Logo::Img(_) => p.image(img, dst, alpha),
                Logo::Mask(_) => p.mask(img, dst, fg, alpha),
            }
            return;
        }
    }
    if v.slug == "aftereffects" {
        // cuadro azul marino con "Ae" lavanda, como el ícono de la app
        let b = crate::gfx::rect(cx - 8.0, cy - 8.0, cx + 8.0, cy + 8.0);
        p.fill(b, 3.5, Rgb(0.0, 0.0, 91.0 / 255.0), alpha);
        p.stroke(b, 3.5, Rgb(0.6, 0.6, 1.0), 0.55 * alpha, 0.8);
        p.text("Ae", &g.f.ae, crate::gfx::rect(b.left - 2.0, b.top, b.right + 2.0, b.bottom), Rgb(0.6, 0.6, 1.0), alpha, crate::gfx::Align::Center);
        return;
    }
    let f = if v.mono.chars().count() >= 3 { &g.f.tiny } else { &g.f.mono_sm };
    let tw = g.width(&v.mono, f);
    let w = (tw + 5.0).clamp(15.0, 22.0);
    let b = crate::gfx::rect(cx - w / 2.0, cy - 7.5, cx + w / 2.0, cy + 7.5);
    p.fill(b, 3.5, c, 0.2 * alpha.max(0.6));
    p.text(&v.mono, f, crate::gfx::rect(b.left - 4.0, b.top, b.right + 4.0, b.bottom), c, alpha, crate::gfx::Align::Center);
}
