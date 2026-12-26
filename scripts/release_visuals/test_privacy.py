"""Privacy stills use the stock preview, never an account, display or network on the host."""
import io
import json
from pathlib import Path
import os
import unittest
from unittest.mock import Mock, call, patch

if __package__:
    from . import phone, previews, render
else:
    import phone, previews, render


class PrivacyTests(unittest.TestCase):
    def test_live_tool_stills_never_inherit_a_host_account_draft_or_demo(self):
        private = {'JCODE_MOBILE_USE_CLI_ACCOUNT': '1', 'JCODE_CONTINUITY_TOKEN': 'private',
                   'JCODE_MOBILE_OPEN_URL': 'jcode://session/private', 'JCODE_MOBILE_SEND': 'private',
                   'JCODE_MOBILE_DRAFT': 'private', 'JCODE_MOBILE_DEMO': 'todos'}
        with patch.dict(os.environ, private), patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
            for fixture in (*phone.TOOL_CHATS, *phone.INTENT_CHATS, *phone.RECEIPT_CHATS):
                with self.subTest(fixture=fixture):
                    args, env = phone.sandbox(dict(fixture=fixture, draft='', appearance='dark'), '/app', None)
                    self.assertEqual(env['JCODE_MOBILE_DRAFT'], '')
                    self.assertEqual(private.keys() & env.keys(), {'JCODE_MOBILE_DRAFT'})
                    self.assertEqual(env['JCODE_HOME'], '/tmp/home/.jcode')
                    self.assertIn('--unshare-all', args)
                    self.assertNotIn('--share-net', args)

    def test_only_internal_stills_with_fixed_inputs_on_both_stock_apps(self):
        pins = {'build-1': {'revision': '1'*40, 'staged': False}, 'build-2': {'revision': '2'*40}}
        for fixture in (*phone.PRIVACY, 'ring-glasses', *phone.SETTINGS_SECTIONS, *phone.CLEAR_MENU):
            scene = dict(before='build-1', after='build-2', fixture=fixture,
                         draft='', appearance='light', crop=[0, 0, 780, 1688])
            with self.subTest(fixture=fixture), patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                render.validate(scene, pins, internal=True)
                with self.assertRaisesRegex(ValueError, 'Unknown phone fixture'):
                    render.validate(scene | dict(published_at='2026-12-24T00:00:00Z'), pins)
                for change in (dict(draft=' '), dict(video='observe'), dict(video='send-text')):
                    with self.assertRaises(ValueError):
                        render.validate(scene | change, pins, internal=True)
                    with self.assertRaises(ValueError):
                        phone.sandbox(scene | change, '/app', None)
                for side in ('before', 'after'):
                    self.assertEqual(render._preview(scene, side), (scene[side], previews.APP))
                args, env = phone.sandbox(scene, '/app', None)
                self.assertIn('--unshare-all', args)
                self.assertEqual(env['JCODE_MOBILE_KEYBOARD'], '0')
                self.assertEqual(env.get('JCODE_MOBILE_PREVIEW_AI_PERMISSION'),
                                 '1' if fixture == 'privacy-permission' else None)
                demo = 'todos' if fixture in (*phone.OFFLINE_SETTINGS, *phone.CLEAR_MENU) else None
                if fixture in phone.GITHUB:
                    demo = f'todos-{fixture}'
                    self.assertEqual(env['JCODE_MOBILE_DIAGNOSTICS_OFF'], '1')
                    self.assertEqual(env['JCODE_MOBILE_SIZE'], '390x844')
                self.assertEqual(env.get('JCODE_MOBILE_DEMO'), demo)
                self.assertFalse({'DISPLAY', 'JCODE_MOBILE_SEND', 'JCODE_MOBILE_USE_CLI_ACCOUNT',
                                  'JCODE_MOBILE_OPEN_URL'} & env.keys())

    def test_only_settings_uses_input_and_never_taps_a_policy_or_account_button(self):
        for action in (*phone.PRIVACY, 'ring-glasses'):
            with (self.subTest(action=action), patch.object(phone, 'start_display'),
                  patch.object(phone, 'launch') as launch, patch.object(phone.time, 'sleep'),
                  patch.object(phone, '_profile', self.fail), patch.object(phone, '_start_privacy_home') as home,
                  patch.object(phone, '_xdotool') as touch, patch.object(phone, '_wait_mic_row'),
                  patch.dict(phone.os.environ, DISPLAY=':private', JCODE_MOBILE_SIZE='390x844'), patch('PIL.ImageGrab.grab') as grab):
                launch.return_value.poll.return_value = None
                grab.return_value.convert.return_value.getextrema.return_value = (0, 255)
                phone._inside(action)
                self.assertEqual(home.called, action == 'privacy-permission')
                self.assertEqual(home.return_value.called, home.called)
                if action in phone.OFFLINE_SETTINGS:
                    auto = Mock()
                    phone._interact_mic('voice-auto', auto)
                    scroll = call('mousemove', 390, 650, 'click', '--repeat', 12, '--delay', 55, 5)
                    self.assertEqual(touch.call_args_list, auto.call_args_list + [scroll] * (action == 'privacy-settings'))
                else:
                    touch.assert_not_called()

    def test_restored_account_is_private_and_only_serves_saved_history(self):
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            phone._start_privacy_home()
        with (patch.object(phone, '__file__', '/phone.py'), patch.object(Path, 'is_file', return_value=True),
              patch('http.server.ThreadingHTTPServer') as server, patch('threading.Thread'),
              patch.object(phone, '_profile') as profile):
            server.return_value.server_port = 1234
            check = phone._start_privacy_home()
        bind, handler = server.call_args.args
        self.assertEqual(bind, ('127.0.0.1', 0))
        profile.assert_called_once_with(dict(api_base='http://127.0.0.1:1234', api_key='offline-sample',
                                             name='Offline preview'))

        def request(method, path):
            stream = Mock()
            stream.makefile.return_value = io.BytesIO(f'{method} {path} HTTP/1.0\r\n\r\n'.encode())
            handler(stream, ('127.0.0.1', 1234), server.return_value)
            return b''.join(c.args[0] for c in stream.sendall.call_args_list).partition(b'\r\n\r\n')[2]

        check()  # Consent blocks workspace startup entirely.
        home, = json.loads(request('GET', '/mobile/sessions'))['sessions']
        with self.assertRaises(RuntimeError):
            check()  # A partially loaded workspace is not the before state.
        history = json.loads(request('GET', '/mobile/sessions/home?after_seq=-1'))
        self.assertEqual(history['session'], home)
        self.assertEqual([row['role'] for row in history['messages']], ['assistant'])
        check()
        request('POST', '/mobile/commands')
        with self.assertRaises(RuntimeError):
            check()
