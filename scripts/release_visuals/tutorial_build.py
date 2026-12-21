"""Release-profile Linux GPUI previews for tutorials, not gallery builds or IPAs."""
from __future__ import annotations

import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib

if __package__:
    from . import common, previews
else:
    import common, previews


# The signed build used a sibling checkout for voice AND a separate Git SDK.
# Gallery previews use the SDK revision for both and a different resolved lock.
_PIN = {
    'build': 'build-1796813801',
    'revision': 'c10e4d4d8c3a770156cd0e6b788bd6c78c3731ee',
    'jcode_revision': '0f1c1cf5421539ef4fef52f4aab510d6cf594c06',
    'sdk_revision': '5e60d7d1e97e345e2aaa4b3eb41c8c8187a403ef',
    'gpui_revision': '3589779ef865497a475632dd6be232d6bfc1a97c',
    'lock_sha256': '322f0179ee0a7769f07fc5520697214c4898fac1d581d9a918f2c9a059c522cc',
    'ipa_sha256': 'be3d34623a3c6f987ffb8db6975d0cc80898d11f721274a00e8aa8165e25305b',
    'profile': 'release',
    'renderer': common.RENDERERS['mobile'],
}


def _public_id(build):
    if build != _PIN['build']:
        raise ValueError('Expected a reviewed public tutorial build')
    ledger = (previews.ROOT / 'docs/TESTFLIGHT.md').read_text(encoding='utf-8')
    sections = re.findall(rf'^## Build {build[6:]}(?=,|$).*?(?=^## |\Z)', ledger, re.M | re.S)
    section = sections[0] if len(sections) == 1 else ''
    approval = re.search(r'^- Apple confirmed external `IN_BETA_TESTING` .*?for build ID `([0-9a-f-]{36})`\. '
                         r'Exact build membership in Public Beta, enabled public link and release notes were verified\.',
                         section, re.M)
    signed = f"\n- Mobile source `{_PIN['revision']}`. Signed IPA SHA-256 `{_PIN['ipa_sha256']}`."
    if not approval or signed not in section or '**Internal only.**' in section:
        raise ValueError('Missing matching Public Beta record for the signed tutorial release')
    return approval[1]


def source(build: str) -> dict:
    """Offline public proof. Never export fields from a private receipt."""
    _public_id(build)
    return _PIN.copy()


def _check_release(build, release_dir):
    apple_id = _public_id(build)
    receipt = release_dir / 'availability.json'
    archive = release_dir / 'JcodeMobile.ipa'
    try:
        if release_dir.is_symlink() or any(p.is_symlink() or not p.is_file() for p in (receipt, archive)):
            raise ValueError
        data = json.loads(receipt.read_bytes())
        ipa = data['ipa']
        number = build[6:]
        if not (data['build_number'] == number and data['build_id'] == apple_id
                and data['processing'] == 'VALID' and data['expired'] is False
                and data['external'] == 'IN_BETA_TESTING' and data['public_group_membership'] is True
                and ipa['bundles']['sh.jcode.mobile.rust'] == number
                and all(v == number for v in ipa['bundles'].values())
                and ipa['source'] == [_PIN['revision'], _PIN['jcode_revision']]
                and ipa['crc'] == 'pass' and ipa['rcodesign_verify'].split()[:1] == ['pass']
                and ipa['sha256'] == _PIN['ipa_sha256'] == common.sha256(archive)):
            raise ValueError
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        # Neither private paths nor receipt values belong in diagnostics.
        raise ValueError('Expected the matching signed IPA and public availability receipt') from None


def _proof(binary, pin):
    if binary.is_symlink() or not binary.is_file() or not os.access(binary, os.X_OK):
        raise ValueError('Expected a regular executable tutorial preview')
    with binary.open('rb') as f:
        if f.read(4) != b'\x7fELF':
            raise ValueError('Expected a Linux tutorial preview')
    return pin | {'sha256': common.sha256(binary)}


def prepare(build: str, artifacts: Path, jcode: Path, release_dir: Path) -> None:
    """Only preparation needs the private release archive and hosted JustRust."""
    _check_release(build, release_dir)
    if artifacts.is_symlink() or artifacts.resolve().is_relative_to(release_dir.resolve()):
        raise ValueError('Use a separate private tutorial artifact directory')
    target = artifacts / build
    if target.exists() or target.is_symlink():
        verified(build, artifacts)
        return
    artifacts.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=artifacts) as tmp:
        stage = Path(tmp)
        mobile = stage / previews.APP
        previews._archive(previews.ROOT, _PIN['revision'], mobile)
        previews._archive(jcode, _PIN['jcode_revision'], stage / 'jcode', 'Cargo.toml', 'Cargo.lock', 'crates')
        manifest = tomllib.loads((mobile / 'Cargo.toml').read_text())
        deps = manifest['workspace']['dependencies']
        core = tomllib.loads((mobile / 'crates/jcode-mobile-core/Cargo.toml').read_text())
        lock = mobile / 'Cargo.lock'
        if (any(deps[k]['rev'] != _PIN['gpui_revision'] for k in ('gpui', 'gpui_platform'))
                or core['dependencies']['jcode-sdk']['rev'] != _PIN['sdk_revision']
                or manifest['dependencies']['jcode-voice']['path'] != '../jcode/crates/jcode-voice'
                or common.sha256(lock) != _PIN['lock_sha256']):
            raise ValueError('Tutorial dependencies differ from the shipped sources')
        subprocess.run(['justrust', 'build', '--remote', '--locked', '--release', '--bin', previews.APP],
                       cwd=mobile, check=True)
        if common.sha256(lock) != _PIN['lock_sha256']:
            raise ValueError('Hosted build changed the pinned Cargo.lock')
        ready = stage / 'ready'
        ready.mkdir()
        binary = (mobile / 'target/release' / previews.APP).rename(ready / previews.APP)
        proof = _proof(binary, _PIN)
        (ready / 'receipt.json').write_text(json.dumps(proof, indent=2) + '\n')
        ready.rename(target)


def verified(build: str, artifacts: Path) -> tuple[Path, dict]:
    """Recheck a trusted local release receipt before replay. No rebuilds."""
    pin = source(build)
    folder = artifacts / build
    binary = folder / previews.APP
    receipt = folder / 'receipt.json'
    if artifacts.is_symlink() or folder.is_symlink() or receipt.is_symlink() or not receipt.is_file():
        raise ValueError('Expected a local tutorial release receipt')
    proof = _proof(binary, pin)
    if json.loads(receipt.read_bytes()) != proof:
        raise ValueError('Tutorial preview differs from its release receipt. Prepare fresh artifacts.')
    return binary, proof
