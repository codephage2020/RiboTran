"""Build an offline preview or use the latest public GitHub release for downloads."""
import argparse
import base64
import hashlib
import html
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import urllib.error
import urllib.request
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT / "pages"
OUTPUT = ROOT / "build" / "pages"
FILES = ("style.css", "open-service.js", "main.js", "translate.png", "reply.png", "settings.png",
         "dark-translate.png", "dark-reply.png", "dark-settings.png", "services.png", "dark-services.png")
INFO = ROOT / "packaging/Info.plist"
BRAND = "packaging/icons/RiboTran.svg"
# Reuse the small offline fixtures used by the desktop and its API examples.
EXAMPLES = {"ocr": "crates/macos/src/ocr/prepare.png", "qr": "crates/app/src/api/qr.png"}
PACKAGES = (
    ("mac", "macOS", "macOS 15 及以上 · Apple 芯片", "macOS-arm64.dmg"),
    ("win", "Windows", "Windows 10 / 11 · x64", "Windows-x64.zip"),
    ("browser", "浏览器扩展", "Chrome / Edge · 配合桌面端使用", "browser.zip"),
)
VERSION = re.compile(r"v?((?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*))")


def repository(value):
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9_][A-Za-z0-9_.-]*", value):
        raise argparse.ArgumentTypeError("Expected a GitHub owner/repository")
    return value


def fetch(url, limit):
    request = urllib.request.Request(url, headers={"User-Agent": "RiboTran-Pages"})
    # Hosted runners share an anonymous API quota. Authenticate only the two
    # release metadata requests. Redirects and downloads remain anonymous.
    token = os.environ.get("RIBOTRAN_PAGES_TOKEN")
    if token and re.fullmatch(r"https://api\.github\.com/repos/[\w.-]+/[\w.-]+/releases(?:/latest)?", url):
        request.add_unredirected_header("Authorization", "Bearer " + token)
    with urllib.request.urlopen(request, timeout=30) as response:
        data = response.read(limit + 1)
    if len(data) > limit:
        raise ValueError("Unexpected size for " + url)
    return data


def verify_package(url, size, checksum):
    # Check that visitors can fetch the actual file, including for releases
    # with no digest metadata. Keep downloaded packages out of the site.
    request = urllib.request.Request(url, headers={"User-Agent": "RiboTran-Pages"})
    digest = hashlib.sha256()
    received = 0
    with urllib.request.urlopen(request, timeout=30) as response:
        while chunk := response.read(1024 * 1024):
            received += len(chunk)
            if received > size:
                raise ValueError("Unexpected size for " + url)
            digest.update(chunk)
    if received != size or digest.hexdigest() != checksum.lower():
        raise ValueError("Invalid download for " + url)


def package_checksum(name, checksum):
    match = re.fullmatch(r"([a-fA-F0-9]{64}) [ *]" + re.escape(name) + r"\s*", checksum)
    if not match:
        raise ValueError("Invalid checksum for " + name)
    return match[1].lower()


def public_release(repo, expected_tag=None):
    endpoint = "https://api.github.com/repos/" + repository(repo) + "/releases/latest"
    try:
        release = json.loads(fetch(endpoint, 1024 * 1024))
    except urllib.error.HTTPError as error:
        if error.code != 404 or expected_tag:
            raise
        # Manual first deployment on a public repository with no stable version.
        releases = json.loads(fetch(endpoint.removesuffix("/latest"), 1024 * 1024))
        if not isinstance(releases, list) or any(
                r.get("draft") is not True and r.get("prerelease") is not True for r in releases):
            raise
        return None
    tag = release.get("tag_name", "")
    version = VERSION.fullmatch(tag)
    if not version or not tag.startswith("v") or release.get("draft") is not False or release.get("prerelease") is not False:
        raise ValueError("Expected a stable, published version")
    if expected_tag and expected_tag != tag:
        raise ValueError("Expected " + expected_tag + " but latest public release is " + tag)
    base = f"https://github.com/{repo}/releases"
    assets = {a["name"]: a for a in release["assets"]}
    if len(assets) != len(release["assets"]):
        raise ValueError("Duplicate release asset")
    downloads = {}
    for _, _, _, suffix in PACKAGES:
        name = f"RiboTran-{version[1]}-{suffix}"
        url = f"{base}/download/{tag}/{name}"
        for extra in ("", ".sha256"):
            asset = assets.get(name + extra, {})
            if (asset.get("state") != "uploaded" or asset.get("size", 0) <= 0
                    or asset.get("browser_download_url") != url + extra):
                raise ValueError("Missing or invalid public asset " + name + extra)
        checksum = package_checksum(name, fetch(url + ".sha256", 4096).decode("ascii"))
        digest = assets[name].get("digest")
        if digest and digest != "sha256:" + checksum:
            raise ValueError("Checksum mismatch for " + name)
        verify_package(url, assets[name]["size"], checksum)
        downloads[suffix] = url
    return tag, f"{base}/tag/{tag}", downloads


def regular_file(path):
    # Match the source archive policy before copying or reading public inputs.
    if path.resolve() != path or not path.is_file():
        raise ValueError("Expected a regular file: " + path.name)
    return path


