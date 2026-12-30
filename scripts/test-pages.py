"""Exercise the release-page gate with synthetic GitHub responses, offline."""
import base64
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import unittest
from urllib.error import HTTPError
from unittest.mock import patch
from zipfile import ZipFile

spec = importlib.util.spec_from_file_location("pages", Path(__file__).with_name("build-pages.py"))
pages = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pages)

REPO = "example/RiboTran"
PROJECT = "https://github.com/codephage2020/RiboTran"
ROOT = f"https://github.com/{REPO}/releases/download/v1.2.3/"
PAYLOAD = b"release data" * 100000
DIGEST = hashlib.sha256(PAYLOAD).hexdigest()


def asset(name):
    return dict(name=name, state="uploaded", size=len(PAYLOAD), digest="sha256:" + DIGEST,
                browser_download_url=ROOT + name)


class PagesTest(unittest.TestCase):
    def setUp(self):
        self.names = ["RiboTran-1.2.3-" + suffix for _, _, _, suffix in pages.PACKAGES]
        self.release = dict(tag_name="v1.2.3", draft=False, prerelease=False,
                            assets=[asset(name + ext) for name in self.names for ext in ("", ".sha256")])
        self.checksum = DIGEST
        self.payload = PAYLOAD

    def load(self, tag="v1.2.3"):
        def response(url, limit):
            if url == f"https://api.github.com/repos/{REPO}/releases/latest":
                return json.dumps(self.release).encode()
            self.assertTrue(url.startswith(ROOT) and url.endswith(".sha256"))
            return f"{self.checksum}  {url[len(ROOT):-7]}\r\n".encode()

        def download(request, timeout):
            self.assertIn(request.full_url, [ROOT + name for name in self.names])
            self.assertFalse(request.has_header("Authorization"))
            return io.BytesIO(self.payload)

        with patch.object(pages, "fetch", response), patch.object(pages.urllib.request, "urlopen", download):
            return pages.render(pages.public_release(REPO, tag))

    def test_preview_has_no_downloads_or_private_files(self):
        with TemporaryDirectory() as temp, patch.object(pages, "OUTPUT", Path(temp) / "out"):
            pages.OUTPUT.mkdir()
            (pages.OUTPUT / "private.log").touch()
            pages.build()
            self.assertEqual({p.name for p in pages.OUTPUT.iterdir()},
                             {"index.html", "brand.svg", "NOTICE.txt", *pages.FILES})
            self.assertEqual((pages.OUTPUT / "NOTICE.txt").read_bytes(), (pages.ROOT / "NOTICE").read_bytes())
            text = (pages.OUTPUT / "index.html").read_text(encoding="utf-8")
            self.assertCountEqual(re.findall(r'href="(https?://[^"]+)"', text), [
                "https://codephage2020.github.io/RiboTran/", PROJECT, PROJECT,
                PROJECT + "/blob/main/docs/integrations.md", PROJECT + "/blob/main/docs/usage.md",
                PROJECT + "/blob/main/docs/development.md#从源码运行", PROJECT + "/issues",
            ])
            self.assertNotIn("{{", text)
            self.assertLess(text.index('src="./open-service.js"'), text.index('src="./main.js"'))
            for name, source in pages.EXAMPLES.items():
                encoded = re.search(rf'data-{name}="([^"]+)"', text).group(1)
                self.assertEqual(base64.b64decode(encoded, validate=True), (pages.ROOT / source).read_bytes())
            self.assertNotIn("-local", text)
            self.assertIn('id="download"', text)
            self.assertIn('class="primary" href="#playground"><span>体验划词翻译</span>', text)
            self.assertNotIn(' download ', text)
            self.assertNotIn("下载 RiboTran", text)
            self.assertIn("安装包正在准备中", text)
            self.assertEqual(text.count("<span>准备中</span>"), 3)
            version = pages.plistlib.loads(pages.INFO.read_bytes())["CFBundleShortVersionString"]
            self.assertIn(f'RiboTran {version} <span>macOS', text)

    def test_navigation_and_service_screens_are_in_the_bundle(self):
        text = pages.render()
        anchors = re.findall(r'\bid="([^"]+)"', text)
        self.assertEqual(len(anchors), len(set(anchors)))
        for target in re.findall(r'\bhref="#([^"]+)"', text):
            self.assertIn(target, anchors)
        self.assertIn('id="open-service"', text)
        self.assertLess(text.index('id="open-service"'), text.index('id="playground"'))
        for image in ("services.png", "dark-services.png"):
            self.assertIn(image, pages.FILES)
            self.assertTrue((pages.SITE / image).read_bytes().startswith(b"\x89PNG"))

    def test_desktop_buttons_use_only_verified_installers(self):
        text = self.load()
        self.assertIn('class="primary" href="#download"><span>下载 RiboTran</span>', text)
        self.assertIn("RiboTran 1.2.3 <span>macOS", text)
        self.assertNotIn("安装包正在准备中", text)
        for i, platform in enumerate(("mac", "win", "browser")):
            row = text.split(f'id="package-{platform}"', 1)[1].split("</li>", 1)[0]
            links = re.findall(r'href="([^"]+)" download', row)
            self.assertEqual(links, [ROOT + self.names[i]])
        self.assertNotIn("../dist/", text)

    def test_local_installers_require_explicit_preview_and_matching_checksums(self):
        with TemporaryDirectory() as temp, patch.object(pages, "ROOT", Path(temp).resolve()):
            dist = pages.ROOT / "build/dist"
            dist.mkdir(parents=True)
            for name in ("RiboTran-1.2.3-macOS-arm64-local.dmg", "RiboTran-1.2.3-Windows-x64-local.zip"):
                (dist / name).write_bytes(PAYLOAD)
                (dist / (name + ".sha256")).write_text(f"{DIGEST}  {name}\n", encoding="ascii")
                self.assertIn(f'href="../dist/{name}" download', pages.render(local_version="1.2.3"))
            self.assertNotIn("-local", pages.render())
            self.assertNotIn("-local", self.load())
            for version in ("1.2.4", "../1.2.3"):
                with self.assertRaises(ValueError):
                    pages.render(local_version=version)
            (dist / name).write_bytes(b"modified")
            with self.assertRaises(ValueError):
                pages.render(local_version="1.2.3")

    def test_local_extension_link_requires_a_desktop_build_and_verified_checksums(self):
        with TemporaryDirectory() as temp, patch.object(pages, "ROOT", Path(temp).resolve()):
            dist = pages.ROOT / "build/dist"
            dist.mkdir(parents=True)
            extension = "RiboTran-1.2.3-browser.zip"
            desktop = "RiboTran-1.2.3-macOS-arm64-local.dmg"
            for name in (extension, desktop):
                (dist / name).write_bytes(PAYLOAD)
                (dist / (name + ".sha256")).write_text(f"{DIGEST}  {name}\n", encoding="ascii")
                if name == extension:
                    with self.assertRaisesRegex(ValueError, "No local desktop package"):
                        pages.render(local_version="1.2.3")
            preview = pages.render(local_version="1.2.3")
            self.assertIn(f'href="../dist/{extension}" download', preview)
            self.assertIn(f'href="../dist/{extension}.sha256"', preview)
            self.assertNotIn("../dist/", pages.render())
            (dist / extension).write_bytes(b"modified")
            with self.assertRaises(ValueError):
                pages.render(local_version="1.2.3")

    def test_project_links_are_independent_of_the_distribution_repo(self):
        for text in (pages.render(), self.load()):
            nav = text.split("<nav ", 1)[1].split("</nav>", 1)[0]
            download = text.split('id="download"', 1)[1].split("</section>", 1)[0]
            self.assertIn(f'href="{PROJECT}"', nav)
            self.assertIn(f'href="{PROJECT}">github.com/codephage2020/RiboTran</a>', download)

    def test_build_rejects_symlinked_inputs_before_replacing_the_site(self):
        for name in ("index.html", "style.css"):
            with self.subTest(name=name), TemporaryDirectory() as temp:
                root = Path(temp).resolve()
                site = root / "pages"
                site.mkdir()
                marker = root / "unlisted"
                marker.touch()
                for source in ("index.html", *pages.FILES):
                    if source != name:
                        (site / source).touch()
                try:
                    (site / name).symlink_to(marker)
                except OSError as error:
                    if getattr(error, "winerror", None) == 1314:
                        self.skipTest("Creating symbolic links requires Windows developer mode")
                    raise
                with patch.object(pages, "SITE", site), patch.object(pages, "OUTPUT", root / "out"):
                    with self.assertRaisesRegex(ValueError, "regular file"):
                        pages.build()
                    self.assertFalse(pages.OUTPUT.exists())

    def test_download_links_only_known_packages_and_checksums(self):
        self.release["assets"].append(asset("RiboTran-1.2.3-macOS-arm64-local.dmg"))
        self.checksum = self.checksum.upper()
        text = self.load()
        for name in self.names:
            self.assertIn('href="' + ROOT + name + '"', text)
            self.assertIn('href="' + ROOT + name + '.sha256"', text)
        self.assertNotIn("-local", text)
        self.assertIn("稳定版 v1.2.3", text)

    def test_public_source_bundle_contains_only_release_site_files(self):
        expected = {".github/workflows/pages.yml", "LICENSE", "NOTICE",
                    "packaging/icons/RiboTran.svg", "packaging/Info.plist", "scripts/build-pages.py",
                    "scripts/test-pages.py", "pages/index.html", "pages/main.js",
                    "pages/open-service.js", "crates/macos/src/ocr/prepare.png",
                    "crates/app/src/api/qr.png",
                    "pages/style.css", "pages/reply.png", "pages/settings.png",
                    "pages/services.png", "pages/dark-services.png",
                    "pages/translate.png", "pages/dark-translate.png",
                    "pages/dark-reply.png", "pages/dark-settings.png"}
        with TemporaryDirectory() as temp, patch.object(pages, "ROOT", Path(temp).resolve()):
            for name in [*expected, "crates/app/src/app.rs", "pages/test.log", "build/recheck/report.html"]:
                path = pages.ROOT / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(name, encoding="utf-8")
            pages.source_archive()
            bundle = pages.ROOT / "build/dist/RiboTran-pages-source.zip"
            digest = hashlib.sha256(bundle.read_bytes()).hexdigest()
            self.assertEqual(bundle.with_suffix(".zip.sha256").read_text(), f"{digest}  {bundle.name}\n")
            with ZipFile(bundle) as archive:
                self.assertEqual(set(archive.namelist()), expected)
                self.assertIsNone(archive.testzip())

    def test_reject_a_release_with_only_local_builds(self):
        self.release["assets"] = [asset("RiboTran-1.2.3-macOS-arm64-local.dmg")]
        with self.assertRaises(ValueError):
            self.load()

    def test_require_both_platforms_and_extension(self):
        self.release["assets"] = self.release["assets"][:2]
        with self.assertRaises(ValueError):
            self.load()

    def test_only_empty_public_repository_can_fall_back_to_preview(self):
        missing = HTTPError("url", 404, "missing", {}, None)
        with patch.object(pages, "fetch", side_effect=[missing, b"[]"]):
            self.assertIsNone(pages.public_release(REPO))
        with patch.object(pages, "fetch", side_effect=[missing, b"[]"]):
            with self.assertRaises(HTTPError):
                pages.public_release(REPO, "v1.2.3")
        with patch.object(pages, "fetch", side_effect=[missing, missing]):
            with self.assertRaises(HTTPError):
                pages.public_release(REPO)
        with patch.object(pages, "fetch", side_effect=[missing, b'[{"draft":true,"prerelease":false}]']):
            self.assertIsNone(pages.public_release(REPO))
        with patch.object(pages, "fetch", side_effect=[missing, b'[{"draft":false,"prerelease":false}]']):
            with self.assertRaises(HTTPError):
                pages.public_release(REPO)

    def test_metadata_credentials_stay_off_redirects_and_downloads(self):
        api = f"https://api.github.com/repos/{REPO}/releases"
        def respond(request, timeout):
            if request.full_url in (api, api + "/latest"):
                self.assertEqual(request.get_header("Authorization"), "Bearer test-only")
                redirected = pages.urllib.request.HTTPRedirectHandler().redirect_request(
                    request, None, 302, "redirect", {}, "https://example.org/elsewhere")
                self.assertFalse(redirected.has_header("Authorization"))
            else:
                self.assertFalse(request.has_header("Authorization"))
            return io.BytesIO(PAYLOAD)

        with patch.dict(os.environ, RIBOTRAN_PAGES_TOKEN="test-only"), \
                patch.object(pages.urllib.request, "urlopen", respond):
            for url in (api, api + "/latest", api + "/assets/123", ROOT + self.names[0] + ".sha256",
                        api.replace("api.github.com", "api.github.com.example.org")):
                pages.fetch(url, len(PAYLOAD))
            pages.verify_package(ROOT + self.names[0], len(PAYLOAD), DIGEST)

    def test_reject_non_stable_and_stale_releases(self):
        for change in ({"draft": True}, {"prerelease": True},
                       {"tag_name": "v1.2.3-beta"}, {"tag_name": "v1.2.3/anything"}):
            with patch.dict(self.release, change), self.assertRaises(ValueError):
                self.load("")
        with self.assertRaises(ValueError):
            self.load("v1.2.2")

    def test_reject_incomplete_or_misdirected_assets(self):
        for change in ({"size": 0}, {"state": "new"}, {"browser_download_url": "https://example.com/a"}):
            with patch.dict(self.release["assets"][0], change), self.assertRaises(ValueError):
                self.load()
        self.release["assets"].pop()
        with self.assertRaises(ValueError):
            self.load()
        self.release["assets"] = []
        with self.assertRaises(ValueError):
            self.load()

    def test_verify_bytes_with_and_without_github_digest(self):
        for digest in (None, "sha256:" + DIGEST):
            with self.subTest(digest=digest), patch.dict(self.release["assets"][0], digest=digest):
                self.payload = PAYLOAD
                self.assertIn(self.names[0], self.load())
                for content in (b"", PAYLOAD[:-1], PAYLOAD + b".", PAYLOAD[:-1] + b"!"):
                    self.payload = content
                    with self.assertRaises(ValueError):
                        self.load()

    def test_reject_missing_or_wrong_hash(self):
        for digest in ("", "12" * 32):
            self.checksum = digest
            with self.assertRaises(ValueError):
                self.load()


if __name__ == "__main__":
    unittest.main()
