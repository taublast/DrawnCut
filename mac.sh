#!/bin/sh
# macOS, on a Mac with Xcode: builds DrawnCut.app (Rust, DrawnUI) universal (Apple silicon + Intel),
# signs it with Developer ID, notarizes it and packs the release disk image the update check looks
# for: <target>/macos/drawncut-<version digits>-mac.dmg (0.1.1: drawncut-011-mac.dmg).
#   ./mac.sh            build, sign, notarize, disk image (the release)
#   ./mac.sh build      build only, ad-hoc signed (checks the build; Gatekeeper refuses it elsewhere)
#   ./mac.sh dev        debug build for this Mac, signed with the Apple Development identity found
#                       here: the signature stays the same between builds, so the Screen Recording
#                       permission given once stays (an ad-hoc signature changes with every build)
#
# Signing and notarizing happen on this Mac: the team's "Developer ID Application" identity in the
# login keychain signs the app and the disk image, and notarytool's stored credentials (profile
# MAC_NOTARY_PROFILE, default `notary`, made once with `xcrun notarytool store-credentials`) send
# both to Apple. No Xcode account is used. The team: MAC_TEAM from the environment or
# mac-signing.properties (MAC_TEAM=..., not in git).
set -eu
cd "$(dirname "$0")"
root="$PWD"

name=DrawnCut
bundle_id=com.appomobi.drawncut
min_macos=14.0   # ScreenCaptureKit's screenshots (the picker) need macOS 14

action=release
for arg in "$@"; do
    case "$arg" in
        build|dev|release) action=$arg ;;
        *) echo "unknown option $arg"; exit 1 ;;
    esac
done

target_dir=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
work="$target_dir/macos"
mkdir -p "$work"
export MACOSX_DEPLOYMENT_TARGET=$min_macos
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
build_number=$(git rev-list --count HEAD 2>/dev/null || echo 1)

# 1. The binary. A release is universal, its builder's paths remapped so it names no home folder.
if [ "$action" = dev ]; then
    cargo build
    binary="$target_dir/debug/$name"
    app="$target_dir/debug/$name.app"
else
    RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$root=/build"
    export RUSTFLAGS
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
        rustup target add "$target" >/dev/null 2>&1 || true
        cargo build --target "$target" --release
    done
    unset RUSTFLAGS
    binary="$work/$name"
    lipo -create "$target_dir/aarch64-apple-darwin/release/$name" "$target_dir/x86_64-apple-darwin/release/$name" -output "$binary"
    app="$work/$name.app"
    if strings "$binary" | grep -q "$HOME"; then
        echo "the binary names $HOME: a path was not remapped" >&2
        exit 1
    fi
fi

# 2. The bundle. Nothing but code in MacOS/ (the notary service reads everything there as code):
# the assets go to Resources, where the app finds them. LSUIElement: a menu bar app, no Dock icon.
contents="$app/Contents"
rm -rf "$app"
mkdir -p "$contents/MacOS" "$contents/Resources"
cp "$binary" "$contents/MacOS/$name"
cp -R "$root/assets" "$contents/Resources/assets"

# The icon: the .ico's PNG pictures at the iconset's sizes; the 512 px brand picture for the big ones.
iconset="$work/$name.iconset"
rm -rf "$iconset"
mkdir -p "$iconset"
python3 - "$root/icon.ico" "$iconset" "$root/brand/icon-desktop-512.png" <<'PY'
import struct, sys
d = open(sys.argv[1], 'rb').read()
pics = {}
for i in range(struct.unpack('<H', d[4:6])[0]):
    w, h, c, r, p, b, size, off = struct.unpack('<BBBBHHII', d[6 + 16 * i:22 + 16 * i])
    pics[w or 256] = d[off:off + size]
pics[512] = open(sys.argv[3], 'rb').read()
names = {16: ['16x16'], 32: ['16x16@2x', '32x32'], 64: ['32x32@2x'], 128: ['128x128'], 256: ['128x128@2x', '256x256'], 512: ['256x256@2x', '512x512']}
for size, list in names.items():
    for name in list:
        if size in pics:
            open(f'{sys.argv[2]}/icon_{name}.png', 'wb').write(pics[size])
PY
iconutil -c icns "$iconset" -o "$contents/Resources/$name.icns"
rm -rf "$iconset"

cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>$name</string>
    <key>CFBundleIdentifier</key><string>$bundle_id</string>
    <key>CFBundleName</key><string>$name</string>
    <key>CFBundleDisplayName</key><string>$name</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>$build_number</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleIconFile</key><string>$name</string>
    <key>CFBundleLocalizations</key><array><string>en</string><string>de</string><string>es</string><string>fr</string><string>it</string><string>pt</string><string>sr</string><string>ru</string></array>
    <key>LSMinimumSystemVersion</key><string>$min_macos</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.video</string>
    <key>LSUIElement</key><true/>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSHumanReadableCopyright</key><string>MIT License</string>
</dict>
</plist>
PLIST

