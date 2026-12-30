#!/bin/bash
# User-scoped bootstrap from a reviewed checkout of RiboTran.
set -euo pipefail
set +x
umask 077

repo=codephage2020/RiboTran
name=ribotran-mac-mini
base="$HOME/Library/RiboTran-CI"
scripts=$(cd "$(dirname "$0")" && pwd)
mode=${1:-install}
fail() { printf 'RiboTran CI: %s\n' "$*" >&2; exit 1; }

case "$mode" in
  install|--prepare|--token-stdin) ;;
  *) fail 'Usage: setup-mac-mini.command [--prepare|--token-stdin]' ;;
esac
[[ $(uname -s) == Darwin && $EUID -ne 0 ]] || fail '请使用 Mac mini 的普通登录账户运行。'
[[ $(sw_vers -productVersion | cut -d. -f1) -ge 15 ]] || fail '需要 macOS 15 或更新版本。'
[[ $(sysctl -in sysctl.proc_translated) != 1 ]] || fail '请在原生终端中运行，关闭 Rosetta。'
arch=$(uname -m)
[[ "$arch" == arm64 ]] || fail '此工作流需要 Apple 芯片的 Mac mini。'
rust_sum=217d1f3386b158fa54c14e234bf59b060abfb955d511e2603e94ace0467796f8
node_sum=61736b6519adcc3142aba5a7cffe0763cd750f96b58a27ea4c95f109d9fe6515
chrome_sum=8f64b835cbc04ab0a6f6cf014fcf5b1acd97bc386045e96d5e3d8fddc9714a54
runner_sum=7858ee3f0b31047857e4d2a5ab1858ac57dc585152033cc3c806434376826962

echo "RiboTran · macOS $(sw_vers -productVersion) · $arch"
if ! xcode-select -p >/dev/null 2>&1; then
  xcode-select --install || true
  fail '请完成 Apple 命令行工具安装，再运行此文件。'
fi
xcrun --find swiftc
xcrun --show-sdk-version
/usr/bin/python3 --version
git --version

mkdir -p "$base"
cd "$base"
tmp=$(mktemp -d "$base/setup.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
fetch() {
  echo "获取并校验 $1"
  curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 --connect-timeout 25 \
    --max-time 900 "$2" -o "$tmp/$1"
  (cd "$tmp" && printf '%s  %s\n' "$3" "$1" | shasum -a 256 -c -)
}

export CARGO_HOME="$base/cargo" RUSTUP_HOME="$base/rustup"
export PATH="$CARGO_HOME/bin:$base/node/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
if [[ ! -x "$CARGO_HOME/bin/rustup" ]]; then
  fetch rustup-init "https://static.rust-lang.org/rustup/archive/1.29.4/aarch64-apple-darwin/rustup-init" "$rust_sum"
  chmod u+x "$tmp/rustup-init"
  "$tmp/rustup-init" -y --no-modify-path --profile minimal --default-toolchain none
fi
rustup toolchain install 1.101.0 --no-self-update --profile minimal --component rustfmt,clippy
rustc +1.101.0 --version

if [[ ! -x node/bin/node ]]; then
  fetch node.tgz "https://nodejs.org/dist/v26.15.1/node-v26.15.1-darwin-$arch.tar.gz" "$node_sum"
  mkdir "$tmp/node"
  tar -xzf "$tmp/node.tgz" --strip-components=1 -C "$tmp/node"
  mv "$tmp/node" node
fi
node/bin/node --version
chrome="chrome-headless-shell-mac-$arch"
if [[ ! -x chrome/chrome-headless-shell ]]; then
  fetch chrome.zip "https://storage.googleapis.com/chrome-for-testing-public/159.0.8154.112/mac-$arch/$chrome.zip" "$chrome_sum"
  unzip -q "$tmp/chrome.zip" -d "$tmp"
  mv "$tmp/$chrome" chrome
fi
chrome/chrome-headless-shell --version

if [[ ! -e runner ]]; then
  fetch runner.tgz "https://github.com/actions/runner/releases/download/v2.339.1/actions-runner-osx-$arch-2.339.1.tar.gz" "$runner_sum"
  mkdir "$tmp/runner"
  tar -xzf "$tmp/runner.tgz" -C "$tmp/runner"
  mv "$tmp/runner" runner
fi
cd runner
./bin/Runner.Listener --version
if [[ "$mode" == --prepare ]]; then
  echo '环境准备完成，尚未注册运行器。'
  exit 0
fi
launchctl print "gui/$UID" >/dev/null || fail '请登录桌面后再启动服务。'
[[ -f "$scripts/runner-guard.cjs" && -f "$scripts/../.github/workflows/release.yml" ]] ||
  fail '请从已核对的完整仓库运行安装脚本。'
if [[ -f .service && $(./svc.sh status) == *Started:* ]]; then
  fail '请先确认运行器空闲，运行 ./svc.sh stop，再重新安装。'
fi
if [[ ! -f .runner ]]; then
  if [[ "$mode" == --token-stdin ]]; then
    IFS= read -r token
  elif command -v gh >/dev/null && token=$(gh api --hostname github.com -X POST "repos/$repo/actions/runners/registration-token" --jq .token 2>/dev/null); then
    echo '已通过 GitHub CLI 获取临时注册令牌。'
  else
    echo "请从 https://github.com/$repo/settings/actions/runners/new 复制 --token 后的临时注册令牌。"
    IFS= read -rs -p '粘贴临时令牌并回车（输入隐藏） ' token </dev/tty
    echo
  fi
  [[ -n "$token" ]] || fail '注册令牌为空。'
  ACTIONS_RUNNER_INPUT_TOKEN="$token" ./config.sh --unattended --url "https://github.com/$repo" \
    --name "$name" --labels "$name" --work _work
  unset token
fi
[[ $(plutil -extract agentName raw .runner) == "$name" &&
   $(plutil -extract gitHubUrl raw .runner) == "https://github.com/$repo" ]] ||
  fail '已有的运行器与本项目不匹配，请检查注册。'
"$base/node/bin/node" "$scripts/runner-guard.cjs" --install-local
[[ -f .service ]] || ./svc.sh install
if [[ $(./svc.sh status) != *Started:* ]]; then
  ./svc.sh start
fi
[[ $(./svc.sh status) == *Started:* ]] || fail '请在 Mac mini 的登录桌面检查启动项。'
echo "已启动 $name · https://github.com/$repo/settings/actions/runners"
