#!/bin/bash
# Arma dist/AeConsole.plugin para Intel y Apple Silicon a la vez.
#   SIGN_APP: certificado "Developer ID Application: …"; sin él se firma sin certificado (ad-hoc),
#             que es lo mínimo para que macOS deje cargar el plugin.
set -euo pipefail
cd "$(dirname "$0")/.."

export MACOSX_DEPLOYMENT_TARGET=11.0
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
target=${CARGO_TARGET_DIR:-target}
arm=aarch64-apple-darwin
intel=x86_64-apple-darwin

cargo build --release --locked --target $arm --target $intel

plugin=dist/AeConsole.plugin
rm -rf "$plugin"
mkdir -p "$plugin/Contents/MacOS" "$plugin/Contents/Resources"
lipo -create "$target/$arm/release/libaeconsole.dylib" "$target/$intel/release/libaeconsole.dylib" -output "$plugin/Contents/MacOS/AeConsole"
install_name_tool -id "@loader_path/AeConsole" "$plugin/Contents/MacOS/AeConsole"

# la "tarjeta" que lee After Effects (la escribe build.rs)
# (cada versión de Cargo la deja en una carpeta distinta; la más nueva es la buena)
rsrc=$(find "$target/$arm/release" -name AeConsole.rsrc -exec ls -t {} + | head -1)
cp "$rsrc" "$plugin/Contents/Resources/AeConsole.rsrc"

if [ -d vendors ]; then
  mkdir "$plugin/Contents/Resources/vendors"
  find vendors -maxdepth 1 -type f ! -name 'pendiente-*' -exec cp {} "$plugin/Contents/Resources/vendors/" \;
fi

printf 'AEgxFXTC' > "$plugin/Contents/PkgInfo"
cat > "$plugin/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key><string>en</string>
	<key>CFBundleExecutable</key><string>AeConsole</string>
	<key>CFBundleIdentifier</key><string>com.xjuanfx.aeconsole</string>
	<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
	<key>CFBundleName</key><string>AeConsole</string>
	<key>CFBundlePackageType</key><string>AEgx</string>
	<key>CFBundleSignature</key><string>FXTC</string>
	<key>CFBundleShortVersionString</key><string>$version</string>
	<key>CFBundleVersion</key><string>$version</string>
	<key>CFBundleSupportedPlatforms</key><array><string>MacOSX</string></array>
	<key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
	<key>LSRequiresCarbon</key><true/>
</dict>
</plist>
PLIST
plutil -lint -s "$plugin/Contents/Info.plist"

if [ -n "${SIGN_APP:-}" ]; then
  codesign --force --options runtime --timestamp --sign "$SIGN_APP" "$plugin"
else
  codesign --force --sign - "$plugin"
fi
codesign --verify --strict "$plugin"
echo "$plugin $version: $(lipo -archs "$plugin/Contents/MacOS/AeConsole")"
