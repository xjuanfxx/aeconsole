#!/bin/bash
# Con dist/AeConsole.plugin ya armado, hace dist/AeConsole.pkg (instalador) y dist/AeConsole-macOS.zip.
#   SIGN_PKG:       certificado "Developer ID Installer: …" (opcional)
#   NOTARY_PROFILE: perfil guardado con `xcrun notarytool store-credentials` (opcional)
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
plugin=dist/AeConsole.plugin
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# ---- instalador: deja el plugin en Application Support y postinstall lo copia a cada After Effects
root="$work/root"
base="$root/Library/Application Support/AeConsole"
mkdir -p "$base" "$work/resources"
ditto "$plugin" "$base/AeConsole.plugin"
install -m 755 "macos/Uninstall AeConsole.command" "$base/"

cat > "$work/component.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<array>
	<dict>
		<key>RootRelativeBundlePath</key><string>Library/Application Support/AeConsole/AeConsole.plugin</string>
		<key>BundleIsRelocatable</key><false/>
		<key>BundleIsVersionChecked</key><false/>
		<key>BundleHasStrictIdentifier</key><true/>
		<key>BundleOverwriteAction</key><string>upgrade</string>
	</dict>
</array>
</plist>
PLIST
chmod 755 macos/pkg/scripts/postinstall
pkgbuild --root "$root" --component-plist "$work/component.plist" --scripts macos/pkg/scripts \
  --identifier com.xjuanfx.aeconsole --version "$version" --ownership recommended "$work/component.pkg"

cp macos/pkg/welcome.html macos/pkg/conclusion.html "$work/resources/"
sips -Z 132 setup/assets/icon-1024.png --out "$work/resources/icon.png" >/dev/null
sed "s/@VERSION@/$version/g" macos/pkg/distribution.xml > "$work/distribution.xml"
sign=()
[ -n "${SIGN_PKG:-}" ] && sign=(--sign "$SIGN_PKG" --timestamp)
rm -f dist/AeConsole.pkg dist/AeConsole-macOS.zip
productbuild --distribution "$work/distribution.xml" --resources "$work/resources" --package-path "$work" ${sign[@]+"${sign[@]}"} dist/AeConsole.pkg

if [ -n "${NOTARY_PROFILE:-}" ]; then
  xcrun notarytool submit dist/AeConsole.pkg --keychain-profile "$NOTARY_PROFILE" --wait
  xcrun stapler staple dist/AeConsole.pkg
fi

# ---- zip para instalar a mano
zip="$work/AeConsole $version"
mkdir "$zip"
ditto "$plugin" "$zip/AeConsole.plugin"
install -m 755 "macos/Uninstall AeConsole.command" "$zip/"
cp "macos/pkg/Read me.txt" "$zip/"
ditto -c -k --keepParent "$zip" dist/AeConsole-macOS.zip
ls -lh dist/*.pkg dist/*.zip
