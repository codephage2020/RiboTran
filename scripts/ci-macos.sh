#!/bin/bash
# Run from a clean checkout with the tools installed by setup-mac-mini.command.
set -euo pipefail
cd "$(dirname "$0")/.."
base="$HOME/Library/RiboTran-CI"
export CARGO_HOME="$base/cargo" RUSTUP_HOME="$base/rustup" RUSTUP_TOOLCHAIN=1.101.0
export CARGO_TARGET_DIR="$base/target" CHROME_BIN="$base/chrome/chrome-headless-shell"
export PATH="$CARGO_HOME/bin:$base/node/bin:/usr/bin:/bin:/usr/sbin:/sbin"
export PYTHONDONTWRITEBYTECODE=1 LANG=en_US.UTF-8
# Keep ad-hoc CI/preview apps separate from developer and distribution identities.
export RIBOTRAN_BUILD_DIR="$PWD/build/ci-local"
unset RIBOTRAN_PREPARE_OCR RIBOTRAN_RELEASE_PAGE PYTHONOPTIMIZE
version=$(plutil -extract CFBundleShortVersionString raw packaging/Info.plist)
fail() { echo "::error::$*" >&2; exit 1; }
report() { echo "$*" | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"; }
check_release() {
  [[ ${GITHUB_EVENT_NAME:-} == workflow_dispatch && ${GITHUB_REF:-} == refs/heads/main &&
     ${GITHUB_REPOSITORY:-} == codephage2020/RiboTran &&
     ${RIBOTRAN_RELEASE_REPO:-} == "$GITHUB_REPOSITORY" ]] || fail 'Use RiboTran CI and Release on main'
  case ${RELEASE_MODE:-} in check|preview|draft) ;; *) fail 'Unknown release mode' ;; esac
  python3 scripts/release.py version
  if [[ -d /Applications/Xcode.app/Contents/Developer ]]; then
    export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
  fi
}

check_signing() {
  local identities count sdk ready=yes
  if sdk=$(xcrun --show-sdk-path) &&
     [[ -d "$sdk/System/Library/Frameworks/FoundationModels.framework" ]]; then
    report 'Foundation Models SDK available for RiboReading'
  else
    report 'Public packages require a macOS 26+ SDK with Foundation Models'
    ready=no
  fi
  if xcrun --find notarytool >/dev/null 2>&1 && xcrun --find stapler >/dev/null 2>&1; then
    report 'Apple notarization tools available'
  else
    report 'Install Xcode with notarytool and stapler'
    ready=no
  fi
  identities=$(security find-identity -v -p codesigning |
    awk -F'"' '$2 ~ /^Developer ID Application: / {print $2}')
  count=$(printf '%s\n' "$identities" | awk 'NF{n++} END{print n+0}')
  report "Valid Developer ID Application identities — $count"
  if [[ -z ${RIBOTRAN_CODESIGN_IDENTITY:-} && $count == 1 ]]; then
    RIBOTRAN_CODESIGN_IDENTITY=$identities
  fi
  if [[ -z ${RIBOTRAN_CODESIGN_IDENTITY:-} || $RIBOTRAN_CODESIGN_IDENTITY == *$'\n'* ]] ||
     ! grep -Fxq -- "$RIBOTRAN_CODESIGN_IDENTITY" <<< "$identities"; then
    report 'Create a Developer ID Application identity in the login keychain. Select one with RIBOTRAN_CODESIGN_IDENTITY if multiple are installed.'
    ready=no
  fi
  export RIBOTRAN_CODESIGN_IDENTITY RIBOTRAN_NOTARY_PROFILE="${RIBOTRAN_NOTARY_PROFILE:-RiboTran}"
  if [[ $ready == yes ]]; then
    if xcrun notarytool history --keychain-profile "$RIBOTRAN_NOTARY_PROFILE" >/dev/null 2>&1; then
      report 'Apple notarization credentials verified'
    else
      report 'Set up credentials with xcrun notarytool store-credentials RiboTran in the runner account.'
      ready=no
    fi
  else
    report 'Apple notarization credentials will be checked once the signing identity and tools are ready.'
  fi
  report "macOS signing ready — $ready"
  [[ $ready == yes || $RELEASE_MODE != draft ]] || fail 'macOS signing setup incomplete'
}

