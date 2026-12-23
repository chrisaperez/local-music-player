#!/bin/bash
# Builds "Music Player Native.app" (release, ad-hoc signed) and a .dmg of it into
# <cargo target dir>/bundle/ and reports their size. Run from anywhere:
#
#   packaging/build-app.sh
#
# It installs nothing and writes only under the cargo target directory. The
# release profile (lto, one codegen unit, strip) is in Cargo.toml. The
# interface font is compiled into the binary, so the bundle holds no font file.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(dirname "$HERE")
TARGET=${CARGO_TARGET_DIR:-$REPO/target}
NAME="Music Player Native"
ALBUM="Music Player Samples"
OUT=$TARGET/bundle
APP=$OUT/$NAME.app

die() {
  echo "build-app: $*" >&2
  exit 1
}

[ -d "$REPO/samples/$ALBUM" ] || die "missing $REPO/samples/$ALBUM"

VERSION=$(sed -n '/^\[workspace\.package\]/,/^\[profile/s/^version *= *"\(.*\)"/\1/p' "$REPO/Cargo.toml")
[ -n "$VERSION" ] || die "no version in $REPO/Cargo.toml"

# Keeps the builder's home folder out of the panic messages in the binary.
SEP=$(printf '\037')
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$REPO=/src${SEP}--remap-path-prefix=$HOME=/home"
export CFLAGS="${CFLAGS:-} -ffile-prefix-map=$HOME=/home"

cargo build --release --manifest-path "$REPO/Cargo.toml" --target-dir "$TARGET" \
  -p mp-app --bin mp-app
BIN=$TARGET/release/mp-app

# The oldest macOS the binary itself says it runs on.
MINOS=$(vtool -show-build "$BIN" | awk '$1 == "minos" { print $2; exit }')
[ -n "$MINOS" ] || die "cannot read the deployment target of $BIN"

mkdir -p "$OUT"
STAGE=$(mktemp -d "$OUT/stage.XXXXXX")
trap 'rm -rf "$STAGE"' EXIT
NEW=$STAGE/$NAME.app
RES=$NEW/Contents/Resources
mkdir -p "$NEW/Contents/MacOS" "$RES/samples/$ALBUM"

cp -X "$BIN" "$NEW/Contents/MacOS/$NAME"
sed -e "s/@VERSION@/$VERSION/g" -e "s/@MINOS@/$MINOS/g" "$HERE/Info.plist" >"$NEW/Contents/Info.plist"
plutil -lint -s "$NEW/Contents/Info.plist"
printf 'APPL????' >"$NEW/Contents/PkgInfo"

ICON=$REPO/assets/icon/icon.icns
[ -f "$ICON" ] || die "missing $ICON (packaging/make-icon.sh makes it)"
cp -X "$ICON" "$RES/icon.icns"

# Licence texts travel with the binary.
cp -X "$REPO/LICENSE" "$RES/LICENSE.txt"
cp -X "$REPO/assets/fonts/LICENSE.txt" "$RES/RobotoSlab-LICENSE.txt"

# The sample tracks (hidden files left out) and their licence credits.
cp -X "$REPO/samples/$ALBUM/"* "$RES/samples/$ALBUM/"
cp -X "$REPO/samples/CREDITS.md" "$RES/samples/CREDITS.md"

# Attributes such as quarantine would be refused by codesign or follow the
# samples into the user's Music folder.
xattr -cr "$NEW"
codesign --force --sign - --timestamp=none "$NEW"
codesign --verify --deep --strict "$NEW"

rm -rf "$APP"
mv "$NEW" "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"

# A disk image with the app and a shortcut to Applications.
DMG="$OUT/Music-Player-Native-$VERSION-$(uname -m).dmg"
mkdir "$STAGE/dmg"
ditto "$APP" "$STAGE/dmg/$NAME.app"
ln -s /Applications "$STAGE/dmg/Applications"
hdiutil create -quiet -ov -volname "$NAME" -srcfolder "$STAGE/dmg" -format UDZO "$DMG"

bytes() { find "$@" -type f -exec stat -f %z {} + | awk '{ n += $1 } END { print n }'; }
mb() { awk -v n="$1" 'BEGIN { printf "%.1f MB", n / 1000000 }'; }
echo
echo "built $APP"
echo "  bundle  $(mb "$(bytes "$APP")")"
echo "  binary  $(mb "$(bytes "$APP/Contents/MacOS")")"
echo "  samples $(mb "$(bytes "$APP/Contents/Resources/samples")")"
echo "  icon    $(mb "$(bytes "$APP/Contents/Resources/icon.icns")")"
echo "  dmg     $(mb "$(bytes "$DMG")") $DMG"
