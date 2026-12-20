"""Source pins and hosted builds for Linux phone previews, never iOS bundles."""
from __future__ import annotations

import hashlib
from functools import lru_cache
import json
from pathlib import Path
import plistlib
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
INTERNAL_SCENES = ROOT / 'changelog/discord-visuals'
# One stock, zero-message loopback server is shared by both November previews.
FIXTURE_SOURCE = 'build-1794827452'
FIXTURE = 'mobile_latency_fixture'
# The synced HTTP transcript is not the native History event. For the refresh
# regression only, reuse the after revision's stock loopback simulator with a
# canned reply. Both *applications* are built from untouched Git archives.
PHOTO_FIXTURE = 'mobile_photo_fixture'
PHOTO_REPLY = '''
                    let mut reply: Value = serde_json::from_slice(
                        &std::fs::read("/tmp/history.json").unwrap()).unwrap();
                    reply["session_id"] = json!(sid);
                    self.state.stage(if reply["images"] == json!([]) { "photo_refresh" } else { "photo_initial" });
                    reply
'''
PHOTO_PREFIX = PHOTO_FIXTURE + '-' + hashlib.sha256(PHOTO_REPLY.encode()).hexdigest()[:16] + '-'
APP = 'jcode-mobile'
PIN_LENGTHS = {'revision': 40, 'jcode_revision': 40, 'gpui_revision': 40, 'lock_sha256': 64}


def _ledger(directory, lengths):
    records = (ROOT / 'docs/TESTFLIGHT.md').read_text(encoding='utf-8')
    pins = json.loads((directory / 'sources.json').read_bytes())
    if not isinstance(pins, dict) or not pins:
        raise ValueError('Expected a nonempty build ledger')
    for version, pin in pins.items():
        if not re.fullmatch(r'build-[0-9]+', version):
            raise ValueError(f'Expected a build number: {version}')
        if not isinstance(pin, dict) or pin.keys() != lengths.keys() or not all(
                isinstance(pin[k], str) and re.fullmatch(rf'[0-9a-f]{{{n}}}', pin[k])
                for k, n in lengths.items()):
            raise ValueError(f'Invalid source pins for {version}')
        section = re.search(rf'^## Build {version[6:]}\b.*?(?=^## |\Z)', records, re.M | re.S)
        yield version, pin, section[0] if section else ''


def sources():
    """A build number isn't proof of a public release. Check its own ledger section."""
    pins = {}
    for version, pin, section in _ledger(SCENES, PIN_LENGTHS):
        if not ('Public Beta' in section
                and re.search(r'\bexternal\s+`IN_BETA_TESTING`', section, re.I)
                and f"mobile source `{pin['revision']}`" in section.lower()):
            raise ValueError(f'No matching external Public Beta and mobile source for {version}')
        pins[version] = pin
    return pins


def internal_sources():
    """Opt-in review of signed internal builds. Never a fallback for sources()."""
    pins = {}
    for version, pin, section in _ledger(INTERNAL_SCENES, PIN_LENGTHS | {'ipa_sha256': 64}):
        signed = f"Signed Mobile `{pin['revision']}`"
        staged = bool(re.search(r'^- \*\*Signed for internal testing\.\*\*$', section, re.M))
        if staged:
            evidence = not re.search(r'Internal only\.|IN_BETA_TESTING|\bexternal\b', section, re.I)
        else:
            evidence = ('**Internal only.**' in section and '`IN_BETA_TESTING`' in section
                        and re.search(r'\b(?:no|zero) external groups\b', section, re.I))
        if not (evidence and not re.search(r'public beta|\bexternal\s+`IN_BETA_TESTING`', section, re.I)
                and signed in section
                and re.search(rf"\b(?:Jcode(?: iOS dependency)?|iOS dependency) `{pin['jcode_revision']}`", section)
                and f"IPA SHA-256 `{pin['ipa_sha256']}`" in section):
            raise ValueError(f'No matching internal-only signed Mobile and Jcode sources for {version}')
        pins[version] = pin | {'staged': staged}
        # Only the signed build's own record can supply an installed ordinal.
        # Earlier IPAs had CFBundleVersion alone. Never infer an ordinal for them.
        if 'JcodeTestFlightOrdinal' in section:
            line = next(line for line in section.splitlines() if signed in line)
            marker = re.search(r'\bJcodeTestFlightOrdinal `([^`]*)`', line)
            if not marker or section.count('JcodeTestFlightOrdinal') != 1:
                raise ValueError(f'Expected one signed JcodeTestFlightOrdinal for {version}')
            pins[version]['testflight_ordinal'] = marker[1]
        elif marker := re.search(r'\bsigned ordinal was `([1-9][0-9]{0,8})`', section):
            # Some confirmation records give the signed value in prose. This
            # is for captions only, not permission to change the plist fixture.
            pins[version]['display_ordinal'] = marker[1]
    return pins


