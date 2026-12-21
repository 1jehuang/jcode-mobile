"""Public market inputs are isolated, identical for both builds and read-only."""
import io
import json
from pathlib import Path
import threading
from concurrent.futures import ThreadPoolExecutor
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import gestures, phone, public_review, render
else:
    import gestures, phone, public_review, render


class MarketTests(unittest.TestCase):
    def test_only_the_fixed_review_timeline_is_allowed(self):
        pins = {'build-1': {'revision': '1'*40}, 'build-2': {'revision': '2'*40}}
        for action, timeline in phone.PUBLIC_REVIEW.items():
            scene = dict(before='build-1', after='build-2', fixture=action, video=timeline, draft='',
                         appearance='dark', crop=[0, 94, 780, 940], published_at='2026-12-21T00:00:00Z')
            render.validate(scene, pins)
            for changes in (dict(draft='hi'), dict(draft=' '), dict(video='observe'), dict(video=None), dict(after_crop=[])):
                with self.assertRaises(ValueError):
                    render.validate(scene | changes, pins)
            self.assertNotIn(action, phone.INTERNAL_DEVICES)
            with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                args, env = phone.sandbox(scene, '/preview-bin', None)
            self.assertIn('/fixtures/public_review.py', args)
            self.assertNotIn('/internal.py', args)
            self.assertNotIn('JCODE_MOBILE_OPEN_URL', env)
            self.assertFalse({'DISPLAY', 'JCODE_MOBILE_SEND', 'JCODE_MOBILE_USE_CLI_ACCOUNT'} & env.keys())
            plan = gestures.timeline(timeline, action, scene['crop'])
            self.assertEqual(any(plan.samples), action in ('market-swipe', 'market-fresh'))

    def test_server_binds_loopback_without_send_or_real_credentials(self):
        with self.assertRaisesRegex(ValueError, 'Unknown'):
            public_review.Market('doom-ready')
        with self.assertRaisesRegex(RuntimeError, 'sandbox'):
            public_review.start('market-swipe', self.fail)
        profile = {}
        with (patch.object(public_review, '__file__', '/fixtures/public_review.py'),
              patch.object(Path, 'is_file', return_value=True),
              patch.object(public_review, 'ThreadingHTTPServer') as server,
              patch.object(public_review.threading, 'Thread')):
            server.return_value.server_port = 1234
            market = public_review.start('market-swipe', profile.update)
        bind, handler = server.call_args.args
        self.assertEqual(bind, ('127.0.0.1', 0))
        self.assertFalse(hasattr(handler, 'do_POST'))
        self.assertEqual(profile['api_base'], 'http://127.0.0.1:1234')
        self.assertEqual(profile['api_key'], '')
        bad = Mock(path='/mobile/sessions/unknown')
        handler.do_GET(bad)
        bad.send_error.assert_called_once_with(404)
        for query in ('metadata=1&limit=1&after_seq=-1', 'limit=100'):
            self.assertFalse(market.ready.is_set())
            request = Mock(path='/mobile/sessions/market-0?' + query, wfile=io.BytesIO())
            handler.do_GET(request)
            self.assertEqual(json.loads(request.wfile.getvalue())['session']['session_id'], 'market-0')
        self.assertTrue(market.ready.is_set())
        self.assertEqual([s.is_set() for s in market.loaded], [True, False, False, False])

    def test_overlapping_polls_share_one_update_without_blocking_other_tabs(self):
        market = public_review.Market('market-wait')
        market.entered.set()
        release = threading.Event()
        with (ThreadPoolExecutor(max_workers=3) as pool,
              patch.object(public_review.time, 'sleep', side_effect=lambda _: release.wait(3)) as hold):
            first = pool.submit(market.page, 1, True)
            try:
                self.assertTrue(market.poll.wait(1))
                again = pool.submit(market.page, 1, True)
                other = pool.submit(market.page, 2, True)
                self.assertTrue(other.result(timeout=1)['session']['busy'])
                self.assertFalse(market.updated.is_set())
            finally:
                release.set()
            self.assertEqual(first.result(), again.result())
            self.assertFalse(first.result()['session']['busy'])
            hold.assert_called_once()

    def test_live_inputs_only_update_the_one_expected_chat_after_entry(self):
        for action, index, metadata in [('market-fresh', 1, True), ('market-wait', 1, True),
                                        ('market-followup', 0, False)]:
            market = public_review.Market(action)
            before = [market.page(i, False) for i in range(4)]
            self.assertEqual(all(s['busy'] for s in market.sessions), action == 'market-wait')
            self.assertFalse(market.updated.is_set())
            market.entered.set()
            market.page(index, not metadata)
            self.assertFalse(market.updated.is_set())
            with patch.object(public_review.time, 'sleep') as delay:
                market.page(index, metadata)
                self.assertTrue(market.poll.is_set() and market.updated.is_set())
                after = [market.page(i, False) for i in range(4)]
                delay.assert_called_once()
            self.assertEqual([i for i in range(4) if before[i] != after[i]], [index])
            changed = after[index]
            self.assertEqual(changed['messages'][:-1], before[index]['messages'])
            self.assertEqual(changed['messages'][-1]['role'], 'assistant' if metadata else 'user')
            self.assertEqual(changed['session']['busy'], not metadata)
            self.assertEqual(len(changed['messages']), changed['session']['message_count'])
            if action == 'market-fresh':
                self.assertGreater(changed['messages'][-1]['created_at'], after[3]['messages'][-1]['created_at'])
