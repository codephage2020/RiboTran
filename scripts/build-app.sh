#!/bin/sh
# Build RiboTran.app. Pass "debug" for a development build.
set -eu

ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

PROFILE=${1:-release}
packaging=no
case "$PROFILE" in
  release) ;;
  debug) PROFILE=dev ;;
  package) PROFILE=release; packaging=yes ;;
  *) echo "usage: scripts/build-app.sh [release|debug|package]" >&2; exit 64 ;;
esac

BUILD_DIR=${RIBOTRAN_BUILD_DIR:-"$ROOT/build"}
mkdir -p "$BUILD_DIR"
BUILD_DIR=$(cd "$BUILD_DIR" && pwd -P)
DEST="$BUILD_DIR/RiboTran.app"
STAGE=$(mktemp -d "$BUILD_DIR/stage.XXXXXX")
cleanup() {
  if [ -d "$STAGE/previous.app" ] && [ ! -e "$DEST" ]; then
    mv "$STAGE/previous.app" "$DEST" || { echo "Previous app preserved in $STAGE" >&2; return; }
  fi
  rm -rf "$STAGE"
}
trap cleanup EXIT
# A temporary CI signature changes with every binary. Never install it over
# an app whose identity the user's keychain already trusts.
previous_requirement() {
  /usr/bin/codesign -d -r- "$1" 2>&1 | sed -n 's/^designated => //p'
}
signing_mismatch() {
  echo 'Signing identity changed. Use the previous signing identity to upgrade this app.' >&2
  echo 'Use a separate RIBOTRAN_BUILD_DIR for a test build. The previous app is unchanged.' >&2
  exit 1
}
if [ -L "$DEST" ]; then
  echo "Refusing to replace a symlink at $DEST" >&2
  exit 1
fi
if [ -e "$DEST" ]; then
  /usr/bin/codesign --verify --strict "$DEST"
  if [ "${RIBOTRAN_CODESIGN_IDENTITY:-}" = "-" ] && [ -n "$(previous_requirement "$DEST")" ]; then
    signing_mismatch
  fi
fi
# Cargo can use a custom target directory or target triple. Only stage the
# executable that this invocation produced, even if an older build is present.
set -- cargo build --locked --profile "$PROFILE" -p ribotran --bin ribotran \
  --message-format=json-render-diagnostics
if [ "$packaging" = yes ]; then
  rustc --edition=2024 -O scripts/package-privacy.rs -o "$STAGE/package-privacy"
  set -- "$STAGE/package-privacy" cargo "$@"
fi
"$@" > "$STAGE/build.jsonl"
BINARY=$(python3 - "$STAGE/build.jsonl" <<'PY'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as messages:
    binaries = [entry["executable"] for entry in map(json.loads, messages)
                if entry["reason"] == "compiler-artifact" and entry.get("executable")
                and entry["target"]["name"] == "ribotran" and "bin" in entry["target"]["kind"]]
if len(binaries) != 1:
    sys.exit("Expected one RiboTran executable from Cargo")
print(binaries[0])
PY
)
APP="$STAGE/RiboTran.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BINARY" "$APP/Contents/MacOS/ribotran"
cp LICENSE NOTICE packaging/icons/RiboTran.icns "$APP/Contents/Resources/"
cp packaging/Info.plist "$APP/Contents/Info.plist"

# Keep helpers on the architecture selected by Cargo.
SWIFT_TARGET="$(lipo -archs "$BINARY")-apple-macosx15.0"
set -- -O -parse-as-library -target "$SWIFT_TARGET"
if [ "$packaging" = yes ]; then
  set -- "$@" -file-prefix-map "$HOME=/build"
fi
# The native picker filters moving mouse overlays and the insertion point for OCR.
PICKER="$APP/Contents/MacOS/RiboCapture"
xcrun swiftc "$@" packaging/macos/Capture.swift -o "$PICKER"
SPEECH="$APP/Contents/MacOS/RiboSpeech"
xcrun swiftc "$@" packaging/macos/Speech.swift -o "$SPEECH"

# Compile the on-device reader when the host SDK provides Foundation Models.
READER="$APP/Contents/MacOS/RiboReading"
if [ -d "$(xcrun --show-sdk-path)/System/Library/Frameworks/FoundationModels.framework" ]; then
  xcrun swiftc "$@" packaging/macos/Reading.swift -o "$READER"
fi
if [ "$packaging" = yes ]; then
  "$STAGE/package-privacy" check "$APP"/Contents/MacOS/*
fi

# Keep the signing identity stable. macOS can still request Keychain approval
# for a self-signed app when its code directory hash changes.
# An ad-hoc signature is enough to launch locally, but macOS may ask for the permissions again
# after each rebuild because its designated requirement changes.
# Order: explicit identity, then "RiboTran Development", then ad-hoc.
# See docs/development.md for local signing and docs/releasing.md for distribution.
adhoc=no
if [ "${RIBOTRAN_CODESIGN_IDENTITY:-}" = "-" ]; then
  # Isolate CI test builds from any identity in the user's keychain.
  adhoc=yes
elif [ -n "${RIBOTRAN_CODESIGN_IDENTITY:-}" ]; then
  set -- --force --options runtime --timestamp --sign "$RIBOTRAN_CODESIGN_IDENTITY"
elif IDENTITY=$(/usr/bin/security find-identity -v -p codesigning 2>/dev/null | awk -F'"' '$2 == "RiboTran Development" { print $2; exit }') && [ -n "$IDENTITY" ]; then
  set -- --force --sign "$IDENTITY"
else
  adhoc=yes
fi
if [ "$adhoc" = yes ]; then
  if [ "$BUILD_DIR" = "$ROOT/build" ] && [ -n "$(previous_requirement /Applications/RiboTran.app)" ]; then
    signing_mismatch
  fi
  echo "Using a temporary signature. Keychain access may require approval after a rebuild." >&2
  set -- --force --sign - --timestamp=none
fi
for item in "$PICKER" "$SPEECH" "$READER" "$APP"; do
  if [ -e "$item" ] && ! /usr/bin/codesign "$@" "$item"; then
    echo "Signing failed. Check the login keychain and signing identity. The previous app is unchanged." >&2
    exit 1
  fi
done
/usr/bin/codesign --verify --deep --strict "$APP"
if [ -e "$DEST" ]; then
  requirement=$(previous_requirement "$DEST")
  if [ -n "$requirement" ]; then
    /usr/bin/codesign --verify --strict -R="$requirement" "$APP" || signing_mismatch
  fi
fi
if [ "$packaging" = yes ]; then
  "$STAGE/package-privacy" check "$APP"/Contents/MacOS/*
fi
if [ -e "$DEST" ]; then mv "$DEST" "$STAGE/previous.app"; fi
mv "$APP" "$DEST"
echo "built $DEST"

# The model cache is local to this Mac and can change with the signed executable.
# Prepare only when building for local use, after the final signature is in place.
if [ "${RIBOTRAN_PREPARE_OCR:-0}" = 1 ]; then
  RIBOTRAN_BUILD_DIR="$BUILD_DIR" python3 scripts/prepare-ocr.py
fi