# Copy only the verified allowlist. A failed run leaves the last good build intact.
save_packages() {
  local dmg="$1" ext="RiboTran-$version-browser.zip" site=RiboTran-pages-source.zip
  local root="$base/artifacts" revision="${GITHUB_SHA:?Missing commit SHA}"
  local dest file
  [[ $revision =~ ^[0-9a-f]{40}$ ]] || fail 'Invalid commit SHA'
  mkdir -p "$root"
  dest=$(mktemp -d "$root/$2-$version-${revision:0:8}.XXXXXX")
  for file in "$dmg" "$ext" "$site"; do
    cp "build/dist/$file" "build/dist/$file.sha256" "$dest/"
  done
  (cd "$dest" && shasum -a 256 -c ./*.sha256 && hdiutil verify -quiet "$dmg" &&
    unzip -tq "$ext" && unzip -tq "$site")
  printf '%s\n' "$revision" > "$dest/commit.txt"
  if [[ $2 == test ]]; then
    ln -sfn "$(basename "$dest")" "$root/latest"
    # Keep the three latest successful test builds and all signed releases.
    /usr/bin/python3 - "$root" <<'PY'
from pathlib import Path
import re
import shutil
import sys
root = Path(sys.argv[1])
builds = [p for p in root.iterdir()
          if re.fullmatch(r"test-[0-9]+\.[0-9]+\.[0-9]+-[a-f0-9]{8}\.[A-Za-z0-9]{6}", p.name)
          and not p.is_symlink() and (p / "commit.txt").is_file()]
for path in sorted(builds, key=lambda p: p.stat().st_mtime_ns, reverse=True)[3:]:
    if path != (root / "latest").resolve():
        shutil.rmtree(path)
PY
  else
    report "Apple signature, notarization and Gatekeeper passed for v$version"
  fi
  if [[ ${RELEASE_MODE:-} == preview || ${RELEASE_MODE:-} == draft ]]; then
    python3 scripts/release.py receipt "$dest"
  fi
  report "Verified $2 packages for $revision in ~/Library/RiboTran-CI/artifacts/$(basename "$dest")"
  { echo; sed 's/^/    /' "$dest"/*.sha256; } >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
}

# Keep the Mac awake only while a build is running. The display can still sleep.
case "${1:-}" in
  lint|verify|release) caffeinate -i -w "$$" >/dev/null 2>&1 & ;;
esac

case "${1:-}" in
  check)
    [[ $(uname -m) == arm64 ]] || fail 'Expected an Apple silicon runner'
    [[ -x "$CARGO_HOME/bin/rustup" && -x "$base/node/bin/node" && -x "$CHROME_BIN" ]] ||
      fail 'Run scripts/setup-mac-mini.command on the Mac mini'
    report "macOS $(sw_vers -productVersion) · $(uname -m) · SDK $(xcrun --show-sdk-version)"
    sleep_minutes=$(pmset -g custom | awk '/AC Power:/{ac=1;next} ac && $1=="sleep"{s=$2} END {print s}')
    report "AC idle sleep (minutes, 0 = off) — ${sleep_minutes:-unknown}"
    rustc --version
    node --version
    "$CHROME_BIN" --version
    /usr/bin/python3 --version
    if [[ -d /Applications/Xcode.app/Contents/Developer ]]; then
      export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
    fi
    if xcrun --find notarytool >/dev/null 2>&1 && xcrun --find stapler >/dev/null 2>&1; then
      report 'Apple notarization tools available'
    else
      report 'Signed releases require Xcode with notarytool and stapler'
    fi
    # Only a count is reported. Signing credentials stay in the login keychain.
    count=$(security find-identity -v -p codesigning | awk '/"Developer ID Application: / {n++} END {print n+0}')
    report "Developer ID Application identities available for manual releases — $count"
    ;;
  lint)
    cargo fmt --all -- --check
    cargo clippy --locked --workspace --all-targets -- -D warnings
    python3 scripts/test-pages.py
    python3 scripts/test-language.py --validate
    python3 scripts/test-language.py --context --validate
    python3 scripts/test-language.py --fidelity --validate
    python3 scripts/test-language.py --appraisal --validate
    python3 scripts/test-release.py
    node --test scripts/test-*.cjs
    node --check pages/main.js
    python3 scripts/build-pages.py --source-zip
    ;;
  verify)
    unset RIBOTRAN_RELEASE_REPO RIBOTRAN_NOTARY_PROFILE
    RIBOTRAN_CODESIGN_IDENTITY=- scripts/package-macos.sh local
    python3 scripts/test-desktop.py
    save_packages "RiboTran-$version-macOS-arm64-local.dmg" test
    ;;
  preflight)
    check_release
    report "Preparing RiboTran v$version on Apple silicon"
    check_signing
    ;;
  release)
    check_release
    case $RELEASE_MODE in
      preview)
        RIBOTRAN_CODESIGN_IDENTITY=- RIBOTRAN_RELEASE_PAGE=github-pages scripts/package-macos.sh local
        python3 scripts/test-desktop.py
        save_packages "RiboTran-$version-macOS-arm64-local.dmg" test
        ;;
      draft)
        check_signing
        export RIBOTRAN_BUILD_DIR="$PWD/build/ci-public"
        scripts/package-macos.sh public
        python3 scripts/test-desktop.py
        save_packages "RiboTran-$version-macOS-arm64.dmg" release
        ;;
      *) fail 'Choose preview or draft' ;;
    esac
    ;;
  *) fail 'Usage: scripts/ci-macos.sh check|lint|verify|preflight|release' ;;
esac
