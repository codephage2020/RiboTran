"""Verify native Mac deliverables and build the offline review package."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import subprocess
import tempfile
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


def verified_digest(path):
    manifest = path.with_name(path.name + ".sha256")
    regular(path)
    regular(manifest)
    checksum = manifest.read_bytes()
    actual = digest(path)
    require(re.fullmatch(rb"([0-9a-fA-F]{64})  " + re.escape(path.name.encode()) + rb"\n", checksum)
            and checksum[:64].decode().lower() == actual, f"Bad checksum for {path.name}")
    return actual


def app_contents(app):
    """Compare every bundle file and executable bit, including the signature resources."""
    require(app.is_dir() and not app.is_symlink(), "Expected RiboTran.app")
    entries = {}
    for path in app.rglob("*"):
        require(not path.is_symlink(), "Unexpected link in application")
        name = path.relative_to(app)
        if path.is_dir():
            entries[name] = None
        else:
            regular(path)
            entries[name] = (digest(path), path.stat().st_mode & 0o111)
    return entries


def check_developer_id(path, hardened):
    # Keep certificate names out of the job log.
    info = subprocess.run(["/usr/bin/codesign", "--display", "--verbose=4", path],
                          check=True, capture_output=True, text=True).stderr.splitlines()
    identity = os.environ.get("RIBOTRAN_CODESIGN_IDENTITY", "")
    require(identity.startswith("Developer ID Application: ") and f"Authority={identity}" in info,
            "Unexpected Developer ID signing identity")
    require(any(line.startswith("Timestamp=") for line in info), "Missing trusted timestamp")
    if hardened:
        require(any(line.startswith("CodeDirectory ") and "runtime" in line for line in info),
                "Missing hardened runtime")


def validate_volume(volume, preview):
    require({p.name for p in volume.iterdir()} == {"RiboTran.app", "Applications"},
            "Unexpected disk image contents")
    link = volume / "Applications"
    require(link.is_symlink() and os.readlink(link) == "/Applications", "Invalid Applications shortcut")
    app = volume / "RiboTran.app"
    built = ROOT / os.environ.get("RIBOTRAN_BUILD_DIR", "build") / "RiboTran.app"
    require(app_contents(app) == app_contents(built), "Disk image differs from the tested application")
    require((app / "Contents/Info.plist").read_bytes() == (ROOT / "packaging/Info.plist").read_bytes(),
            "Unexpected packaged Info.plist")
    binaries = app / "Contents/MacOS"
    names = {"ribotran", "RiboCapture", "RiboSpeech"}
    if not preview or (binaries / "RiboReading").exists():
        names.add("RiboReading")
    check_dir(binaries, names)
    subprocess.run(["/usr/bin/codesign", "--verify", "--deep", "--strict", app], check=True)
    for name in sorted(names):
        binary = binaries / name
        arch = subprocess.run(["/usr/bin/lipo", "-archs", binary], check=True,
                              capture_output=True, text=True).stdout.strip()
        require(arch == "arm64" and binary.stat().st_mode & 0o111, f"Expected executable arm64 {name}")
        if not preview:
            check_developer_id(binary, hardened=True)
    if not preview:
        subprocess.run(["/usr/sbin/spctl", "--assess", "--type", "execute", app], check=True)


def validate_image(path, preview):
    subprocess.run(["/usr/bin/hdiutil", "verify", "-quiet", path], check=True)
    if not preview:
        subprocess.run(["/usr/bin/codesign", "--verify", "--strict", path], check=True)
        check_developer_id(path, hardened=False)
        subprocess.run(["/usr/bin/xcrun", "stapler", "validate", path], check=True)
        subprocess.run(["/usr/sbin/spctl", "--assess", "--type", "open", "--context",
                        "context:primary-signature", path], check=True)
    volume = Path(tempfile.mkdtemp(prefix="ribotran-image-")).resolve()
    try:
        subprocess.run(["/usr/bin/hdiutil", "attach", "-quiet", "-readonly", "-nobrowse",
                        "-noautoopen", "-mountpoint", volume, path], check=True)
        try:
            validate_volume(volume, preview)
        finally:
            subprocess.run(["/usr/bin/hdiutil", "detach", "-quiet", volume], check=True)
    finally:
        # Never recursively remove a mount point, including after a failed detach.
        if volume.exists() and not volume.is_mount():
            volume.rmdir()


def validate_package(path, preview):
    checksum = verified_digest(path)
    if path.suffix == ".dmg":
        validate_image(path, preview)
        return checksum
    with ZipFile(path) as archive:
        require(sorted(archive.namelist()) == sorted(BROWSER), f"Unexpected files in {path.name}")
        require(all(0 < f.file_size < 256 * 1024 * 1024 and f.external_attr >> 28 != 10
                    for f in archive.infolist()), "Invalid ZIP member")
        require(archive.testzip() is None, "Corrupt ZIP")
        for name in BROWSER:
            source = ROOT / name if name == "NOTICE" else ROOT / "packaging/browser-extension" / name
            require(archive.read(name) == source.read_bytes(), f"Unexpected {name} in {path.name}")
    return checksum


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


def package_names(v, preview):
    suffix = "-local" if preview else ""
    return [f"RiboTran-{v}-macOS-arm64{suffix}.dmg", f"RiboTran-{v}-browser.zip"]


def receipt(folder, v, mode, sha):
    require(re.fullmatch("[0-9a-f]{40}", sha) and mode in ("preview", "draft"), "Invalid run")
    packages = package_names(v, mode == "preview")
    check_dir(folder, ["commit.txt", *pairs([*packages, "RiboTran-pages-source.zip"])])
    require((folder / "commit.txt").read_text(encoding="ascii").strip() == sha, "Commit mismatch")
    verified_digest(folder / "RiboTran-pages-source.zip")
    return dict(version=v, sha=sha, mode=mode, folder=folder.name,
                files={name: validate_package(folder / name, mode == "preview") for name in packages})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("version", "verify", "receipt", "site"))
    parser.add_argument("folder", nargs="?", type=Path)
    parser.add_argument("--mode", choices=("local", "public"))
    args = parser.parse_args()
    if args.action in ("verify", "receipt") and not args.folder:
        parser.error("Specify the package folder")
    if args.action == "verify" and not args.mode:
        parser.error("Specify --mode local or --mode public")
    v = version()
    print(f"RiboTran v{v}")
    if args.action == "site":
        preview_zip(ROOT / f"build/RiboTran-{v}-site-preview.zip")
    elif args.action == "verify":
        preview = args.mode == "local"
        for name in package_names(v, preview):
            validate_package(args.folder / name, preview)
        print("Verified the mounted application, browser extension and checksums")
    elif args.action == "receipt":
        result = receipt(args.folder, v, os.environ["RELEASE_MODE"], os.environ["GITHUB_SHA"])
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
            print("receipt=" + json.dumps(result, separators=(",", ":")), file=output)


if __name__ == "__main__":
    main()
