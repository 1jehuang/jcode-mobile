"""Source pins and hosted builds for Linux phone previews, never iOS bundles."""
from __future__ import annotations

import json
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile

if __package__:
    from . import common
else:
    import common

ROOT = Path(__file__).resolve().parents[2]
SCENES = ROOT / 'changelog/visuals'
# One stock, zero-message loopback server is shared by both November previews.
FIXTURE_SOURCE = 'build-1794827452'
FIXTURE = 'mobile_latency_fixture'
APP = 'jcode-mobile'
PIN_LENGTHS = {'revision': 40, 'jcode_revision': 40, 'gpui_revision': 40, 'lock_sha256': 64}


def sources():
    """A build number isn't proof of a public release. Check its own ledger section."""
    records = (ROOT / 'docs/TESTFLIGHT.md').read_text(encoding='utf-8')
    pins = json.loads((SCENES / 'sources.json').read_bytes())
    if not isinstance(pins, dict) or not pins:
        raise ValueError('Expected a nonempty public build ledger')
    for version, pin in pins.items():
        if not re.fullmatch(r'build-[0-9]+', version):
            raise ValueError(f'Expected a public build number: {version}')
        if not isinstance(pin, dict) or pin.keys() != PIN_LENGTHS.keys() or not all(
                isinstance(pin[k], str) and re.fullmatch(rf'[0-9a-f]{{{n}}}', pin[k])
                for k, n in PIN_LENGTHS.items()):
            raise ValueError(f'Invalid source pins for {version}')
        section = re.search(rf'^## Build {version[6:]}\b.*?(?=^## |\Z)', records, re.M | re.S)
        if not (section and 'Public Beta' in section[0]
                and re.search(r'\bexternal\s+`IN_BETA_TESTING`', section[0], re.I)
                and f"mobile source `{pin['revision']}`" in section[0].lower()):
            raise ValueError(f'No matching external Public Beta and mobile source for {version}')
    return pins


def _archive(repo, revision, dest, *paths):
    # No checkout, worktree mutation or application edits.
    dest.mkdir()
    with tempfile.TemporaryFile(dir=dest.parent) as archive:
        subprocess.run(['git', '-C', repo, 'archive', '--format=tar', revision, *paths],
                       check=True, stdout=archive)
        archive.seek(0)
        with tarfile.open(fileobj=archive) as tar:
            tar.extractall(dest, filter='data')


def prepare(artifacts, jcode, versions, pins):
    """Explicit opt-in. Only this step runs JustRust. Never reuse an unverified binary."""
    import tomllib

    artifacts.mkdir(parents=True, exist_ok=True)
    for version in sorted(versions):
        target = artifacts / version
        pin = pins[version]
        if target.exists():
            verified(artifacts, version, pin)
            if version == FIXTURE_SOURCE:
                verified(artifacts, version, pin, FIXTURE)
            continue
        print(f'Preparing {version} from {pin["revision"]}', flush=True)
        with tempfile.TemporaryDirectory(dir=artifacts) as tmp:
            stage = Path(tmp)
            mobile = stage / APP
            _archive(ROOT, pin['revision'], mobile)
            _archive(jcode, pin['jcode_revision'], stage / 'jcode', 'Cargo.toml', 'Cargo.lock', 'crates')
            manifest = tomllib.loads((mobile / 'Cargo.toml').read_text())
            deps = manifest['workspace']['dependencies']
            if any(deps[key]['rev'] != pin['gpui_revision'] for key in ('gpui', 'gpui_platform')):
                raise ValueError(f'{version}: GPUI source differs from reviewed pin')
            ready = stage / 'ready'
            ready.mkdir()
            builds = {APP: ['--bin', APP]}
            if version == FIXTURE_SOURCE:
                builds['examples/' + FIXTURE] = ['-p', 'jcode-mobile-core', '--example', FIXTURE]
            hashes = {}
            for path, flags in builds.items():
                subprocess.run(['justrust', 'build', '--remote', *flags], cwd=mobile, check=True)
                resolved = common.sha256(mobile / 'Cargo.lock')
                if resolved != pin['lock_sha256']:
                    raise ValueError(f'{version}: review the resolved Cargo.lock hash: {resolved}')
                name = Path(path).name
                (mobile / 'target/debug' / path).rename(ready / name)
                hashes[name] = common.sha256(ready / name)
            (ready / 'receipt.json').write_text(json.dumps({'source': pin, 'files': hashes}, indent=2) + '\n')
            ready.rename(target)


def verified(artifacts, version, pin, name=APP):
    folder = artifacts / version
    path = folder / name
    receipt = json.loads((folder / 'receipt.json').read_bytes())
    if (folder.is_symlink() or path.is_symlink() or not path.is_file()
            or not isinstance(receipt, dict) or receipt.get('source') != pin):
        raise ValueError(f'{version}: preview source mismatch, prepare a fresh artifact directory')
    digest = common.sha256(path)
    if not isinstance(receipt.get('files'), dict) or receipt['files'].get(name) != digest:
        raise ValueError(f'{version}: {name} differs from the hosted build receipt')
    return path, {'sha256': digest, **pin}
