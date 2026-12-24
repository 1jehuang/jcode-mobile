"""Matched repo taps with an unsent draft and a real empty-session bind."""
import io
import json
from pathlib import Path
import unittest
from unittest.mock import Mock, call, patch

if __package__:
    from . import gestures, phone, previews, render, repo_open
else:
    import gestures, phone, previews, render, repo_open


class RepoOpenTests(unittest.TestCase):
    def test_only_named_inputs_and_the_reviewed_repo_tap(self):
        pins = {'build-1': {'revision': '1'*40, 'staged': False}, 'build-2': {'revision': '2'*40}}
        crop = [0, 444, 880, 1424]
        for fixture in phone.REPO_OPEN:
            internal = fixture in phone.INTERNAL_REPO_OPEN
            scene = dict(before='build-1', after='build-2', fixture=fixture,
                         draft='', appearance='dark', crop=crop)
            if not internal:
                scene.update(published_at='2026-12-21T00:00:00Z')
            with self.subTest(fixture=fixture):
                self.assertEqual(phone.SIZES[fixture], (440, 956))
                self.assertNotIn(fixture, phone.DEVICES if internal else phone.INTERNAL_DEVICES)
                for side in ('before', 'after'):
                    self.assertEqual(render._preview(scene, side), (scene[side], previews.APP))
                bad = [dict(draft=' '), dict(video='observe'), dict(video='send-text'), dict(delay=1)]
                options = [scene]
                if fixture.endswith('-open'):
                    options.append(scene | dict(video='tap-repo'))
                    bad.append(dict(video='tap-repo', crop=[0, 600, 880, 900]))
                else:
                    bad.append(dict(video='tap-repo'))
                for change in bad:
                    with self.assertRaises(ValueError):
                        render.validate(scene | change, pins, internal=internal)
                for recipe in options:
                    render.validate(recipe, pins, internal=internal)
                    with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                        args, env = phone.sandbox(recipe, '/app', None)
                    self.assertIn('--unshare-all', args)
                    self.assertIn('/fixtures/repo_open.py', args)
                    self.assertEqual('/internal.py' in args, internal)
                    self.assertEqual('/fixtures/gestures.py' in args, 'video' in recipe)
                    self.assertEqual(env['JCODE_MOBILE_TEXT_SCALE'], '0.8')
                    self.assertEqual(env['JCODE_MOBILE_KEYBOARD'], '1' if 'video' in recipe else '0')
                    self.assertFalse({'DISPLAY', 'JCODE_MOBILE_SEND', 'JCODE_MOBILE_USE_CLI_ACCOUNT'} & env.keys())
        with self.assertRaises(ValueError):
            gestures.timeline('tap-repo', 'repo-start', crop)

    def test_identical_keystrokes_while_held_and_only_one_tap_in_the_clip(self):
        drafts = set()
        for prefix in ('repo', 'atlas'):
            clip = repo_open.RepoOpen(prefix + '-open', True)
            touch = Mock()
            clip.interact(touch)
            touch.assert_called_once_with('mousemove', 830, 140, 'click', 1, 'sleep', '0.9')
            plan = gestures.timeline('tap-repo', prefix + '-open', [0, 444, 880, 1424])
            self.assertEqual(plan.samples, gestures.rest(16) + gestures.hold(3, 440, 554) + gestures.rest(89))
            self.assertTrue(19 < plan.poster < 19 + 2 * gestures.FPS)
            drafts.add(clip.draft)
            for scene in ('open', 'typing', 'ready', 'failed', 'cloud'):
                repo = repo_open.RepoOpen(prefix + '-' + scene, False)
                self.assertEqual(repo.sessions, clip.sessions)
                self.assertEqual(repo.draft, clip.draft)
                repo.started.set()
                repo.finished.set()
                tap = Mock(side_effect=lambda *args: self.assertFalse(repo.release.is_set()))
                with patch.object(repo_open.time, 'sleep'):
                    repo.interact(tap)
                expected = touch.call_args_list + [call('mousemove', 440, 554, 'click', 1)]
                if scene != 'open':
                    expected.append(call('sleep', '0.38', 'type', '--delay', 25, repo.draft))
                self.assertEqual(tap.call_args_list, expected)
                self.assertEqual(repo.release.is_set(), scene in ('ready', 'failed'))
        self.assertEqual(len(drafts), 2)

    def server(self, action, clip=False):
        profile = {}
        with (patch.object(repo_open, '__file__', '/fixtures/repo_open.py'),
              patch.object(Path, 'is_file', return_value=True),
              patch.object(Path, 'mkdir'), patch.object(Path, 'write_text') as cache,
              patch.object(repo_open, 'ThreadingHTTPServer') as server,
              patch.object(repo_open.threading, 'Thread')):
            server.return_value.server_port = 1234
            repo = repo_open.start(action, profile.update, clip=clip)
        if action.endswith('-cloud'):
            cache.assert_called_once_with(json.dumps(repo.cloud_catalog()))
        else:
            cache.assert_not_called()
        bind, handler = server.call_args.args
        self.assertEqual(bind, ('127.0.0.1', 0))
        self.assertEqual(profile['api_base'], 'http://127.0.0.1:1234')
        self.assertEqual(profile['api_key'], 'offline-sample')

        def request(path, body=None):
            req = Mock(path=path)
            if body is None:
                handler.do_GET(req)
            else:
                data = json.dumps(body).encode()
                req.headers = {'Content-Length': str(len(data))}
                req.rfile = io.BytesIO(data)
                handler.do_POST(req)
            return req

        request('/mobile/sessions/' + repo.source['session_id'] + '?after_seq=-1&tail=1')
        self.assertTrue(repo.ready.is_set())
        return repo, request

    def test_cloud_requires_a_pending_probe_after_selection_and_no_computer_start(self):
        for action, folder in [('repo-cloud', 'trail-guide'), ('atlas-cloud', 'metro-map')]:
            repo, request = self.server(action)
            rows = repo.cloud_catalog()['sessions']
            self.assertGreater(len(rows), len(repo.sessions))
            self.assertEqual({row['working_dir'] for row in rows}, {'/projects/' + folder})
            probe = ('/cloud/host/connect', {'public_key': 'probe'})
            request(*probe).send_error.assert_called_once_with(404)
            with self.assertRaises(RuntimeError):
                repo.check()  # Automatic discovery on a blank tab is not the selection.
            repo.picking.set()

            def pending(timeout):
                repo.check()
                self.assertFalse(repo.release.is_set())
                return False  # Waiting too long must invalidate the scene.

            with patch.object(repo.release, 'wait', side_effect=pending):
                request(*probe).reply.assert_not_called()
            with self.assertRaises(RuntimeError):
                repo.check()
            repo, request = self.server(action)
            request('/mobile/commands', repo.request).send_error.assert_called_once_with(400)
            self.assertTrue(repo.invalid)

    def test_success_requires_the_result_session_read_and_failure_never_binds(self):
        with self.assertRaisesRegex(RuntimeError, 'sandbox'):
            repo_open.start('repo-ready', self.fail, clip=False)
        for scene in ('repo-open', 'atlas-ready', 'repo-failed'):
            repo, request = self.server(scene, clip=scene == 'repo-open')
            result = '/mobile/sessions/' + repo.target['session_id'] + '?metadata=1&live_tail=1'
            receipt = '/mobile/commands/' + repo_open.RECEIPT + '?receipt=1'
            request(receipt).send_error.assert_called_once_with(404)
            request(result).send_error.assert_called_once_with(404)
            repo.release.set()
            with patch.object(repo_open.time, 'sleep') as sleep:
                queued = request('/mobile/commands', repo.request).reply.call_args.kwargs['command']
            self.assertEqual(queued['status'], 'queued')
            if repo.clip:
                sleep.assert_called_once_with(2)
            request(result).send_error.assert_called_once_with(404)
            answer = request(receipt).reply.call_args.kwargs['command']
            if scene.endswith('-failed'):
                self.assertEqual(answer['status'], 'failed')
                self.assertNotIn('result_session_id', answer)
                request(result).send_error.assert_called_once_with(404)
            else:
                self.assertEqual(answer['status'], 'done')
                metadata = request(result.partition('&')[0]).reply.call_args.kwargs
                self.assertNotIn('messages', metadata)
                conditional = request(result + '&if_window=' + 'a' * 64).reply.call_args.kwargs
                self.assertTrue(conditional['unchanged'])
                with self.assertRaises(RuntimeError):
                    repo.check()
                history = request(result).reply.call_args.kwargs
                self.assertEqual(history['session']['session_id'], answer['result_session_id'])
                self.assertEqual(history['messages'], [])
                self.assertEqual(history['session']['message_count'], 0)
                self.assertFalse(history['more'] or history['unchanged'])
            repo.check()

    def test_sends_and_wrong_receivers_are_not_starts(self):
        for path, extra in (('/mobile/commands', {'session_id': 'other'}),
                            ('/mobile/commands', {'text': 'Send'}), ('/mobile/send', {}),
                            ('/cloud/host/connect', {'public_key': 'probe'})):
            repo, request = self.server('atlas-typing')
            request(path, repo.request | extra).send_error.assert_called_once_with(400)
            self.assertFalse(repo.started.is_set())
            self.assertTrue(repo.invalid)

    def test_held_start_rejects_repeat_even_before_acknowledgement(self):
        repo, request = self.server('atlas-typing')
        with self.assertRaises(RuntimeError):
            repo.check()

        def pending(timeout):
            request('/cloud/host/connect', {'public_key': 'probe'}).send_error.assert_called_once_with(404)
            repo.check()
            request('/mobile/commands', repo.request).send_error.assert_called_once_with(400)
            with self.assertRaises(RuntimeError):
                repo.check()
            return False

        with patch.object(repo.release, 'wait', side_effect=pending):
            request('/mobile/commands', repo.request).reply.assert_not_called()
