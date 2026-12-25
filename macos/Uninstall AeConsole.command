#!/bin/bash
# Removes AeConsole from every After Effects version. Your settings are kept.
found=()
for f in "/Applications/Adobe After Effects"*/Plug-ins/AeConsole.plugin "/Library/Application Support/AeConsole"; do
  [ -e "$f" ] && found+=("$f")
done
if [ ${#found[@]} -eq 0 ]; then
  echo "AeConsole is not installed."
  exit 0
fi
echo "This will remove:"
printf '  %s\n' "${found[@]}"
echo "Quit After Effects first. macOS will ask for your password."
sudo rm -rf "${found[@]}" || exit 1
sudo pkgutil --forget com.xjuanfx.aeconsole >/dev/null 2>&1
echo "Done. Your settings are still in ~/Library/Application Support/AeConsole."
