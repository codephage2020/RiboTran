"""Verify native Mac deliverables and build the offline review package."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import subprocess
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED

ROOT = Path(__file__).resolve().parents[1]
BROWSER = {"NOTICE", "manifest.json", "popup.html", "popup.js", "background.js",
           "waiting.js", "content.js", "icon-16.png", "icon-32.png", "icon-48.png", "icon-128.png"}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def version():
    with (ROOT / "packaging/Info.plist").open("rb") as source:
        value = plistlib.load(source)["CFBundleShortVersionString"]
    require(re.fullmatch(r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}", value), "Invalid app version")
    cargo = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    package = re.search(r"^\[workspace\.package\]\s*([^\[]+)", cargo, re.M)
    require(package and re.findall(r'^version\s*=\s*"([^"]+)"$', package[1], re.M) == [value],
            "Cargo.toml and Info.plist disagree")
    notes = ROOT / "docs" / "releases" / f"{value}.md"
    regular(notes)
    require(notes.read_text(encoding="utf-8").startswith(f"# RiboTran {value}\n\n"),
            "Release notes and Info.plist disagree")
    lock = (ROOT / "Cargo.lock").read_text(encoding="utf-8")
    require(re.findall(r'^name = "ribotran"\nversion = "([^"]+)"$', lock, re.M) == [value],
            "Cargo.lock and Info.plist disagree")
    manifest = json.loads((ROOT / "packaging/browser-extension/manifest.json").read_text(encoding="utf-8"))
    require(manifest.get("version") == value, "browser-extension manifest.json and Info.plist disagree")
    return value


def pairs(files):
    return [name + ext for name in files for ext in ("", ".sha256")]


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def regular(path):
    require(not path.is_symlink() and path.is_file() and path.stat().st_size > 0,
            f"Missing or unexpected file {path.name}")


def check_dir(folder, expected):
    require(folder.is_dir() and folder.resolve() == folder, f"Expected a local directory {folder.name}")
    require({f.name for f in folder.iterdir()} == set(expected), f"Unexpected contents in {folder.name}")
    for name in expected:
        regular(folder / name)


def validate_package(path, preview):
    checksum = path.with_name(path.name + ".sha256").read_bytes()
    require(re.fullmatch(rb"([0-9a-fA-F]{64})  " + re.escape(path.name.encode()) + rb"\n", checksum)
            and checksum[:64].decode().lower() == digest(path), f"Bad checksum for {path.name}")
    if path.suffix == ".dmg":
        subprocess.run(["/usr/bin/hdiutil", "verify", "-quiet", path], check=True)
        if not preview:
            subprocess.run(["/usr/bin/codesign", "--verify", "--strict", path], check=True)
            subprocess.run(["/usr/bin/xcrun", "stapler", "validate", path], check=True)
            subprocess.run(["/usr/sbin/spctl", "--assess", "--type", "open", "--context",
                            "context:primary-signature", path], check=True)
        return
    with ZipFile(path) as archive:
        require(sorted(archive.namelist()) == sorted(BROWSER), f"Unexpected files in {path.name}")
        require(all(0 < f.file_size < 256 * 1024 * 1024 and f.external_attr >> 28 != 10
                    for f in archive.infolist()), "Invalid ZIP member")
        require(archive.testzip() is None, "Corrupt ZIP")
        for name in BROWSER:
            source = ROOT / name if name == "NOTICE" else ROOT / "packaging/browser-extension" / name
            require(archive.read(name) == source.read_bytes(), f"Unexpected {name} in {path.name}")


def preview_zip(target):
    # A preview contains the rendered site only. Keep its bytes stable across retries.
    from importlib.util import module_from_spec, spec_from_file_location
    spec = spec_from_file_location("pages", ROOT / "scripts/build-pages.py")
    pages = module_from_spec(spec)
    spec.loader.exec_module(pages)
    files = ["index.html", "brand.svg", "NOTICE.txt", *pages.FILES]
    check_dir(pages.OUTPUT, files)
    with ZipFile(target, "x") as output:
        for name in files:
            output.writestr(ZipInfo(name), (pages.OUTPUT / name).read_bytes(), compress_type=ZIP_DEFLATED)
    target.with_name(target.name + ".sha256").write_text(f"{digest(target)}  {target.name}\n", encoding="ascii")


def receipt(folder, v, mode, sha):
    require(re.fullmatch("[0-9a-f]{40}", sha) and mode in ("preview", "draft"), "Invalid run")
    suffix = "-local" if mode == "preview" else ""
    packages = [f"RiboTran-{v}-macOS-arm64{suffix}.dmg", f"RiboTran-{v}-browser.zip"]
    check_dir(folder, ["commit.txt", *pairs([*packages, "RiboTran-pages-source.zip"])])
    require((folder / "commit.txt").read_text(encoding="ascii").strip() == sha, "Commit mismatch")
    for name in packages:
        validate_package(folder / name, mode == "preview")
    return dict(version=v, sha=sha, mode=mode, folder=folder.name,
                files={name: digest(folder / name) for name in packages})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("version", "receipt", "site"))
    parser.add_argument("folder", nargs="?", type=Path)
    args = parser.parse_args()
    v = version()
    print(f"RiboTran v{v}")
    if args.action == "site":
        preview_zip(ROOT / f"build/RiboTran-{v}-site-preview.zip")
    elif args.action == "receipt":
        result = receipt(args.folder, v, os.environ["RELEASE_MODE"], os.environ["GITHUB_SHA"])
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
            print("receipt=" + json.dumps(result, separators=(",", ":")), file=output)


if __name__ == "__main__":
    main()
