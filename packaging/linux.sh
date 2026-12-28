#!/usr/bin/env bash
# Richtet WyrmLink für den eigenen Benutzer ein: Programm, Startmenü und Symbol.
# Liegt dem fertigen Paket als einrichten.sh bei.
set -euo pipefail
cd "$(dirname "$0")"
data=${XDG_DATA_HOME:-$HOME/.local/share}
bin=$HOME/.local/bin/wyrmlink
install -Dm755 wyrmlink "$bin"
# Das Hilfsprogramm muss neben der App liegen.
install -Dm755 wyrmlink-dienst "$HOME/.local/bin/wyrmlink-dienst"
install -Dm644 icon.png "$data/icons/hicolor/512x512/apps/wyrmlink.png"
install -d "$data/applications"
# Unter Wayland findet das Dock das Symbol nur über diese Datei.
sed "s|^Exec=.*|Exec=\"$bin\"|" wyrmlink.desktop > "$data/applications/wyrmlink.desktop"
if command -v update-desktop-database > /dev/null; then
    update-desktop-database -q "$data/applications"
fi
if command -v kbuildsycoca6 > /dev/null; then kbuildsycoca6 > /dev/null 2>&1 || true; fi
echo "Eingerichtet: $bin"
