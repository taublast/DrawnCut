#!/bin/sh
# Builds DrawnCut.app on macOS: cargo build, the bundle (no Dock icon: LSUIElement), the icon from
# icon.ico, the assets next to the binary, and a signature. A stable signing identity keeps the
# Screen Recording permission across rebuilds (an ad-hoc signature changes with every build).
#   scripts/mac-app.sh [debug|release] [identity]
# The app lands in the cargo target folder: <target>/<profile>/DrawnCut.app.
set -e
cd "$(dirname "$0")/.."
profile=${1:-release}
identity=${2:-${DRAWNCUT_SIGN:-$(security find-identity -v -p codesigning | sed -n 's/.*"\(Apple Development: [^"]*\)".*/\1/p' | head -1)}}
if [ "$profile" = release ]; then cargo build --release; else cargo build; fi
target=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
out="$target/$profile"
app="$out/DrawnCut.app"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$out/DrawnCut" "$app/Contents/MacOS/DrawnCut"
# Only code beside the binary; drawnui finds the assets in the working folder (the app sets it).
cp -R assets "$app/Contents/Resources/assets"

# The icon: the .ico's PNG pictures into an iconset.
icons=$(mktemp -d)/DrawnCut.iconset
mkdir -p "$icons"
python3 - "$icons" <<'PY'
import struct, sys
d = open('icon.ico', 'rb').read()
n = struct.unpack('<H', d[4:6])[0]
pics = {}
for i in range(n):
    w, h, c, r, p, b, size, off = struct.unpack('<BBBBHHII', d[6 + 16 * i:22 + 16 * i])
    pics[w or 256] = d[off:off + size]
names = {16: ['16x16'], 32: ['16x16@2x', '32x32'], 64: ['32x32@2x'], 128: ['128x128'], 256: ['128x128@2x', '256x256']}
for size, list in names.items():
    if size in pics:
        for name in list:
            open(f'{sys.argv[1]}/icon_{name}.png', 'wb').write(pics[size])
PY
iconutil -c icns "$icons" -o "$app/Contents/Resources/DrawnCut.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>DrawnCut</string>
    <key>CFBundleDisplayName</key><string>DrawnCut</string>
    <key>CFBundleIdentifier</key><string>com.appomobi.drawncut</string>
    <key>CFBundleExecutable</key><string>DrawnCut</string>
    <key>CFBundleIconFile</key><string>DrawnCut</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <key>LSUIElement</key><true/>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSHumanReadableCopyright</key><string>MIT License</string>
</dict>
</plist>
PLIST

if [ -n "$identity" ]; then
    codesign --force --options runtime --sign "$identity" "$app"
else
    codesign --force --sign - "$app"
fi
echo "$app"
