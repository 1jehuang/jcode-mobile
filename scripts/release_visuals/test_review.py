"""Private review comparisons: verify inputs, never prescribe the app's selection."""
from copy import deepcopy
from pathlib import Path
import unittest
from unittest.mock import Mock, call, patch

if __package__:
    from . import gestures, internal, phone
else:
    import gestures
    import internal
    import phone


class ReviewTests(unittest.TestCase):
    def setUp(self):
        for name in ('REVIEW_LOADED', 'REVIEW_OPEN', 'REVIEW_POLL', 'REVIEW_FINISHED'):
            self.enterContext(patch.object(internal, name, internal.threading.Event()))

    def test_four_live_tabs_use_real_dated_answers_and_unanswered_questions(self):
        for action, busy in [('doom-ready', [False, True, False, False]),
                             ('doom-advance', [False, True, False, False]),
                             ('doom-working', [True] * 4), ('doom-resume', [True] * 4),
                             ('doom-live', [False, True, True, False])]:
            with self.subTest(action=action):
                self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
                tabs = internal.inventory(action)
                self.assertEqual([s['title'] for s in tabs], ['Trail guide', 'Lake map', 'Packing list', 'Ferry times'])
                self.assertEqual([s['layout']['focused'] for s in tabs], [True, False, False, False])
                self.assertEqual([s['busy'] for s in tabs], busy)
                for session in tabs:
                    self.assertTrue(session['live'])
                    rows = internal._scroll_messages(action, session)
                    self.assertEqual(session['message_count'], len(rows))
                    self.assertEqual(rows[-1]['role'], 'user' if session['busy'] else 'assistant')
                    self.assertEqual(session['todos'][0]['status'], 'in_progress' if session['busy'] else 'completed')
                if action == 'doom-ready':
                    answers = [internal._scroll_messages(action, s)[-1] for s in tabs[2:]]
                    self.assertLess(answers[0]['created_at'], answers[1]['created_at'])
                    self.assertIn('6 PM', answers[1]['text'])

    def server(self, action):
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.object(internal.threading, 'Thread'))
        server = self.enterContext(patch.object(internal, 'ThreadingHTTPServer'))
        delay = self.enterContext(patch.object(internal.time, 'sleep'))
        internal.start(action, Mock())
        address, handler = server.call_args.args
        self.assertEqual(address, ('127.0.0.1', 0))

        def get(path):
            request = Mock(path='/mobile/sessions' + path)
            handler.do_GET(request)
            request.reply.assert_called_once()
            return deepcopy(request.reply.call_args.args[0])
        return get, delay

    def test_only_a_parked_lookup_during_review_finishes_lake_map(self):
        get, delay = self.server('doom-live')
        lookup = '?metadata=1&limit=1&after_seq=-1'
        before = get('')['sessions']
        self.assertEqual(get('/trail-1' + lookup), {'session': before[1]})
        for i in (0, 2, 3):
            get(f'/trail-{i}?limit=100')
        self.assertFalse(internal.REVIEW_LOADED.is_set())  # Metadata did not warm the tab.
        initial = get('/trail-1?limit=100')['messages']
        self.assertTrue(internal.REVIEW_LOADED.is_set())
        internal.REVIEW_OPEN.set()
        self.assertEqual(get('/trail-2' + lookup), {'session': before[2]})
        self.assertEqual(get('/trail-1?limit=100')['messages'], initial)
        self.assertFalse(internal.REVIEW_POLL.is_set())
        self.assertFalse(internal.REVIEW_FINISHED.is_set())
        received = get('/trail-1' + lookup)
        self.assertTrue(internal.REVIEW_POLL.is_set())
        self.assertTrue(internal.REVIEW_FINISHED.is_set())
        after = get('')['sessions']
        self.assertEqual(received, {'session': after[1]})
        self.assertEqual(after[:1] + after[2:], before[:1] + before[2:])
        self.assertFalse(after[1]['busy'])
        self.assertEqual(after[1]['todos'][0]['status'], 'completed')
        rows = get('/trail-1?limit=100')['messages']
        self.assertEqual(rows[:-1], initial)
        self.assertEqual(len(rows), after[1]['message_count'])
        self.assertEqual(rows[-1]['role'], 'assistant')
        self.assertGreater(rows[-1]['created_at'], get('/trail-3')['messages'][-1]['created_at'])
        self.assertEqual(get('/trail-1' + lookup), received)
        delay.assert_called_once_with(0.9)

    def test_first_reply_arrives_in_an_otherwise_busy_inventory(self):
        get, delay = self.server('doom-resume')
        before = get('')['sessions']
        self.assertTrue(all(s['busy'] for s in before))
        internal.REVIEW_OPEN.set()
        get('/trail-1?metadata=1&limit=1&after_seq=-1')
        self.assertTrue(internal.REVIEW_FINISHED.is_set())
        after = get('')['sessions']
        self.assertEqual(before[:1] + before[2:], after[:1] + after[2:])
        self.assertFalse(after[1]['busy'])
        self.assertEqual(get('/trail-1')['messages'][-1]['role'], 'assistant')
        delay.assert_called_once_with(0.9)

    def test_followup_only_in_the_current_chat_after_entry(self):
        get, delay = self.server('doom-advance')
        first = get('/trail-0?limit=100')
        self.assertFalse(first['session']['busy'])
        other = get('')['sessions'][1:]
        internal.REVIEW_OPEN.set()
        get('/trail-1?metadata=1&limit=1&after_seq=-1')
        self.assertFalse(internal.REVIEW_POLL.is_set())
        second = get('/trail-0?limit=100')
        self.assertTrue(internal.REVIEW_FINISHED.is_set())
        self.assertTrue(second['session']['busy'])
        self.assertEqual(second['session']['message_count'], len(second['messages']))
        self.assertEqual(second['messages'][:-1], first['messages'])
        self.assertEqual(second['messages'][-1]['role'], 'user')
        self.assertEqual(get('')['sessions'][1:], other)
        self.assertEqual(get('/trail-0?limit=100'), second)
        delay.assert_called_once_with(1.2)

    def test_entry_loads_tabs_before_double_tap_and_never_taps_a_destination(self):
        with patch.object(internal.REVIEW_LOADED, 'wait', return_value=False), self.assertRaisesRegex(RuntimeError, 'loaded'):
            internal.interact('doom-live', Mock())
        self.assertFalse(internal.REVIEW_OPEN.is_set())
        internal.REVIEW_LOADED.set()
        with patch.object(internal.REVIEW_POLL, 'wait', return_value=False), self.assertRaisesRegex(RuntimeError, 'lookup'):
            internal.interact('doom-live', Mock())
        self.assertTrue(internal.REVIEW_OPEN.is_set())
        internal.REVIEW_POLL.set()
        for action in internal.REVIEW_TABS:
            touch = Mock()
            internal.interact(action, touch)
            expected = [call('mousemove', x, 140, 'click', 1, 'sleep', '0.5') for x in (284, 340, 396, 228)]
            point = (234, 476) if action in internal.REVIEW_EMPTY else (300, 334)
            expected.append(call('mousemove', *point, 'click', '--repeat', 2, '--delay', 200, 1))
            if action != 'doom-working':
                expected.append(call('sleep', '2.1'))
            self.assertEqual(touch.call_args_list, expected)
        for action in ('doom-resume', 'doom-advance'):
            self.assertFalse(any(gestures.timeline('review-update', action, [0, 94, 780, 928]).samples))

    def test_matched_up_swipe_with_clean_posters_and_deliberate_return(self):
        crop = [0, 94, 780, 700]
        ready = gestures.timeline('swipe-ready', 'doom-ready', crop)
        live = gestures.timeline('swipe-live', 'doom-live', crop)
        up = tuple(p for p in live.samples if p)
        self.assertTrue(all(x == a and y >= b for (x, y), (a, b) in zip(up, up[1:])))
        self.assertGreater(up[0][1] - up[-1][1], 120 * 2)
        self.assertEqual(live.samples, gestures.rest(48) + up + gestures.rest(56))
        self.assertEqual(ready.samples, gestures.rest(16) + up + gestures.rest(48) + up[::-1] + gestures.rest(36))
        for plan, start in [(ready, 16), (live, 48)]:
            self.assertGreaterEqual(plan.poster - start - len(up), 18)
            self.assertFalse(any(plan.samples[plan.poster-6:plan.poster+7]))
        with self.assertRaisesRegex(ValueError, 'reviewed video gesture'):
            gestures.timeline('swipe-ready', 'doom-scroll', crop)
        with self.assertRaisesRegex(ValueError, 'entire gesture'):
            gestures.timeline('swipe-live', 'doom-live', [0, 94, 780, 620])
