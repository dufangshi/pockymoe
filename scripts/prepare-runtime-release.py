#!/usr/bin/env python3
"""Assemble one immutable, complete GitHub runtime release; no npm packages.

Windows is built only when the owner asks for it (`--windows true`); without
it the release has every other platform and no Windows asset.
"""
import argparse
import hashlib
import json
import pathlib
import re
import shutil
import zipfile

PLATFORMS = {
    'darwin-arm64': ('pockymoe', 'remote-codex-darwin-arm64'),
    'linux-arm64-gnu': ('pockymoe', 'remote-codex-linux-arm64-gnu'),
    'linux-x64-gnu': ('pockymoe', 'remote-codex-linux-x64-gnu'),
    'win32-x64-msvc': ('pockymoe.exe', 'remote-codex-win32-x64-msvc-cli.exe'),
}
WINDOWS = 'win32-x64-msvc'
# The install scripts ship with the release so README commands can fetch them
# from releases/latest/download instead of a Web origin.
SCRIPTS = pathlib.Path(__file__).resolve().parent
SETUP_SCRIPTS = ('setup.sh', 'setup.ps1')

def platforms(windows):
    """The platform keys a release carries: all of them, or all but Windows."""
    return [key for key in PLATFORMS if windows or key != WINDOWS]

def prepare(artifacts, web, out, version, windows):
    if not re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+', version):
        raise ValueError('A stable runtime version is required')
    if not (web / 'index.html').is_file():
        raise ValueError('Web build is incomplete: no index.html')
    keys = platforms(windows)
    # An artifact the plan did not ask for means the build and the plan disagree.
    unexpected = sorted(path.name for path in artifacts.iterdir() if path.name not in keys) if artifacts.is_dir() else []
    if unexpected:
        raise ValueError(f'Unexpected native release artifacts: {", ".join(unexpected)}')
    binaries = [(artifacts / key / PLATFORMS[key][0], PLATFORMS[key][1]) for key in keys]
    for source, _ in binaries:
        if not source.is_file() or source.stat().st_size == 0:
            raise ValueError(f'Missing native release artifact: {source}')
    out.mkdir(parents=True, exist_ok=False)
    for source, target in binaries:
        shutil.copyfile(source, out / target)
        (out / target).chmod(0o755)
    for name in SETUP_SCRIPTS:
        shutil.copyfile(SCRIPTS / name, out / name)
    with zipfile.ZipFile(out / 'remote-codex-web.zip', 'w', compression=zipfile.ZIP_DEFLATED) as archive:
        for source in sorted(web.rglob('*')):
            if source.is_symlink():
                raise ValueError(f'Web build contains a symlink: {source}')
            if source.is_file():
                info = zipfile.ZipInfo(source.relative_to(web).as_posix(), date_time=(2020, 1, 1, 0, 0, 0))
                info.compress_type = zipfile.ZIP_DEFLATED
                info.external_attr = 0o100644 << 16
                archive.writestr(info, source.read_bytes())
    (out / 'runtime-version.txt').write_text(version + '\n')
    sums = []
    for asset in sorted(out.iterdir()):
        sums.append(f'{hashlib.sha256(asset.read_bytes()).hexdigest()}  {asset.name}\n')
    (out / 'SHA256SUMS').write_text(''.join(sums))
    print(f'Assembled GitHub runtime {version} for {", ".join(keys)}: {len(sums)} checked assets')

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifacts-dir', type=pathlib.Path, required=True)
    parser.add_argument('--web-dir', type=pathlib.Path, required=True)
    parser.add_argument('--out', type=pathlib.Path, required=True)
    parser.add_argument('--windows', choices=['true', 'false'], required=True,
                        help='whether this release includes the Windows build')
    args = parser.parse_args()
    version = json.loads((pathlib.Path(__file__).resolve().parent.parent / 'package.json').read_text())['version']
    prepare(args.artifacts_dir, args.web_dir, args.out, version, args.windows == 'true')
