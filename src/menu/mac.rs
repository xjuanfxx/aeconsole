//! Menús de macOS (NSMenu): con el aspecto, el teclado y la accesibilidad del sistema.

use super::MItem;
use crate::gfx::{symbol, Gfx};
use crate::plat;
use crate::settings::parse_hotkey;
use crate::theme::Theme;
use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSControlStateValueOn, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSString};
use std::cell::Cell;

define_class!(
    /// Recibe el elemento elegido.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AeConsoleMenuTarget"]
    #[ivars = Cell<Option<u32>>]
    struct Target;

    impl Target {
        #[unsafe(method(pick:))]
        fn pick(&self, item: &NSMenuItem) {
            self.ivars().set(Some(item.tag() as u32));
        }
    }

    unsafe impl NSObjectProtocol for Target {}
);

/// "Cmd+F" → la tecla y los modificadores que enseña NSMenu; None si el texto no es una tecla.
fn key_of(hint: &str) -> Option<(String, NSEventModifierFlags)> {
    if hint == "Esc" {
        return Some(("\u{1b}".into(), NSEventModifierFlags::empty()));
    }
    // los atajos se escriben con mayúscula; un alias ("gb", "f5") va siempre en minúsculas
    if !hint.starts_with(|c: char| c.is_ascii_uppercase()) {
        return None;
    }
    let h = parse_hotkey(hint)?;
    let key = match h.vk {
        0x0D => "\r".into(),
        0x09 => "\t".into(),
        0x20 => " ".into(),
        // NSF1FunctionKey…
        0x70..=0x87 => char::from_u32(0xF704 + (h.vk as u32 - 0x70))?.to_string(),
        0x30..=0x39 | 0x41..=0x5A => ((h.vk as u8) as char).to_ascii_lowercase().to_string(),
        _ => hint.chars().last().filter(|c| c.is_ascii_punctuation())?.to_string(),
    };
    let mut m = NSEventModifierFlags::empty();
    for (on, f) in [(h.ctrl, NSEventModifierFlags::Control), (h.shift, NSEventModifierFlags::Shift), (h.alt, NSEventModifierFlags::Option), (h.cmd, NSEventModifierFlags::Command)] {
        if on {
            m |= f;
        }
    }
    Some((key, m))
}

fn build(items: &[MItem], target: &Target, mtm: MainThreadMarker) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    for it in items {
        let mi = match it {
            MItem::Sep => NSMenuItem::separatorItem(mtm),
            _ => NSMenuItem::new(mtm),
        };
        match it {
            MItem::Sep => {}
            MItem::Header(s) => {
                mi.setTitle(&NSString::from_str(s));
                mi.setEnabled(false);
            }
            MItem::Sub { label, icon, items } => {
                mi.setTitle(&NSString::from_str(label));
                mi.setImage(icon.and_then(|c| symbol(c, 13.0)).as_deref());
                mi.setSubmenu(Some(&build(items, target, mtm)));
            }
            MItem::Item { id, label, hint, icon, checked, enabled } => {
                match key_of(hint) {
                    Some((k, m)) => {
                        mi.setTitle(&NSString::from_str(label));
                        mi.setKeyEquivalent(&NSString::from_str(&k));
                        mi.setKeyEquivalentModifierMask(m);
                    }
                    // un alias o un texto: junto al nombre
                    None if !hint.is_empty() => mi.setTitle(&NSString::from_str(&format!("{label}   ({hint})"))),
                    None => mi.setTitle(&NSString::from_str(label)),
                }
                mi.setImage(icon.and_then(|c| symbol(c, 13.0)).as_deref());
                mi.setTag(*id as isize);
                mi.setEnabled(*enabled);
                if *checked {
                    mi.setState(NSControlStateValueOn);
                }
                // los que no hacen nada (id 0) son informativos: se cierran sin más
                unsafe {
                    mi.setTarget(Some(target));
                    mi.setAction(Some(sel!(pick:)));
                }
            }
        }
        menu.addItem(&mi);
    }
    menu
}

/// Muestra el menú en (x, y) de pantalla. Bloquea hasta elegir o cancelar.
pub fn popup(_g: &Gfx, _t: &Theme, _dpi: f32, items: Vec<MItem>, x: i32, y: i32) -> Option<u32> {
    let mtm = MainThreadMarker::new()?;
    let target: Retained<Target> = unsafe { msg_send![super(Target::alloc(mtm).set_ivars(Cell::new(None))), init] };
    let menu = build(&items, &target, mtm);
    let (view, at) = plat::in_console(x, y)?;
    menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(&view));
    target.ivars().get()
}
