"""Source pins and hosted builds for Linux phone previews, never iOS bundles."""
from __future__ import annotations

import hashlib
from datetime import datetime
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
# A separate simulator holds a synthetic photo before acknowledgement or
# returns the sanitized SDK login failure. Never patch the app or its SDK.
MEDIA_FIXTURE = 'mobile_media_fixture'
MEDIA_REQUEST = '''                "send_message" => {
                    let expected: Value = serde_json::from_slice(
                        &std::fs::read("/tmp/submission.json").unwrap()).unwrap();
                    if self.attached.get(&channel) != Some(&sid)
                        || req["content"] != expected["content"] || req["images"] != expected["images"] {
                        return Err(russh::Error::Disconnect);
                    }
                    self.state.stage("photo_submitted");
                    if expected["login_failure"] == true {
                        delayed_frames(session.handle(), channel, vec![
                            (id, json!({"ev":"message_accepted", "session_id":sid})),
                            (None, json!({"ev":"error", "code":"invalid_request",
                                "message":"Cloud couldn't refresh the selected provider login. Sign in to that provider again or choose another model."})),
                            (None, json!({"ev":"turn_done", "session_id":sid})),
                        ], 0, self.pending.clone())?;
                        self.state.stage("login_failure");
                    }
                    continue;
                }
'''
MEDIA_INPUTS = {
    '                "get_history" => {': MEDIA_REQUEST + '                "get_history" => {',
    '"messages":messages': '''"messages":(if messages.is_empty() { messages } else { vec![
                        json!({"role":"user", "content":"Help me write captions for a sky guide."}),
                        json!({"role":"assistant", "content":"What does the first picture show?"}),
                    ] })''',
    '"working_dir":"/fixture"': '"working_dir":"/projects/sky-guide"',
    '"fixture-model"': '"gpt-5.1"',
    '"routes":[]': '"routes":[{"model":"gpt-5.2", "provider":"OpenAI", "api_method":"serverless:openai", "available":true, "detail":""}]',
}
MEDIA_PREFIX = MEDIA_FIXTURE + '-' + hashlib.sha256(json.dumps(MEDIA_INPUTS).encode()).hexdigest()[:16] + '-'
# A fresh Cloud VM chat. Validation identifies the serverless runtime. A
# separate ModelInfo push names the provider, so the passive mobile_session
# read can report the same route without repeating its selected method.
AUTH_FIXTURE = 'mobile_auth_fixture'
AUTH_INPUTS = {
    '"sessions":[info("fixture-resume")]': '"sessions":[]',
    '"working_dir":"/fixture"': '"working_dir":"/projects/trails"',
    '"fixture-model"': '"gpt-5.1"',
    '"routes":[]': '"routes":[],"auth_method":std::env::var("MOBILE_PREVIEW_METHOD").unwrap()',
    '(None, runtime_info(&sid)),': '''(None, runtime_info(&sid)),
                            (None, json!({"ev":"model_info", "session_id":sid,
                                "provider":"openai", "model":"gpt-5.1", "auth_method":runtime_info(&sid)["auth_method"]})),''',
    '                "get_history" => {': '''                "runtime_command" if req["command"] == "info"
                    && req["args"] == json!(["mobile_session"]) && self.attached.get(&channel) == Some(&sid) => {
                    self.state.stage("auth_poll");
                    json!({"ev":"runtime_command_result", "session_id":sid, "command":"info", "message":"",
                        "data":{"mobile_session":true, "session_id":sid, "provider":"openai", "model":"gpt-5.1"}})
                }
                "get_history" => {''',
}
AUTH_PREFIX = AUTH_FIXTURE + '-' + hashlib.sha256(json.dumps(AUTH_INPUTS).encode()).hexdigest()[:16] + '-'
# The production app cannot select another gateway. Only this disposable
# Linux debug example links the pinned source's test-only loopback installer.
# Run the same application entry point. No SDK, state or UI patches.
CONTINUITY_FIXTURE = 'mobile_continuity_fixture'
CONTINUITY_RUNNER = '''fn main() {
    assert!(std::path::Path::new("/fixtures/continuity.py").is_file());
    jcode_mobile_core::continuity::install_test_loopback().expect("private loopback profile");
    std::fs::File::create_new("/tmp/expect-continuity").unwrap();
    jcode_mobile::run();
}
'''
CONTINUITY_PREFIX = CONTINUITY_FIXTURE + '-' + hashlib.sha256(CONTINUITY_RUNNER.encode()).hexdigest()[:16] + '-'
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


def _confirmed_internal(section):
    return ('**Internal only.**' in section and '`IN_BETA_TESTING`' in section
            and re.search(r'\b(?:no|zero) external groups\b', section, re.I))


def _promotion_history(version, revision, section):
    """Separate one later release of the same signed build from its original evidence."""
    initial, _, tail = section.partition('\n- **External release.** ')
    release, _, rest = tail.partition('\n')
    day = r'([A-Z][a-z]+ [0-9]{1,2}, [0-9]{4})'
    clock = r'([0-9]{2}:[0-9]{2}:[0-9]{2}) UTC'
    uuid = r'[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}'
    date = re.search(day + r' \(UTC\)$', initial.partition('\n')[0])
    status = re.search(r'^- \*\*Internal only\.\*\* .+$', initial, re.M)
    times = re.findall(clock, status[0]) if status else []
    proof = re.fullmatch(rf'At {clock} on {day}, App Store Connect confirmed Public Beta membership '
                         rf'and external `IN_BETA_TESTING` for build `({uuid})`, mobile source `{revision}`\.',
                         release)
    if not (proof and date and status and times and _confirmed_internal(status[0])
            and section.count('**External release.**') == 1 and section.count('**Internal only.**') == 1
            and re.findall(rf'`({uuid})`', status[0]) == [proof[3]]
            and re.findall(r'^- Signed Mobile `([^`]+)`', initial[status.end():], re.M) == [revision]):
        raise ValueError(f'No matching Public Beta promotion for {version}')
    # Some status lines give upload completion first and internal availability second.
    stamp = '%B %d, %Y %H:%M:%S'
    confirmed = datetime.strptime(f'{date[1]} {times[-1]}', stamp)
    promoted = datetime.strptime(f'{proof[2]} {proof[1]}', stamp)
    if promoted <= confirmed:
        raise ValueError(f'Public Beta promotion must follow internal confirmation for {version}')
    return initial + '\n' + rest


