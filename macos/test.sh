#!/bin/bash
# Prueba el instalador y el plugin en un Mac sin After Effects (para GitHub Actions: instala y borra
# cosas en /Applications). Uso: test.sh <carpeta con los artefactos> <carpeta de salida> <arm64|x86_64>
set -uo pipefail
cd "$(dirname "$0")/.."
in=$1 out=$2 arch=$3
[ -n "${CI:-}" ] || { echo "Solo para GitHub Actions."; exit 2; }
mkdir -p "$out"
out=$(cd "$out" && pwd)
pkg="$in/AeConsole-macOS/AeConsole.pkg"
ae="/Applications/Adobe After Effects 2026"
plugin="$ae/Plug-ins/AeConsole.plugin"
fail=0
check() { # check <qué> <comando…>
  local what=$1; shift
  if "$@" >"$out/last.txt" 2>&1; then echo "  ok   $what"; else echo "FALLA  $what"; cat "$out/last.txt"; fail=1; fi
}
not() { ! "$@"; }
echo "== $(sw_vers -productVersion) $(uname -m)"
check "este Mac es $arch" [ "$(uname -m)" = "$arch" ]

echo "== instalador"
check "sin After Effects no se instala" not sudo installer -pkg "$pkg" -target /

app="$ae/Adobe After Effects 2026.app/Contents"
mkdir -p "$app/MacOS" "$ae/Plug-ins" "$ae/Presets/Transitions"
echo preset > "$ae/Presets/Transitions/Test Wipe.ffx"
install -m 755 "$in/test-host/aeconsole-host" "$app/MacOS/After Effects"
cat > "$app/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>After Effects</string>
<key>CFBundleIdentifier</key><string>com.xjuanfx.aeconsole.host</string>
<key>CFBundleName</key><string>After Effects</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>26.5</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
check "se instala" sudo installer -pkg "$pkg" -target /
check "se puede instalar encima" sudo installer -pkg "$pkg" -target /
check "el plugin está en After Effects" [ -x "$plugin/Contents/MacOS/AeConsole" ]
check "la firma sigue siendo válida" codesign --verify --strict --verbose=2 "$plugin"
check "lo puede leer cualquiera" [ "$(stat -f %Lp "$plugin/Contents/Info.plist")" = 644 ]
check "no quedan restos" [ -z "$(find "$ae/Plug-ins" -maxdepth 1 -name '.AeConsole*')" ]

# ajustes y fotos aparte de los del usuario
export HOME="$RUNNER_TEMP/home"
mkdir -p "$HOME"
host="$app/MacOS/After Effects"

echo "== vistas"
"$host" "$plugin" demo "$out/vistas" || fail=1
echo "== consola"
"$host" "$plugin" test "$out/consola" || fail=1
echo "== registro del plugin"
cat "$HOME/Library/Application Support/AeConsole/aeconsole.log"
for r in ~runner/Library/Logs/DiagnosticReports/*.ips; do [ -e "$r" ] && cp "$r" "$out/"; done

echo "== desinstalar"
check "se desinstala" bash "macos/Uninstall AeConsole.command"
check "no queda el plugin" [ ! -e "$plugin" ]
check "no queda la copia" [ ! -e "/Library/Application Support/AeConsole" ]
rm -f "$out/last.txt"
exit $fail
