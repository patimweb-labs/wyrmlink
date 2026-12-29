#!/bin/bash
# Aufruf: macos.sh Apple|Intel, nach cargo build --release.
set -euo pipefail
cd "$(dirname "$0")/.."
app=dist/WyrmLink.app
icons=target/WyrmLink.iconset
mkdir -p "$app/Contents/"{MacOS,Resources} "$icons"
cp target/release/wyrmlink target/release/wyrmlink-dienst "$app/Contents/MacOS/"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" crates/desktop/assets/icon.png --out "$icons/icon_${size}x${size}.png" > /dev/null
    sips -z "$((size * 2))" "$((size * 2))" crates/desktop/assets/icon.png --out "$icons/icon_${size}x${size}@2x.png" > /dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/WyrmLink.icns"
cp packaging/Info.plist "$app/Contents/"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
version=${version%%-*}
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $version" -c "Set :CFBundleVersion $version" "$app/Contents/Info.plist"
codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"
ditto -c -k --keepParent "$app" "dist/WyrmLink-macOS-$1.zip"
# Zum Installieren: ein Fenster mit der App und dem Ordner Programme.
stage=target/dmg
rm -rf "$stage"
mkdir -p "$stage"
mv "$app" "$stage/"
ln -s /Applications "$stage/Applications"
hdiutil create -quiet -volname "WyrmLink" -srcfolder "$stage" -ov -format UDZO "dist/WyrmLink-macOS-$1.dmg"
