#!/bin/bash
# Makes Nook-Native-linux-x64.AppImage from a built binary: one file that runs on most desktops,
# and what the app updates itself from. Run on 64-bit Linux, from native/:
#   installer/linux/bundle.sh <binary> <out folder>
# The two tools are pinned, and checked against their sums before they run.
set -euo pipefail
binary="$1"
out="$2"
here="$(cd "$(dirname "$0")" && pwd)"
icon="$here/../../../desktop/build/icon.png"
id="app.nook.native"

fetch() { # url, sum, file
  curl -fsSL --retry 3 -o "$3" "$1"
  echo "$2  $3" | sha256sum -c -
}

rm -rf "$out" && mkdir -p "$out"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

app="$work/Nook.AppDir"
mkdir -p "$app/usr/bin" "$app/usr/share/applications" "$app/usr/share/icons/hicolor/1024x1024/apps"
cp "$binary" "$app/usr/bin/nook"
strip "$app/usr/bin/nook"
chmod 755 "$app/usr/bin/nook"
ln -s usr/bin/nook "$app/AppRun"
cp "$here/$id.desktop" "$app/$id.desktop"
cp "$here/$id.desktop" "$app/usr/share/applications/$id.desktop"
cp "$icon" "$app/$id.png"
cp "$icon" "$app/usr/share/icons/hicolor/1024x1024/apps/$id.png"
ln -s "$id.png" "$app/.DirIcon"

fetch https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
  ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 "$work/appimagetool"
fetch https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
  2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d "$work/runtime"
chmod +x "$work/appimagetool"
ARCH=x86_64 "$work/appimagetool" --appimage-extract-and-run --no-appstream --runtime-file "$work/runtime" \
  "$app" "$out/Nook-Native-linux-x64.AppImage"
chmod 755 "$out/Nook-Native-linux-x64.AppImage"
ls -la "$out"