def local_downloads(version):
    """Link local test packages from a file preview without copying them into Pages."""
    if not VERSION.fullmatch(version) or version.startswith("v"):
        raise ValueError("Expected a local version such as 0.1.0")
    downloads = {}
    for platform, _, _, suffix in PACKAGES:
        # Local and release builds share the same extension archive name.
        stem, ext = suffix.rsplit(".", 1)
        marker = "" if platform == "browser" else "-local"
        name = f"RiboTran-{version}-{stem}{marker}.{ext}"
        package = ROOT / "build/dist" / name
        if not package.exists():
            continue
        checksum = package.with_name(name + ".sha256")
        for path in (package, checksum):
            if path.resolve() != path or not path.is_file() or not path.stat().st_size:
                raise ValueError("Expected a regular nonempty file: " + path.name)
        digest = package_checksum(name, checksum.read_text(encoding="ascii"))
        verify_package(package.as_uri(), package.stat().st_size, digest)
        downloads[suffix] = "../dist/" + name
    if not any(suffix in downloads for platform, _, _, suffix in PACKAGES if platform != "browser"):
        raise ValueError("No local desktop package for " + version)
    return downloads


def render(release=None, *, local_version=None):
    if release:
        tag, link, downloads = release
        status = f'<p>稳定版 {html.escape(tag)} · <a href="{html.escape(link)}">查看发布说明</a></p>'
    elif local_version is not None:
        downloads = local_downloads(local_version)
        status = f"<p>本地测试版 {local_version} · 仅供本机使用</p>"
    else:
        downloads = {}
        status = ('<p>安装包正在准备中。现在可以体验网页示例，或按照'
                  '<a href="https://github.com/codephage2020/RiboTran/blob/main/docs/development.md#从源码运行">'
                  '开发指南</a>从源码运行。</p>')
    rows = []
    for platform, title, requirement, suffix in PACKAGES:
        links = "<span>准备中</span>"
        if suffix in downloads:
            if local_version:
                requirement += " · 本地测试版"
            url = html.escape(downloads[suffix])
            kind = suffix.rsplit(".", 1)[1].upper()
            links = (f'<div><a href="{url}" download aria-label="下载 {title} {kind}">下载 {kind} ↓</a>'
                     f'<a href="{url}.sha256" aria-label="{title} 校验文件">SHA-256</a></div>')
        rows.append(f'<li id="package-{platform}"><div><strong>{title}</strong>'
                    f'<small>{requirement}</small></div>{links}</li>')
    template = regular_file(SITE / "index.html").read_text(encoding="utf-8")
    version = release[0][1:] if release else local_version or plistlib.loads(
        regular_file(INFO).read_bytes())["CFBundleShortVersionString"]
    if not VERSION.fullmatch(version) or version.startswith("v"):
        raise ValueError("Unexpected site version")
    fields = {
        "version": version, "status": status, "packages": "\n".join(rows),
        "download_nav": "下载" if downloads else "版本",
        "primary_href": "#download" if downloads else "#playground",
        "primary_label": "下载 RiboTran" if downloads else "体验划词翻译",
        "platform_hint": "macOS · Windows · 浏览器扩展" if downloads else "网页示例 · 免安装",
        "secondary_href": "#playground" if downloads else "#download",
        "secondary_label": "在线试一试" if downloads else "查看版本与安装",
        "download_heading": "下载 RiboTran" if downloads else "RiboTran " + version,
    }
    for name, value in fields.items():
        template = template.replace("{{" + name + "}}", value)
    return template


def build(release=None, *, local_version=None):
    page = render(release, local_version=local_version)
    # Deploy only the public files listed here, even if a previous build left other data.
    assets = {name: regular_file(SITE / name) for name in FILES}
    assets["brand.svg"] = regular_file(ROOT / BRAND)
    assets["NOTICE.txt"] = regular_file(ROOT / "NOTICE")
    for name, source in EXAMPLES.items():
        encoded = base64.b64encode(regular_file(ROOT / source).read_bytes()).decode("ascii")
        page = page.replace("{{" + name + "}}", encoded)
    if OUTPUT.is_symlink() or OUTPUT.parent.is_symlink():
        raise ValueError("Expected a local build directory")
    if OUTPUT.exists():
        shutil.rmtree(OUTPUT)
    OUTPUT.mkdir(parents=True)
    for name, source in assets.items():
        shutil.copyfile(source, OUTPUT / name)
    (OUTPUT / "index.html").write_text(page, encoding="utf-8")
    label = f"(local preview {local_version})" if local_version else "(offline preview)"
    print("Built", OUTPUT / "index.html", release[0] if release else label)


def source_archive():
    """Keep a local copy of the inputs needed to rebuild the Pages site."""
    target = ROOT / "build/dist/RiboTran-pages-source.zip"
    target.parent.mkdir(parents=True, exist_ok=True)
    sources = (".github/workflows/pages.yml", "LICENSE", "NOTICE", BRAND, "packaging/Info.plist", "scripts/build-pages.py",
               "scripts/test-pages.py", "pages/index.html", *EXAMPLES.values(),
               *("pages/" + name for name in FILES))
    with ZipFile(target, "w", compression=ZIP_DEFLATED) as archive:
        for name in sources:
            archive.write(regular_file(ROOT / name), name)
    digest = hashlib.sha256(target.read_bytes()).hexdigest()
    target.with_suffix(".zip.sha256").write_text(f"{digest}  {target.name}\n", encoding="ascii")
    print("Staged", target)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--repository", type=repository, help="owner/public-distribution-repo")
    source.add_argument("--local-version", help="Preview verified local desktop packages and optional browser extension from build/dist")
    parser.add_argument("--tag", help="Require this tag to be the latest public release")
    parser.add_argument("--source-zip", action="store_true",
                        help="Also archive the Pages sources and build scripts")
    args = parser.parse_args()
    if args.tag and not args.repository:
        parser.error("--tag requires --repository")
    build(public_release(args.repository, args.tag) if args.repository else None, local_version=args.local_version)
    if args.source_zip:
        source_archive()
