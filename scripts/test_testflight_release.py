"""Offline acceptance tests for TestFlight eligibility, queued delivery and receipts."""

import contextlib
import copy
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from urllib.parse import unquote

import testflight_release as release


BUILD = '102'
BUILD_ID = 'build-102'
GROUP_ID = 'public-group'
PUBLIC_LINK = 'https://testflight.apple.com/join/AbCd1234'
WEBHOOK = 'https://discord.com/api/webhooks/123/queue-secret'
BUILDS = '/v1/builds?filter[app]=6830033634&filter[version]=102&limit=2'
VERSION = f'/v1/builds/{BUILD_ID}/preReleaseVersion'
NOTES = f'/v1/builds/{BUILD_ID}/betaBuildLocalizations'
DETAIL = f'/v1/builds/{BUILD_ID}/buildBetaDetail'
GROUPS = '/v1/apps/6830033634/betaGroups'
MEMBERS = f'/v1/betaGroups/{GROUP_ID}/relationships/builds?limit=200'


def asc_fixture():
    build = {'type': 'builds', 'id': BUILD_ID, 'attributes': {
        'version': BUILD, 'processingState': 'VALID', 'expired': False,
        'expirationDate': '2099-01-01T00:00:00Z'}}
    return {
        BUILDS: (200, {'data': [build]}),
        VERSION: (200, {'data': {'id': 'version-1', 'attributes': {'version': '0.9.0'}}}),
        NOTES: (200, {'data': [
            {'id': 'fr', 'attributes': {'locale': 'fr-FR', 'whatsNew': 'French notes'}},
            {'id': 'en', 'attributes': {'locale': 'en-US', 'whatsNew': '- Faster chat\n- Voice fixes'}},
        ]}),
        DETAIL: (200, {'data': {'id': 'detail', 'attributes': {'externalBuildState': 'IN_BETA_TESTING'}}}),
        GROUPS: (200, {'data': [{'id': GROUP_ID, 'attributes': {
            'name': 'Public Beta', 'publicLinkEnabled': True, 'publicLink': PUBLIC_LINK}}]}),
        MEMBERS: (200, {'data': [copy.deepcopy(build)]}),
    }


class FakeASC:
    def __init__(self):
        self.responses = asc_fixture()
        self.calls = []

    def __call__(self, method, path, body=None):
        path = unquote(path)
        self.calls.append((method, path, body))
        if method != 'GET' or body is not None:
            raise AssertionError(f'Unexpected ASC mutation: {method} {path}')
        if path not in self.responses:
            raise AssertionError(f'Unexpected ASC path: {path}')
        return copy.deepcopy(self.responses[path])


