//! Menús emergentes. En Windows son propios (con el tema de AeConsole); en macOS, los del sistema.

#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod win;

#[cfg(target_os = "macos")]
pub use mac::popup;
#[cfg(windows)]
pub use win::popup;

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
}
