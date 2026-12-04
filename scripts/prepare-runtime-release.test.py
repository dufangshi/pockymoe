#!/usr/bin/env python3
import contextlib
import hashlib
import importlib.util
import io
from pathlib import Path
import tempfile
import unittest
import zipfile

spec = importlib.util.spec_from_file_location('native_release', Path(__file__).with_name('prepare-runtime-release.py'))
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)

class RuntimeReleaseTest(unittest.TestCase):
    def fixture(self, root, windows=True):
        artifacts, web = root / 'artifacts', root / 'web'
        for platform in release.platforms(windows):
            binary = release.PLATFORMS[platform][0]
            target = artifacts / platform / binary
            target.parent.mkdir(parents=True)
            target.write_bytes(platform.encode())
        web.mkdir()
        (web / 'index.html').write_text('<html>Native web</html>')
        (web / 'assets').mkdir()
        (web / 'assets/app.js').write_text('console.log("web")')
        return artifacts, web

    def test_complete_deterministic_assets_and_checksums(self):
        with tempfile.TemporaryDirectory() as tmp, contextlib.redirect_stdout(io.StringIO()):
            root = Path(tmp)
            artifacts, web = self.fixture(root)
            first, second = root / 'first', root / 'second'
            release.prepare(artifacts, web, first, '0.12.75', True)
            release.prepare(artifacts, web, second, '0.12.75', True)
            self.assertEqual(len(list(first.iterdir())), 9)
            self.assertEqual((first / 'setup.sh').read_bytes(), Path(release.__file__).with_name('setup.sh').read_bytes())
            for asset in first.iterdir():
                self.assertEqual(asset.read_bytes(), (second / asset.name).read_bytes())
            for entry in (first / 'SHA256SUMS').read_text().splitlines():
                digest, name = entry.split()
                self.assertEqual(digest, hashlib.sha256((first / name).read_bytes()).hexdigest())
            with zipfile.ZipFile(first / 'remote-codex-web.zip') as archive:
                self.assertEqual(sorted(archive.namelist()), ['assets/app.js', 'index.html'])

    def test_partial_platform_release_is_rejected(self):
        for windows, missing in [(True, 'linux-arm64-gnu/pockymoe'), (True, 'win32-x64-msvc/pockymoe.exe'),
                                 (False, 'darwin-arm64/pockymoe')]:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                artifacts, web = self.fixture(root, windows)
                (artifacts / missing).unlink()
                with self.assertRaisesRegex(ValueError, 'Missing native release artifact'):
                    release.prepare(artifacts, web, root / 'output', '0.12.75', windows)
                self.assertFalse((root / 'output').exists())

    def test_a_release_without_windows_has_every_other_platform_and_no_windows_asset(self):
        with tempfile.TemporaryDirectory() as tmp, contextlib.redirect_stdout(io.StringIO()):
            root = Path(tmp)
            artifacts, web = self.fixture(root, windows=False)
            release.prepare(artifacts, web, root / 'output', '0.12.75', False)
            names = sorted(asset.name for asset in (root / 'output').iterdir())
            self.assertEqual(names, ['SHA256SUMS', 'remote-codex-darwin-arm64', 'remote-codex-linux-arm64-gnu',
                                     'remote-codex-linux-x64-gnu', 'remote-codex-web.zip', 'runtime-version.txt',
                                     'setup.ps1', 'setup.sh'])
            listed = [line.split()[1] for line in (root / 'output/SHA256SUMS').read_text().splitlines()]
            self.assertEqual(listed, [name for name in names if name != 'SHA256SUMS'])

    def test_artifacts_must_match_the_planned_platforms(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            artifacts, web = self.fixture(root, windows=True)
            # A Windows build that this release did not ask for.
            with self.assertRaisesRegex(ValueError, 'Unexpected native release artifacts: win32-x64-msvc'):
                release.prepare(artifacts, web, root / 'output', '0.12.75', False)
            self.assertFalse((root / 'output').exists())

if __name__ == '__main__':
    unittest.main()
