"""Offline tests for the public comparison fixtures. No listener or display."""
import base64
import io
import json
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import phone, previews, public_sync, render
else:
    import phone
    import previews
    import public_sync
    import render


class PublicSyncTests(unittest.TestCase):
    def test_fixed_inputs_and_only_image_fixture_mounts_the_icon(self):
        pins = previews.sources()
        scenes = render.recipes(sorted(previews.SCENES.glob('*/*.json')), pins)
        linked = {s['fixture']: s for _, s in scenes if s.get('fixture') in phone.PUBLIC_SYNC}
        self.assertEqual(linked.keys(), phone.PUBLIC_SYNC.keys())
        for action, scene in linked.items():
            with self.subTest(action=action), patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                args, env = phone.sandbox(scene, '/app', None)
                self.assertEqual(env['JCODE_MOBILE_OPEN_URL'], 'jcode://session/preview')
                self.assertEqual(env['JCODE_MOBILE_DRAFT'], '')
                self.assertNotIn('JCODE_MOBILE_DEMO', env)
                self.assertIn('/fixtures/public_sync.py', args)
                self.assertEqual('/icon.png' in args, action == 'image-viewer')
                for extra in (dict(draft='changed'), dict(messages=[]), dict(api_base='http://localhost')):
                    with self.assertRaises(ValueError):
                        render.validate(scene | extra, pins)

    def test_trail_charts_use_text_only_and_keyboard_does_not_change_the_reply(self):
        page = public_sync.snapshot('trail-chart')
        self.assertEqual(page, public_sync.snapshot('trail-keyboard'))
        self.assertEqual([m['role'] for m in page['messages']], ['user', 'assistant'])
        self.assertIn('flowchart TD', page['messages'][1]['text'])
        self.assertIn('E --> B', page['messages'][1]['text'])
        mixed = public_sync.snapshot('trail-syntax')['messages'][-1]['text']
        self.assertIn('flowchart LR', mixed)
        self.assertIn('sequenceDiagram', mixed)
        for action in ('trail-chart', 'trail-keyboard', 'trail-syntax'):
            with self.subTest(action=action), patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                scene = dict(fixture=action, appearance='light', draft='')
                args, env = phone.sandbox(scene, '/app', None)
                self.assertEqual(env['JCODE_MOBILE_KEYBOARD'], '1' if action == 'trail-keyboard' else '0')
                self.assertNotIn('/internal.py', args)
                self.assertNotIn('/icon.png', args)
                for row in public_sync.snapshot(action)['messages']:
                    self.assertEqual(set(row), {'role', 'text', 'seq'})

    def test_trail_reader_waits_for_transcript_not_list_or_metadata(self):
        with (patch.object(public_sync, '__file__', '/fixtures/public_sync.py'),
              patch.object(Path, 'is_file', return_value=True),
              patch.object(public_sync, 'ThreadingHTTPServer') as server,
              patch.object(public_sync.threading, 'Thread')):
            server.return_value.server_port = 12345
            ready = public_sync.start('trail-chart', lambda _: None)
        _, handler = server.call_args.args
        self.assertFalse(hasattr(handler, 'do_POST'))
        for suffix in ('', '/preview?metadata=1&limit=1&after_seq=-1',
                       '/preview?metadata=1&limit=1&after_seq=-1&live_tail=1&prompt_hint=1',
                       '/preview?after_seq=-1&tail=1&prompt_hint=1'):
            self.assertFalse(ready.is_set())
            req = Mock(path='/mobile/sessions' + suffix, wfile=io.BytesIO())
            handler.do_GET(req)
            req.send_response.assert_called_once_with(200)
            self.assertEqual(ready.is_set(), 'messages' in json.loads(req.wfile.getvalue()))
        self.assertTrue(ready.is_set())
        unknown = Mock(path='/mobile/sessions/other?after_seq=-1')
        handler.do_GET(unknown)
        unknown.send_error.assert_called_once_with(404)

    def test_snapshots_use_real_wire_shapes_and_only_the_pinned_icon(self):
        result = public_sync.snapshot('synced-result')['messages'][-1]
        self.assertEqual(result['role'], 'tool')
        self.assertEqual(result.keys(), {'role', 'text', 'seq'})  # No invented call metadata.
        busy = public_sync.snapshot('jump-status')
        self.assertTrue(busy['session']['busy'])
        self.assertEqual(busy['messages'][-1]['tool_calls'][0]['input'], {'command': 'cargo test'})
        icon = (previews.ROOT / 'ios-res/Icons.xcassets/AppIcon.appiconset/AppIcon.png').read_bytes()
        with patch.object(Path, 'read_bytes', return_value=icon):
            image = public_sync.snapshot('image-viewer')['messages'][-1]['images'][0]
            self.assertEqual(base64.b64decode(image['data'], validate=True), icon)
        with patch.object(Path, 'read_bytes', return_value=b'changed'), self.assertRaises(ValueError):
            public_sync.snapshot('image-viewer')

    def test_only_transcript_get_signals_readiness_in_private_namespace(self):
        with self.assertRaisesRegex(RuntimeError, 'sandbox'):
            public_sync.start('synced-result', self.fail)
        account = {}
        with (patch.object(public_sync, '__file__', '/fixtures/public_sync.py'),
              patch.object(Path, 'is_file', return_value=True),
              patch.object(public_sync, 'ThreadingHTTPServer') as server,
              patch.object(public_sync.threading, 'Thread')):
            server.return_value.server_port = 12345
            ready = public_sync.start('synced-result', account.update)
        address, handler = server.call_args.args
        self.assertEqual(address, ('127.0.0.1', 0))
        self.assertEqual(account['api_base'], 'http://127.0.0.1:12345')
        self.assertEqual(account['api_key'], '')
        self.assertFalse(hasattr(handler, 'do_POST'))
        unknown = Mock(path='/other')
        handler.do_GET(unknown)
        unknown.send_error.assert_called_once_with(404)
        for query in ('limit=1&after_seq=-1', 'after_seq=-1'):
            self.assertFalse(ready.is_set())
            req = Mock(path='/mobile/sessions/preview?' + query, wfile=io.BytesIO())
            handler.do_GET(req)
            req.send_response.assert_called_once_with(200)
            self.assertEqual(json.loads(req.wfile.getvalue())['session']['session_id'], 'preview')
        self.assertTrue(ready.is_set())
