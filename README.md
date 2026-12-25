# AeConsole

A fast, keyboard-first search console for After Effects on Windows: a modern
replacement for FXConsole. Press the hotkey, type, and apply effects, presets
and menu commands to the selected layers.

- Fuzzy search over every installed effect, animation preset and command
- Apply to the selected layers, or on a new adjustment layer (Shift+Enter)
- Effect Controls comes to the front with the new effect selected, ready to tweak
  (can be turned off in Settings > General)
- Favorites (Ctrl+F), aliases (Ctrl+Enter) and per-item shortcuts (Ctrl+K)
- Quick frame export: PNG, JPG or clipboard, at the comp's resolution or Full
- Themes (Catppuccin Mocha by default) and vendor badges per effect
- Settings inside the console, no extra windows

Windows only (Direct2D/DirectWrite UI). Tested with After Effects 2024–2027.

## Install

Download `AeConsole-Setup.exe` from [Releases](../../releases), close After
Effects and run it. It installs `AeConsole.aex` into every After Effects version
it finds and can move FXConsole aside (and restore it when uninstalling).

## Shortcuts

| Key | Action |
| --- | --- |
| Enter | Apply |
| Shift+Enter | Apply on an adjustment layer |
| Ctrl+F | Add / remove favorite |
| Ctrl+Enter | Add alias |
| Ctrl+K | Assign shortcut |
| Ctrl+, | Settings |
| Esc | Close |

## Building

Requirements: Rust (stable, MSVC toolchain). The After Effects SDK is not
needed: the few AEGP suites used are declared in `src/ae.rs`.

```powershell
cargo build --release
```

That builds `target\release\aeconsole.dll`; copy it to `dist\AeConsole.aex`
(or straight into `Support Files\Plug-ins` of After Effects). Then the setup,
which embeds `dist\AeConsole.aex`:

```powershell
cargo build --release --manifest-path setup\Cargo.toml
```

### Vendor logos

Vendor logos are not included in this repository (they belong to their
owners). Put your own `.png`, `.mono.png` (white silhouette, tinted by the
theme) or `.svg` files in `vendors\` before building the setup, named after the
vendor slug in `src\vendor.rs` (e.g. `redgiant.png`), or drop them in
`%APPDATA%\AeConsole\vendors`. Without them, effects show a lettered badge.

## Releasing

Releases are built by GitHub Actions (`.github/workflows/release.yml`):

1. Bump `version` in both `Cargo.toml` and `setup/Cargo.toml`, and commit.
2. Tag and push: `git tag v0.2.0` then `git push origin main v0.2.0`.

The workflow builds the plugin and the setup and publishes the release with
`AeConsole-Setup.exe`. Running it by hand from the Actions tab only builds, and
leaves the setup as an artifact to try first.

The setup's vendor logos come from the draft release `logos` (`vendors.zip`),
which only the repository's maintainers can see. To update them, zip the files
from `vendors\` and run `gh release upload logos vendors.zip --clobber`.

## Fonts

Inter, Archivo and JetBrains Mono, under the SIL Open Font License (see
`fonts\*-OFL.txt`).
