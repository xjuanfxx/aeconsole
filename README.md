<p align="center">
  <img src="docs/img/banner.webp" alt="AeConsole: type a few letters and apply any effect in After Effects" width="100%">
</p>

<p align="center">
  <a href="../../releases/latest/download/AeConsole-Setup.exe"><b>Download for Windows</b></a> ·
  <a href="../../releases/latest/download/AeConsole.pkg"><b>Download for macOS</b></a> (experimental) ·
  <a href="../../releases">All releases</a> ·
  <a href="#building">Build it</a>
</p>

AeConsole is a search bar for After Effects. Press **Ctrl + Space**, type a few
letters and press **Enter**: the effect, preset or menu command is applied to the
selected layers, without a trip through the menus. It is a modern replacement for
FXConsole, native on Windows and macOS.

## What it does

<table>
  <tr>
    <td width="50%"><img src="docs/img/search.webp" alt="Searching blur shows effects and presets, with the logo of each vendor"></td>
    <td width="50%"><img src="docs/img/keys.webp" alt="Giving Gaussian Blur the alias gb and the shortcut Ctrl+Alt+B"></td>
  </tr>
  <tr>
    <td valign="top"><b>Finds everything.</b> Installed effects, animation presets and menu commands, with a search that forgives what you leave out. Third-party effects show who makes them.</td>
    <td valign="top"><b>Learns your names.</b> Give an effect an alias (<code>gb</code>), its own shortcut, or a star to keep it on top.</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/img/frame.webp" alt="Frame export settings: PNG, JPG or copy, at the comp's resolution or full"></td>
    <td width="50%"><img src="docs/img/themes.webp" alt="Appearance settings with a grid of themes"></td>
  </tr>
  <tr>
    <td valign="top"><b>Exports the frame.</b> The camera saves the current frame as PNG or JPG, or copies it, at the comp's resolution or Full.</td>
    <td valign="top"><b>Matches your setup.</b> Twelve themes, plus one that follows your AeTint palette live. Settings open inside the console.</td>
  </tr>
</table>

It also applies on a new adjustment layer (**Shift + Enter**), and brings Effect
Controls to the front with the new effect selected, ready to tweak. You can turn
that off in Settings > General.

<p align="center">
  <img src="docs/img/palettes.webp" alt="The console in eight of its themes" width="100%">
</p>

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

## Install

### Windows

<p align="center">
  <img src="docs/img/setup.webp" alt="The setup installing AeConsole in three versions of After Effects" width="620">
</p>

1. Download [`AeConsole-Setup.exe`](../../releases/latest/download/AeConsole-Setup.exe).
2. Close After Effects and run it.
3. Choose the versions of After Effects you want, and press **Install**.

If you have FXConsole, the setup can set it aside; uninstalling AeConsole brings
it back. To update or uninstall, run the setup again.

### macOS

[Releases](../../releases) has two files for macOS, with the same plugin inside.
**You only need one, and for most people it's the first:**

| File | What it is |
| --- | --- |
| `AeConsole.pkg` | The installer. It puts the plugin into every After Effects version in the Applications folder |
| `AeConsole-macOS.zip` | The plugin on its own, to copy it by hand: if the installer doesn't work, or to install it in just one version. Follow the `Read me.txt` inside |

Download `AeConsole.pkg`, quit After Effects and open it.

- The installer is not notarized by Apple, so macOS blocks it the first time.
  Close the warning, go to System Settings > Privacy & Security, scroll down to
  Security and click **Open Anyway**.
- If Control + Space changes your keyboard language instead of opening the
  console, turn off "Select the previous input source" in System Settings >
  Keyboard > Keyboard Shortcuts > Input Sources, or pick another shortcut in
  Window > AeConsole Settings.
- To uninstall, open `Uninstall AeConsole.command` in
  `/Library/Application Support/AeConsole` (it is also in the zip).

## Compatibility

| | Status |
| --- | --- |
| Windows | Tested with After Effects 2024–2027 |
| macOS 11 or later, Intel and Apple Silicon | **Experimental** |

The macOS version is tested automatically on real Macs, but with a program that
stands in for After Effects, and we don't know yet if After Effects 25.2 and later
accepts its signature. If you try it, please [open an issue](../../issues) with
your After Effects version and how it went.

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

1. Bump `version` in `Cargo.toml`, `setup/Cargo.toml` and `macos/host/Cargo.toml`,
   build so that their `Cargo.lock` files follow, and commit.
2. Tag and push, with the new version: `git tag vX.Y.Z` then
   `git push origin main vX.Y.Z`.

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

### Logo and images

The logo is a keyframe with the console's prompt cut out of it. It lives in
`docs/brand`, and `setup/src/mark.rs` draws it in the setup. The images of this page
come from the plugin and the setup themselves, with demo data: see
`tools/make_art.py`. To see the setup without installing anything, build it with
`SETUP_PREVIEW=1`.

## Author

AeConsole is made by [xjuanfxx](https://github.com/xjuanfxx). It is not affiliated
with Adobe or Video Copilot, and the names and logos of other products belong to
their owners.

## Fonts

Inter, Archivo and JetBrains Mono, under the SIL Open Font License (see
`fonts\*-OFL.txt`).
