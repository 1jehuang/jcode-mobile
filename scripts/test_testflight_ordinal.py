import contextlib
import io
import json
import os
from pathlib import Path
import plistlib
import runpy
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, call, patch
from urllib.parse import parse_qs, urlsplit
import zipfile

import testflight_ordinal as ordinal


def build(bid, state='VALID', version='ios-1', expired=False):
    return {
        'type': 'builds', 'id': bid,
        'attributes': {'processingState': state, 'expired': expired},
        'relationships': {'preReleaseVersion': {'data': {'type': 'preReleaseVersions', 'id': version}}},
    }


NEXT = 'https://api.appstoreconnect.apple.com/v1/builds?cursor=next'


def page(*rows, total=None, link=None):
    return {
        'data': list(rows), 'links': {'next': link},
        'meta': {'paging': {'total': len(rows) if total is None else total}},
        'included': [
            {'type': 'preReleaseVersions', 'id': vid, 'attributes': {'version': version, 'platform': platform}}
            for vid, version, platform in (('ios-1', '1.0', 'IOS'), ('ios-0', '0.1.0', 'IOS'), ('mac', '1.0', 'MAC_OS'))
        ],
    }


class TestFlightOrdinalTests(unittest.TestCase):
    def test_all_valid_ios_builds_across_versions_and_expirations(self):
        current = [build(str(100 + i)) for i in range(79)]
        older = [build(str(i), version='ios-0', expired=True) for i in range(7)]
        ignored = [build('a', 'FAILED'), build('b', 'INVALID'), build('c', version='mac'),
                   build('d', 'PROCESSING', version='mac')]
        read = Mock(side_effect=[(200, page(*current, *ignored, total=90, link=NEXT)),
                                 (200, page(*older, total=90))])
        self.assertEqual(ordinal.next_ordinal(read), 87)
        self.assertEqual(read.mock_calls, [call('GET', ordinal.FEED), call('GET', '/v1/builds?cursor=next')])
        feed = urlsplit(ordinal.FEED)
        self.assertEqual(feed.path, '/v1/builds')
        filters = {k: v for k, v in parse_qs(feed.query).items() if k.startswith('filter[')}
        self.assertEqual(filters, {'filter[app]': ['6830033634']})

    def test_unsettled_ios_history_is_never_rounded_down(self):
        for state in ('PROCESSING', 'UNKNOWN', None):
            with self.subTest(state=state), self.assertRaisesRegex(ValueError, 'Unsettled'):
                ordinal.next_ordinal(Mock(return_value=(200, page(build('new', state), build('old')))))

    def test_bad_or_uncertain_replies(self):
        valid = page(build('old'))
        for reply in [None, {}, page(), page(build('a', 'INVALID')), page(build('a', version='missing')),
                      page(build('a', version='mac')), page(build('a'), build('a')), page(build('')),
                      {**valid, 'errors': []}, {**valid, 'data': {}}, {**valid, 'links': []},
                      {**valid, 'meta': {}}, {**valid, 'included': valid['included'] * 2},
                      page(build('a'), total=True), page(build('a'), total='1')]:
            with self.subTest(reply=reply), self.assertRaises(ValueError):
                ordinal.next_ordinal(Mock(return_value=(200, reply)))

    def test_pagination_must_be_complete_and_consistent(self):
        first = (200, page(build('a'), total=2, link=NEXT))
        for replies in [[(200, page(build('a'), total=2))], [(200, page(build('a'), link=NEXT))],
                        [first, (503, {})], [first, (200, page(build('b'), total=3))],
                        [first, (200, page(build('a'), total=2))],
                        [(200, page(build('a'), total=3, link=NEXT)), (200, page(build('b'), total=3, link=NEXT))]]:
            with self.subTest(replies=replies), self.assertRaises(ValueError):
                ordinal.next_ordinal(Mock(side_effect=replies))

    def test_pagination_cannot_change_host_endpoint_or_app(self):
        for link in [NEXT.replace('https:', 'http:'), NEXT.replace('apple.com', 'example.org'),
                     NEXT.replace('/builds', '/apps'), NEXT + '&filter%5Bapp%5D=other', '', 42]:
            read = Mock(return_value=(200, page(build('a'), total=2, link=link)))
            with self.subTest(link=link), self.assertRaises(ValueError):
                ordinal.next_ordinal(read)
            read.assert_called_once_with('GET', ordinal.FEED)

    def test_cli_prints_only_an_ordinal_and_never_a_partial_result(self):
        asc = Mock()
        asc.call.side_effect = [(200, page(build('old'))), (503, {})]
        output = io.StringIO()
        with patch.dict(sys.modules, {'asc': asc}), contextlib.redirect_stdout(output):
            runpy.run_path(ordinal.__file__, run_name='__main__')
            self.assertEqual(output.getvalue(), '2\n')
            output.seek(0)
            output.truncate()
            with self.assertRaisesRegex(SystemExit, 'HTTP 503'):
                runpy.run_path(ordinal.__file__, run_name='__main__')
            self.assertEqual(output.getvalue(), '')


