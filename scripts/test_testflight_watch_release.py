"""Offline coverage for the managed TestFlight discovery timer and its client."""
import contextlib
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.parse import unquote

import testflight_release as tf
import testflight_watch as watch
from test_testflight_release import BUILD, BUILD_ID, FakeASC, MEMBERS, NOTES, PUBLIC_LINK, WEBHOOK


def feed(*numbers, next_url=None):
    data, included = [], []
    for number in numbers:
        attrs = {'version': number, 'processingState': 'VALID', 'expired': False,
                 'uploadedDate': f'2025-01-01T10:00:{int(number) % 100:02}-08:00'}
        detail = {'type': 'buildBetaDetails', 'id': 'detail-' + number}
        version = {'type': 'preReleaseVersions', 'id': 'version-' + number}
        included.extend([
            {**detail, 'attributes': {'internalBuildState': 'IN_BETA_TESTING',
                                      'externalBuildState': 'READY_FOR_BETA_SUBMISSION'}},
            {**version, 'attributes': {'platform': 'IOS', 'version': '0.9.0'}},
        ])
        data.append({'id': 'build-' + number, 'attributes': attrs, 'relationships': {
            'buildBetaDetail': {'data': detail}, 'preReleaseVersion': {'data': version}}})
    return {'data': data, 'included': included, 'links': {'next': next_url}}


