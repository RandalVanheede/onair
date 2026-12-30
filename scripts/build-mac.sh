#!/bin/bash
# Builds Onair.app on a Mac (Apple Silicon or Intel). Run it from anywhere: bash scripts/build-mac.sh
set -euo pipefail
cd "$(dirname "$0")/.."
VER=1.28.9
# checksums of that version: a new version needs new ones (the .sha256sum next to each download)
RUN_SUM=05d27c8e9b4374bbcf1788cf1604bb4b1a4bdcbdc13bc37b67d3a225c8aa86a6
DEV_SUM=54e27ccc9af096f7f12cff32b6111b7f1b867d968cb8888e80719ad46a97c777
fw=/Library/Frameworks/GStreamer.framework/Versions/1.0

xcode-select -p >/dev/null 2>&1 || { echo "First run: xcode-select --install"; exit 1; }
command -v cargo >/dev/null || { echo "First install Rust from https://rustup.rs, then open a new terminal."; exit 1; }

if [ ! -f "$fw/lib/pkgconfig/gstreamer-1.0.pc" ]; then
  tmp=$(mktemp -d)
  base=https://gstreamer.freedesktop.org/data/pkg/osx/$VER
  for one in "$RUN_SUM gstreamer-1.0-$VER-universal.pkg" "$DEV_SUM gstreamer-1.0-devel-$VER-universal.pkg"; do
    want=${one%% *} f=${one#* }
    echo "Downloading $f"
    curl -fL -o "$tmp/$f" "$base/$f"
    echo "$want  $tmp/$f" | shasum -a 256 -c
    sudo installer -pkg "$tmp/$f" -target /
  done
  rm -rf "$tmp"
fi

export PATH="$fw/bin:$PATH"
export PKG_CONFIG_PATH="$fw/lib/pkgconfig"
export RUSTFLAGS="-C link-args=-Wl,-rpath,$fw/lib"
cargo build --release

app=Onair.app/Contents
rm -rf Onair.app
mkdir -p $app/MacOS
cp target/release/onair $app/MacOS/
mkdir -p $app/Resources
cp LICENSE ui/*-OFL.txt $app/Resources/
cat > $app/Info.plist <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>onair</string>
<key>CFBundleIdentifier</key><string>io.github.onair</string>
<key>CFBundleName</key><string>Onair</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSMicrophoneUsageDescription</key><string>Your voice goes into your stream.</string>
<key>NSCameraUsageDescription</key><string>Your camera goes into your stream.</string>
<key>NSAudioCaptureUsageDescription</key><string>Game sound goes into your stream.</string>
</dict></plist>
PLIST
# macOS ties permissions to the signature. Without a certificate that is different every build, and the app has to
# ask everything again; naming only the app makes it the same every time. The price: another program on this Mac that
# calls itself io.github.onair gets the same permissions. An Apple certificate has no such gap, and is used if you have one.
cert=$(security find-identity -v -p codesigning 2>/dev/null | awk '/Apple Development|Developer ID Application/ && !c {c = $2} END {print c}')
if [ -n "$cert" ]; then codesign -s "$cert" --force Onair.app
else codesign -s - --force -r='designated => identifier "io.github.onair"' Onair.app; fi
# Permissions of a build with another signature still look granted but are ignored: forget them, once.
signed="$HOME/Library/Application Support/Onair/signed-as"
now=$(codesign -d -r- Onair.app 2>/dev/null)
if [ "$now" != "$(cat "$signed" 2>/dev/null)" ]; then
  tccutil reset All io.github.onair >/dev/null 2>&1 || true
  mkdir -p "$(dirname "$signed")"
  echo "$now" > "$signed"
fi
ditto -c -k --keepParent Onair.app onair-macos.zip
echo "Done: $PWD/Onair.app (the Mac that runs it needs GStreamer installed too)"

# last, so a failing test still leaves you an app to try
cargo test --release