class BundleOrdinalTests(unittest.TestCase):
    def setUp(self):
        # Only run a copy, with inert compiler/signer and no ASC client or keys.
        self.root = root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (root / 'scripts').mkdir()
        shutil.copy(Path(__file__).with_name('ios-bundle.sh'), root / 'scripts')
        (root / 'scripts/testflight_ordinal.py').write_text('open("lookup", "w").close()\nprint(87)\n')
        (root / 'scripts/testflight_source.py').write_text(
            'import os, sys\nprint("a" * 40, ("c" if len(sys.argv) > 1 and os.getenv("DRIFT") else "b") * 64)\n')
        (root / 'scripts/ios-ext.sh').write_text('#!/bin/sh\nexit 0\n')
        (root / 'scripts/ios-ext.sh').chmod(0o700)
        (root / 'compiler').write_text('#!/bin/sh\necho "$@" > compiler.args\n')
        (root / 'compiler').chmod(0o700)
        for name in ['ios-res/Assets.car', 'ios-res/AppIcon60x60@2x.png', 'ios-res/PrivacyInfo.xcprivacy',
                     'target/aarch64-apple-ios/release/jcode-mobile', 'target/aarch64-apple-ios-sim/release/jcode-mobile',
                     '.appstoreconnect/signing/appstore.mobileprovision']:
            (root / name).parent.mkdir(parents=True, exist_ok=True)
            (root / name).touch()
        (root / 'rcodesign').write_text('#!/bin/sh\ncp target/ios/Payload/JcodeMobile.app/Info.plist signed.plist\n')
        (root / 'rcodesign').chmod(0o700)
        self.env = dict(HOME=str(root), PATH=f'{root}:{os.environ["PATH"]}', CARGO='compiler',
                        BUILD_NUMBER='1797770610')

    def bundle(self, *args, **env):
        subprocess.run(['bash', 'scripts/ios-bundle.sh', *args], cwd=self.root, env={**self.env, **env},
                       capture_output=True, check=True)
        with zipfile.ZipFile(self.root / 'target/ios/JcodeMobile.ipa') as archive:
            return plistlib.loads(archive.read('Payload/JcodeMobile.app/Info.plist'))

    def test_store_and_device_names_match_without_changing_app_identity(self):
        # Run the real extension packaging too, with inert Swift build outputs.
        scripts = Path(__file__).resolve().parent
        name = json.loads((scripts.parent / 'appstore/metadata.json').read_text())['name']
        self.assertEqual(name, 'Jcode Mobile')
        shutil.copy(scripts / 'ios-ext.sh', self.root / 'scripts')
        for manifest in ('PrivacyInfo.xcprivacy', 'JcodeBridge.xcprivacy'):
            shutil.copy(scripts.parent / 'ios-res' / manifest, self.root / 'ios-res')
        (self.root / 'swift').write_text('#!/bin/sh\necho built\n')
        (self.root / 'swift').chmod(0o700)
        binaries = self.root / 'ios-ext/.build/arm64-apple-ios/release'
        binaries.mkdir(parents=True)
        for binary in ('libJcodeBridge.dylib', 'JcodeLive', 'JcodeShare'):
            (binaries / binary).touch()
        for suffix in ('live', 'share'):
            (self.root / f'.appstoreconnect/signing/{suffix}.mobileprovision').touch()

        info = self.bundle('--testflight', TESTFLIGHT_ORDINAL='88')
        self.assertEqual(info['CFBundleDisplayName'], name)
        self.assertEqual(info['CFBundleName'], name)
        self.assertIn('Nari', info['NSMicrophoneUsageDescription'])
        self.assertEqual(info['CFBundleIdentifier'], 'sh.jcode.mobile.rust')
        self.assertEqual(info['CFBundleExecutable'], 'jcode-mobile')
        self.assertEqual(info['CFBundleURLTypes'][0]['CFBundleURLSchemes'], ['jcode'])
        with zipfile.ZipFile(self.root / 'target/ios/JcodeMobile.ipa') as archive:
            app = 'Payload/JcodeMobile.app/'
            privacy = plistlib.loads(archive.read(app + 'PrivacyInfo.xcprivacy'))
            self.assertFalse(privacy['NSPrivacyTracking'])
            fields = privacy['NSPrivacyCollectedDataTypes']
            self.assertEqual({x['NSPrivacyCollectedDataType'] for x in fields}, {
                'NSPrivacyCollectedDataType' + kind for kind in (
                    'EmailAddress', 'UserID', 'DeviceID', 'PhotosorVideos', 'AudioData',
                    'OtherUserContent', 'CrashData', 'PerformanceData', 'OtherDiagnosticData',
                    'ProductInteraction')})
            for item in fields:
                self.assertTrue(item['NSPrivacyCollectedDataTypeLinked'])
                self.assertFalse(item['NSPrivacyCollectedDataTypeTracking'])
                self.assertEqual(item['NSPrivacyCollectedDataTypePurposes'],
                                 ['NSPrivacyCollectedDataTypePurposeAppFunctionality'])
            bridge = plistlib.loads(archive.read(app + 'Frameworks/JcodeBridge.framework/PrivacyInfo.xcprivacy'))
            self.assertEqual({api['NSPrivacyAccessedAPIType']: set(api['NSPrivacyAccessedAPITypeReasons'])
                              for api in bridge['NSPrivacyAccessedAPITypes']}, {
                'NSPrivacyAccessedAPICategoryFileTimestamp': {'C617.1', '3B52.1'},
                'NSPrivacyAccessedAPICategorySystemBootTime': {'35F9.1'},
            })
            for ext, suffix in [('JcodeShare', 'share'), ('JcodeLive', 'live')]:
                plist = f'Payload/JcodeMobile.app/PlugIns/{ext}.appex/Info.plist'
                child = plistlib.loads(archive.read(plist))
                self.assertEqual(child['CFBundleDisplayName'], name)
                self.assertEqual(child['CFBundleIdentifier'], f'sh.jcode.mobile.rust.{suffix}')
                self.assertEqual(child['CFBundleExecutable'], ext)

    def test_direct_lookup_and_host_override_both_stamp_before_signing(self):
        for env, expected in [({'TESTFLIGHT_ORDINAL': '999999999'}, '999999999'), ({}, '87')]:
            info = self.bundle('--testflight', **env)
            self.assertEqual(info['JcodeTestFlightOrdinal'], expected)
            self.assertEqual(info['JcodeSourceRevision'], 'a' * 40)
            self.assertEqual(info['JcodeSourceSHA256'], 'b' * 64)
            self.assertIn('--locked', (self.root / 'compiler.args').read_text().split())
            self.assertEqual(info['CFBundleVersion'], '1797770610')
            self.assertEqual(info, plistlib.loads((self.root / 'signed.plist').read_bytes()))
            self.assertEqual((self.root / 'lookup').exists(), not env)

    def test_unsigned_and_simulator_runs_do_not_lookup_or_stamp(self):
        for env in [{}, {'SIM': '1'}, {'TESTFLIGHT_ORDINAL': '88'}]:
            info = self.bundle(**env)
            self.assertNotIn('JcodeTestFlightOrdinal', info)
            self.assertNotIn('JcodeSourceRevision', info)
            self.assertNotIn('JcodeSourceSHA256', info)
            self.assertNotIn('--locked', (self.root / 'compiler.args').read_text().split())
        self.assertFalse((self.root / 'lookup').exists())
        self.assertFalse((self.root / 'signed.plist').exists())

    def test_unpinned_build_or_mid_compile_change_cannot_reach_signing(self):
        for flag in ('SIM', 'GPUI_LOCAL', 'NO_IOS_EXT', 'DRIFT'):
            with self.subTest(flag=flag), self.assertRaises(subprocess.CalledProcessError):
                self.bundle('--testflight', TESTFLIGHT_ORDINAL='88', **{flag: '1'})
            self.assertFalse((self.root / 'signed.plist').exists())

    def test_bad_override_cannot_reach_packaging_or_trigger_lookup(self):
        for value in ('', '0', '01', '-1', '1.0', ' 1', '1\n', '１', '2</string>', '1000000000'):
            with self.subTest(value=value), self.assertRaises(subprocess.CalledProcessError):
                self.bundle('--testflight', TESTFLIGHT_ORDINAL=value)
        self.assertFalse((self.root / 'lookup').exists())
        self.assertFalse((self.root / 'target/ios').exists())

    def test_managed_host_resolves_before_docker_and_only_for_signing(self):
        root = self.root
        shutil.copy(Path(__file__).with_name('cloud-ios-build.sh'), root / 'scripts')
        (root / 'scripts/cloud-ios.Dockerfile').touch()
        # Mock only the SDK prerequisite checks and Docker runner, not routing.
        harness = 'test() { return 0; }; sudo() { echo "$*"; }; source "$0" "$@"'
        for args, override, expected, lookup in [
            ([], None, '87', True), (['--testflight'], None, '87', True),
            (['bash', 'scripts/ios-bundle.sh', '--testflight'], None, '87', True),
            ([], '999999999', '999999999', False), (['bash', 'scripts/ios-bundle.sh'], None, '', False),
            (['bash', 'custom.sh'], '88', '88', False), ([], '1000000000', None, False),
        ]:
            with self.subTest(args=args, override=override):
                (root / 'lookup').unlink(missing_ok=True)
                env = dict(self.env, JCODE_SRC=str(root))
                if override is not None:
                    env['TESTFLIGHT_ORDINAL'] = override
                run = subprocess.run(['bash', '-c', harness, 'scripts/cloud-ios-build.sh', *args],
                                     cwd=root, env=env, capture_output=True, text=True)
                self.assertEqual((root / 'lookup').exists(), lookup)
                if expected is None:
                    self.assertNotEqual(run.returncode, 0)
                    self.assertEqual(run.stdout, '')
                else:
                    self.assertEqual(run.returncode, 0, run.stderr)
                    self.assertIn(f'-e BUILD_NUMBER=1797770610 -e TESTFLIGHT_ORDINAL={expected} ', run.stdout)
                    self.assertNotIn('AuthKey', run.stdout)
                    self.assertNotIn('.appstoreconnect:', run.stdout)
                    if args == ['--testflight']:
                        self.assertTrue(run.stdout.strip().endswith('jcode-mobile-ios:ubuntu24'))


if __name__ == '__main__':
    unittest.main()
