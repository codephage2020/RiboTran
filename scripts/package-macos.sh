#!/bin/sh
# Local builds stay explicitly labelled. Public mode requires Apple approval.
set -eu
cd "$(dirname "$0")/.."
mode=${1:-local}
case "$mode" in
  local) suffix=-local ;;
  public)
    test "${RIBOTRAN_RELEASE_REPO:-}" = codephage2020/RiboTran ||
      { echo "Set RIBOTRAN_RELEASE_REPO to codephage2020/RiboTran" >&2; exit 1; }
    : "${RIBOTRAN_NOTARY_PROFILE:?Set the notarytool keychain profile}"
    case "${RIBOTRAN_CODESIGN_IDENTITY:-}" in
      "Developer ID Application: "*) ;;
      *) echo "A Developer ID Application signing identity is required" >&2; exit 1 ;;
    esac
    export RIBOTRAN_RELEASE_PAGE=github-pages
    suffix="" ;;
  *) echo "usage: scripts/package-macos.sh [local|public]" >&2; exit 64 ;;
esac
python3 -B scripts/release.py version
cargo fmt --all -- --check
cargo test --workspace --locked
for script in packaging/browser-extension/*.js; do node --check "$script"; done
scripts/test-extension.sh
scripts/build-app.sh package
app="${RIBOTRAN_BUILD_DIR:-build}/RiboTran.app"
binary=$app/Contents/MacOS/ribotran
codesign --verify --deep --strict "$app"
if [ ! -x "$app/Contents/MacOS/RiboReading" ]; then
  if [ "$mode" = public ]; then
    echo "Error: public macOS releases require RiboReading (macOS 26+ SDK with Foundation Models)." >&2
    exit 1
  fi
  echo "Warning: this SDK lacks Foundation Models. The package will require a configured translation service." >&2
fi
version=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
test "$("$binary" --version)" = "ribotran $version"
arch=$(lipo -archs "$binary" | tr ' ' '-')
[ "$arch" = arm64 ] || { echo 'Expected an Apple silicon application' >&2; exit 1; }
mkdir -p build
stage=$(mktemp -d "$PWD/build/dist.XXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/image"
ditto "$app" "$stage/image/RiboTran.app"
# Only put the signed, privacy-checked executables into the image.
for executable in "$stage/image/RiboTran.app"/Contents/MacOS/*; do
  cmp -s "$executable" "$app/Contents/MacOS/${executable##*/}" ||
    { echo 'Executable changed while staging the disk image' >&2; exit 1; }
done
ln -s /Applications "$stage/image/Applications"
dmg="RiboTran-$version-macOS-$arch$suffix.dmg"
ext="RiboTran-$version-browser.zip"
(cd packaging/browser-extension && zip -q -X "$stage/$ext" manifest.json popup.html popup.js background.js waiting.js content.js icon-*.png)
zip -q -X "$stage/$ext" NOTICE
unzip -tq "$stage/$ext"
# Avoid a transient APFS container that can stay attached between CI builds.
hdiutil create -fs HFS+ -format UDZO -volname RiboTran -srcfolder "$stage/image" "$stage/$dmg"
if [ "$mode" = public ]; then
  codesign --timestamp --sign "$RIBOTRAN_CODESIGN_IDENTITY" "$stage/$dmg"
  codesign --verify --strict "$stage/$dmg"
  xcrun notarytool submit "$stage/$dmg" --keychain-profile "$RIBOTRAN_NOTARY_PROFILE" \
    --wait --output-format json > "$stage/notary.json"
  python3 - "$stage/notary.json" <<'PY'
import json
import sys
with open(sys.argv[1], encoding="utf-8") as result:
    response = json.load(result)
if response.get("status") != "Accepted":
    sys.exit("Apple notarization failed. Check notarytool log for " + str(response.get("id")))
PY
  xcrun stapler staple "$stage/$dmg"
fi
(cd "$stage" && shasum -a 256 "$dmg" > "$dmg.sha256" && shasum -a 256 "$ext" > "$ext.sha256")
python3 -B scripts/release.py verify "$stage" --mode "$mode"
mkdir -p build/dist
mv "$stage/$dmg" "$stage/$ext" "$stage/$dmg.sha256" "$stage/$ext.sha256" build/dist/
(cd build/dist && shasum -a 256 -c "$dmg.sha256" "$ext.sha256")
