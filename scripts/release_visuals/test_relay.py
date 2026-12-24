"""Read-only paired relay failures, draft retention and automatic recovery."""
import io
import json
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import phone, previews, relay, render
else:
    import phone, previews, relay, render


class RelayTests(unittest.TestCase):
    def test_separate_audiences_share_stock_binaries_and_only_fixed_inputs(self):
        pins = {'build-1': {'revision': '1'*40, 'staged': False}, 'build-2': {'revision': '2'*40}}
        for action in phone.RELAY:
            internal = action in phone.INTERNAL_RELAY
            scene = dict(before='build-1', after='build-2', fixture=action, draft='',
                         appearance='dark', crop=[0, 136, 750, 1152])
            if not internal:
                scene.update(published_at='2026-12-21T00:00:00Z')
            with self.subTest(action=action):
                render.validate(scene, pins, internal=internal)
                self.assertNotIn(action, phone.DEVICES if internal else phone.INTERNAL_DEVICES)
                for side in ('before', 'after'):
                    self.assertEqual(render._preview(scene, side), (scene[side], previews.APP))
                bad = [dict(draft=' '), dict(video='send-text'), dict(after_timeout=0)]
                if action.endswith('-advice'):
                    bad.append(dict(video='observe'))
                else:
                    render.validate(scene | dict(video='observe'), pins, internal=internal)
                for change in bad:
                    with self.assertRaises(ValueError):
                        render.validate(scene | change, pins, internal=internal)
                with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                    args, env = phone.sandbox(scene, '/app', None)
                self.assertIn('/fixtures/relay.py', args)
                self.assertEqual('/internal.py' in args, internal)
                self.assertEqual(env['JCODE_MOBILE_OPEN_URL'], 'jcode://session/preview')
                self.assertEqual(env['JCODE_MOBILE_KEYBOARD'], '0')
                self.assertEqual(env.get('JCODE_MOBILE_REDUCE_TRANSPARENCY') == '1', action.endswith('-advice'))
                self.assertFalse({'DISPLAY', 'JCODE_MOBILE_SEND', 'JCODE_MOBILE_USE_CLI_ACCOUNT'} & env.keys())

    def server(self, recover):
        profile = {}
        with (patch.object(relay, '__file__', '/fixtures/relay.py'), patch.object(Path, 'is_file', return_value=True),
              patch.object(relay, 'ThreadingHTTPServer') as server, patch.object(relay.threading, 'Thread')):
            server.return_value.server_port = 1234
            link = relay.start('relay-outage', profile.update, recover=recover)
        bind, handler = server.call_args.args
        self.assertEqual(bind, ('127.0.0.1', 0))
        self.assertEqual(profile['api_base'], 'http://127.0.0.1:1234')
        self.assertEqual(profile['api_key'], 'offline-sample')
        return link, handler

    def test_only_a_cached_poll_can_fail_and_a_real_retry_is_required(self):
        with self.assertRaisesRegex(RuntimeError, 'sandbox'):
            relay.start('relay-outage', self.fail, recover=False)
        for recover in (False, True):
            link, handler = self.server(recover)

            def get(path):
                request = Mock(path=path, wfile=io.BytesIO())
                handler.do_GET(request)
                return request

            get(relay.META)
            get(relay.POLL).send_error.assert_called_once_with(404)
            self.assertFalse(link.ready.is_set() or link.poll.is_set())
            page = json.loads(get(relay.TAIL).wfile.getvalue())
            self.assertTrue(page['session']['live'])
            self.assertEqual(page['messages'], link.messages)
            poll = relay.TAIL + '&if_window=' + page['revision']
            link.release.set()
            with patch.object(relay.time, 'sleep'):
                get(poll).connection.close.assert_called_once()
            with self.assertRaises(RuntimeError):
                link.check()
            second = get(poll)
            if recover:
                reply = json.loads(second.wfile.getvalue())
                self.assertTrue(reply['unchanged'])
                self.assertEqual(reply['revision'], page['revision'])
                self.assertEqual(reply['messages'], [])
            else:
                second.connection.close.assert_called_once()
            link.check()
            handler.do_POST(Mock())
            with self.assertRaises(RuntimeError):
                link.check()

    def test_advice_adds_one_tap_to_the_same_unsent_draft(self):
        drafts = set()
        for prefix in ('relay', 'garden'):
            normal, advice = (relay.Relay(f'{prefix}-{kind}', False) for kind in ('outage', 'advice'))
            self.assertEqual(normal.messages, advice.messages)
            self.assertEqual(normal.draft, advice.draft)
            drafts.add(normal.draft)
            regular, tapped = Mock(), Mock()
            for link, touch in ((normal, regular), (advice, tapped)):
                link.poll.set()
                link.failed.set()
                with patch.object(relay.time, 'sleep'):
                    link.interact(touch)
                self.assertEqual(touch.call_args_list[0].args[-1], link.draft)
            self.assertEqual(regular.call_args_list, tapped.call_args_list[:-1])
            self.assertEqual(tapped.call_args.args[:5], ('mousemove', 695, 1166, 'click', 1))
        self.assertEqual(len(drafts), 2)