def _signed_ordinal(version, revision, section):
    if 'JcodeTestFlightOrdinal' not in section:
        return None
    lines = [line for line in section.splitlines() if line.startswith(f'- Signed Mobile `{revision}`')]
    marker = re.search(r'\bJcodeTestFlightOrdinal `([1-9][0-9]{0,8})`', lines[0]) if len(lines) == 1 else None
    if not marker or section.count('JcodeTestFlightOrdinal') != 1:
        raise ValueError(f'Expected one signed JcodeTestFlightOrdinal for {version}')
    return marker[1]


def sources(*, labels=False):
    """A build number isn't proof of a public release. Check its own ledger section."""
    pins = {}
    for version, pin, section in _ledger(SCENES, PIN_LENGTHS):
        if '**Internal only.**' in section or '**External release.**' in section:
            history = _promotion_history(version, pin['revision'], section)
            # Display only. Never copy an IPA pin into the public ledger or
            # infer an ordinal from upload order or a different build.
            if labels and (ordinal := _signed_ordinal(version, pin['revision'], history)):
                pin = pin | {'display_ordinal': ordinal}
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
        if '**External release.**' in section:
            section = _promotion_history(version, pin['revision'], section)
        signed = f"Signed Mobile `{pin['revision']}`"
        staged = bool(re.search(r'^- \*\*Signed for internal testing\.\*\*$', section, re.M))
        if staged:
            evidence = not re.search(r'Internal only\.|IN_BETA_TESTING|\bexternal\b', section, re.I)
        else:
            evidence = _confirmed_internal(section)
        if not (evidence and not re.search(r'public beta|\bexternal\s+`IN_BETA_TESTING`', section, re.I)
                and signed in section
                and re.search(rf"\b(?:Jcode(?: iOS dependency)?|iOS dependency) `{pin['jcode_revision']}`", section)
                and f"IPA SHA-256 `{pin['ipa_sha256']}`" in section):
            raise ValueError(f'No matching internal-only signed Mobile and Jcode sources for {version}')
        pins[version] = pin | {'staged': staged}
        # Only the signed build's own record can supply an installed ordinal.
        # Earlier IPAs had CFBundleVersion alone. Never infer an ordinal for them.
        if ordinal := _signed_ordinal(version, pin['revision'], section):
            pins[version]['testflight_ordinal'] = ordinal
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


def _simulator_example(mobile, example):
    inputs = {MEDIA_FIXTURE: MEDIA_INPUTS, AUTH_FIXTURE: AUTH_INPUTS}[example]
    examples = mobile / 'crates/jcode-mobile-core/examples'
    variant = (examples / (FIXTURE + '.rs')).read_text()
    if '"send_message" =>' in variant or (example == AUTH_FIXTURE and '"runtime_command"' in variant):
        raise ValueError('Unexpected latency simulator. Review its request handling separately')
    for marker, replacement in inputs.items():
        # The model appears in runtime info, the model list and its selection.
        if variant.count(marker) != (3 if marker == '"fixture-model"' else 1):
            raise ValueError(f'Unexpected latency simulator. Review {example} inputs separately')
        variant = variant.replace(marker, replacement)
    (examples / (example + '.rs')).write_text(variant)


def _continuity_example(mobile):
    examples = mobile / 'examples'
    examples.mkdir(exist_ok=True)
    with (examples / (CONTINUITY_FIXTURE + '.rs')).open('x') as runner:
        runner.write(CONTINUITY_RUNNER)


def prepare(artifacts, jcode, versions, pins):
    """Explicit opt-in. Only this step runs JustRust. Never reuse an unverified binary."""
    import tomllib

    artifacts.mkdir(parents=True, exist_ok=True)
    for version in sorted(versions):
        target = artifacts / version
        example = None
        source = version
        if version.startswith(PHOTO_PREFIX):
            source, example = version.removeprefix(PHOTO_PREFIX), PHOTO_FIXTURE
        elif version.startswith(MEDIA_PREFIX):
            source, example = version.removeprefix(MEDIA_PREFIX), MEDIA_FIXTURE
        elif version.startswith(AUTH_PREFIX):
            source, example = version.removeprefix(AUTH_PREFIX), AUTH_FIXTURE
        elif version.startswith(CONTINUITY_PREFIX):
            source, example = version.removeprefix(CONTINUITY_PREFIX), CONTINUITY_FIXTURE
        pin = _linux_pin(pins[source])
        if target.exists():
            verified(artifacts, version, pin, example or APP)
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
            if example == CONTINUITY_FIXTURE:
                _continuity_example(mobile)
                builds = {'examples/' + example: ['-p', APP, '--example', example]}
            elif example:
                if example == PHOTO_FIXTURE:
                    _photo_example(mobile)
                else:
                    _simulator_example(mobile, example)
                builds = {'examples/' + example: ['-p', 'jcode-mobile-core', '--example', example]}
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