class WatchTests(unittest.TestCase):
    def setUp(self):
        self.gallery = self.enterContext(patch('discord_gallery.catalog', return_value={}))
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())) / 'state'
        self.asc = FakeASC()
        self.page = feed(BUILD, '101')
        self.asc.responses[unquote(watch.FEED)] = (200, self.page)
        self.post = self.enterContext(patch.object(tf, 'post_to_discord', return_value='1234'))
        self.edit = self.enterContext(patch.object(tf, 'edit_discord_message', return_value='1234'))
        self.out = self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.err = self.enterContext(contextlib.redirect_stderr(io.StringIO()))
        self.enterContext(patch.dict(os.environ, {}, clear=True))

    def enable(self):
        return watch.enable(self.root, self.asc, WEBHOOK, True, include_current=BUILD)

    def poll(self, expected=0):
        self.assertEqual(watch.poll(self.root, self.asc, WEBHOOK, True), expected, self.err.getvalue())

    def test_unconfigured_and_fresh_watch_never_backfill(self):
        self.poll()
        self.assertEqual(self.asc.calls, [])
        self.assertFalse(self.root.exists())
        watch.enable(self.root, self.asc, WEBHOOK, True)
        self.poll()
        self.post.assert_not_called()
        with self.assertRaises(ValueError):
            self.enable()
        self.assertNotIn(WEBHOOK, (self.root / 'watch').read_text())
        self.assertEqual((self.root / 'watch').stat().st_mode & 0o077, 0)

    def test_setup_preview_is_exact_and_has_no_side_effects(self):
        with self.assertRaises(ValueError):
            watch.enable(self.root, self.asc, WEBHOOK, True, include_current='101')
        with patch('asc.call', self.asc), patch.object(watch, 'load_webhook', return_value=WEBHOOK):
            self.assertEqual(watch.main(['--enable', '--include-current', BUILD,
                                         '--state-dir', str(self.root)]), 0)
        self.assertIn('Internal testers only', self.out.getvalue())
        self.assertNotIn('build 101', self.out.getvalue())
        self.assertFalse(self.root.exists())
        self.post.assert_not_called()

    def test_timer_picks_up_new_build_without_a_public_job_or_private_notes(self):
        self.enable()
        self.asc.calls.clear()
        for _ in range(2):
            with patch('asc.call', self.asc), patch.object(watch, 'load_webhook', return_value=WEBHOOK):
                self.assertEqual(watch.main(['--poll', '--execute', '--state-dir', str(self.root)]), 0)
        self.post.assert_called_once_with(WEBHOOK, '## Jcode Mobile 0.9.0 (build 102)\n'
                                          'iOS TestFlight · **Internal testers only**')
        self.assertEqual(self.asc.calls, [('GET', unquote(watch.FEED), None)] * 2)
        self.assertNotIn('Faster chat', self.post.call_args.args[1])
        self.edit.assert_not_called()

    def test_prepared_notes_are_bounded_and_do_not_change_availability(self):
        self.enable()
        watch.prepare(self.root, BUILD, 'Smoother animation\n' + '📱' * 3000, execute=True)
        self.poll()
        content = self.post.call_args.args[1]
        self.assertLessEqual(len(content.encode('utf-16-le')), 4000)
        self.assertIn('Internal testers only', content)
        self.assertIn('- Smoother animation', content)
        self.assertNotIn('http', content)
        self.assertNotIn('Smoother animation', self.out.getvalue())

    def test_invalid_or_unavailable_builds_are_not_announced(self):
        self.enable()
        for index, changes in [(None, {'expired': True}), (None, {'processingState': 'PROCESSING'}),
                               (None, {'processingState': 'INVALID'}), (1, {'platform': 'MAC_OS'}),
                               (0, {'internalBuildState': 'IN_EXPORT_COMPLIANCE_REVIEW'}),
                               (0, {'externalBuildState': 'BETA_REJECTED'}),
                               (0, {'externalBuildState': 'WAITING_FOR_BETA_REVIEW'})]:
            with self.subTest(changes=changes):
                page = feed(BUILD)
                item = page['data'][0] if index is None else page['included'][index]
                item['attributes'].update(changes)
                self.asc.responses[unquote(watch.FEED)] = (200, page)
                self.poll()
        self.post.assert_not_called()
        self.asc.responses[unquote(watch.FEED)] = (200, self.page)
        self.poll()
        self.post.assert_called_once()

    def test_catchup_follows_pages_and_delayed_builds_in_upload_order(self):
        self.enable()
        page = feed('104', '103', next_url='https://api.appstoreconnect.apple.com/v1/builds?cursor=next')
        detail = page['included'][2]['attributes']
        detail['internalBuildState'] = 'PROCESSING'
        self.asc.responses[unquote(watch.FEED)] = (200, page)
        self.asc.responses['/v1/builds?cursor=next'] = (200, self.page)
        self.poll()
        detail['internalBuildState'] = 'IN_BETA_TESTING'
        self.poll()
        self.poll()
        self.assertEqual([call.args[1].split('build ')[1][:3] for call in self.post.call_args_list],
                         ['102', '104', '103'])

    def test_watcher_respects_explicit_queue_and_opt_out(self):
        self.enable()
        tf.queue_release(BUILD_ID, BUILD, WEBHOOK, self.root)
        self.poll()
        watch.prepare(self.root, BUILD, execute=True)
        self.assertEqual(tf.drain_pending(self.asc, WEBHOOK, True, self.root), 0)
        self.assertFalse((self.root / f'{BUILD_ID}.pending').exists())
        self.page['included'][0]['attributes']['externalBuildState'] = 'IN_BETA_TESTING'
        self.poll()
        self.post.assert_not_called()

    def test_external_promotion_requires_membership_and_edits_same_message(self):
        self.enable()
        self.poll()
        self.page['included'][0]['attributes']['externalBuildState'] = 'IN_BETA_TESTING'
        self.asc.responses[MEMBERS][1]['data'] = []
        self.poll()
        self.edit.assert_not_called()
        self.asc.responses[MEMBERS][1]['data'] = [{'id': BUILD_ID}]
        self.asc.responses[NOTES][1]['data'][1]['attributes']['whatsNew'] = 'Live release notes'
        self.poll()
        self.poll()
        self.post.assert_called_once()
        self.edit.assert_called_once()
        self.assertEqual(self.edit.call_args.args[:2], (WEBHOOK, '1234'))
        self.assertIn('Live release notes', self.edit.call_args.args[2])
        self.assertIn(PUBLIC_LINK, self.edit.call_args.args[2])

    def test_already_public_build_never_gets_an_internal_notice(self):
        self.enable()
        self.page['included'][0]['attributes']['externalBuildState'] = 'IN_BETA_TESTING'
        self.poll()
        self.poll()
        self.post.assert_called_once()
        self.assertIn(PUBLIC_LINK, self.post.call_args.args[1])
        self.edit.assert_not_called()

    def test_apple_failure_and_changed_destination_cannot_post(self):
        self.enable()
        self.asc.responses[unquote(watch.FEED)] = (503, {})
        with self.assertRaisesRegex(ValueError, 'HTTP 503'):
            self.poll()
        self.asc.responses[unquote(watch.FEED)] = (200, self.page)
        with self.assertRaisesRegex(ValueError, 'webhook'):
            watch.poll(self.root, self.asc, WEBHOOK + '-other', True)
        self.post.assert_not_called()
        self.poll()
        self.post.assert_called_once()

    def test_ambiguous_post_does_not_repeat_or_block_other_builds(self):
        self.enable()
        self.asc.responses[unquote(watch.FEED)] = (200, feed('103', BUILD))
        self.post.side_effect = [TimeoutError(WEBHOOK), '4321']
        self.poll(expected=1)
        self.poll(expected=1)
        self.assertEqual(self.post.call_count, 2)
        self.assertNotIn(WEBHOOK, self.err.getvalue())
        saved = json.loads((self.root / f'{BUILD_ID}.json').read_text())
        self.assertEqual(saved['state'], 'posting_uncertain')

    def test_rate_limit_is_retried_on_next_tick_without_an_immediate_repost(self):
        self.enable()
        self.post.side_effect = [HTTPError(WEBHOOK, 429, 'rate limited', {}, None), '1234']
        self.poll(expected=1)
        self.post.assert_called_once()
        self.assertFalse((self.root / f'{BUILD_ID}.json').exists())
        self.poll()
        self.poll()
        self.assertEqual(self.post.call_count, 2)
        self.assertNotIn(WEBHOOK, self.err.getvalue())

    @patch('testflight_release.subprocess.run')
    def test_client_delegates_without_a_local_fallback(self, run):
        self.root.mkdir()
        (self.root / 'managed-host').touch()
        watch.prepare(self.root, BUILD, 'Public-safe text', execute=True)
        self.assertEqual(run.call_args.args[0][-3:], ['--prepare', BUILD, '--execute'])
        self.assertEqual(run.call_args.kwargs['input'], 'Public-safe text')
        self.assertNotIn('Public-safe text', ' '.join(run.call_args.args[0]))
        with self.assertRaises(ValueError):
            tf.delegate(self.root, '--queue', '123 abc')
        with self.assertRaises(ValueError):
            self.enable()
        run.side_effect = OSError('offline')
        with self.assertRaises(OSError):
            watch.prepare(self.root, BUILD, execute=True)
        self.assertEqual(list(self.root.iterdir()), [self.root / 'managed-host'])
        self.post.assert_not_called()


if __name__ == '__main__':
    unittest.main()
