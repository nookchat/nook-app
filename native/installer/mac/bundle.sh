#!/bin/bash
# Makes Nook.app from a built binary, then Nook-Native-mac.zip (what the app updates itself
# from) and Nook-Native-mac.dmg (what people download). Run on a Mac, from native/:
#   installer/mac/bundle.sh <version> <binary> <out folder>
# No signing certificate: the app gets an ad hoc signature, as the Electron app does.
set -euo pipefail
version="$1"
binary="$2"
out="$3"
here="$(cd "$(dirname "$0")" && pwd)"
icon="$here/../../../desktop/build/icon.png"

rm -rf "$out" && mkdir -p "$out"
app="$out/Nook.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/nook"
chmod +x "$app/Contents/MacOS/nook"
sed "s/@VERSION@/$version/g" "$here/Info.plist" > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"

# The icon, at every size macOS asks for.
set_dir="$out/nook.iconset"
mkdir -p "$set_dir"
for size in 16 32 128 256 512; do
  sips -z $size $size "$icon" --out "$set_dir/icon_${size}x${size}.png" > /dev/null
  double=$((size * 2))
  sips -z $double $double "$icon" --out "$set_dir/icon_${size}x${size}@2x.png" > /dev/null
done
iconutil -c icns "$set_dir" -o "$app/Contents/Resources/nook.icns"
rm -rf "$set_dir"

codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"

ditto -c -k --keepParent "$app" "$out/Nook-Native-mac.zip"

stage="$out/dmg"
mkdir -p "$stage"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
# hdiutil's own guess at the image's size can come out too small, and then it fails with
# "No space left on device" though the disk has room: give it twice what the app takes.
size_mb=$(( $(du -sm "$stage" | cut -f1) * 2 + 20 ))
hdiutil create -volname "Nook" -srcfolder "$stage" -size "${size_mb}m" -ov -format UDZO "$out/Nook-Native-mac.dmg" > /dev/null
rm -rf "$stage"
ls -la "$out"
