//! After Effects de mentira: carga AeConsole.plugin como lo haría AE, le ofrece las pocas funciones
//! del SDK que usa y maneja la consola con teclas y clics de verdad. Sirve para probar el plugin en
//! los Mac de GitHub, donde no hay After Effects.
//!
//!   aeconsole-host <AeConsole.plugin> demo <carpeta>   dibuja todas las vistas en PNG
//!   aeconsole-host <AeConsole.plugin> test <carpeta>   recorre la consola y guarda pantallazos
//!
//! No imita el proyecto de AE: `ExecuteScript` contesta lo que contestaría en cada caso y apunta los
//! scripts que recibe.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("solo para macOS");
}

#[cfg(target_os = "macos")]
fn main() {
    host::main();
}

#[cfg(target_os = "macos")]
mod host {
    use dispatch2::run_on_main;
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::*;
    use objc2_core_foundation::{CFBundle, CFDictionary, CFRetained, CFString, CFURL};
    use objc2_core_graphics::CGImage;
    use objc2_foundation::*;
    use objc2_image_io::CGImageDestination;
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::path::{Path, PathBuf};
    use std::ptr::{null_mut, NonNull};
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::SeqCst};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    static FAILED: AtomicU32 = AtomicU32::new(0);
    static DONE: AtomicBool = AtomicBool::new(false);
    static T0: OnceLock<Instant> = OnceLock::new();

    fn say(s: &str) {
        println!("[{:5}] {s}", T0.get_or_init(Instant::now).elapsed().as_millis());
    }

    fn check(what: &str, ok: bool) -> bool {
        say(&format!("{} {what}", if ok { "  ok " } else { "FALLA" }));
        if !ok {
            FAILED.fetch_add(1, SeqCst);
        }
        ok
    }

    // -----------------------------------------------------------------------------------------
    // Las funciones del SDK. Cada tabla es una lista de punteros en el orden de AE_GeneralPlug.h.

    type Hook6 = unsafe extern "C" fn(*mut c_void, *mut c_void, i32, u32, u8, *mut u8) -> i32;
    type Hook3 = unsafe extern "C" fn(*mut c_void, *mut c_void, i32) -> i32;
    type Hook2 = unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32;
    type Idle = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut i32) -> i32;

    #[derive(Default)]
    struct Hooks {
        command: Vec<(i32, Hook6)>,
        menu: Option<Hook3>,
        death: Option<Hook2>,
        idle: Option<Idle>,
    }
    static HOOKS: Mutex<Hooks> = Mutex::new(Hooks { command: vec![], menu: None, death: None, idle: None });
    static MENU: Mutex<Vec<(i32, String)>> = Mutex::new(vec![]);
    static SCRIPTS: Mutex<Vec<String>> = Mutex::new(vec![]);
    static MAIN_WINDOW: AtomicIsize = AtomicIsize::new(0);

    unsafe extern "C" fn unexpected() -> i32 {
        check("el plugin llamó a una función que no debería usar", false);
        1
    }

    unsafe extern "C" fn reg_command(_: i32, _: u32, cmd: i32, f: Hook6, _: *mut c_void) -> i32 {
        HOOKS.lock().unwrap().command.push((cmd, f));
        0
    }
    unsafe extern "C" fn reg_menu(_: i32, f: Hook3, _: *mut c_void) -> i32 {
        HOOKS.lock().unwrap().menu = Some(f);
        0
    }
    unsafe extern "C" fn reg_death(_: i32, f: Hook2, _: *mut c_void) -> i32 {
        HOOKS.lock().unwrap().death = Some(f);
        0
    }
    unsafe extern "C" fn reg_idle(_: i32, f: Idle, _: *mut c_void) -> i32 {
        HOOKS.lock().unwrap().idle = Some(f);
        0
    }

    unsafe extern "C" fn unique_command(c: *mut i32) -> i32 {
        static NEXT: AtomicU32 = AtomicU32::new(12001);
        *c = NEXT.fetch_add(1, SeqCst) as i32;
        0
    }
    unsafe extern "C" fn insert_command(c: i32, name: *const c_char, _: i32, _: i32) -> i32 {
        MENU.lock().unwrap().push((c, CStr::from_ptr(name).to_string_lossy().into_owned()));
        0
    }
    unsafe extern "C" fn enable_command(_: i32) -> i32 {
        0
    }

    unsafe extern "C" fn cause_idle() -> i32 {
        0
    }

    /// Contesta como AE a los scripts del plugin.
    fn answer(s: &str) -> String {
        const FX: &[(&str, &str, &str)] = &[
            ("Gaussian Blur", "ADBE Gaussian Blur 2", "Blur & Sharpen"),
            ("Glow", "ADBE Glo2", "Stylize"),
            ("Curves", "ADBE CurvesCustom", "Color Correction"),
            ("Lumetri Color", "ADBE Lumetri", "Color Correction"),
            ("Fractal Noise", "ADBE Fractal Noise", "Noise & Grain"),
            ("Drop Shadow", "ADBE Drop Shadow", "Perspective"),
            ("S_Blur", "S_Blur", "Sapphire Blur+Sharpen"),
            ("Shine", "tc Shine", "RG Trapcode"),
            ("Optical Flares", "VIDEOCOPILOT OpticalFlares", "Video Copilot"),
        ];
        if s.contains("app.effects") {
            return FX.iter().map(|(a, b, c)| format!("{a}\u{1}{b}\u{1}{c}")).collect::<Vec<_>>().join("\u{2}");
        }
        if s.contains("resolutionFactor") {
            return "Main Comp_00012\u{1}1,1\u{1}0,0,0".into();
        }
        if s.contains("addProperty") || s.contains("applyPreset") {
            return "OK:Glow → Layer 1".into();
        }
        if s.contains("selectedLayers.length+") {
            return "1\u{1}Main Comp".into();
        }
        String::new()
    }

    unsafe extern "C" fn execute_script(_: i32, code: *const c_char, _: u8, res: *mut *mut c_void, err: *mut *mut c_void) -> i32 {
        if MainThreadMarker::new().is_none() {
            check("los scripts se ejecutan en el hilo principal", false);
        }
        let code = CStr::from_ptr(code).to_str().expect("script en UTF-8").to_string();
        *res = Box::into_raw(Box::new(CString::new(answer(&code)).unwrap())) as *mut c_void;
        *err = null_mut();
        SCRIPTS.lock().unwrap().push(code);
        0
    }

    unsafe extern "C" fn free_handle(h: *mut c_void) -> i32 {
        drop(Box::from_raw(h as *mut CString));
        0
    }
    unsafe extern "C" fn lock_handle(h: *mut c_void, p: *mut *mut c_void) -> i32 {
        *p = (*(h as *mut CString)).as_ptr() as *mut c_void;
        0
    }
    unsafe extern "C" fn unlock_handle(_: *mut c_void) -> i32 {
        0
    }

    const SOME: *mut c_void = 0x1234 as *mut c_void;
    const FRAME: (usize, usize) = (128, 72);
    const ROW: usize = FRAME.0 * 4 + 64;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct ATime {
        value: i32,
        scale: u32,
    }

    unsafe extern "C" fn active_item(p: *mut *mut c_void) -> i32 {
        *p = SOME;
        0
    }
    unsafe extern "C" fn item_type(_: *mut c_void, t: *mut i32) -> i32 {
        *t = 2;
        0
    }
    unsafe extern "C" fn item_time(_: *mut c_void, t: *mut ATime) -> i32 {
        *t = ATime { value: 12, scale: 24 };
        0
    }
    unsafe extern "C" fn opts_new(_: i32, _: *mut c_void, o: *mut *mut c_void) -> i32 {
        *o = SOME;
        0
    }
    unsafe extern "C" fn opts_free(_: *mut c_void) -> i32 {
        0
    }
    unsafe extern "C" fn opts_time(_: *mut c_void, t: ATime) -> i32 {
        check("el frame se pide en el tiempo de la comp", t.value == 12 && t.scale == 24);
        0
    }
    unsafe extern "C" fn opts_type(_: *mut c_void, t: i32) -> i32 {
        check("el frame se pide a 8 bits", t == 1);
        0
    }
    unsafe extern "C" fn opts_down(_: *mut c_void, x: i16, y: i16) -> i32 {
        check("el frame se pide a la resolución de la comp", x == 1 && y == 1);
        0
    }
    unsafe extern "C" fn render(_: *mut c_void, _: *const c_void, _: *mut c_void, r: *mut *mut c_void) -> i32 {
        *r = SOME;
        0
    }
    unsafe extern "C" fn checkin(_: *mut c_void) -> i32 {
        0
    }
    unsafe extern "C" fn receipt_world(_: *mut c_void, w: *mut *mut c_void) -> i32 {
        *w = SOME;
        0
    }
    unsafe extern "C" fn world_size(_: *mut c_void, w: *mut i32, h: *mut i32) -> i32 {
        *w = FRAME.0 as i32;
        *h = FRAME.1 as i32;
        0
    }
    unsafe extern "C" fn world_row(_: *mut c_void, r: *mut u32) -> i32 {
        *r = ROW as u32;
        0
    }
    /// Mitad izquierda, rojo opaco; mitad derecha, azul al 50 % (premultiplicado, ARGB).
    unsafe extern "C" fn world_base(_: *mut c_void, p: *mut *mut u8) -> i32 {
        static PIXELS: OnceLock<Vec<u8>> = OnceLock::new();
        let v = PIXELS.get_or_init(|| {
            let mut v = vec![0xEE; ROW * FRAME.1];
            for y in 0..FRAME.1 {
                for x in 0..FRAME.0 {
                    let px: [u8; 4] = if x < FRAME.0 / 2 { [255, 255, 0, 0] } else { [128, 0, 0, 128] };
                    v[y * ROW + x * 4..][..4].copy_from_slice(&px);
                }
            }
            v
        });
        *p = v.as_ptr() as *mut u8;
        0
    }

    fn suites() -> &'static Vec<(&'static str, i32, Vec<usize>)> {
        static S: OnceLock<Vec<(&'static str, i32, Vec<usize>)>> = OnceLock::new();
        S.get_or_init(|| {
            let table = |n: usize, f: &[(usize, *const c_void)]| {
                let mut v = vec![unexpected as *const c_void as usize; n];
                for (i, p) in f {
                    v[*i] = *p as usize;
                }
                v
            };
            macro_rules! f {
                ($($i:literal => $f:ident),*) => { &[$(($i, $f as *const c_void)),*] };
            }
            vec![
                ("AEGP Register Suite", 6, table(12, f![0 => reg_command, 1 => reg_menu, 2 => reg_death, 8 => reg_idle])),
                ("AEGP Command Suite", 1, table(8, f![0 => unique_command, 1 => insert_command, 4 => enable_command])),
                // sin GetMainHWND (10): en macOS no se debe llamar
                ("AEGP Utility Suite", 13, table(34, f![23 => cause_idle, 28 => execute_script])),
                ("AEGP Memory Suite", 1, table(8, f![1 => free_handle, 2 => lock_handle, 3 => unlock_handle])),
                ("AEGP Item Suite", 14, table(26, f![2 => active_item, 5 => item_type, 15 => item_time])),
                ("AEGP Render Options Suite", 4, table(20, f![0 => opts_new, 2 => opts_free, 3 => opts_time, 9 => opts_type, 11 => opts_down])),
                ("AEGP Render Suite", 8, table(12, f![0 => render, 4 => checkin, 5 => receipt_world])),
                ("AEGP World Suite", 3, table(14, f![3 => world_size, 4 => world_row, 5 => world_base])),
            ]
        })
    }

    unsafe extern "C" fn acquire(name: *const c_char, version: i32, out: *mut *const c_void) -> i32 {
        let name = CStr::from_ptr(name).to_str().unwrap();
        match suites().iter().find(|(n, v, _)| *n == name && *v == version) {
            Some((_, _, t)) => {
                *out = t.as_ptr() as *const c_void;
                0
            }
            None => {
                check(&format!("el plugin pide {name} {version}, que existe"), false);
                1
            }
        }
    }
    unsafe extern "C" fn release(_: *const c_char, _: i32) -> i32 {
        0
    }

    // -----------------------------------------------------------------------------------------
    // Cargar el plugin

    fn load(path: &Path) -> CFRetained<CFBundle> {
        let url = CFURL::from_directory_path(path).expect("ruta del plugin");
        let b = CFBundle::new(None, Some(&url)).expect("el plugin no es un bundle válido");
        let (mut kind, mut creator) = (0u32, 0u32);
        unsafe { b.package_info(&mut kind, &mut creator) };
        check("el bundle es de tipo AEgx/FXTC", kind.to_be_bytes() == *b"AEgx" && creator.to_be_bytes() == *b"FXTC");
        if !check("el ejecutable se carga", unsafe { b.load_executable() }) {
            std::process::exit(1);
        }
        b
    }

    fn function(b: &CFBundle, name: &str) -> *mut c_void {
        let p = b.function_pointer_for_name(Some(&CFString::from_str(name)));
        if !check(&format!("el plugin exporta {name}"), !p.is_null()) {
            std::process::exit(1);
        }
        p
    }

    fn demo(b: &CFBundle, out: &Path) {
        let f: unsafe extern "C" fn(*const c_char) = unsafe { std::mem::transmute(function(b, "AeConsoleRenderDemo")) };
        let views = [
            ("console", "catppuccin-mocha", "console", ""),
            ("blur", "catppuccin-mocha", "console", "blur"),
            ("nord", "nord", "console", "gl"),
            ("latte", "catppuccin-latte", "console", "s"),
            ("none", "catppuccin-mocha", "console", "zzzz"),
            ("alias", "catppuccin-mocha", "alias", "blur"),
            ("shortcut", "catppuccin-mocha", "shortcut", "blur"),
            ("toast", "catppuccin-mocha", "toast", ""),
            ("toasterr", "catppuccin-mocha", "toast-err", ""),
            ("s-general", "catppuccin-mocha", "settings:gen", ""),
            ("s-appearance", "catppuccin-mocha", "settings:app", ""),
            ("s-favorites", "catppuccin-mocha", "settings:fav", ""),
            ("s-aliases", "catppuccin-mocha", "settings:ali", ""),
            ("s-shortcuts", "catppuccin-mocha", "settings:sho", ""),
            ("s-frame", "catppuccin-mocha", "settings:fra", ""),
        ];
        for (name, theme, view, query) in views {
            let png = out.join(format!("{name}.png"));
            let cmd = CString::new(format!("{} {theme} {view} {query}", png.display())).unwrap();
            unsafe { f(cmd.as_ptr()) };
            check(&format!("se dibuja la vista {name}"), std::fs::metadata(&png).is_ok_and(|m| m.len() > 1000));
        }
    }

    // -----------------------------------------------------------------------------------------
    // Manejar la aplicación desde un hilo aparte, como lo haría una persona

    fn app(mtm: MainThreadMarker) -> Retained<NSApplication> {
        NSApplication::sharedApplication(mtm)
    }

    fn panels(mtm: MainThreadMarker) -> Vec<Retained<NSWindow>> {
        app(mtm).windows().iter().filter(|w| w.isVisible() && w.class().name().to_str() == Ok("AeConsolePanel")).collect()
    }

    fn console(mtm: MainThreadMarker) -> Option<Retained<NSWindow>> {
        panels(mtm).into_iter().find(|w| !w.ignoresMouseEvents())
    }

    fn sleep(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    /// Espera a que se cumpla algo (se mira en el hilo principal).
    fn until(ms: u64, f: impl Fn(MainThreadMarker) -> bool + Send + Sync) -> bool {
        let t = Instant::now();
        loop {
            if run_on_main(&f) {
                return true;
            }
            if t.elapsed().as_millis() as u64 > ms {
                return false;
            }
            sleep(15);
        }
    }

    fn opened(ms: u64) -> bool {
        until(ms, |m| console(m).is_some_and(|w| w.isKeyWindow() && w.alphaValue() > 0.99))
    }

    fn closed(ms: u64) -> bool {
        until(ms, |m| console(m).is_none())
    }

    fn key_in(win: isize, code: u16, ch: &str, flags: NSEventModifierFlags) {
        let ch = ch.to_string();
        run_on_main(move |m| {
            let s = NSString::from_str(&ch);
            for t in [NSEventType::KeyDown, NSEventType::KeyUp] {
                let time = NSProcessInfo::processInfo().systemUptime();
                let e = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                    t, NSPoint::new(0.0, 0.0), flags, time, win, None, &s, &s, false, code,
                );
                app(m).postEvent_atStart(&e.unwrap(), false);
            }
        });
    }

    fn key(code: u16, ch: &str, flags: NSEventModifierFlags) {
        let win = run_on_main(|m| app(m).keyWindow().map(|w| w.windowNumber()).unwrap_or(0));
        key_in(win, code, ch, flags);
    }

    const NONE: NSEventModifierFlags = NSEventModifierFlags::empty();
    const RETURN: (u16, &str) = (36, "\r");
    const ESC: (u16, &str) = (53, "\u{1b}");
    const DOWN: (u16, &str) = (125, "\u{F701}");

    fn type_text(s: &str) {
        // el código da igual para las letras: se miran los caracteres (50 es la tecla `)
        for c in s.chars() {
            key(if c == ' ' { 49 } else { 50 }, &c.to_string(), NONE);
            sleep(25);
        }
        sleep(150);
    }

    fn mouse(t: NSEventType, x: f64, y: f64) {
        run_on_main(move |m| {
            let Some(w) = console(m) else { return };
            let at = NSPoint::new(x, w.frame().size.height - y);
            let time = NSProcessInfo::processInfo().systemUptime();
            let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(t, at, NONE, time, w.windowNumber(), None, 0, 1, 1.0);
            app(m).postEvent_atStart(&e.unwrap(), false);
        });
    }

    /// Lo que hay dibujado en la ventana (la imagen de su capa).
    fn snap(out: &Path, name: &str, toast: bool) {
        let png = out.join(format!("{name}.png"));
        let p = png.clone();
        let ok = run_on_main(move |m| unsafe {
            let Some(w) = panels(m).into_iter().find(|w| w.ignoresMouseEvents() == toast) else { return false };
            let Some(img) = w.contentView().and_then(|v| v.layer()).and_then(|l| l.contents()) else { return false };
            let img = &*(Retained::as_ptr(&img) as *const CGImage);
            let url = CFURL::from_file_path(&p).unwrap();
            let Some(d) = CGImageDestination::with_url(&url, &CFString::from_str("public.png"), 1, None) else { return false };
            d.add_image(img, None::<&CFDictionary>);
            d.finalize()
        });
        check(&format!("la ventana tiene dibujo ({name}.png)"), ok);
    }

    /// Pantallazo completo: sombra, esquinas y menús. Si el sistema no da permiso, no es un fallo.
    fn screen(out: &Path, name: &str) {
        let ok = std::process::Command::new("/usr/sbin/screencapture").arg("-x").arg(out.join(format!("{name}.png"))).status().is_ok_and(|s| s.success());
        say(&format!("      pantallazo {name}: {}", if ok { "hecho" } else { "no se pudo" }));
    }

    fn command(name: &str) -> bool {
        let cmd = MENU.lock().unwrap().iter().find(|(_, n)| n == name).map(|(c, _)| *c);
        let Some(cmd) = cmd else { return false };
        run_on_main(move |_| {
            let hook = HOOKS.lock().unwrap().command.iter().find(|(c, _)| *c == cmd).map(|(_, h)| *h);
            let mut handled = 0u8;
            if let Some(h) = hook {
                unsafe { h(null_mut(), null_mut(), cmd, 1, 0, &mut handled) };
            }
            handled == 1
        })
    }

    fn scripts() -> Vec<String> {
        std::mem::take(&mut *SCRIPTS.lock().unwrap())
    }

    fn home() -> PathBuf {
        std::env::home_dir().unwrap()
    }

    fn settings() -> String {
        std::fs::read_to_string(home().join("Library/Application Support/AeConsole/settings.json")).unwrap_or_default()
    }

    /// El color de un punto de una imagen: (r, g, b, a).
    fn pixel(data: &NSData, x: isize, y: isize) -> Option<(i32, [i32; 4])> {
        let rep = NSBitmapImageRep::imageRepWithData(data)?;
        let c = rep.colorAtX_y(x, y)?;
        let v = |f: f64| (f * 255.0).round() as i32;
        Some((rep.pixelsWide() as i32, [v(c.redComponent()), v(c.greenComponent()), v(c.blueComponent()), v(c.alphaComponent())]))
    }

    fn near(a: Option<(i32, [i32; 4])>, w: usize, b: [i32; 4]) -> bool {
        let ok = a.is_some_and(|(aw, a)| aw == w as i32 && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 3));
        if !ok {
            say(&format!("      color {a:?}, se esperaba {b:?}"));
        }
        ok
    }

    static IN_MENU: AtomicBool = AtomicBool::new(false);
    thread_local! {
        /// el menú abierto (solo en el hilo principal)
        static OPEN_MENU: std::cell::RefCell<Option<Retained<NSMenu>>> = const { std::cell::RefCell::new(None) };
    }

    fn scenario(out: &Path) {
        let ae = MAIN_WINDOW.load(SeqCst);
        let ctrl = NSEventModifierFlags::Control;
        let space = |f| key_in(ae, 49, " ", f);
        let focus_back = || until(1500, move |m| app(m).keyWindow().is_some_and(|w| w.windowNumber() == ae));

        say("— menú Window → AeConsole");
        let names: Vec<_> = MENU.lock().unwrap().iter().map(|(_, n)| n.clone()).collect();
        check("los comandos están en el menú", names == ["AeConsole", "AeConsole Settings..."]);
        check("el comando es del plugin", command("AeConsole"));
        if !check("la consola se abre y tiene el teclado", opened(5000)) {
            return;
        }
        sleep(200);
        snap(out, "1-abierta", false);
        screen(out, "1-pantalla");

        say("— buscar y aplicar");
        scripts();
        type_text("glow");
        snap(out, "2-glow", false);
        key(RETURN.0, RETURN.1, NONE);
        check("se cierra al aplicar", closed(1500));
        check("AE recupera el teclado", focus_back());
        sleep(400);
        let s = scripts();
        check("se aplica Glow", s.iter().any(|s| s.contains("ADBE Glo2") && s.contains("addProperty")));
        check("se abre Effect Controls", s.last().is_some_and(|s| s.contains("Open Effect Controls")));
        check("sale el aviso", run_on_main(|m| panels(m).iter().any(|w| w.ignoresMouseEvents())));
        snap(out, "3-aviso", true);
        screen(out, "3-pantalla");

        say("— atajo Ctrl+Espacio");
        space(ctrl);
        check("abre", opened(1500));
        let near_mouse = run_on_main(|m| {
            let (w, p) = (console(m).unwrap().frame(), NSEvent::mouseLocation());
            let s = NSScreen::mainScreen(m).unwrap().visibleFrame();
            // la barra queda bajo el cursor, salvo lo justo para no salirse de la pantalla
            let x = (p.x - 20.0).clamp(s.origin.x + 4.0, s.origin.x + s.size.width - w.size.width - 4.0);
            let top = (p.y + 19.0).clamp(s.origin.y + 4.0 + w.size.height, s.origin.y + s.size.height - 4.0);
            say(&format!("      ratón {p:?}, consola {w:?}"));
            (w.origin.x - x).abs() <= 2.0 && (w.origin.y + w.size.height - top).abs() <= 2.0
        });
        check("sale bajo el cursor", near_mouse);
        key(49, " ", ctrl);
        check("el mismo atajo la cierra", closed(1500));
        space(NONE);
        sleep(200);
        check("el espacio solo no la abre", run_on_main(|m| console(m).is_none()));

        say("— abrir y cerrar muy rápido");
        space(ctrl);
        until(1500, |m| console(m).is_some());
        key(ESC.0, ESC.1, NONE);
        check("se cierra", closed(1000));
        sleep(500);
        check("no vuelve a aparecer", run_on_main(|m| console(m).is_none()));
        check("AE recupera el teclado", focus_back());

        say("— clic fuera");
        space(ctrl);
        opened(1500);
        sleep(200);
        run_on_main(move |m| app(m).windowWithWindowNumber(ae).unwrap().makeKeyWindow());
        check("se cierra al perder el foco", closed(1500));

        say("— menú de un efecto");
        space(ctrl);
        opened(1500);
        type_text("curves");
        mouse(NSEventType::RightMouseDown, 120.0, 38.0 + 1.0 + 4.0 + 22.0 + 12.0);
        if check("se abre", until(2500, |_| IN_MENU.load(SeqCst))) {
            sleep(500);
            screen(out, "4-menu");
            // Apply, Apply on adjustment layer, Add to favorites
            for _ in 0..3 {
                key(DOWN.0, DOWN.1, NONE);
                sleep(80);
            }
            key(RETURN.0, RETURN.1, NONE);
            if !check("se elige con el teclado", until(2000, |_| !IN_MENU.load(SeqCst))) {
                run_on_main(|_| OPEN_MENU.with_borrow(|m| m.as_ref().map(|m| m.cancelTracking())).is_some());
                until(1500, |_| !IN_MENU.load(SeqCst));
            }
            sleep(300);
            check("Curves queda en favoritos", settings().contains("effect:ADBE CurvesCustom"));
            check("la consola sigue abierta y con el teclado", opened(500));
            snap(out, "5-favorito", false);
        }
        key(ESC.0, ESC.1, NONE);
        closed(1500);

        say("— clic en un efecto");
        space(ctrl);
        opened(1500);
        type_text("fractal");
        scripts();
        mouse(NSEventType::LeftMouseDown, 120.0, 38.0 + 1.0 + 4.0 + 22.0 + 12.0);
        mouse(NSEventType::LeftMouseUp, 120.0, 38.0 + 1.0 + 4.0 + 22.0 + 12.0);
        check("se cierra", closed(1500));
        check("se aplica", until(1500, |_| SCRIPTS.lock().unwrap().iter().any(|s| s.contains("ADBE Fractal Noise") && s.contains("addProperty"))));

        say("— frame al portapapeles y a PNG");
        space(ctrl);
        opened(1500);
        type_text("copy frame");
        key(RETURN.0, RETURN.1, NONE);
        let copied = until(4000, |_| unsafe { NSPasteboard::generalPasteboard().dataForType(NSPasteboardTypePNG).is_some() });
        if check("hay una imagen en el portapapeles", copied) {
            sleep(100);
            run_on_main(|_| unsafe {
                let pb = NSPasteboard::generalPasteboard();
                let png = pb.dataForType(NSPasteboardTypePNG).unwrap();
                check("PNG: rojo opaco a la izquierda", near(pixel(&png, 10, 10), FRAME.0, [255, 0, 0, 255]));
                check("PNG: azul medio transparente a la derecha", near(pixel(&png, 100, 10), FRAME.0, [0, 0, 255, 128]));
                match pb.dataForType(NSPasteboardTypeTIFF) {
                    Some(t) => check("TIFF: sobre el fondo de la comp", near(pixel(&t, 100, 10), FRAME.0, [0, 0, 128, 255])),
                    None => check("también hay TIFF", false),
                };
            });
        }
        closed(1500);
        space(ctrl);
        opened(1500);
        type_text("frame as png");
        key(RETURN.0, RETURN.1, NONE);
        let png = home().join("Pictures/AeConsole/Main Comp_00012.png");
        check("se guarda el PNG", until(4000, |_| png.metadata().is_ok_and(|m| m.len() > 100)));
        sleep(100);
        let d = std::fs::read(&png).unwrap_or_default();
        check("el PNG guardado es el frame", run_on_main(move |_| near(pixel(&NSData::with_bytes(&d), 100, 10), FRAME.0, [0, 0, 255, 128])));

        say("— diálogo de guardar");
        closed(1500);
        space(ctrl);
        opened(1500);
        type_text("export frame as…");
        snap(out, "6-guardar-como", false);
        key(RETURN.0, RETURN.1, NONE);
        if check("se abre el diálogo del sistema", until(8000, |m| app(m).modalWindow().is_some())) {
            sleep(700);
            screen(out, "6-dialogo");
            let modal = run_on_main(|m| app(m).modalWindow().unwrap().windowNumber());
            key_in(modal, 49, " ", ctrl);
            sleep(400);
            check("con el diálogo abierto el atajo no hace nada", run_on_main(|m| console(m).is_none()));
            run_on_main(|m| app(m).abortModal());
            check("se cierra", until(4000, |m| app(m).modalWindow().is_none()));
        }

        say("— ajustes");
        check("el comando es del plugin", command("AeConsole Settings..."));
        check("se abren", opened(3000));
        sleep(400);
        let centered = run_on_main(move |m| {
            let (w, o) = (console(m).unwrap().frame(), app(m).windowWithWindowNumber(ae).unwrap().frame());
            say(&format!("      ajustes {w:?}, AE {o:?}"));
            let mid = |r: NSRect| (r.origin.x + r.size.width / 2.0, r.origin.y + r.size.height / 2.0);
            (w.size.width, w.size.height) == (600.0, 520.0) && (mid(w).0 - mid(o).0).abs() <= 2.0 && (mid(w).1 - mid(o).1).abs() <= 2.0
        });
        check("centrados sobre la ventana de AE", centered);
        snap(out, "7-ajustes", false);
        screen(out, "7-pantalla");
        key(ESC.0, ESC.1, NONE);
        sleep(400);
        key(ESC.0, ESC.1, NONE);
        check("Esc vuelve y cierra", closed(1500));
        check("AE recupera el teclado", focus_back());
    }

    pub fn main() {
        T0.get_or_init(Instant::now);
        let args: Vec<String> = std::env::args().collect();
        let [_, plugin, mode, out] = &args[..] else {
            eprintln!("uso: aeconsole-host <AeConsole.plugin> demo|test <carpeta>");
            std::process::exit(2);
        };
        let out = std::path::absolute(out).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        // nada debe tardar tanto: si se bloquea, que se sepa
        std::thread::spawn(|| {
            sleep(150_000);
            say("FALLA tiempo agotado (¿el hilo principal está bloqueado?)");
            std::process::exit(3);
        });
        let mtm = MainThreadMarker::new().unwrap();
        say(&format!("macOS {}, {}", NSProcessInfo::processInfo().operatingSystemVersionString(), std::env::consts::ARCH));
        let bundle = load(Path::new(plugin));
        if mode == "demo" {
            demo(&bundle, &out);
        } else {
            test(&bundle, mtm, out);
        }
        let n = FAILED.load(SeqCst);
        say(&if n == 0 { "todo bien".to_string() } else { format!("{n} fallos") });
        std::process::exit((n > 0) as i32);
    }

    fn test(bundle: &CFBundle, mtm: MainThreadMarker, out: PathBuf) {
        let app = app(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.finishLaunching();

        type Entry = unsafe extern "C" fn(*const c_void, i32, i32, i32, *mut *mut c_void) -> i32;
        let entry: Entry = unsafe { std::mem::transmute(function(bundle, "EntryPointFunc")) };
        // la tabla de verdad tiene más funciones; el plugin solo usa las dos primeras
        let basic: &'static [usize; 8] = Box::leak(Box::new([acquire as *const c_void as usize, release as *const c_void as usize, 0, 0, 0, 0, 0, 0]));
        let mut refcon = null_mut();
        check("EntryPointFunc devuelve 0", unsafe { entry(basic.as_ptr() as *const c_void, 119, 0, 7, &mut refcon) } == 0);
        let (idle, death, menu) = {
            let h = HOOKS.lock().unwrap();
            (h.idle, h.death, h.menu)
        };
        let (Some(idle), Some(death), Some(menu)) = (idle, death, menu) else {
            check("el plugin se registra", false);
            return;
        };
        check("el plugin se registra", true);
        unsafe { menu(null_mut(), null_mut(), 0) };

        let frame = NSRect::new(NSPoint::new(60.0, 60.0), NSSize::new(900.0, 640.0));
        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Resizable;
        let win = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), frame, style, NSBackingStoreType::Buffered, false) };
        unsafe { win.setReleasedWhenClosed(false) };
        win.setTitle(&NSString::from_str("Adobe After Effects (de mentira)"));
        win.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(0.12, 0.12, 0.13, 1.0)));
        win.makeKeyAndOrderFront(None);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        MAIN_WINDOW.store(win.windowNumber(), SeqCst);

        let watch = |name: &NSNotificationName, v: bool| unsafe {
            let b = block2::RcBlock::new(move |n: NonNull<NSNotification>| {
                let menu = n.as_ref().object().and_then(|o| o.downcast::<NSMenu>().ok());
                OPEN_MENU.set(menu.filter(|_| v));
                IN_MENU.store(v, SeqCst);
            });
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(name), None, None, &b)
        };
        let _w = unsafe { [watch(NSMenuDidBeginTrackingNotification, true), watch(NSMenuDidEndTrackingNotification, false)] };

        let script = std::thread::spawn(move || {
            sleep(500);
            let r = std::panic::catch_unwind(|| scenario(&out));
            check("el recorrido llega al final", r.is_ok());
            DONE.store(true, SeqCst);
        });
        while !DONE.load(SeqCst) {
            autoreleasepool(|_| {
                let t = NSDate::dateWithTimeIntervalSinceNow(0.02);
                if let Some(e) = app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&t), unsafe { NSDefaultRunLoopMode }, true) {
                    app.sendEvent(&e);
                    app.updateWindows();
                }
                let mut max = 1000;
                unsafe { idle(null_mut(), null_mut(), &mut max) };
            });
        }
        let _ = script.join();
        check("el plugin se cierra sin error", unsafe { death(null_mut(), null_mut()) } == 0);
        check("no deja ventanas", panels(mtm).is_empty());
    }
}
