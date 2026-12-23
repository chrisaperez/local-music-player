#!/bin/bash
# Rebuilds assets/icon/icon-1024.png and icon.icns from assets/icon/icon.svg.
# Needs rsvg-convert (brew install librsvg).
set -euo pipefail
cd "$(dirname "$0")/../assets/icon"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
set="$tmp/icon.iconset"
mkdir "$set"
rsvg-convert -w 1024 -h 1024 icon.svg -o icon-1024.png
for size in 16 32 128 256 512; do
  rsvg-convert -w $size -h $size icon.svg -o "$set/icon_${size}x${size}.png"
  rsvg-convert -w $((size * 2)) -h $((size * 2)) icon.svg -o "$set/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$set" -o icon.icns
echo "wrote $(pwd)/icon.icns"
