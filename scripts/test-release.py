"""Native release checks using the repository's actual browser extension files."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import release


class PackageTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.sha = "a" * 40
        self.version = release.version()
        self.dmg = self.root / f"RiboTran-{self.version}-macOS-arm64-local.dmg"
        self.browser = self.root / f"RiboTran-{self.version}-browser.zip"
        self.dmg.write_bytes(b"DMG fixture")
        site = self.root / "RiboTran-pages-source.zip"
        site.write_bytes(b"site fixture")
        with ZipFile(self.browser, "w") as package:
            for name in release.BROWSER:
                source = release.ROOT if name == "NOTICE" else release.ROOT / "packaging/browser-extension"
                package.write(source / name, name)
        for path in (site, self.dmg, self.browser):
            self.manifest(path)
        (self.root / "commit.txt").write_text(self.sha + "\n")

    def manifest(self, path):
        (self.root / (path.name + ".sha256")).write_text(f"{release.digest(path)}  {path.name}\n")

    def test_release_version_covers_workspace_and_notes(self):
        paths = ["Cargo.toml", "Cargo.lock", "packaging/Info.plist",
                 "packaging/browser-extension/manifest.json", f"docs/releases/{self.version}.md"]
        for name in paths:
            path = self.root / name
            path.parent.mkdir(exist_ok=True, parents=True)
            path.write_bytes((release.ROOT / name).read_bytes())
        with patch.object(release, "ROOT", self.root):
            self.assertEqual(release.version(), self.version)
            for name in [paths[0], paths[-1]]:
                path = self.root / name
                contents = path.read_text(encoding="utf-8")
                path.write_text(contents.replace(self.version, "99.99.99"), encoding="utf-8")
                with self.assertRaises(ValueError):
                    release.version()
                path.write_text(contents, encoding="utf-8")

    def test_preview_receipt_and_commit_binding(self):
        with patch.object(release.subprocess, "run") as check:
            result = release.receipt(self.root, self.version, "preview", self.sha)
            self.assertEqual(result["files"], {p.name: release.digest(p) for p in [self.browser, self.dmg]})
            self.assertEqual(check.call_count, 1)
            with self.assertRaises(ValueError):
                release.receipt(self.root, self.version, "preview", "b" * 40)
            with self.assertRaises(ValueError):
                release.receipt(self.root, self.version, "draft", self.sha)

    def test_signed_mode_requires_all_apple_checks(self):
        with patch.object(release.subprocess, "run") as check:
            release.validate_package(self.dmg, False)
            self.assertEqual([Path(c.args[0][0]).name for c in check.call_args_list],
                             ["hdiutil", "codesign", "xcrun", "spctl"])
            self.assertTrue(all(c.kwargs["check"] for c in check.call_args_list))

    def test_reject_checksum_tampering_and_additional_files(self):
        self.browser.with_suffix(".zip.sha256").write_text(release.digest(self.browser) + "  other.zip\n")
        with self.assertRaises(ValueError):
            release.validate_package(self.browser, True)
        self.manifest(self.browser)
        with ZipFile(self.browser, "a") as package:
            package.writestr("../unexpected", "fixture")
        with self.assertRaises(ValueError):
            release.validate_package(self.browser, True)
        self.manifest(self.browser)
        with self.assertRaises(ValueError):
            release.validate_package(self.browser, True)
        with self.assertRaises(ValueError):
            release.receipt(self.root, self.version, "check", self.sha)


class PowerShellEncodingTest(unittest.TestCase):
    def test_windows_scripts_use_powershell_5_safe_encoding(self):
        for path in (release.ROOT / "scripts").glob("*.ps1"):
            data = path.read_bytes()
            with self.subTest(path=path.name):
                self.assertTrue(
                    data.isascii() or data.startswith(b"\xef\xbb\xbf"),
                    f"{path.name} needs ASCII or a UTF-8 BOM for Windows PowerShell 5.1",
                )


if __name__ == "__main__":
    unittest.main()
