import contextlib
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import asc_public_beta as beta
import testflight_release as release

WEBHOOK = 'https://discord.com/api/webhooks/123/private-test-token'


class PublicBetaTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch('discord_gallery.catalog', return_value={}))
        self.requests = []
        self.localizations = []
        self.review_status = 200
        self.review = {'data': {'attributes': {'betaReviewState': 'APPROVED'}}}
        self.external = 'IN_BETA_TESTING'
        self.builds = [{'id': 'build-id', 'attributes': {
            'version': '123', 'processingState': 'VALID', 'expired': False}}]
        self.env = patch.dict(os.environ, {}, clear=True)
        self.env.start()
        self.addCleanup(self.env.stop)
        directory = self.enterContext(tempfile.TemporaryDirectory())
        os.environ['XDG_CONFIG_HOME'] = directory
        self.config = Path(directory) / 'jcode-mobile/discord-release-webhook'
        self.enterContext(patch.object(Path, 'home', return_value=Path(directory) / 'home'))
        self.state = release.state_root(None)

    def call(self, method, path, body=None):
        self.requests.append((method, path, body))
        if path.startswith('/v1/builds?'):
            return 200, {'data': self.builds}
        if path == '/v1/builds/build-id/betaBuildLocalizations':
            return 200, {'data': self.localizations}
        if path == '/v1/betaBuildLocalizations' and method == 'POST':
            self.localizations.append({'id': 'loc-id', 'attributes': body['data']['attributes']})
            return 201, {}
        if path == '/v1/builds/build-id/buildBetaDetail':
            return 200, {'data': {'attributes': {'externalBuildState': self.external}}}
        if path == '/v1/builds/build-id/preReleaseVersion':
            return 200, {'data': {'attributes': {'version': '1.0'}}}
        if path == '/v1/betaGroups/group-id/relationships/builds?limit=200':
            return 200, {'data': [{'id': 'build-id'}]}
        if path == '/v1/apps/6830033634/betaGroups':
            return 200, {'data': [{'id': 'group-id', 'attributes': {
                'name': 'Public Beta', 'publicLinkEnabled': True,
                'publicLink': 'https://testflight.apple.com/join/abc'}}]}
        if path == '/v1/builds/build-id/betaAppReviewSubmission':
            return self.review_status, self.review
        if path == '/v1/betaAppReviewSubmissions':
            return 201, {'data': {'attributes': {'betaReviewState': 'WAITING_FOR_REVIEW'}}}
        return 200, {}

    def run_beta(self, args):
        with patch.object(beta, 'call', side_effect=self.call), contextlib.redirect_stdout(io.StringIO()):
            beta.main(args)

    def test_notes_file_attached_to_exact_build(self):
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / 'notes.md'
            notes.write_text('- Voice improvements\n- Faster chat\n')
            self.run_beta(['123', '--notes-file', str(notes), '--no-discord'])
        post = next(req for req in self.requests if req[:2] == ('POST', '/v1/betaBuildLocalizations'))
        self.assertEqual(post[2]['data']['attributes']['whatsNew'], '- Voice improvements\n- Faster chat')
        self.assertEqual(post[2]['data']['relationships']['build']['data']['id'], 'build-id')
        self.assertIn('filter%5Bversion%5D=123', self.requests[0][1])
        self.assertFalse(self.state.exists())

    def test_updates_existing_build_notes(self):
        self.localizations = [{'id': 'loc-id', 'attributes': {'locale': 'en-US'}}]
        self.run_beta(['123', '--notes', 'Build-specific fixes', '--no-discord'])
        request = next(req for req in self.requests if req[0] == 'PATCH')
        self.assertEqual(request[1], '/v1/betaBuildLocalizations/loc-id')
        self.assertEqual(request[2]['data']['attributes']['whatsNew'], 'Build-specific fixes')

    @patch('testflight_release.announce')
    def test_private_config_announces(self, announce):
        self.config.parent.mkdir()
        self.config.write_text(f' {WEBHOOK}\n', encoding='utf-8')
        self.config.chmod(0o600)
        self.run_beta(['123', '--notes', 'Build fixes'])
        self.assertEqual(announce.call_args.args[2], WEBHOOK)

    @patch('asc_public_beta.load_webhook')
    @patch('testflight_release.announce')
    def test_no_discord_publishes_without_loading_webhook(self, announce, load):
        job = release.queue_release('build-id', '123', 'webhook')
        other = release.queue_release('another-build', '456', 'webhook')
        self.run_beta(['123', '--notes', 'Build fixes', '--no-discord'])
        self.assertTrue(any(req[1].endswith('/relationships/builds') for req in self.requests))
        self.assertFalse(job.exists())
        self.assertTrue(other.exists())
        load.assert_not_called()
        announce.assert_not_called()

    @patch('testflight_release.subprocess.run')
    @patch('testflight_release.post_to_discord')
    def test_managed_client_hands_off_public_build_without_second_post(self, post, run):
        self.state.mkdir(parents=True)
        (self.state / 'managed-host').touch()
        self.config.parent.mkdir()
        self.config.write_text(WEBHOOK)
        self.config.chmod(0o600)
        self.run_beta(['123', '--notes', 'Build fixes'])
        run.assert_called_once()
        self.assertEqual(run.call_args.args[0][-3:], ['--queue', '123', '--execute'])
        self.assertNotIn(WEBHOOK, str(run.call_args))
        self.assertFalse((self.state / 'build-id.pending').exists())
        post.assert_not_called()

    @patch('testflight_release.subprocess.run', side_effect=OSError('offline'))
    def test_managed_client_opt_out_fails_closed_before_apple_writes(self, run):
        self.state.mkdir(parents=True)
        (self.state / 'managed-host').touch()
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            self.run_beta(['123', '--no-discord'])
        self.assertEqual(run.call_args.args[0][-3:], ['--skip', '123', '--execute'])
        self.assertTrue(all(method == 'GET' for method, _, _ in self.requests))

    def test_insecure_config_fails_before_apple_changes(self):
        self.config.parent.mkdir()
        self.config.write_text('private-test-webhook', encoding='utf-8')
        self.config.chmod(0o644)
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr), self.assertRaises(SystemExit):
            self.run_beta(['123', '--notes', 'Build fixes'])
        self.assertFalse(self.requests)
        self.assertNotIn('private-test-webhook', stderr.getvalue())

    @patch('testflight_release.post_to_discord', return_value='message-id')
    def test_configured_webhook_announces_even_if_already_reviewed(self, post):
        os.environ['DISCORD_RELEASE_WEBHOOK'] = WEBHOOK
        custom = self.config.parent / 'state'
        self.run_beta(['123', '--notes', 'Build fixes', '--announcement-state-dir', str(custom)])
        post.assert_called_once()
        self.assertIn('Build fixes', post.call_args.args[1])
        self.assertFalse(self.state.exists())
        self.assertFalse((custom / 'build-id.pending').exists())
        self.assertEqual(json.loads((custom / 'build-id.json').read_text())['message_id'], 'message-id')
        self.assertFalse(any(req[1] == '/v1/betaAppReviewSubmissions' for req in self.requests))

    @patch('testflight_release.post_to_discord', return_value='message-id')
    def test_submission_queues_then_timer_posts_without_another_apple_write(self, post):
        os.environ['DISCORD_RELEASE_WEBHOOK'] = WEBHOOK
        self.review_status, self.review = 404, {}
        self.external = 'WAITING_FOR_BETA_REVIEW'
        self.run_beta(['123', '--notes', 'Build fixes'])
        self.assertTrue((self.state / 'build-id.pending').exists())
        post.assert_not_called()
        self.requests.clear()
        self.external = 'IN_BETA_TESTING'
        with patch('asc.call', side_effect=self.call), contextlib.redirect_stdout(io.StringIO()), \
                patch('sys.argv', ['testflight_release.py', '--pending', '--execute']):
            self.assertEqual(release.main(), 0)
            self.assertEqual(release.main(), 0)
        self.assertTrue(all(method == 'GET' for method, _, _ in self.requests))
        post.assert_called_once_with(WEBHOOK, '## Jcode Mobile 1.0 (build 123)\n'
                                    'iOS TestFlight beta\n\n**What changed**\n- Build fixes\n\n'
                                    '[Join the TestFlight beta](<https://testflight.apple.com/join/abc>)')
        self.assertFalse((self.state / 'build-id.pending').exists())

    @patch('testflight_release.announce', side_effect=ValueError('Not available yet'))
    def test_pending_review_does_not_fail_distribution(self, announce):
        os.environ['DISCORD_RELEASE_WEBHOOK'] = WEBHOOK
        self.review_status, self.review = 404, {}
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            self.run_beta(['123', '--notes', 'Build fixes'])
        self.assertTrue(any(req[1] == '/v1/betaAppReviewSubmissions' for req in self.requests))
        self.assertIn('--queue 123 --execute', stderr.getvalue())
        self.assertNotIn('private-test-token', stderr.getvalue())

    def test_empty_notes_fail_before_network(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            self.run_beta(['123', '--notes', '   '])
        self.assertFalse(self.requests)

    def test_announcement_requires_exact_build_and_notes(self):
        os.environ['DISCORD_RELEASE_WEBHOOK'] = WEBHOOK
        for args in [[], ['123'], ['--notes', 'Fixes']]:
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                self.run_beta(args)
        self.assertFalse(self.requests)

    def test_no_silent_publication_if_announcement_config_is_missing_or_invalid(self):
        for flags in ([], ['--announce-discord']):
            for value in (None, '', 'https://example.com/api/webhooks/123/private-test-token'):
                if value is None:
                    os.environ.pop('DISCORD_RELEASE_WEBHOOK', None)
                else:
                    os.environ['DISCORD_RELEASE_WEBHOOK'] = value
                error = io.StringIO()
                with self.subTest(flags=flags, value=value), contextlib.redirect_stderr(error), self.assertRaises(SystemExit):
                    self.run_beta(['123', '--notes', 'Fixes', *flags])
                self.assertIn('Discord' if value else '--no-discord', error.getvalue())
                self.assertNotIn('private-test-token', error.getvalue())
                self.assertFalse(self.requests)
                self.assertFalse(self.state.exists())

    def test_review_read_error_never_submits(self):
        os.environ['DISCORD_RELEASE_WEBHOOK'] = WEBHOOK
        self.review_status, self.review = 503, {}
        with self.assertRaises(SystemExit):
            self.run_beta(['123', '--notes', 'Fixes'])
        self.assertFalse(any(req[1] == '/v1/betaAppReviewSubmissions' for req in self.requests))
        self.assertFalse(self.state.exists())

    def test_wrong_or_missing_build_never_writes(self):
        os.environ['DISCORD_RELEASE_WEBHOOK'] = WEBHOOK
        for builds in [[], [{'id': 'wrong', 'attributes': {'version': '456'}}]]:
            self.requests.clear()
            self.builds = builds
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                self.run_beta(['123', '--notes', 'Fixes'])
            self.assertTrue(all(req[0] == 'GET' for req in self.requests))


if __name__ == '__main__':
    unittest.main()