class TestFlightEligibilityTests(unittest.TestCase):
    def test_loads_exact_public_external_build_and_english_notes(self):
        asc = FakeASC()
        item = release.load_release(BUILD, asc)
        self.assertEqual(item, {
            'build_id': BUILD_ID, 'build_number': BUILD, 'version': '0.9.0',
            'notes': '- Faster chat\n- Voice fixes', 'public_link': PUBLIC_LINK,
        })
        self.assertEqual([path for _, path, _ in asc.calls],
                         [BUILDS, DETAIL, VERSION, NOTES, GROUPS, MEMBERS])

    def assert_ineligible(self, change):
        asc = FakeASC()
        change(asc.responses)
        with self.assertRaises(ValueError):
            release.load_release(BUILD, asc)

    def test_missing_or_ambiguous_build_is_rejected(self):
        for count in (0, 2):
            with self.subTest(count=count):
                self.assert_ineligible(lambda responses: responses[BUILDS][1].update(
                    data=responses[BUILDS][1]['data'] * count))

    def test_processing_expired_or_wrong_build_is_rejected(self):
        for field, value in [('processingState', 'PROCESSING'), ('processingState', 'FAILED'),
                             ('expired', True), ('version', '101')]:
            with self.subTest(field=field, value=value):
                self.assert_ineligible(lambda responses: responses[BUILDS][1]['data'][0]['attributes'].update(
                    {field: value}))

    def test_external_beta_must_be_live(self):
        for state in ('WAITING_FOR_BETA_REVIEW', 'READY_FOR_BETA_TESTING', 'EXPIRED'):
            with self.subTest(state=state):
                self.assert_ineligible(lambda responses: responses[DETAIL][1]['data']['attributes'].update(
                    externalBuildState=state))

    def test_requires_nonempty_english_notes(self):
        for notes in ([], [{'attributes': {'locale': 'fr-FR', 'whatsNew': 'Bonjour'}}],
                      [{'attributes': {'locale': 'en-US', 'whatsNew': '  \n'}}]):
            with self.subTest(notes=notes):
                self.assert_ineligible(lambda responses: responses[NOTES][1].update(data=notes))

    def test_requires_enabled_public_beta_group_and_testflight_link(self):
        for field, value in [('name', 'Internal Beta'), ('publicLinkEnabled', False),
                             ('publicLink', ''), ('publicLink', 'https://example.com/join/abc')]:
            with self.subTest(field=field, value=value):
                self.assert_ineligible(lambda responses: responses[GROUPS][1]['data'][0]['attributes'].update(
                    {field: value}))

    def test_build_must_belong_to_public_group(self):
        for members in ([], [{'id': 'different-build'}]):
            with self.subTest(members=members):
                self.assert_ineligible(lambda responses: responses[MEMBERS][1].update(data=members))

    def test_membership_accepts_exact_id_among_other_group_builds(self):
        asc = FakeASC()
        asc.responses[MEMBERS][1]['data'] = [{'id': 'other'}, {'id': BUILD_ID}]
        self.assertEqual(release.load_release(BUILD, asc)['build_id'], BUILD_ID)

    def test_membership_follows_asc_pagination(self):
        asc = FakeASC()
        next_path = MEMBERS + '&cursor=next'
        asc.responses[MEMBERS] = (200, {'data': [{'id': 'other'}], 'links': {
            'next': 'https://api.appstoreconnect.apple.com' + next_path}})
        asc.responses[next_path] = (200, {'data': [{'id': BUILD_ID}]})
        self.assertEqual(release.load_release(BUILD, asc)['build_id'], BUILD_ID)
        self.assertIn(('GET', next_path, None), asc.calls)

    def test_membership_rejects_pagination_loop(self):
        self.assert_ineligible(lambda responses: responses[MEMBERS][1].update(
            data=[], links={'next': 'https://api.appstoreconnect.apple.com' + MEMBERS}))

    def test_membership_rejects_untrusted_pagination(self):
        self.assert_ineligible(lambda responses: responses[MEMBERS][1].update(
            data=[], links={'next': 'https://example.com/steal-credentials'}))

    def test_api_failure_is_not_eligible(self):
        self.assert_ineligible(lambda responses: responses.update({BUILDS: (403, {'errors': []})}))

    def test_message_contains_release_identity_notes_and_link(self):
        item = release.load_release(BUILD, FakeASC())
        self.assertEqual(release.format_message(item), (
            f'## Jcode Mobile 0.9.0 (build {BUILD})\niOS TestFlight beta\n\n'
            '**What changed**\n- Faster chat\n- Voice fixes\n\n'
            f'[Join the TestFlight beta](<{PUBLIC_LINK}>)'))

    def test_apple_bullets_and_plain_lines_use_one_marker(self):
        item = release.load_release(BUILD, FakeASC())
        item['notes'] = '• Faster chat\r\n•Voice fixes\r\n\r\n* New themes\nBetter reconnects'
        self.assertIn('**What changed**\n- Faster chat\n- Voice fixes\n- New themes\n- Better reconnects\n',
                      release.format_message(item))

    def test_existing_bold_sections_are_not_rewrapped(self):
        item = release.load_release(BUILD, FakeASC())
        item['notes'] = '**What changed**\n- Faster chat\n\n**What to test**\nTry a voice call.'
        message = release.format_message(item)
        self.assertIn(item['notes'], message)
        self.assertEqual(message.count('**What changed**'), 1)

    def test_long_notes_preserve_identity_and_public_link(self):
        item = release.load_release(BUILD, FakeASC())
        item['notes'] = 'Reconnecting ' * 1000
        message = release.format_message(item)
        self.assertLessEqual(len(message.encode('utf-16-le')) // 2, 2000)
        self.assertTrue(message.startswith(f'## Jcode Mobile 0.9.0 (build {BUILD})\niOS TestFlight beta\n'))
        self.assertTrue(message.endswith(f'Reconnecting…\n\n[Join the TestFlight beta](<{PUBLIC_LINK}>)'))

    def test_single_oversized_emoji_bullet_retains_text_and_link(self):
        item = release.load_release(BUILD, FakeASC())
        item['notes'] = '• ' + '📱' * 2000
        message = release.format_message(item)
        self.assertLessEqual(len(message.encode('utf-16-le')) // 2, 2000)
        self.assertIn('**What changed**\n- 📱', message)
        self.assertTrue(message.endswith(f'📱…\n\n[Join the TestFlight beta](<{PUBLIC_LINK}>)'))

    def test_oversized_metadata_is_not_silently_truncated(self):
        item = release.load_release(BUILD, FakeASC())
        item['version'] = '📱' * 1000
        with self.assertRaises(ValueError):
            release.format_message(item)


class TestFlightAnnouncementTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch('discord_gallery.catalog', return_value={}))

    def receipt(self, directory):
        files = list(Path(directory).rglob('*.json'))
        self.assertEqual(len(files), 1, files)
        return json.loads(files[0].read_text())

    def receipt_state(self, receipt):
        return receipt.get('status', receipt.get('state'))

    def retry_without_posting(self, directory, post):
        try:
            release.announce(BUILD, FakeASC(), webhook=WEBHOOK, execute=True, state_dir=directory)
        except (ValueError, RuntimeError):
            pass
        self.assertEqual(post.call_count, 1)

    @patch.object(release, 'post_to_discord')
    def test_default_preview_has_no_send_or_filesystem_writes(self, post):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root) / 'not-created'
            with contextlib.redirect_stdout(io.StringIO()):
                release.announce(BUILD, FakeASC(), state_dir=state)
            self.assertFalse(state.exists())
            post.assert_not_called()

    @patch.object(release, 'post_to_discord')
    def test_execute_requires_webhook_before_writing_receipt(self, post):
        with tempfile.TemporaryDirectory() as root:
            for webhook in (None, 'invalid'):
                with self.assertRaises(ValueError):
                    release.announce(BUILD, FakeASC(), webhook=webhook, execute=True, state_dir=root)
            self.assertEqual(list(Path(root).iterdir()), [])
            post.assert_not_called()

    @patch.object(release, 'post_to_discord')
    def test_ineligible_build_never_posts_or_creates_receipt(self, post):
        asc = FakeASC()
        asc.responses[BUILDS][1]['data'][0]['attributes']['expired'] = True
        with tempfile.TemporaryDirectory() as root:
            with self.assertRaises(ValueError):
                release.announce(BUILD, asc, webhook=WEBHOOK, execute=True, state_dir=root)
            self.assertEqual(list(Path(root).iterdir()), [])
            post.assert_not_called()

    @patch.object(release, 'post_to_discord')
    def test_pending_is_durable_before_send_and_success_is_not_reposted(self, post):
        with tempfile.TemporaryDirectory() as root:
            def send(webhook, content):
                self.assertEqual(webhook, WEBHOOK)
                self.assertIn(PUBLIC_LINK, content)
                self.assertIn('- Faster chat', content)
                self.assertEqual(self.receipt_state(self.receipt(root)), 'posting_uncertain')
                return 'discord-message-123'
            post.side_effect = send
            release.announce(BUILD, FakeASC(), webhook=WEBHOOK, execute=True, state_dir=root)
            receipt = self.receipt(root)
            self.assertEqual(self.receipt_state(receipt), 'announced')
            self.assertEqual(receipt['message_id'], 'discord-message-123')
            self.assertEqual(receipt['build_id'], BUILD_ID)
            self.retry_without_posting(root, post)

    @patch.object(release, 'post_to_discord', side_effect=OSError('uncertain delivery'))
    def test_uncertain_delivery_keeps_pending_receipt_and_prevents_retry(self, post):
        with tempfile.TemporaryDirectory() as root:
            try:
                release.announce(BUILD, FakeASC(), webhook=WEBHOOK, execute=True, state_dir=root)
            except (OSError, ValueError, RuntimeError):
                pass
            self.assertEqual(self.receipt_state(self.receipt(root)), 'posting_uncertain')
            self.retry_without_posting(root, post)


class TestFlightQueueTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch('discord_gallery.catalog', return_value={}))
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())) / 'state'
        self.receipt = self.root / f'{BUILD_ID}.json'
        self.asc = FakeASC()
        self.post = self.enterContext(patch.object(release, 'post_to_discord', return_value='msg-102'))
        self.edit = self.enterContext(patch.object(release, 'edit_discord_message'))
        self.out = self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.err = self.enterContext(contextlib.redirect_stderr(io.StringIO()))

    def deliver_internal(self):
        self.post.return_value = self.edit.return_value = '123456789'
        release.deliver({'audience': 'internal', 'build_id': BUILD_ID, 'build_number': BUILD,
                         'version': '0.9.0'}, 'internal content', WEBHOOK, self.root)
        return self.receipt.read_bytes()

    def queue(self, bid=BUILD_ID):
        return release.queue_release(bid, BUILD, WEBHOOK, state_dir=self.root)

    def drain(self, *, webhook=WEBHOOK, status=0):
        result = release.drain_pending(self.asc, webhook, execute=True, state_dir=self.root)
        self.assertEqual(result, status, self.err.getvalue())

    def test_queue_cli_follows_an_external_submission_without_apple_writes(self):
        detail = self.asc.responses[DETAIL][1]['data']['attributes']
        detail['externalBuildState'] = 'WAITING_FOR_BETA_REVIEW'
        args = ['testflight_release.py', '--queue', BUILD, '--state-dir', str(self.root)]
        with patch('asc.call', self.asc), patch.object(release, 'load_webhook', return_value=WEBHOOK):
            with patch('sys.argv', args):
                self.assertEqual(release.main(), 0)
                self.assertIn('Preview only', self.out.getvalue())
                self.assertIn('Faster chat', self.out.getvalue())
                self.assertFalse(self.root.exists())
            with patch('sys.argv', args + ['--execute']):
                self.assertEqual(release.main(), 0)
                self.assertTrue(self.receipt.with_suffix('.pending').is_file())
                self.post.assert_not_called()
                self.asc.responses[NOTES][1]['data'][1]['attributes']['whatsNew'] = 'Final notes'
                detail['externalBuildState'] = 'IN_BETA_TESTING'
                self.drain()
                self.assertEqual(release.main(), 0)
                self.drain()
        self.assertTrue(all(method == 'GET' for method, _, _ in self.asc.calls))
        self.post.assert_called_once()
        self.assertIn('Final notes', self.post.call_args.args[1])
        self.assertEqual(list(self.root.iterdir()), [self.receipt])

    def test_adoption_requires_a_real_submission_notes_group_and_webhook(self):
        for state in ('READY_FOR_BETA_SUBMISSION', 'EXPIRED', 'BETA_REJECTED', None):
            asc = FakeASC()
            asc.responses[DETAIL][1]['data']['attributes']['externalBuildState'] = state
            with self.subTest(state=state), self.assertRaises(ValueError):
                release.follow_public_beta(BUILD, asc, WEBHOOK, True, self.root)
        for missing in (MEMBERS, NOTES, GROUPS):
            asc = FakeASC()
            asc.responses[missing][1]['data'] = []
            with self.subTest(missing=missing), self.assertRaises(ValueError):
                release.follow_public_beta(BUILD, asc, WEBHOOK, True, self.root)
        for webhook in (None, 'invalid'):
            with self.assertRaises(ValueError):
                release.follow_public_beta(BUILD, self.asc, webhook, True, self.root)
        self.assertFalse(self.root.exists())
        self.post.assert_not_called()

    def test_explicit_handoff_never_rebinds_a_pending_job(self):
        job = self.queue()
        original = job.read_bytes()
        self.assertEqual(self.queue(), job)
        with self.assertRaisesRegex(ValueError, 'different build or webhook'):
            release.follow_public_beta(BUILD, self.asc, WEBHOOK + '-other', True, self.root)
        self.assertEqual(list(self.root.iterdir()), [job])
        self.assertEqual(job.read_bytes(), original)
        self.post.assert_not_called()

    def test_waits_for_review_and_group_then_posts_fresh_notes_once(self):
        job = self.queue()
        detail = self.asc.responses[DETAIL][1]['data']['attributes']
        detail['externalBuildState'] = 'WAITING_FOR_BETA_REVIEW'
        self.drain()
        self.assertEqual([path for _, path, _ in self.asc.calls], [BUILDS, DETAIL])
        self.assertTrue(job.exists())

        detail['externalBuildState'] = 'IN_BETA_TESTING'
        self.asc.responses[MEMBERS][1]['data'] = [{'id': 'older-build'}]
        self.drain()
        self.assertEqual(list(self.root.iterdir()), [job])
        self.post.assert_not_called()

        self.asc.responses[NOTES][1]['data'][1]['attributes']['whatsNew'] = 'Updated after review'
        self.asc.responses[MEMBERS][1]['data'].append({'id': BUILD_ID})
        self.drain()
        self.post.assert_called_once()
        webhook, content = self.post.call_args.args
        self.assertEqual(webhook, WEBHOOK)
        self.assertIn('Updated after review', content)
        self.assertNotIn('Faster chat', content)
        self.assertIn(PUBLIC_LINK, content)
        self.assertFalse(job.exists())
        receipt = json.loads(self.receipt.read_text())
        self.assertEqual((receipt['state'], receipt['message_id']), ('announced', 'msg-102'))

        self.asc.calls.clear()
        self.queue()
        self.drain()
        self.assertFalse(job.exists())
        self.assertEqual(self.asc.calls, [])
        self.post.assert_called_once()

    def test_internal_post_waits_for_review_then_promotes_once_even_if_requeued(self):
        original = self.deliver_internal()
        job = self.queue()
        detail = self.asc.responses[DETAIL][1]['data']['attributes']
        detail['externalBuildState'] = 'WAITING_FOR_BETA_REVIEW'
        self.drain()
        self.assertTrue(job.is_file())
        self.assertEqual(self.receipt.read_bytes(), original)
        self.edit.assert_not_called()

        detail['externalBuildState'] = 'IN_BETA_TESTING'
        self.asc.responses[NOTES][1]['data'][1]['attributes']['whatsNew'] = 'Final public notes'
        self.drain()
        self.assertFalse(job.exists())
        receipt = json.loads(self.receipt.read_text())
        self.assertEqual((receipt['state'], receipt['message_id']), ('announced', self.post.return_value))
        self.assertEqual(receipt['public_link'], PUBLIC_LINK)

        self.queue()
        self.drain()
        self.assertFalse(job.exists())
        self.post.assert_called_once_with(WEBHOOK, 'internal content')
        self.edit.assert_called_once()
        webhook, message_id, content = self.edit.call_args.args
        self.assertEqual((webhook, message_id), (WEBHOOK, self.post.return_value))
        self.assertIn('Final public notes', content)
        self.assertIn(PUBLIC_LINK, content)

    def test_failed_promotion_preserves_internal_receipt_and_retries_same_edit(self):
        original = self.deliver_internal()
        job = self.queue()
        self.edit.side_effect = [OSError('Edit timed out'), self.post.return_value]
        self.drain(status=1)
        self.assertTrue(job.is_file())
        self.assertEqual(self.receipt.read_bytes(), original)
        self.edit.assert_called_once()
        attempt = self.edit.call_args
        self.assertEqual(attempt.args[:2], (WEBHOOK, self.post.return_value))

        self.drain()
        self.assertFalse(job.exists())
        self.assertEqual(json.loads(self.receipt.read_text())['public_link'], PUBLIC_LINK)
        self.assertEqual(self.edit.call_args_list, [attempt, attempt])
        self.post.assert_called_once_with(WEBHOOK, 'internal content')

    def test_promotion_rejects_a_queued_webhook_different_from_internal_receipt(self):
        original = self.deliver_internal()
        other = WEBHOOK + '-other'
        job = release.queue_release(BUILD_ID, BUILD, other, state_dir=self.root)
        self.drain(webhook=other, status=1)
        self.assertTrue(job.is_file())
        self.assertEqual(self.receipt.read_bytes(), original)
        self.edit.assert_not_called()
        self.post.assert_called_once_with(WEBHOOK, 'internal content')

    def test_watched_cancellation_blocks_promotion_even_if_requeued(self):
        original = self.deliver_internal()
        (self.root / 'watch').touch()
        job = self.queue()
        release.cancel_pending(BUILD_ID, state_dir=self.root)
        self.assertFalse(job.exists())
        self.assertTrue(self.receipt.with_suffix('.skip').is_file())

        self.queue()
        self.drain()
        self.assertFalse(job.exists())
        self.assertEqual(self.receipt.read_bytes(), original)
        self.edit.assert_not_called()
        self.post.assert_called_once_with(WEBHOOK, 'internal content')

    def test_no_backfill_from_apple_or_historical_receipts(self):
        self.drain()
        self.assertFalse(self.root.exists())
        self.root.mkdir()
        self.receipt.write_text(json.dumps({'build_number': BUILD, 'state': 'announced'}))
        self.drain()
        self.assertEqual(self.asc.calls, [])
        self.assertEqual(list(self.root.iterdir()), [self.receipt])
        self.post.assert_not_called()

    def test_default_preview_leaves_job_untouched(self):
        job = self.queue()
        before = job.read_bytes()
        self.assertEqual(release.drain_pending(self.asc, None, state_dir=self.root), 0)
        self.assertIn('Faster chat', self.out.getvalue())
        self.assertEqual(list(self.root.iterdir()), [job])
        self.assertEqual(job.read_bytes(), before)
        self.post.assert_not_called()

    def test_private_job_requires_original_webhook(self):
        job = self.queue()
        self.assertEqual(job.stat().st_mode & 0o077, 0)
        self.assertEqual(set(json.loads(job.read_text())), {'build_number', 'webhook_sha256'})
        self.assertNotIn('queue-secret', job.read_text())
        for webhook in (None, WEBHOOK + '-changed'):
            self.drain(webhook=webhook, status=1)
            self.assertEqual(list(self.root.iterdir()), [job])
        self.assertNotIn('queue-secret', self.out.getvalue() + self.err.getvalue())
        self.assertEqual(self.asc.calls, [])
        self.post.assert_not_called()
        self.drain()
        self.post.assert_called_once()

    def test_wrong_apple_id_cannot_announce_or_expire_a_job_with_the_same_number(self):
        job = self.queue('another-build-id')
        for expired in (False, True):
            with self.subTest(expired=expired):
                self.asc.responses[BUILDS][1]['data'][0]['attributes']['expired'] = expired
                self.drain(status=1)
                self.assertEqual(list(self.root.iterdir()), [job])
        self.assertEqual(self.asc.calls, [('GET', BUILDS, None)] * 2)
        self.post.assert_not_called()

    def test_transient_apple_error_retries_without_a_discord_receipt(self):
        job = self.queue()
        self.asc.responses[NOTES] = (503, {'errors': []})
        self.drain(status=1)
        self.assertEqual(list(self.root.iterdir()), [job])
        self.post.assert_not_called()
        self.asc = FakeASC()
        self.drain()
        self.assertEqual(list(self.root.iterdir()), [self.receipt])
        self.post.assert_called_once()

    def test_one_failed_job_does_not_block_a_later_job(self):
        blocked = release.queue_release('build-101', '101', 'other-webhook', state_dir=self.root)
        self.queue()
        self.drain(status=1)
        self.assertCountEqual(self.root.iterdir(), [blocked, self.receipt])
        self.post.assert_called_once()

    def test_expired_or_rejected_job_removed_only_on_execute(self):
        for expired, state in ((True, 'IN_BETA_TESTING'), (False, 'EXPIRED'), (False, 'BETA_REJECTED')):
            with self.subTest(expired=expired, state=state):
                job = self.queue()
                self.asc.responses[BUILDS][1]['data'][0]['attributes']['expired'] = expired
                self.asc.responses[DETAIL][1]['data']['attributes']['externalBuildState'] = state
                self.assertEqual(release.drain_pending(self.asc, None, state_dir=self.root), 0)
                self.assertTrue(job.exists())
                self.drain()
                self.assertEqual(list(self.root.iterdir()), [])
        self.post.assert_not_called()

    def test_uncertain_discord_attempt_is_not_retried_even_if_requeued(self):
        self.post.side_effect = OSError(f'Timeout posting Faster chat to {WEBHOOK}')
        job = self.queue()
        self.drain(status=1)
        self.assertFalse(job.exists())
        self.assertEqual(json.loads(self.receipt.read_text())['state'], 'posting_uncertain')
        logs = self.out.getvalue() + self.err.getvalue()
        self.assertNotIn('queue-secret', logs + self.receipt.read_text())
        self.assertNotIn('Faster chat', logs)
        self.asc.calls.clear()
        self.drain()
        self.queue()
        self.drain(status=1)
        self.assertEqual(list(self.root.iterdir()), [self.receipt])
        self.assertEqual(self.asc.calls, [])
        self.post.assert_called_once()

    def test_cancellation_during_apple_reads_prevents_posting(self):
        self.queue()

        def cancel_during_read(method, path):
            if path == NOTES:
                release.cancel_pending(BUILD_ID, state_dir=self.root)
            return self.asc(method, path)

        result = release.drain_pending(cancel_during_read, WEBHOOK, execute=True, state_dir=self.root)
        self.assertEqual(result, 1)
        self.assertEqual(list(self.root.iterdir()), [])
        self.post.assert_not_called()


if __name__ == '__main__':
    unittest.main()
