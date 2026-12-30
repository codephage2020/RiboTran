#!/bin/sh
# Refresh the checked-in native and extension resources after editing the SVGs.
# Only icon authors need librsvg, ffmpeg and the macOS icon tools.
set -eu
cd "$(dirname "$0")/../packaging"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
setdir="$work/RiboTran.iconset"
mkdir "$setdir"
for size in 16 32 128 256 512; do
  for scale in 1 2; do
    suffix=
    if [ "$scale" = 2 ]; then suffix=@2x; fi
    side=$((size * scale))
    inset=$((side * 9 / 100))
    rsvg-convert -w "$((side - 2 * inset))" --page-width "$side" --page-height "$side" \
      --top "$inset" --left "$inset" icons/RiboTran.svg > "$setdir/icon_${size}x$size$suffix.png"
  done
done
iconutil -c icns "$setdir" -o icons/RiboTran.icns
rsvg-convert icons/Tray.svg > icons/Tray.png
for size in 16 32 48 128; do
  rsvg-convert -w "$size" icons/RiboTran.svg > "browser-extension/icon-$size.png"
done
rsvg-convert -w 256 icons/RiboTran.svg > "$work/large.png"
ffmpeg -loglevel error -y -i browser-extension/icon-16.png -i browser-extension/icon-32.png \
  -i browser-extension/icon-48.png -i browser-extension/icon-128.png -i "$work/large.png" \
  -map 0 -map 1 -map 2 -map 3 -map 4 -c copy icons/RiboTran.ico
