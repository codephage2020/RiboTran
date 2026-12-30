"""Native release checks using the repository's actual browser extension files."""
import os
from pathlib import Path
import shutil
from subprocess import CompletedProcess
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
        with patch.object(release, "validate_image") as check:
            result = release.receipt(self.root, self.version, "preview", self.sha)
            self.assertEqual(result["files"], {p.name: release.digest(p) for p in [self.browser, self.dmg]})
            check.assert_called_once_with(self.dmg, True)
            with self.assertRaises(ValueError):
                release.receipt(self.root, self.version, "preview", "b" * 40)
            with self.assertRaises(ValueError):
                release.receipt(self.root, self.version, "draft", self.sha)
            (self.root / "RiboTran-pages-source.zip").write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "Bad checksum"):
                release.receipt(self.root, self.version, "preview", self.sha)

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


@unittest.skipIf(os.name == "nt", "Disk image fixtures require POSIX links and executable bits")
class ImageTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.image = self.root / "archive.dmg"
        self.volume = self.root / "mount"
        self.volume.mkdir()
        (self.volume / "Applications").symlink_to("/Applications")
        self.app = self.volume / "RiboTran.app"
        self.binaries = self.app / "Contents/MacOS"
        self.binaries.mkdir(parents=True)
        shutil.copyfile(release.ROOT / "packaging/Info.plist", self.app / "Contents/Info.plist")
        for name in ("ribotran", "RiboReading", "RiboSpeech", "RiboCapture"):
            binary = self.binaries / name
            binary.write_bytes(name.encode())
            binary.chmod(0o755)
        self.built = self.root / "built/RiboTran.app"
        shutil.copytree(self.app, self.built)
        identity = "Developer ID Application: Test Only (EXAMPLE)"
        env = patch.dict(os.environ, RIBOTRAN_BUILD_DIR=str(self.built.parent),
                         RIBOTRAN_CODESIGN_IDENTITY=identity)
        env.start()
        self.addCleanup(env.stop)
        self.info = f"Authority={identity}\nTimestamp=Example\nCodeDirectory v=20500 flags=0x10000(runtime)\n"
        calls = patch.object(release.subprocess, "run", side_effect=self.command)
        self.run_tool = calls.start()
        self.addCleanup(calls.stop)
        self.arch = "arm64"

    def command(self, args, **kwargs):
        self.assertTrue(kwargs["check"])
        return CompletedProcess(args, 0, self.arch, self.info)

    def test_signed_mode_checks_ticket_gatekeeper_and_mounted_signatures(self):
        with patch.object(release, "validate_volume") as volume:
            release.validate_image(self.image, False)
            calls = [c.args[0] for c in self.run_tool.call_args_list]
            self.assertEqual([Path(c[0]).name for c in calls],
                             ["hdiutil", "codesign", "codesign", "xcrun", "spctl", "hdiutil", "hdiutil"])
            self.assertEqual(calls[3][1:3], ["stapler", "validate"])
            self.assertIn("open", calls[4])
            self.assertIn("-readonly", calls[-2])
            self.assertIn("-nobrowse", calls[-2])
            volume.assert_called_once_with(calls[-2][-2], False)
            self.assertEqual(calls[-1][1:], ["detach", "-quiet", calls[-2][-2]])
        self.run_tool.reset_mock()
        release.validate_volume(self.volume, False)
        calls = [c.args[0] for c in self.run_tool.call_args_list]
        self.assertEqual({c[-1].name for c in calls if "--display" in c},
                         {"ribotran", "RiboReading", "RiboSpeech", "RiboCapture"})
        self.assertIn("execute", calls[-1])

    def test_detach_and_remove_private_mount_point_even_when_verification_fails(self):
        with patch.object(release, "validate_volume", side_effect=ValueError("wrong image")):
            with self.assertRaisesRegex(ValueError, "wrong image"):
                release.validate_image(self.image, True)
        calls = [c.args[0] for c in self.run_tool.call_args_list]
        mount = calls[-2][-2]
        self.assertEqual(calls[-1][1:], ["detach", "-quiet", mount])
        self.assertFalse(mount.exists())

    def test_wrong_identity_timestamp_runtime_or_architecture_fails(self):
        details = self.info
        for field in ("Authority=", "Timestamp=", "runtime"):
            self.info = details.replace(field, "missing")
            with self.subTest(field=field), self.assertRaises(ValueError):
                release.validate_volume(self.volume, False)
        self.info = details
        self.arch = "x86_64"
        with self.assertRaisesRegex(ValueError, "arm64"):
            release.validate_volume(self.volume, True)

    def test_reject_changed_executables_permissions_or_install_shortcut(self):
        binary = self.binaries / "ribotran"
        binary.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "differs"):
            release.validate_volume(self.volume, True)
        binary.write_bytes(b"ribotran")
        binary.chmod(0o644)
        with self.assertRaisesRegex(ValueError, "differs"):
            release.validate_volume(self.volume, True)
        binary.chmod(0o755)
        link = self.volume / "Applications"
        link.unlink()
        link.symlink_to("/tmp")
        with self.assertRaisesRegex(ValueError, "shortcut"):
            release.validate_volume(self.volume, True)

    def test_only_local_images_may_omit_the_reader(self):
        for app in (self.built, self.app):
            (app / "Contents/MacOS/RiboReading").unlink()
        release.validate_volume(self.volume, True)
        with self.assertRaisesRegex(ValueError, "Unexpected contents"):
            release.validate_volume(self.volume, False)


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
