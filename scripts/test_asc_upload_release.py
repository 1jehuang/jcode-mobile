import contextlib
import hashlib
import io
import json
from pathlib import Path
import plistlib
import sys
import tempfile
import unittest
from unittest.mock import ANY, Mock, call, patch
import zipfile

import testflight_ordinal as ordinal

# No signing key, third-party ASC dependencies, or announcement host required.
with patch.dict(sys.modules, {'asc': Mock(), 'testflight_release': None, 'testflight_watch': None}):
    import asc_upload as upload


class UploadReleaseTests(unittest.TestCase):
    def setUp(self):
        directory = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.ipa = str(directory / 'App.ipa')
        with zipfile.ZipFile(self.ipa, 'w') as archive:
            archive.writestr('Payload/App.app/Info.plist', plistlib.dumps({
                'CFBundleIdentifier': 'example.app', 'CFBundleShortVersionString': '2.0',
                'CFBundleVersion': '0042.7',
            }))
        self.notes = directory / 'notes.txt'
        self.text = 'Faster résumé search\n'
        self.notes.write_text(self.text, encoding='utf-8')
        self.output = io.StringIO()
        self.enterContext(contextlib.redirect_stdout(self.output))
        self.enterContext(contextlib.redirect_stderr(self.output))

        self.release = Mock(APP='1234')
        self.release.state_root.return_value = directory / 'state'
        self.events = Mock()
        self.enterContext(patch.dict(sys.modules, {
            'testflight_release': self.release, 'testflight_watch': self.events.watch,
        }))
        self.app = {'id': self.release.APP}
        self.lookup = call.asc('GET', '/v1/apps?filter[bundleId]=example.app')
        self.responses = [
            (200, {'data': [self.app]}),
            (201, {'data': {'id': 'upload'}}),
            (201, {'data': {'id': 'file', 'attributes': {'uploadOperations': []}}}),
            (200, {}),
            (200, {'data': {'attributes': {'state': {'state': 'COMPLETE'}}}}),
        ]
        self.events.asc.side_effect = self.responses
        self.enterContext(patch.object(upload.asc, 'call', self.events.asc))

    def stamp(self, value, state='VALID'):
        info = upload.info_plist(self.ipa)
        info['JcodeTestFlightOrdinal'] = value
        with zipfile.ZipFile(self.ipa, 'w') as archive:
            archive.writestr('Payload/App.app/Info.plist', plistlib.dumps(info))
        self.app['id'] = self.release.APP = ordinal.APP
        ref = {'type': 'preReleaseVersions', 'id': 'ios'}
        history = (200, {
            'data': [{'type': 'builds', 'id': 'previous', 'attributes': {'processingState': state},
                      'relationships': {'preReleaseVersion': {'data': ref}}}],
            'included': [{**ref, 'attributes': {'platform': 'IOS'}}],
            'meta': {'paging': {'total': 1}}, 'links': {},
        })
        self.events.reset_mock()
        self.events.asc.side_effect = [self.responses[0], history, *self.responses[1:]]

    def test_stamp_rechecked_before_staging_without_changing_apple_build_number(self):
        self.stamp('2')
        self.assertEqual(upload.cli([self.ipa, '--no-discord']), 0)
        self.assertEqual(self.events.mock_calls[:4], [
            self.lookup, call.asc('GET', ordinal.FEED),
            call.watch.prepare(self.release.state_root.return_value, '0042.7', None, execute=True),
            call.asc('POST', '/v1/buildUploads', ANY),
        ])
        post = self.events.asc.call_args_list[2].args[2]
        self.assertEqual(post['data']['attributes']['cfBundleVersion'], '0042.7')

    def test_stale_stamp_prevents_staging_and_apple_writes(self):
        for stamp in ('1', '3', '999999999'):
            with self.subTest(stamp=stamp):
                self.stamp(stamp)
                with self.assertRaisesRegex(SystemExit, 'Stale TestFlight ordinal.*#2'):
                    upload.cli([self.ipa, '--discord-notes-file', str(self.notes)])
                self.assertEqual(self.events.mock_calls, [self.lookup, call.asc('GET', ordinal.FEED)])

    def test_invalid_stamp_fails_before_history_lookup_or_staging(self):
        for stamp in ('0', '02', '+2', '2\n', '', 2, True, '２', '1000000000'):
            with self.subTest(stamp=stamp):
                self.stamp(stamp)
                with self.assertRaisesRegex(SystemExit, 'Invalid TestFlight ordinal'):
                    upload.cli([self.ipa, '--no-discord'])
                self.assertEqual(self.events.mock_calls, [self.lookup])

    def test_pending_build_also_blocks_plain_upload(self):
        self.stamp('2', state='PROCESSING')
        with self.assertRaisesRegex(SystemExit, 'Cannot verify TestFlight ordinal'):
            upload.cli([self.ipa])
        self.assertEqual(self.events.mock_calls, [self.lookup, call.asc('GET', ordinal.FEED)])

    def test_current_ordinal_cannot_hide_stale_mobile_source(self):
        self.stamp('2')
        info = upload.info_plist(self.ipa) | {'CFBundleIdentifier': 'sh.jcode.mobile.rust'}
        with zipfile.ZipFile(self.ipa, 'w') as archive:
            archive.writestr('Payload/App.app/Info.plist', plistlib.dumps(info))
        with self.assertRaisesRegex(SystemExit, 'Missing TestFlight source revision'):
            upload.cli([self.ipa, '--discord-notes-file', str(self.notes)])
        self.assertEqual(self.events.mock_calls, [call.asc('GET', '/v1/apps?filter[bundleId]=sh.jcode.mobile.rust'),
                                                  call.asc('GET', ordinal.FEED)])

    def test_staging_cannot_swap_out_the_validated_ipa(self):
        original = Path(self.ipa).read_bytes()
        self.events.watch.prepare.side_effect = lambda *a, **kw: Path(self.ipa).write_bytes(b'new build')
        self.assertEqual(upload.cli([self.ipa, '--no-discord']), 0)
        self.assertEqual(self.events.asc.call_args_list[2].args[2]['data']['attributes']['fileSize'], len(original))
        checksums = self.events.asc.call_args_list[3].args[2]['data']['attributes']['sourceFileChecksums']
        self.assertEqual(checksums['file']['hash'], hashlib.md5(original).hexdigest())

    def test_stamped_ipa_for_another_app_is_rejected(self):
        self.stamp('2')
        self.app['id'] = 'other'
        with self.assertRaisesRegex(SystemExit, 'Jcode Mobile'):
            upload.cli([self.ipa])
        self.assertEqual(self.events.mock_calls, [self.lookup])

    def assert_staged(self, notes):
        self.release.state_root.assert_called_once_with(None)
        self.assertEqual(self.events.mock_calls, [
            self.lookup,
            call.watch.prepare(self.release.state_root.return_value, '0042.7', notes, execute=True),
            call.asc('POST', '/v1/buildUploads', ANY),
            call.asc('POST', '/v1/buildUploadFiles', ANY),
            call.asc('PATCH', '/v1/buildUploadFiles/file', ANY),
            call.asc('GET', '/v1/buildUploads/upload'),
        ])
        self.assertNotIn(self.text.strip(), self.output.getvalue())
        self.assertNotIn(self.text.strip(), str(self.events.asc.call_args_list))

    def test_utf8_notes_before_first_apple_write(self):
        self.assertEqual(upload.cli([self.ipa, '--discord-notes-file', str(self.notes)]), 0)
        self.assert_staged(self.text)

    def test_skip_before_first_apple_write(self):
        self.assertEqual(upload.cli(['--no-discord', self.ipa]), 0)
        self.assert_staged(None)

    def test_exact_ipa_checked_and_bundle_staged_before_apple_write(self):
        bundle = {'ipa_sha256': hashlib.sha256(Path(self.ipa).read_bytes()).hexdigest(), 'notes': self.text}
        self.notes.write_text(json.dumps(bundle))
        self.assertEqual(upload.cli([self.ipa, '--discord-visuals-file', str(self.notes)]), 0)
        self.assertEqual(self.events.mock_calls[:3], [self.lookup,
                         call.watch.prepare(self.release.state_root.return_value, '0042.7', bundle=bundle, execute=True),
                         call.asc('POST', '/v1/buildUploads', ANY)])
        self.assertNotIn(self.text.strip(), str(self.events.asc.call_args_list))

    def test_mismatched_ipa_or_missing_bundle_stops_before_apple_write(self):
        for data in ['null', '{', json.dumps({'ipa_sha256': '1' * 64})]:
            self.events.reset_mock()
            self.events.asc.side_effect = self.responses
            self.notes.write_text(data)
            with self.assertRaisesRegex(SystemExit, 'Discord staging failed'):
                upload.cli([self.ipa, '--discord-visuals-file', str(self.notes)])
            self.assertEqual(self.events.mock_calls, [self.lookup])

    def test_visual_bundle_is_exclusive_with_notes_and_opt_out(self):
        for additional in [['--no-discord'], ['--discord-notes-file', str(self.notes)]]:
            with self.assertRaises(SystemExit):
                upload.cli([self.ipa, '--discord-visuals-file', str(self.notes), *additional])
            self.assertEqual(self.events.mock_calls, [])

    def test_default_main_and_positional_cli_need_no_new_imports_or_app_gate(self):
        self.app['id'] = 'other'
        with patch.dict(sys.modules, {'argparse': None, 'testflight_watch': None, 'testflight_release': None,
                                      'testflight_ordinal': None}):
            self.assertEqual(upload.main(self.ipa), 0)
            self.events.asc.side_effect = self.responses
            self.assertEqual(upload.cli([self.ipa]), 0)
        self.assertEqual(self.events.asc.call_count, 10)
        self.events.watch.prepare.assert_not_called()

    def test_conflicting_flags_stop_before_lookup(self):
        with self.assertRaises(SystemExit) as error:
            upload.cli([self.ipa, '--discord-notes-file', str(self.notes), '--no-discord'])
        self.assertEqual(error.exception.code, 2)
        self.assertEqual(self.events.mock_calls, [])

    def test_wrong_app_is_not_staged_or_uploaded(self):
        self.app['id'] += '0'
        with self.assertRaisesRegex(SystemExit, 'Jcode Mobile'):
            upload.cli([self.ipa, '--no-discord'])
        self.assertEqual(self.events.mock_calls, [self.lookup])

    def test_bad_utf8_is_not_staged_or_uploaded(self):
        self.notes.write_bytes(b'not UTF-8: \xff')
        with self.assertRaisesRegex(SystemExit, 'Discord staging failed'):
            upload.cli([self.ipa, '--discord-notes-file', str(self.notes)])
        self.assertEqual(self.events.mock_calls, [self.lookup])

    def test_missing_watcher_does_not_silently_ignore_opt_out(self):
        with patch.dict(sys.modules, {'testflight_watch': None}):
            with self.assertRaisesRegex(SystemExit, 'Discord staging failed'):
                upload.cli([self.ipa, '--no-discord'])
        self.assertEqual(self.events.mock_calls, [self.lookup])

    def test_host_error_is_redacted_and_prevents_apple_writes(self):
        self.events.watch.prepare.side_effect = RuntimeError('secret-token ' + self.text)
        with self.assertRaisesRegex(SystemExit, 'Discord staging failed') as error:
            upload.cli([self.ipa, '--discord-notes-file', str(self.notes)])
        self.events.watch.prepare.assert_called_once()
        self.events.asc.assert_called_once_with('GET', '/v1/apps?filter[bundleId]=example.app')
        output = str(error.exception) + self.output.getvalue()
        self.assertNotIn('secret-token', output)
        self.assertNotIn(self.text.strip(), output)


if __name__ == '__main__':
    unittest.main()