if [ -f mac-signing.properties ] && [ -z "${MAC_TEAM:-}" ]; then
    MAC_TEAM=$(sed -n 's/^MAC_TEAM=//p' mac-signing.properties | head -1)
fi
if [ "$action" = dev ]; then
    identity=$(security find-identity -v -p codesigning | sed -n 's/.*"\(Apple Development: [^"]*\)".*/\1/p' | head -1)
    if [ -n "$identity" ] && [ -n "${MAC_TEAM:-}" ]; then
        # The requirement macOS keys its permissions (Screen Recording) to: this bundle id from this
        # team, whatever the certificate. The Developer ID release meets it too, so one Allow
        # serves the dev builds and the release.
        codesign --force --options runtime --sign "$identity" \
            -r="designated => anchor apple generic and identifier \"$bundle_id\" and certificate leaf[subject.OU] = \"$MAC_TEAM\"" "$app"
    else
        codesign --force --options runtime --sign "${identity:--}" "$app"
    fi
    echo "built: $app"
    exit 0
fi
# Ad-hoc with the hardened runtime: Xcode's export refuses an input without it.
codesign --force --options runtime --sign - "$app"
echo "built: $app"
[ "$action" = build ] && exit 0

# 3. Developer ID and notarization on this Mac: the Developer ID Application identity of the team
# in the login keychain, and notarytool's stored credentials (`xcrun notarytool store-credentials`).
# The team is never guessed: a keychain can hold certificates of several teams.
team="${MAC_TEAM:-}"
[ -n "$team" ] || { echo "set MAC_TEAM (the team to sign for) in the environment or mac-signing.properties"; exit 1; }
profile="${MAC_NOTARY_PROFILE:-notary}"
devid=$(security find-identity -v -p codesigning | sed -n "s/.*\"\(Developer ID Application: [^\"]*($team)\)\".*/\1/p" | head -1)
[ -n "$devid" ] || { echo "no \"Developer ID Application: ... ($team)\" identity in the keychain" >&2; exit 1; }
xcrun notarytool history --keychain-profile "$profile" > /dev/null 2>&1 || {
    echo "notarytool has no working profile \"$profile\": run xcrun notarytool store-credentials $profile --apple-id <id> --team-id $team" >&2
    exit 1
}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# Sends a file to Apple and waits; Apple's reasons are shown when it is refused.
notarize() {
    local file=$1 log=$2
    xcrun notarytool submit "$file" --keychain-profile "$profile" --wait > "$log" 2>&1 || true
    if ! grep -q "status: Accepted" "$log"; then
        echo "notarization of $(basename "$file") was refused or failed; see $log" >&2
        local id
        id=$(sed -n 's/^ *id: //p' "$log" | head -1)
        [ -n "$id" ] && xcrun notarytool log "$id" --keychain-profile "$profile" >&2
        exit 1
    fi
}

# The app: hardened runtime and a secure timestamp (notarization refuses either missing). The same
# designated requirement as the dev builds, so macOS keeps the Screen Recording grant across them.
echo "signing with $devid"
codesign --force --options runtime --timestamp --sign "$devid" \
    -r="designated => anchor apple generic and identifier \"$bundle_id\" and certificate leaf[subject.OU] = \"$team\"" "$app"
codesign --verify --strict "$app"
echo "notarizing the app"
ditto -c -k --keepParent "$app" "$tmp/$name.zip"
notarize "$tmp/$name.zip" "$work/notarize.log"
xcrun stapler staple "$app" >/dev/null
xcrun stapler validate "$app" >/dev/null
spctl --assess --type execute "$app"
echo "app notarized, stapled, and Gatekeeper accepts it"

# 4. The disk image: the app and a link to Applications to drag it onto, the app's icon on the
# volume. Gatekeeper judges the file that was downloaded, so the image itself is signed,
# notarized and stapled too.
dmg="$work/drawncut-${version//./}-mac.dmg"
stage="$tmp/stage"
mkdir -p "$stage"
ditto "$app" "$stage/$name.app"
ln -s /Applications "$stage/Applications"
cp "$app/Contents/Resources/$name.icns" "$stage/.VolumeIcon.icns"
rm -f "$dmg" "$tmp/rw.dmg"
hdiutil create -volname "$name $version" -srcfolder "$stage" -ov -format UDRW "$tmp/rw.dmg" >/dev/null
mount=$(hdiutil attach "$tmp/rw.dmg" -nobrowse -noautoopen | awk -F '\t' '/\/Volumes\// {print $NF}')
xcrun SetFile -a C "$mount"
hdiutil detach "$mount" -quiet
hdiutil convert "$tmp/rw.dmg" -format UDZO -o "$dmg" >/dev/null
codesign --force --timestamp --sign "$devid" "$dmg"
echo "notarizing the disk image"
notarize "$dmg" "$work/dmg-notarize.log"
xcrun stapler staple "$dmg" >/dev/null
xcrun stapler validate "$dmg" >/dev/null
spctl --assess --type open --context context:primary-signature "$dmg"
shasum -a 256 "$dmg"
echo "release: $dmg"
