"""Offline same-chat tests. No display, accounts, HTTP listeners or hosted builds."""
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import continuity as fixture, gestures, phone, previews, render
else:
    import continuity as fixture
    import gestures, phone, previews, render


class ContinuityTests(unittest.TestCase):
    def setUp(self):
        self.pins = {'build-1': dict(staged=False, revision='1' * 40), 'build-2': dict(revision='2' * 40)}
        self.scene = dict(before='build-1', after='build-2', fixture='same-chat-ready', draft='',
                          crop=[0, 1360, 780, 280], appearance='light')

    def test_only_named_private_fixtures_accept_the_exact_input(self):
        with self.assertRaisesRegex(ValueError, 'Unknown'):
            fixture.Chat('custom')
        with self.assertRaisesRegex(RuntimeError, 'sandbox'):
            fixture.start('same-chat-ready', self.fail)
        with self.assertRaisesRegex(RuntimeError, 'sandbox'):
            fixture.Chat('same-chat-send').interact(self.fail, self.fail)
        for name, timeline in phone.CONTINUITY.items():
            with self.subTest(name=name), patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                scene = self.scene | dict(fixture=name)
                if timeline:
                    scene['video'] = timeline
                render.validate(scene, self.pins, internal=True)
                args, env = phone.sandbox(scene, '/app', None)
                self.assertIn('--unshare-all', args)
                self.assertIn('/fixtures/continuity.py', args)
                self.assertEqual(env['JCODE_TEST_SESSION'], '1')
                self.assertFalse({'DISPLAY', 'JCODE_MOBILE_SEND', 'JCODE_CONTINUITY_TOKEN'} & env.keys())
                with self.assertRaisesRegex(ValueError, 'same-chat timeline'):
                    render.validate(scene | {'video': 'observe' if not timeline else None}, self.pins, internal=True)
                with self.assertRaisesRegex(ValueError, 'Unknown phone'):
                    render.validate(scene | dict(published_at='2026-12-21T00:00:00Z'), self.pins)
                if timeline:
                    samples = gestures.timeline(timeline, name, scene['crop']).samples
                    self.assertEqual([p for p in samples if p], [(710, 1524)] * 3 if name in fixture.SEND else [])

    def test_debug_runner_has_its_own_build_receipt_and_never_replaces_the_stock_app(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        previews._continuity_example(root)
        runner = root / 'examples' / (previews.CONTINUITY_FIXTURE + '.rs')
        self.assertEqual(runner.read_text(), previews.CONTINUITY_RUNNER)
        self.assertIn('install_test_loopback()', runner.read_text())
        self.assertIn('jcode_mobile::run();', runner.read_text())
        with self.assertRaises(FileExistsError):
            previews._continuity_example(root)
        target = previews.CONTINUITY_PREFIX + 'build-2'
        self.assertEqual(render._preview(self.scene, 'before'), ('build-1', previews.APP))
        self.assertEqual(render._preview(self.scene, 'after'), (target, previews.CONTINUITY_FIXTURE))
        self.assertEqual(render._preview(self.scene | dict(fixture='footer'), 'after'), ('build-2', previews.APP))
        path = root / 'build-2/ready.json'
        path.parent.mkdir()
        path.write_text(json.dumps(self.scene | dict(title='Draft', caption='Ready', alt_before='Old', alt_after='New')))
        with patch.object(previews, 'internal_sources', return_value=self.pins), patch.object(previews, 'prepare') as build:
            render.main(['--internal', '--prepare', '--jcode', 'sibling', '--artifacts', 'bins', str(path)])
        build.assert_called_once_with(Path('bins'), Path('sibling'), {'build-1', target}, self.pins)

    def test_fresh_native_read_completes_original_turn_without_changing_the_computer_upload(self):
        chat = fixture.Chat('same-chat-finish')
        page = chat.page(False)
        active = chat.snapshot(None)
        self.assertEqual(active['session_id'], page['session']['session_id'])
        self.assertFalse(page['session']['live'] or page['session']['pending_delivery'])
        self.assertEqual(active['history']['messages'][-1]['content'], fixture.PARTIAL)
        self.assertNotIn('history', chat.snapshot(active['cursor']))
        chat.recording.set()
        with patch.object(fixture.time, 'sleep') as pause:
            self.assertEqual(chat.page(True)['session'], page['session'])
            self.assertEqual(chat.page(False), page)
            pause.assert_called_once()
        ready = chat.snapshot(active['cursor'])
        self.assertTrue(chat.poll.is_set())
        self.assertEqual(ready['session_id'], active['session_id'])
        self.assertEqual(ready['revision'], active['active_turn_id'])
        self.assertEqual(ready['history']['messages'][-1]['content'], fixture.ANSWER)
        self.assertNotIn('history', chat.snapshot(ready['cursor']))
        with patch.object(Path, 'is_file', return_value=True):
            chat.check()

    def test_blocked_unknown_and_pending_are_not_a_send_or_copy_request(self):
        for name in phone.CONTINUITY.keys() - set(fixture.SEND) - {'same-chat-finish'}:
            with self.subTest(name=name), patch.object(fixture, '_private'):
                chat = fixture.Chat(name)
                touch, interact = Mock(), Mock()
                chat.interact(touch, interact)
                if name == 'same-chat-copy':
                    interact.assert_called_once_with('sidebar', touch)
                    touch.assert_not_called()
                else:
                    interact.assert_not_called()
                self.assertEqual(chat.session['pending_delivery'], name == 'same-chat-waiting')
                snapshot = chat.snapshot(None)
                if name in fixture.BLOCKED:
                    self.assertNotIn('history', snapshot)
                    self.assertEqual(snapshot['reason'], fixture.BLOCKED[name])
                self.assertIsNone(chat.sent)
                with self.assertRaisesRegex(ValueError, 'Unexpected'):
                    chat.submit({})

    def test_single_submission_confirms_only_the_matching_turn_or_stays_unresolved(self):
        turn = '1f8f2168-006b-4657-b102-b99747df13e5'
        for action in fixture.SEND:
            chat = fixture.Chat(action)
            ready = chat.snapshot(None)
            body = dict(session_id=fixture.SESSION, revision=ready['revision'], content=fixture.DRAFT)
            with self.assertRaisesRegex(ValueError, 'Unexpected'):
                chat.submit(body | dict(content='unmatched'), turn)
            status, receipt = chat.submit(body, turn)
            with patch.object(Path, 'is_file', return_value=True):
                first = chat.snapshot(ready['cursor'])
                with self.assertRaisesRegex(RuntimeError, 'polls'):
                    chat.check()
                second = chat.snapshot(first['cursor'])
                self.assertNotIn('history', second)
                chat.check()
            if action == 'same-chat-send':
                self.assertEqual(status, 202)
                self.assertEqual(receipt['turn_id'], turn)
                self.assertEqual(first['revision'], turn)
                rows = first['history']['messages']
                self.assertEqual([row['content'] for row in rows[-2:]], [fixture.DRAFT, fixture.REPLY])
            else:
                self.assertEqual((status, receipt), (503, {}))
                self.assertEqual(first['revision'], ready['revision'])
                self.assertNotIn('history', first)
            for request in ((body, turn), (dict(kind='transfer', session_id=fixture.SESSION, text=fixture.DRAFT),)):
                with self.assertRaisesRegex(ValueError, 'repeated'):
                    chat.submit(*request)
            self.assertTrue(chat.invalid)

    def test_separate_numeric_loopback_origins_and_synthetic_credentials_only(self):
        relay, gateway = Mock(server_port=8001), Mock(server_port=8002)
        profile = {}
        with (patch.object(fixture, '__file__', '/fixtures/continuity.py'),
              patch.object(Path, 'is_file', return_value=True), patch.dict(os.environ, {'JCODE_TEST_SESSION': '1'}),
              patch.object(fixture, 'ThreadingHTTPServer', side_effect=[relay, gateway]) as servers,
              patch.object(fixture.threading, 'Thread')):
            chat = fixture.start('same-chat-ready', profile.update)
            self.assertEqual(os.environ['JCODE_CONTINUITY_GATEWAY_PORT'], '8002')
            self.assertEqual(os.environ['JCODE_CONTINUITY_RELAY_PORT'], '8001')
            self.assertEqual(os.environ['JCODE_CONTINUITY_TOKEN'], profile['api_key'])
            self.assertEqual(profile['api_base'], 'http://127.0.0.1:8001/v1')
        for call in servers.call_args_list:
            self.assertEqual(call.args[0], ('127.0.0.1', 0))
        handler = servers.call_args.args[1]
        body = json.dumps(dict(account_token=fixture.TOKEN, provider='anthropic', credentials={})).encode()
        req = Mock(path='/v1/auth/exchange', server=gateway, rfile=io.BytesIO(body), headers={'Content-Length': len(body)})
        handler.do_POST(req)
        self.assertEqual(req.reply.call_args.args[1]['grant'], 'preview-anthropic')
        req.server = relay
        req.rfile.seek(0)
        handler.do_POST(req)
        req.send_error.assert_called_once_with(405)
        self.assertTrue(chat.invalid)
        self.assertIsNone(chat.sent)
