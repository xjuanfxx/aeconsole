# AeConsole

A fast, keyboard-first search console for After Effects on Windows and macOS: a
modern replacement for FXConsole. Press the hotkey, type, and apply effects, presets
and menu commands to the selected layers.

- Fuzzy search over every installed effect, animation preset and command
- Apply to the selected layers, or on a new adjustment layer (Shift+Enter)
- Effect Controls comes to the front with the new effect selected, ready to tweak
  (can be turned off in Settings > General)
- Favorites (Ctrl+F), aliases (Ctrl+Enter) and per-item shortcuts (Ctrl+K)
- Quick frame export: PNG, JPG or clipboard, at the comp's resolution or Full
- Themes (Catppuccin Mocha by default) and vendor badges per effect
- Settings inside the console, no extra windows

The interface is native on both systems (Direct2D on Windows; CoreGraphics and
AppKit on macOS 11 or later, Intel and Apple Silicon). The Windows version is
tested with After Effects 2024–2027. **The macOS version is new**: it is tested
automatically on real Macs, but with a program that stands in for After Effects.
If you try it, please [open an issue](../../issues) with how it went.

## Install

### Windows

Download `AeConsole-Setup.exe` from [Releases](../../releases), close After
Effects and run it. It installs `AeConsole.aex` into every After Effects version
it finds and can move FXConsole aside (and restore it when uninstalling).

### macOS

Download `AeConsole.pkg` from [Releases](../../releases), quit After Effects and
open it. It installs the plugin into every After Effects version in the
Applications folder.

- The installer is not notarized by Apple, so macOS blocks it the first time.
  Close the warning, go to System Settings > Privacy & Security, scroll down to
  Security and click **Open Anyway**.
- If Control + Space changes your keyboard language instead of opening the
  console, turn off "Select the previous input source" in System Settings >
  Keyboard > Keyboard Shortcuts > Input Sources, or pick another shortcut in
  Window > AeConsole Settings.
- To uninstall, open `Uninstall AeConsole.command` in
  `/Library/Application Support/AeConsole`.

`AeConsole-macOS.zip` has the plugin on its own, with instructions to copy it by
hand.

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

Ctrl+Space opens the console on both systems. On macOS, the rest use Cmd instead
of Ctrl.

## Building

Requirements: Rust (stable). The After Effects SDK is not needed: the few AEGP
suites used are declared in `src/ae.rs`. What depends on the system lives in
`src/plat`, `src/menu` and `src/gfx.rs` / `src/gfx_mac.rs`; everything else is
shared.

### Windows

With the MSVC toolchain:

```powershell
cargo build --release
```

That builds `target\release\aeconsole.dll`; copy it to `dist\AeConsole.aex`
(or straight into `Support Files\Plug-ins` of After Effects). Then the setup,
which embeds `dist\AeConsole.aex`:

```powershell
cargo build --release --manifest-path setup\Cargo.toml
```

### macOS

With the Xcode command line tools and both Rust targets
(`rustup target add aarch64-apple-darwin x86_64-apple-darwin`):

```sh
macos/bundle.sh   # dist/AeConsole.plugin, universal and signed
macos/pkg.sh      # dist/AeConsole.pkg and dist/AeConsole-macOS.zip
```

`macos/host` is the stand-in for After Effects used by the tests
(`macos/test.sh`): it loads the plugin, answers its SDK calls and drives the
console with real key presses and clicks.

### Vendor logos

Vendor logos are not included in this repository (they belong to their
owners). Put your own `.png`, `.mono.png` (white silhouette, tinted by the
theme) or `.svg` files in `vendors\` before building the setup, named after the
vendor slug in `src\vendor.rs` (e.g. `redgiant.png`), or drop them in
`%APPDATA%\AeConsole\vendors` (`~/Library/Application Support/AeConsole/vendors` on
macOS). Without them, effects show a lettered badge.

## Releasing

Releases are built by GitHub Actions (`.github/workflows/release.yml`):

1. Bump `version` in both `Cargo.toml` and `setup/Cargo.toml`, and commit.
2. Tag and push: `git tag v0.2.0` then `git push origin main v0.2.0`.

The workflow builds both versions, installs and tests the macOS one on an Intel
and an Apple Silicon Mac, and publishes the release with `AeConsole-Setup.exe`,
`AeConsole.pkg` and `AeConsole-macOS.zip`. Running it by hand from the Actions
tab only builds and tests, and leaves the installers as artifacts to try first.

With an Apple Developer account, the workflow can also sign and notarize the
macOS installer, so "Open Anyway" is no longer needed: add the secrets listed at
the top of the workflow file.

The installers' vendor logos come from the draft release `logos` (`vendors.zip`),
which only the repository's maintainers can see. To update them, zip the files
from `vendors\` and run `gh release upload logos vendors.zip --clobber`.

## Fonts

Inter, Archivo and JetBrains Mono, under the SIL Open Font License (see
`fonts\*-OFL.txt`).