@lru_cache(maxsize=128)
def _app_version(revision):
    # Read the version that the pinned source actually bundles, not today's
    # checkout. A receipt-only checkout may have no Git history for this build.
    script = subprocess.run(['git', '-C', ROOT, 'show', f'{revision}:scripts/ios-bundle.sh'],
                            capture_output=True, text=True, timeout=10)
    match = re.search(r'<key>CFBundleShortVersionString</key>\s*<string>([0-9]+(?:\.[0-9]+){1,2})</string>',
                      script.stdout)
    return match[1] if match else None


def display_info(pin):
    result = {}
    if version := _app_version(pin['revision']):
        result['version'] = version
    if ordinal := pin.get('testflight_ordinal', pin.get('display_ordinal')):
        if not isinstance(ordinal, str) or not re.fullmatch('[1-9][0-9]{0,8}', ordinal):
            raise ValueError('Expected a signed TestFlight ordinal for the label')
        result['testflight_ordinal'] = ordinal
    return result


def installed_plist(scene, side, pins):
    """Only the two installed string values the empty chat actually reads."""
    version = scene[side]
    build = re.fullmatch(r'build-([1-9][0-9]{0,9})', version)
    if not build:
        raise ValueError('Expected a canonical installed build number')
    values = {'CFBundleVersion': build[1]}
    if side == 'after' or 'testflight_ordinal' in pins[version]:
        ordinal = pins[version].get('testflight_ordinal')
        if not isinstance(ordinal, str) or not re.fullmatch(r'[1-9][0-9]{0,8}', ordinal):
            raise ValueError(f'Expected a signed JcodeTestFlightOrdinal for {version}')
        values['JcodeTestFlightOrdinal'] = ordinal
    return plistlib.dumps(values, fmt=plistlib.FMT_XML)


def _linux_pin(pin):
    # Signing and distribution evidence gates the recipe, not the Linux build.
    # A staged IPA becoming eligible does not change its preview executable.
    return {key: pin[key] for key in PIN_LENGTHS}


def _archive(repo, revision, dest, *paths):
    # No checkout, worktree mutation or application edits.
    dest.mkdir()
    with tempfile.TemporaryFile(dir=dest.parent) as archive:
        subprocess.run(['git', '-C', repo, 'archive', '--format=tar', revision, *paths],
                       check=True, stdout=archive)
        archive.seek(0)
        with tarfile.open(fileobj=archive) as tar:
            tar.extractall(dest, filter='data')


def _photo_example(mobile):
    examples = mobile / 'crates/jcode-mobile-core/examples'
    original = (examples / (FIXTURE + '.rs')).read_text()
    head, marker, rest = original.partition('"get_history" => {')
    history_arm, end, tail = rest.partition('"list_models" => {')
    if not marker or not end or 'self.state.stage("api_history");' not in history_arm:
        raise ValueError('Unexpected latency simulator. Review the History reply separately')
    variant = head + marker + PHOTO_REPLY + '                }\n                ' + end + tail
    (examples / (PHOTO_FIXTURE + '.rs')).write_text(variant)


def prepare(artifacts, jcode, versions, pins):
    """Explicit opt-in. Only this step runs JustRust. Never reuse an unverified binary."""
    import tomllib

    artifacts.mkdir(parents=True, exist_ok=True)
    for version in sorted(versions):
        target = artifacts / version
        photo = version.startswith(PHOTO_PREFIX)
        pin = _linux_pin(pins[version.removeprefix(PHOTO_PREFIX)])
        if target.exists():
            verified(artifacts, version, pin, PHOTO_FIXTURE if photo else APP)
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
            if photo:
                _photo_example(mobile)
                builds = {'examples/' + PHOTO_FIXTURE: ['-p', 'jcode-mobile-core', '--example', PHOTO_FIXTURE]}
            elif version == FIXTURE_SOURCE:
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
    pin = _linux_pin(pin)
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
