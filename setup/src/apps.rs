//! AeConsole en Configuración > Aplicaciones de Windows: la entrada del registro y la copia del
//! setup que usan sus botones Modificar y Desinstalar.

use std::fs;
use std::path::{Path, PathBuf};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};
use windows::Win32::System::Registry::*;

const SETUP: &str = "AeConsole-Setup.exe";

/// Dónde se registra. Las pruebas usan otra clave y otra carpeta.
#[derive(Clone)]
pub struct Site {
    root: isize,
    key: String,
    folder: PathBuf,
}

fn check(e: WIN32_ERROR) -> Result<(), String> {
    if e == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(windows::core::Error::from(e.to_hresult()).message())
    }
}

impl Site {
    /// Para todos los usuarios, como el plugin.
    pub fn machine(program_files: &Path) -> Site {
        Site::new(HKEY_LOCAL_MACHINE, r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AeConsole", program_files.join("AeConsole"))
    }

    pub fn new(root: HKEY, key: &str, folder: PathBuf) -> Site {
        Site { root: root.0 as isize, key: key.into(), folder }
    }

    fn root(&self) -> HKEY {
        HKEY(self.root as _)
    }

    pub fn copy(&self) -> PathBuf {
        self.folder.join(SETUP)
    }

    pub fn exists(&self) -> bool {
        unsafe { RegGetValueW(self.root(), &HSTRING::from(&self.key), w!("UninstallString"), RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
    }

    /// Guarda una copia de `setup` y crea la entrada, o la actualiza. `extra`: lo que ocupa el plugin.
    pub fn register(&self, setup: &Path, version: &str, extra: u64) -> Result<(), String> {
        let copy = self.copy();
        let same = matches!((setup.canonicalize(), copy.canonicalize()), (Ok(a), Ok(b)) if a == b);
        if !same {
            fs::create_dir_all(&self.folder).and_then(|_| fs::copy(setup, &copy)).map_err(|e| e.to_string())?;
        }
        let size = (fs::metadata(&copy).map(|m| m.len()).unwrap_or(0) + extra) / 1024;
        let path = copy.display().to_string();
        unsafe {
            let mut key = HKEY::default();
            check(RegCreateKeyExW(self.root(), &HSTRING::from(&self.key), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None))?;
            let mut all = Ok(());
            for (name, value) in [
                ("DisplayName", "AeConsole for After Effects".to_string()),
                ("DisplayVersion", version.to_string()),
                ("DisplayIcon", path.clone()),
                ("Publisher", "xjuanfxx".into()),
                ("URLInfoAbout", super::REPO.into()),
                ("InstallLocation", self.folder.display().to_string()),
                ("ModifyPath", format!("\"{path}\"")),
                ("UninstallString", format!("\"{path}\" --uninstall")),
                ("QuietUninstallString", format!("\"{path}\" --uninstall --silent")),
            ] {
                let bytes: Vec<u8> = value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
                all = all.and(check(RegSetValueExW(key, &HSTRING::from(name), None, REG_SZ, Some(&bytes))));
            }
            for (name, value) in [("EstimatedSize", size as u32), ("NoRepair", 1)] {
                all = all.and(check(RegSetValueExW(key, &HSTRING::from(name), None, REG_DWORD, Some(&value.to_le_bytes()))));
            }
            let _ = RegCloseKey(key);
            all
        }
    }

    /// Quita la entrada y la copia, aunque sea la que está abierta.
    pub fn unregister(&self) -> Result<(), String> {
        let gone = unsafe { RegDeleteTreeW(self.root(), &HSTRING::from(&self.key)) };
        if gone != ERROR_FILE_NOT_FOUND {
            check(gone)?;
        }
        let copy = self.copy();
        if copy.exists() && fs::remove_file(&copy).is_err() {
            // un programa abierto no se puede borrar, pero sí mover; Windows lo borra al reiniciar
            let away = std::env::temp_dir().join(format!("AeConsole-Setup-{}.old", std::process::id()));
            let left = if fs::rename(&copy, &away).is_ok() { away } else { copy };
            unsafe {
                let _ = MoveFileExW(&HSTRING::from(left.as_path()), PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT);
            }
        }
        // solo si quedó vacía
        let _ = fs::remove_dir(&self.folder);
        Ok(())
    }
}
