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
            fixture.Chat('same-chat-send').interact(self.fail)
        for name, timeline in phone.CONTINUITY.items():
            with self.subTest(name=name), patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                w, h = phone.SIZES[name]
                scene = self.scene | dict(fixture=name, crop=[0, 0, w * 2, h * 2])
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
                    self.assertEqual([p for p in samples if p], [(710, 1524)] * 3 if timeline == 'send-text' else [])

    def test_flowcharts_use_matching_read_only_transcripts_and_one_wire_tap(self):
        self.assertCountEqual(phone.MATCHED_CHATS, (fixture.LOOP, fixture.WIRE))
        for name, kind, expected in (
                ('md-mermaid-loop', fixture.Chat, 'A[Take order]'),
                ('library-loop', fixture.LibraryChat, 'A[Scan book]'),
                ('md-mermaid-wire', fixture.Chat, 'F(Send)'),
                ('library-wire', fixture.LibraryChat, 'F(Lend)')):
            with self.subTest(name=name), patch.object(fixture, '_private'):
                scene = self.scene | dict(fixture=name)
                for side in ('before', 'after'):
                    self.assertEqual(render._preview(scene, side),
                                     (previews.CONTINUITY_PREFIX + scene[side], previews.CONTINUITY_FIXTURE))
                chat = kind(phone.PUBLIC_CONTINUITY.get(name, name))
                rows = chat.page(False)['messages']
                self.assertEqual([row['role'] for row in rows], ['user', 'assistant'])
                answer = rows[-1]['text']
                self.assertIn(expected, answer)
                self.assertEqual(answer, chat.snapshot(None)['history']['messages'][-1]['content'])
                touch = Mock()
                chat.interact(touch)
                if chat.action == fixture.LOOP:
                    self.assertEqual(answer.count('-->'), 17)
                    self.assertIn('N --> A\n```', answer)
                    touch.assert_not_called()
                else:
                    self.assertIn('D[Save]; E(Edit)', answer)
                    self.assertIn('E ==> D; A --> F', answer)
                    touch.assert_called_once_with('mousemove', 491, 459, 'click', 1, 'sleep', '0.35')
                with patch.object(Path, 'is_file', return_value=True):
                    chat.check()
                with patch.object(Path, 'is_file', return_value=False), self.assertRaisesRegex(RuntimeError, 'native'):
                    chat.check()

    def test_public_library_uses_only_public_sources_and_its_exact_timeline(self):
        for name, action in phone.PUBLIC_CONTINUITY.items():
            timeline = phone.CONTINUITY[action]
            w, h = phone.DEVICES[name]
            scene = self.scene | dict(fixture=name, crop=[0, 0, w * 2, h * 2], published_at='2026-12-21T00:00:00Z')
            if timeline:
                scene['video'] = timeline
            with self.subTest(name=name), patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                render.validate(scene, self.pins)
                self.assertNotIn(name, phone.INTERNAL_DEVICES)
                args, env = phone.sandbox(scene, '/preview-bin', None)
                self.assertNotIn('/internal.py', args)
                self.assertIn('/fixtures/continuity.py', args)
                self.assertIn('--unshare-all', args)
                self.assertEqual(env['JCODE_TEST_SESSION'], '1')
                self.assertFalse({'DISPLAY', 'JCODE_CONTINUITY_TOKEN', 'JCODE_MOBILE_SEND'} & env.keys())
                before = ((previews.CONTINUITY_PREFIX + 'build-1', previews.CONTINUITY_FIXTURE)
                          if action in (*fixture.FOLLOWUPS, *fixture.PAUSED, *phone.MATCHED_CHATS)
                          else ('build-1', previews.APP))
                self.assertEqual(render._preview(scene, 'before'), before)
                self.assertEqual(render._preview(scene, 'after'),
                                 (previews.CONTINUITY_PREFIX + 'build-2', previews.CONTINUITY_FIXTURE))
                for changed in (dict(draft=' '), dict(draft='private'), dict(video='tap-image'),
                                dict(fixture=action), dict(published_at=None)):
                    with self.assertRaises(ValueError):
                        render.validate(scene | changed, self.pins)
                with self.assertRaises(ValueError):
                    render.validate({k: v for k, v in scene.items() if k != 'published_at'}, self.pins, internal=True)
                if timeline:
                    samples = gestures.timeline(timeline, name, scene['crop']).samples
                    self.assertEqual([p for p in samples if p], [(710, 1524)] * 3 if timeline == 'send-text' else [])

    def test_library_uses_distinct_matched_data_and_never_retries_a_send(self):
        turn = '1f8f2168-006b-4657-b102-b99747df13e5'
        for name, action in phone.PUBLIC_CONTINUITY.items():
            chat = fixture.LibraryChat(action)
            page = chat.page(False)
            self.assertEqual(page['session']['title'], 'Book club')
            self.assertNotIn('ferry', json.dumps(page))
            ready = chat.snapshot(None)
            if action not in fixture.SEND:
                self.assertIsNone(chat.sent)
                continue
            body = dict(session_id=fixture.SESSION, revision=ready['revision'], content=chat.draft)
            with self.assertRaises(ValueError):
                chat.submit(body | dict(content=fixture.DRAFT), turn)
            status, receipt = chat.submit(body, turn)
            after = chat.snapshot(ready['cursor'])
            if action == 'same-chat-send':
                self.assertEqual((status, receipt['turn_id']), (202, turn))
                self.assertEqual([m['content'] for m in after['history']['messages'][-2:]], [chat.draft, chat.reply])
            else:
                self.assertEqual((status, receipt), (503, {}))
                self.assertNotIn('history', after)
            self.assertEqual(page, chat.page(False))
            with self.assertRaisesRegex(ValueError, 'repeated'):
                chat.submit(body, turn)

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

    def test_same_active_tools_are_joined_or_separated_by_the_gateway_projection(self):
        self.assertEqual(phone.TOOL_CHATS, fixture.TOOLS)
        for name, roles in [(fixture.TOOL_START, ['tool_start']), (fixture.TOOL_RUNNING, ['tool_running']),
                            (fixture.TOOL_RESULTS, ['tool', 'tool_failed'])]:
            with self.subTest(name=name), patch.object(Path, 'is_file', return_value=True):
                with self.assertRaises(ValueError):
                    fixture.ToolChat(name, None)
                before, after = (fixture.ToolChat(name, source) for source in ('baseline', 'candidate'))
                self.assertEqual(before.page(False), after.page(False))
                old, new = (chat.snapshot(None) for chat in (before, after))
                for chat, view in [(before, old), (after, new)]:
                    self.assertEqual((view['state'], view['active_turn_id']), ('active', fixture.TURN))
                    self.assertNotIn('history', chat.snapshot(view['cursor']))
                    chat.check(chat.source)
                    with self.assertRaises(RuntimeError):
                        chat.check(None)
                plain, structured = (view['history']['messages'] for view in (old, new))
                self.assertEqual(plain[:-1], structured[:len(plain)-1])
                steps = structured[len(plain)-1:]
                self.assertEqual(plain[-1], dict(role='assistant', content=' '.join(s['content'] for s in steps[::2])))
                self.assertEqual([r['role'] for r in steps[1::2]], roles)
                for tool in steps[1::2]:
                    self.assertEqual(set(tool), {'role', 'content', 'tool'})
                    self.assertEqual(tool['content'], '')
                    self.assertEqual(set(tool['tool']), {'id', 'name'})

    def test_active_comparisons_use_two_native_receipts_and_bind_the_checker_to_their_sources(self):
        stills = (fixture.ECHO, *fixture.PAUSED, *fixture.TOOLS, *fixture.INTENTS, *fixture.RECEIPTS)
        self.assertEqual(phone.FOLLOWUPS, dict.fromkeys(fixture.ACTIVE_SEND, 'send-text')
                         | dict.fromkeys(stills))
        self.assertEqual(phone.FOLLOWUP_ACTIONS, {*fixture.FOLLOWUPS, *fixture.PAUSED, *fixture.TOOLS,
                                                 *fixture.INTENTS, *fixture.RECEIPTS, 'library-live',
                                                 'library-interleave', 'library-missed', 'library-echo',
                                                 'library-paused', 'library-paused-large'})
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        path = root / 'build-2/live.json'
        path.parent.mkdir()
        scene = self.scene | dict(fixture=fixture.LIVE, video='send-text', title='A second question',
                                  caption='Tap Send', alt_before='Draft stays', alt_after='Question queued')
        path.write_text(json.dumps(scene))
        pins, targets = {}, set()
        for build, info in self.pins.items():
            pin = {key: info['revision'][0] * size for key, size in previews.PIN_LENGTHS.items()}
            pins[build] = pin | info
            target = previews.CONTINUITY_PREFIX + build
            targets.add(target)
            folder = root / target
            folder.mkdir()
            runner = folder / previews.CONTINUITY_FIXTURE
            runner.write_bytes(build.encode())  # Inert test bytes, never executed.
            files = {runner.name: previews.common.sha256(runner)}
            (folder / 'receipt.json').write_text(json.dumps(dict(source=pin, files=files)))

        def inspect(_path, _output, capture, _pins, *, check):
            for side in ('before', 'after'):
                _, proof = capture(scene, side, frames=io.BytesIO())
                self.assertEqual(proof['revision'], pins[scene[side]]['revision'])

        args = ['--internal', '--artifacts', str(root), str(path)]
        with (patch.object(previews, 'internal_sources', return_value=pins), patch.object(previews, 'prepare') as build,
              patch.object(render.video, 'render', side_effect=inspect), patch.object(phone, 'capture') as capture,
              patch('builtins.print')):
            render.main(['--prepare', '--jcode', 'sibling', *args])
            build.assert_called_once_with(root, Path('sibling'), targets, pins)
            render.main(['--output', str(root / 'review'), *args])
        self.assertEqual([call.args[2] for call in capture.call_args_list], ['baseline', 'candidate'])
        with self.assertRaisesRegex(ValueError, 'Only named'):
            render.validate(scene | dict(source='baseline'), pins, internal=True)

    def test_private_followup_templates_cover_every_note_and_require_both_pins(self):
        examples = previews.ROOT / 'docs/examples'
        templates = json.loads((examples / 'phone-followups.json').read_bytes())
        notes = json.loads((examples / 'phone-followup-coverage.json').read_bytes())
        actions = [item['fixture'] for item in templates]
        self.assertCountEqual(actions, fixture.FOLLOWUPS)
        self.assertEqual(actions, [name for note in notes for name in note['scenes']])
        self.assertFalse(any(previews.common.PRIVATE.search(note['text']) for note in notes))
        old, new = self.scene['after'], f'build-{phone.LAST_CROPPED_BUILD + 1}'
        self.scene['after'] = new
        self.pins[new] = self.pins[old]
        folder = Path(self.enterContext(tempfile.TemporaryDirectory())) / self.scene['after']
        folder.mkdir()
        paths = []
        for template in templates:
            self.assertFalse({'before', 'after', 'published_at', 'entry'} & template.keys())
            scene = template | {side: self.scene[side] for side in previews.common.SIDES}
            path = folder / f"{scene['fixture']}.json"
            path.write_text(json.dumps(scene))
            paths.append(path)
            for side in previews.common.SIDES:
                self.assertEqual(render._preview(scene, side),
                                 (previews.CONTINUITY_PREFIX + scene[side], previews.CONTINUITY_FIXTURE))
        self.assertEqual(len(render.recipes(paths, self.pins, internal=True)), len(templates))
        with self.assertRaisesRegex(ValueError, 'Both internal builds'):
            render.recipes(paths, {}, internal=True)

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
        for name in phone.CONTINUITY.keys() - set(fixture.SEND) - set(fixture.FOLLOWUPS) - {'same-chat-finish'}:
            with self.subTest(name=name), patch.object(fixture, '_private'):
                if name in fixture.INTENTS:
                    chat = fixture.IntentChat(name)
                elif name in fixture.RECEIPTS:
                    chat = fixture.ReceiptChat(name)
                elif name in fixture.TOOLS:
                    chat = fixture.ToolChat(name, 'candidate')
                else:
                    chat = fixture.Chat(name)
                touch = Mock()
                chat.interact(touch)
                if name in fixture.RECEIPTS:
                    touch.assert_not_called()
                if name == 'same-chat-copy':
                    touch.assert_called_once()
                    self.assertIn('mouseup', touch.call_args.args)
                    self.assertNotIn('click', touch.call_args.args)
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


class FollowupTests(unittest.TestCase):
    relay_auth = {'Authorization': 'Bearer ' + fixture.TOKEN}
    read = {'X-Jcode-Tenant-Grant': 'preview-anthropic', 'X-Jcode-Continuity-View': 'mobile',
            'Cache-Control': 'no-cache, no-store'}
    owner = read | {'X-Jcode-Tenant-Grant': 'preview-openai'}
    write = owner | {'Cache-Control': 'no-store'}
    client = '1f8f2168-006b-4657-b102-b99747df13e5'
    commands = '/v1/mobile/commands'
    metadata = '/v1/mobile/sessions/' + fixture.SESSION + '?metadata=1&limit=1&after_seq=-1'
    interleave = fixture.TURN_PATH + '/interleave'
    progress = fixture.TURN_PATH + '/progress'

    def setUp(self):
        self.enterContext(patch.object(fixture, '_private'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))

    def service(self, action, library=False, *, tool_source=None):
        # Exercise the real dispatch paths without any sockets or X server.
        self.relay, self.gateway = Mock(server_port=8001), Mock(server_port=8002)
        with (patch.dict(os.environ), patch.object(fixture.threading, 'Thread'),
              patch.object(fixture, 'ThreadingHTTPServer', side_effect=[self.relay, self.gateway]) as servers):
            chat = fixture.start(action, Mock(), library=library, tool_source=tool_source)
        self.handler = servers.call_args.args[1]
        return chat

    def request(self, path, headers, body=None, *, relay=False, status=200):
        data = json.dumps(body).encode()
        req = Mock(path=path, server=self.relay if relay else self.gateway, rfile=io.BytesIO(data),
                   headers=headers | {'Content-Length': len(data)})
        (self.handler.do_GET if body is None else self.handler.do_POST)(req)
        if status in (404, 405) and not req.reply.called:
            req.send_error.assert_called_once_with(status)
            req.reply.assert_not_called()
            return
        req.send_error.assert_not_called()
        req.reply.assert_called_once()
        self.assertEqual(req.reply.call_args.args[0], status)
        return req.reply.call_args.args[1]

    def snapshot(self, known=None, *, provider=False):
        headers = (self.owner if provider else self.read).copy()
        if known:
            headers['X-Jcode-Continuity-Known'] = known
        return self.request('/v1/sessions/' + fixture.SESSION + '/continuity', headers)

    def test_tool_previews_read_only_the_mobile_snapshot(self):
        for action in fixture.TOOLS:
            for source in ('baseline', 'candidate'):
                with self.subTest(action=action, source=source):
                    chat = self.service(action, tool_source=source)
                    path = '/v1/mobile/sessions/' + fixture.SESSION + '?after_seq=-1&tail=1&prompt_hint=1'
                    self.request(path, self.relay_auth, relay=True)
                    current = self.snapshot()
                    self.assertEqual(current['state'], 'active')
                    self.assertNotIn('history', self.snapshot(current['cursor']))
                    chat.check(source)
                    self.request(self.progress, self.read, status=404)
                    with self.assertRaisesRegex(RuntimeError, 'traffic'):
                        chat.check(source)

    def test_live_intents_use_only_the_actual_mobile_opt_in_on_both_native_phones(self):
        self.assertEqual(phone.INTENT_CHATS, fixture.INTENTS)
        relay = '/v1/mobile/sessions/' + fixture.SESSION + '?after_seq=-1&tail=1&prompt_hint=1'
        path = '/v1/sessions/' + fixture.SESSION + '/continuity'
        opted = self.read | {'X-Jcode-Phone-Tool-Intents': '1'}

        def project(action, side, source, headers):
            scene = dict(fixture=action, before='build-1', after='build-2')
            self.assertEqual(phone.size(scene), (390, 844))
            self.assertEqual(render._preview(scene, side),
                             (previews.CONTINUITY_PREFIX + scene[side], previews.CONTINUITY_FIXTURE))
            chat = self.service(action)
            page = self.request(relay, self.relay_auth, relay=True)
            self.assertFalse(chat.active_history.is_set())
            current = self.request(path, headers)
            self.assertEqual((current['state'], current['active_turn_id']), ('active', fixture.TURN))
            poll = self.request(path, headers | {'X-Jcode-Continuity-Known': current['cursor']})
            self.assertNotIn('history', poll)
            chat.check(source)
            with self.assertRaisesRegex(RuntimeError, 'opt-in'):
                chat.check('candidate' if source == 'baseline' else 'baseline')
            return page, current['history']['messages']

        tools = [dict(id='map', name='read', input=dict(intent='Check the station map')),
                 dict(id='alerts', name='web_search', input=dict(intent='Find lift alerts')),
                 dict(id='guide', name='read')]
        for action, roles in (
                (fixture.INTENT_START, ['tool_start']), (fixture.INTENT_RUNNING, ['tool_running']),
                (fixture.INTENT_SUCCEEDED, ['tool_succeeded']),
                (fixture.INTENT_FAILED, ['tool_succeeded', 'tool_failed']),
                (fixture.INTENT_FALLBACK, ['tool_succeeded', 'tool_failed', 'tool_running'])):
            with self.subTest(action=action):
                old_page, old_rows = project(action, 'before', 'baseline', self.read)
                page, rows = project(action, 'after', 'candidate', opted)
                self.assertEqual(page, old_page)
                n = len(page['messages'])
                self.assertEqual(rows[:n], [dict(role=m['role'], content=m['text']) for m in page['messages']])
                self.assertEqual(rows[:n], old_rows[:n])
                self.assertEqual(rows[n::2], old_rows[n::2])
                self.assertEqual([r['role'] for r in rows[n::2]], ['assistant'] * len(roles))
                self.assertEqual(rows[n+1::2], [dict(role=r, content='', tool=t) for r, t in zip(roles, tools)])
                self.assertEqual(old_rows[n+1::2], [dict(role='tool' if r == 'tool_succeeded' else r, content='',
                                                          tool=dict(id=t['id'], name=t['name']))
                                                    for r, t in zip(roles, tools)])

    def test_intent_comparison_rejects_invalid_or_inconsistent_opt_in_even_on_cursor_hits(self):
        path = '/v1/sessions/' + fixture.SESSION + '/continuity'
        for value in ('0', 'true', '1, 1', ''):
            chat = self.service(fixture.INTENT_SUCCEEDED)
            chat.page(False)
            view = self.request(path, self.read | {fixture.INTENT_HEADER: value})
            self.assertEqual(view['history']['messages'][-1],
                             dict(role='tool', content='', tool=dict(id='map', name='read')))
            for source in ('baseline', 'candidate'):
                with self.assertRaisesRegex(RuntimeError, 'opt-in'):
                    chat.check(source)
        chat = self.service(fixture.INTENT_RUNNING)
        chat.page(False)
        current = self.request(path, self.read | {fixture.INTENT_HEADER: '1'})
        self.assertNotIn('history', self.snapshot(current['cursor']))
        with self.assertRaisesRegex(RuntimeError, 'opt-in'):
            chat.check('candidate')

    def receipt_pair(self, action):
        scene = dict(fixture=action, before='build-1', after='build-2')
        self.assertEqual(phone.size(scene), (390, 844))
        relay = '/v1/mobile/sessions/' + fixture.SESSION + '?after_seq=-1&tail=1&prompt_hint=1'
        path = fixture.CONTINUITY_PATH
        old = self.read | {'X-Jcode-Phone-Tool-Intents': '1'}
        new = old | {'X-Jcode-Phone-Tool-Metrics': '1'}

        def project(side, source, headers):
            self.assertEqual(render._preview(scene, side),
                             (previews.CONTINUITY_PREFIX + scene[side], previews.CONTINUITY_FIXTURE))
            chat = self.service(action)
            page = self.request(relay, self.relay_auth, relay=True)
            self.assertEqual([(r['role'], r['text']) for r in page['messages']], list(fixture.ReceiptChat.history))
            view = self.request(path, headers)
            if action == fixture.RECEIPT_REOPENED:
                self.assertEqual((view['state'], view['revision']), ('ready', fixture.TURN))
                self.assertNotIn('active_turn_id', view)
            else:
                self.assertEqual((view['state'], view['active_turn_id']), ('active', fixture.TURN))
            self.assertNotIn('history', self.request(path, headers | {'X-Jcode-Continuity-Known': view['cursor']}))
            self.assertEqual(view, self.request(path, headers))
            chat.check(source)
            with self.assertRaisesRegex(RuntimeError, 'metrics opt-in'):
                chat.check('candidate' if source == 'baseline' else 'baseline')
            rows = view['history']['messages']
            return page, [r for r in rows if 'tool' not in r], [r for r in rows if 'tool' in r]

        old_page, old_text, before = project('before', 'baseline', old)
        page, text, after = project('after', 'candidate', new)
        self.assertEqual((page, text), (old_page, old_text))
        return before, after

    def test_receipt_sizes_cover_all_three_tiers_without_badging_running_calls(self):
        self.assertEqual(phone.RECEIPT_CHATS, fixture.RECEIPTS)
        before, after = self.receipt_pair(fixture.RECEIPT_SIZES)
        self.assertEqual(len(before), len(after))
        self.assertEqual([r['role'] for r in before], ['tool_succeeded'] * 3 + ['tool_running'])
        for old, new, size in zip(before, after, (6400, 16000, 48000, None)):
            tool = old['tool']
            self.assertEqual(set(tool['input']), {'intent'})
            self.assertEqual(old['content'], '')
            expected = tool['input'] | (dict(output_bytes=size) if size is not None else {})
            self.assertEqual(new, old | dict(tool=tool | dict(input=expected)))

    def test_receipts_match_the_committed_edit_and_keep_failure_on_reopen(self):
        before, live = self.receipt_pair(fixture.RECEIPT_EDIT)
        old, saved = self.receipt_pair(fixture.RECEIPT_REOPENED)
        self.assertEqual([r['role'] for r in old], ['tool', 'tool'])
        self.assertEqual(saved, [old[0], old[1] | dict(role='tool_error')])
        self.assertEqual(saved[0]['tool']['input']['file_path'], 'guide.md')
        self.assertIn('@@ -1 +1,3 @@', saved[0]['content'])
        self.assertEqual(saved[1]['tool']['input']['command'], 'check-links guide.md')
        self.assertIn('timed out', saved[1]['content'])
        for rows in (before, live):
            self.assertEqual([r['role'] for r in rows], ['tool_succeeded', 'tool_failed'])
        for original, current, committed in zip(before, live, saved):
            tool = committed['tool']
            intent = dict(intent=tool['input']['intent'])
            self.assertEqual(original, dict(role=current['role'], tool=tool | dict(input=intent), content=''))
            metrics = intent | dict(output_bytes=len(committed['content'].encode()))
            if tool['name'] == 'edit':
                metrics['changes'] = [3, 1]
            self.assertEqual(current, original | dict(tool=tool | dict(input=metrics)))

    def test_receipt_opt_ins_must_both_match_even_on_conditional_polls(self):
        path = fixture.CONTINUITY_PATH
        old = self.read | {fixture.INTENT_HEADER: '1'}
        new = old | {fixture.METRICS_HEADER: '1'}
        for headers in (self.read, self.read | {fixture.METRICS_HEADER: '1'},
                        *(old | {fixture.METRICS_HEADER: value} for value in ('0', 'true', '1, 1', ''))):
            chat = self.service(fixture.RECEIPT_EDIT)
            chat.page(False)
            view = self.request(path, headers)
            self.assertNotIn('output_bytes', json.dumps(view))
            for source in ('baseline', 'candidate'):
                with self.assertRaisesRegex(RuntimeError, 'metrics opt-in'):
                    chat.check(source)
        for action in fixture.RECEIPTS:
            chat = self.service(action)
            chat.page(False)
            current = self.request(path, new)
            self.assertNotIn('history', self.request(path, old | {'X-Jcode-Continuity-Known': current['cursor']}))
            with self.assertRaisesRegex(RuntimeError, 'metrics opt-in'):
                chat.check('candidate')

    def test_tool_opt_ins_never_leave_the_mobile_gateway_continuity_get(self):
        path = '/v1/sessions/' + fixture.SESSION + '/continuity'
        exchange = dict(account_token=fixture.TOKEN, provider='openai', credentials={})
        for endpoint, headers, body, relay in (
                ('/health', {}, None, False), ('/v1/auth/exchange', {}, exchange, False),
                (self.metadata, self.relay_auth, None, True), (path, self.read, None, True),
                (path, self.read | self.relay_auth, None, False), (path, self.write, None, False),
                (path, self.read | {'X-Jcode-Continuity-View': 'desktop'}, None, False),
                (path + '?extra=1', self.read, None, False), (self.progress, self.read, None, False)):
            for action, header in ((fixture.INTENT_RUNNING, fixture.INTENT_HEADER),
                                   (fixture.RECEIPT_EDIT, fixture.INTENT_HEADER),
                                   (fixture.RECEIPT_REOPENED, fixture.METRICS_HEADER)):
                with self.subTest(endpoint=endpoint, headers=headers, action=action, header=header):
                    chat = self.service(action)
                    self.request(endpoint, headers | {header: '1'}, body, relay=relay, status=405 if body else 404)
                    self.assertTrue(chat.invalid)
                    self.assertFalse(chat.states)
                    self.assertIsNone(chat.sent)

    def active(self, action, library=False):
        chat = self.service(action, library)
        self.assertIn('turns.progress.v1', self.request('/health', {})['capabilities'])
        page = chat.page(False)
        self.assertEqual(page['session']['live'], action in (fixture.LIVE, fixture.IDLE))
        self.assertEqual(page['session']['busy'], action == fixture.LIVE)
        self.assertFalse(page['session']['pending_delivery'])
        active = self.snapshot()
        self.assertEqual((active['state'], active['active_turn_id']), ('active', fixture.TURN))
        self.assertEqual(active['history']['messages'][-1]['content'], chat.partial)
        with self.assertRaisesRegex(RuntimeError, 'verified'):
            chat.check('baseline')  # A missing setup tap is not a disabled Send.
        touch = Mock()
        chat.interact(touch)
        self.assertEqual(touch.call_args_list[0].args[-2:], ('type', chat.draft))
        self.assertEqual(touch.call_count, 2)  # Only the video timeline taps Send.
        if action != fixture.IDLE:
            chat.check('baseline')
        with self.assertRaisesRegex(RuntimeError, 'owner check' if action == fixture.OWNER else 'receipt'):
            chat.check('candidate')
        with self.assertRaisesRegex(RuntimeError, 'verified'):
            chat.check()
        with patch.object(Path, 'is_file', return_value=False), self.assertRaisesRegex(RuntimeError, 'verified'):
            chat.check('baseline')
        return chat, active['cursor']

    def preflight(self, chat, cursor):
        view = self.snapshot(cursor, provider=True)
        self.assertEqual(view['active_turn_id'], fixture.TURN)
        if chat.action == fixture.OWNER:
            self.assertEqual(self.request(self.progress, self.owner, status=404)['error']['code'], 'turn_not_found')
            return
        self.assertEqual(self.request(self.progress, self.owner), {'seq': 1, 'events': []})
        auth = self.relay_auth | {'Cache-Control': 'no-cache, no-store'}
        self.assertEqual(self.request(self.metadata, auth, relay=True), {'session': chat.session})

    def queued(self, chat, cursor):
        self.preflight(chat, cursor)
        body = dict(client_id=self.client, content=chat.draft, display_role='user')
        self.assertEqual(self.request(self.interleave, self.write, body, status=202), {'queued': True})
        for _ in range(2):
            self.assertNotIn('history', self.snapshot(cursor))
            self.assertEqual(self.request(self.progress, self.read), {'seq': 1, 'events': []})
            with self.assertRaisesRegex(RuntimeError, 'receipt'):
                chat.check('candidate')  # Neither a 202 nor the parent ID is delivery.
        return body

    def test_live_tap_requires_one_computer_command_and_a_matching_receipt_read(self):
        for library in (False, True):
            chat, cursor = self.active(fixture.LIVE, library)
            message = dict(kind='message', session_id=fixture.SESSION, text=chat.draft)
            if library:
                message['supports_inline_html'] = True
            reply = self.request(self.commands, self.relay_auth, message, relay=True)
            self.assertEqual(reply['command'], dict(kind='message', session_id=fixture.SESSION,
                                                    command_id=fixture.COMMAND, status='queued'))
            self.assertEqual(self.request(self.commands, self.relay_auth, relay=True)['commands'], [reply['command']])
            with self.assertRaisesRegex(RuntimeError, 'receipt'):
                chat.check('candidate')
            receipt = self.commands + '/' + fixture.COMMAND + '?receipt=1'
            self.assertEqual(self.request(receipt, self.relay_auth, relay=True), reply)
            self.assertNotIn('history', self.snapshot(cursor))
            chat.check('candidate')
            with self.assertRaisesRegex(RuntimeError, 'disabled'):
                chat.check('baseline')
            self.request(self.commands, self.relay_auth, message, relay=True, status=405)
            with self.assertRaisesRegex(RuntimeError, 'unexpected'):
                chat.check('candidate')

    def test_idle_unknown_stills_keep_the_draft_and_only_the_candidate_reads_before_send(self):
        for name, size, scale, editor in [('same-chat-paused', '390x844', None, 1524),
                                          ('same-chat-paused-large', '320x568', '1.8', 1008),
                                          ('library-paused', '390x844', None, 1524),
                                          ('library-paused-large', '320x568', '1.8', 1008)]:
            with self.subTest(name=name), patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                scene = dict(fixture=name, appearance='light', draft='', before='build-1', after='build-2')
                _, env = phone.sandbox(scene, '/app', None)
                self.assertEqual((env['JCODE_MOBILE_SIZE'], env.get('JCODE_MOBILE_TEXT_SCALE')), (size, scale))
                for side in ('before', 'after'):
                    self.assertEqual(render._preview(scene, side),
                                     (previews.CONTINUITY_PREFIX + scene[side], previews.CONTINUITY_FIXTURE))
                public = name in phone.PUBLIC_CONTINUITY
                chat = self.service(phone.PUBLIC_CONTINUITY.get(name, name), library=public)
                page = chat.page(False)
                self.assertTrue(page['messages'])
                row = page['session']
                self.assertEqual(row['title'], 'Book club' if public else 'Pine Cove')
                if public:
                    self.assertNotIn('ferry', json.dumps(page))
                self.assertEqual((row['source'], row['runtime'], row['live'], row['busy'], row['pending_delivery']),
                                 ('local', 'serverless', True, False, False))
                with self.assertRaises(RuntimeError):
                    chat.check('baseline')
                touch = Mock()
                chat.interact(touch)
                self.assertEqual(touch.call_count, 2)
                question = 'Who reads next?' if public else fixture.DRAFT
                self.assertEqual(touch.call_args_list[0].args, ('mousemove', 240, editor, 'click', 1,
                                                               'sleep', '0.25', 'type', question))
                chat.check('baseline')
                with patch.object(Path, 'is_file', return_value=False), self.assertRaises(RuntimeError):
                    chat.check('baseline')
                with self.assertRaises(RuntimeError):
                    chat.check('candidate')
                view = self.snapshot()
                self.assertEqual((view['state'], view['reason']), ('blocked', 'unknown_outcome'))
                self.assertNotIn('history', view)
                self.assertEqual(chat.page(False), page)
                chat.check('candidate')
                with self.assertRaises(RuntimeError):
                    chat.check('baseline')
                message = dict(kind='message', session_id=fixture.SESSION, text=chat.draft)
                self.request(self.commands, self.relay_auth, message, relay=True, status=405)
                with self.assertRaises(RuntimeError):
                    chat.check('candidate')

    def test_idle_unknown_rejects_wrong_origin_or_non_mobile_reads(self):
        for headers, relay in [(self.read, True), (self.read | self.relay_auth, False),
                               (self.write, False), ({}, False)]:
            chat = self.service('same-chat-paused')
            self.request('/v1/sessions/' + fixture.SESSION + '/continuity', headers, relay=relay, status=404)
            self.assertTrue(chat.invalid)
            self.assertFalse(chat.states)

    def test_idle_baseline_uses_only_the_computer_without_waiting_for_a_hosted_read(self):
        chat = self.service(fixture.IDLE)
        page = chat.page(False)
        touch = Mock()
        chat.interact(touch)
        self.assertEqual(touch.call_args_list[0].args[-2:], ('type', chat.draft))
        self.assertEqual(touch.call_count, 2)
        with self.assertRaisesRegex(RuntimeError, 'receipt'):
            chat.check('baseline')  # A missing POST is not an idle computer send.
        message = dict(kind='message', session_id=fixture.SESSION, text=chat.draft)
        reply = self.request(self.commands, self.relay_auth, message, relay=True)
        self.assertEqual(reply['command']['status'], 'queued')
        with self.assertRaisesRegex(RuntimeError, 'receipt'):
            chat.check('baseline')
        self.request(self.commands + '/' + fixture.COMMAND + '?receipt=1', self.relay_auth, relay=True)
        chat.check('baseline')
        self.assertFalse(chat.active_history.is_set())
        self.snapshot()
        with self.assertRaisesRegex(RuntimeError, 'correct route'):
            chat.check('candidate')
        candidate, _ = self.active(fixture.IDLE)
        self.assertEqual(candidate.page(False), page)

    def test_offline_and_idle_taps_require_exact_content_free_injection_proof(self):
        for action, library in ((fixture.INTERLEAVE, False), (fixture.INTERLEAVE, True), (fixture.IDLE, False)):
            chat, cursor = self.active(action, library)
            body = self.queued(chat, cursor)
            self.assertNotIn('history', self.snapshot(cursor))
            event = dict(kind='interleaved', display_role='user', client_ids=[self.client])
            self.assertEqual(self.request(self.progress, self.read), {'seq': 2, 'events': [event]})
            self.assertNotIn(chat.draft, json.dumps(self.snapshot()))
            chat.check('candidate')
            with self.assertRaises(RuntimeError):
                chat.check('baseline')
            self.request(self.interleave, self.write, body, status=405)
            with self.assertRaisesRegex(RuntimeError, 'unexpected'):
                chat.check('candidate')

    def test_queued_without_proof_requires_a_new_finished_history_and_no_retry(self):
        chat, cursor = self.active(fixture.UNCONFIRMED)
        body = self.queued(chat, cursor)
        ready = self.snapshot(cursor)
        self.assertEqual((ready['state'], ready['revision']), ('ready', fixture.TURN))
        self.assertEqual(ready['history']['messages'][-1]['content'], chat.answer)
        self.assertNotIn(chat.draft, json.dumps(ready))
        chat.check('candidate')
        self.request(self.interleave, self.write, body, status=405)
        with self.assertRaisesRegex(RuntimeError, 'unexpected'):
            chat.check('candidate')

    def test_failed_owner_check_refreshes_active_history_without_a_post(self):
        chat, cursor = self.active(fixture.OWNER)
        self.preflight(chat, cursor)
        with self.assertRaisesRegex(RuntimeError, 'fresh read'):
            chat.check('candidate')
        self.assertEqual(self.snapshot(cursor)['active_turn_id'], fixture.TURN)
        self.assertIsNone(chat.sent)
        chat.check('candidate')
        with self.assertRaisesRegex(RuntimeError, 'disabled'):
            chat.check('baseline')
        body = dict(client_id=self.client, content=chat.draft, display_role='user')
        self.request(self.interleave, self.write, body, status=405)
        with self.assertRaisesRegex(RuntimeError, 'unexpected'):
            chat.check('candidate')

    def test_finished_turn_requires_a_fresh_read_without_echo_retry_or_transfer(self):
        for library in (False, True):
            chat, cursor = self.active(fixture.MISSED, library)
            self.preflight(chat, cursor)
            body = dict(client_id=self.client, content=chat.draft, display_role='user')
            error = self.request(self.interleave, self.write, body, status=409)
            self.assertEqual(error['error']['code'], 'turn_finished')
            with self.assertRaisesRegex(RuntimeError, 'receipt'):
                chat.check('candidate')
            ready = self.snapshot(cursor)
            self.assertEqual((ready['state'], ready['revision']), ('ready', fixture.TURN))
            self.assertEqual(ready['history']['messages'][-1]['content'], chat.answer)
            self.assertNotIn(chat.draft, json.dumps(ready))
            chat.check('candidate')
            transfer = dict(kind='transfer', session_id=fixture.SESSION, text=chat.draft)
            self.request(self.commands, self.relay_auth, transfer, relay=True, status=405)
            with self.assertRaisesRegex(RuntimeError, 'unexpected'):
                chat.check('candidate')

    def test_real_idle_send_precedes_busy_gateway_echo_without_a_relay_echo(self):
        for library in (False, True):
            chat = self.service(fixture.ECHO, library)
            idle = chat.page(False)
            self.assertTrue(idle['session']['live'])
            self.assertFalse(idle['session']['busy'])
            self.assertNotIn(chat.draft, json.dumps(idle))
            prior = self.snapshot()
            self.assertEqual(prior['state'], 'ready')
            self.assertNotIn(chat.draft, json.dumps(prior))
            message = dict(kind='message', session_id=fixture.SESSION, text=chat.draft)

            def click(*args):
                if args != ('mousemove', 710, 1524, 'click', 1):
                    return
                self.assertFalse(chat.session['busy'])
                reply = self.request(self.commands, self.relay_auth, message, relay=True)
                self.assertEqual(reply['command']['status'], 'done')
                self.assertTrue(chat.session['busy'])
                self.assertEqual(chat.page(False)['messages'], idle['messages'])
                echo = self.snapshot(prior['cursor'])
                self.assertEqual(echo['state'], 'active')
                rows = echo['history']['messages']
                self.assertEqual(rows[-2], dict(role='user', content=chat.draft))
                self.assertEqual(sum(row['content'] == chat.draft for row in rows), 1)
                self.assertNotIn('history', self.snapshot(echo['cursor']))

            touch = Mock(side_effect=click)
            chat.interact(touch)
            self.assertEqual(touch.call_args_list[0].args[-2:], ('type', chat.draft))
            self.assertEqual(touch.call_count, 3)
            chat.check('baseline')
            chat.check('candidate')
            self.request(self.commands, self.relay_auth, message, relay=True, status=405)
            self.assertTrue(chat.invalid)

    def test_wrong_grant_origin_turn_role_client_or_extra_fields_fail_closed(self):
        body = dict(client_id=self.client, content=fixture.DRAFT, display_role='user')
        bad = [(self.interleave, self.write | {'X-Jcode-Tenant-Grant': 'preview-anthropic'}, body, False),
               (self.interleave, self.write, body, True), (self.interleave, self.owner, body, False),
               (self.interleave, {k: v for k, v in self.write.items() if k != 'X-Jcode-Continuity-View'}, body, False),
               (self.interleave, self.write | {'X-Jcode-Turn-Id': fixture.TURN}, body, False),
               (self.interleave, self.write | self.relay_auth, body, False),
               (self.interleave.replace(fixture.TURN, fixture.REVISION), self.write, body, False)]
        for changed in (dict(display_role='assistant'), dict(client_id=fixture.TURN), dict(client_id='not-a-uuid'),
                        dict(client_id=3), dict(content=fixture.LibraryChat.draft), dict(images=[])):
            bad.append((self.interleave, self.write, body | changed, False))
        for path, headers, payload, relay in bad:
            with self.subTest(path=path, payload=payload, relay=relay):
                chat, cursor = self.active(fixture.INTERLEAVE)
                self.preflight(chat, cursor)
                self.request(path, headers, payload, relay=relay, status=405)
                self.assertIsNone(chat.sent)
                with self.assertRaisesRegex(RuntimeError, 'unexpected'):
                    chat.check('baseline')

    def test_interleave_needs_one_provider_progress_then_exact_relay_check(self):
        body = dict(client_id=self.client, content=fixture.DRAFT, display_role='user')
        auth = self.relay_auth | {'Cache-Control': 'no-cache, no-store'}
        for stage in ('no probe', 'no recheck', 'stale relay', 'wrong auth', 'missing cache control'):
            with self.subTest(stage=stage):
                chat, _ = self.active(fixture.INTERLEAVE)
                self.request(self.metadata, auth, relay=True)
                if stage != 'no probe':
                    self.request(self.progress, self.owner)
                if stage == 'stale relay':
                    self.request(self.metadata.split('?')[0], auth, relay=True)
                if stage in ('wrong auth', 'missing cache control'):
                    self.request(self.metadata, self.relay_auth if stage == 'missing cache control' else {}, relay=True)
                self.request(self.interleave, self.write, body, status=405)
                self.assertIsNone(chat.sent)
                self.assertTrue(chat.invalid)
        chat, _ = self.active(fixture.INTERLEAVE)
        self.request(self.progress, self.owner)
        self.request(self.progress, self.owner, status=404)
        self.assertTrue(chat.invalid)

    def test_progress_scope_and_result_reads_are_checked_even_with_a_correct_receipt(self):
        for headers in ({}, self.owner | self.relay_auth, self.read, self.write,
                        {k: v for k, v in self.owner.items() if k != 'X-Jcode-Continuity-View'}):
            chat, _ = self.active(fixture.INTERLEAVE)
            self.request(self.progress, headers, status=404)
            self.assertTrue(chat.invalid)
        for path, relay in ((self.progress.replace(fixture.TURN, fixture.REVISION), False),
                            (self.progress + '?extra=1', False), (self.progress, True),
                            (fixture.TURN_PATH + '/result', False), (fixture.TURN_PATH + '/result?poll=1', True)):
            with self.subTest(path=path, relay=relay):
                chat, cursor = self.active(fixture.INTERLEAVE)
                self.queued(chat, cursor)
                self.request(path, self.read, status=404, relay=relay)
                self.snapshot(cursor)
                self.assertEqual(self.request(self.progress, self.read)['events'][0]['client_ids'], [self.client])
                with self.assertRaisesRegex(RuntimeError, 'unexpected'):
                    chat.check('candidate')

    def test_live_rejects_wrong_message_and_receipt_even_when_another_request_would_match(self):
        message = dict(kind='message', session_id=fixture.SESSION, text=fixture.DRAFT)
        for change in (dict(kind='transfer'), dict(session_id='other'), dict(text='other'),
                       dict(images=[]), dict(supports_inline_html=False), dict(supports_inline_html=1)):
            chat, _ = self.active(fixture.LIVE)
            self.request(self.commands, self.relay_auth, message | change, relay=True, status=405)
            self.assertTrue(chat.invalid)
            self.assertIsNone(chat.sent)
        for receipt in (fixture.COMMAND, fixture.REVISION + '?receipt=1'):
            chat, _ = self.active(fixture.LIVE)
            self.request(self.commands, self.relay_auth, message, relay=True)
            self.request(self.commands + '/' + receipt, self.relay_auth, relay=True, status=404)
            self.request(self.commands + '/' + fixture.COMMAND + '?receipt=1', self.relay_auth, relay=True)
            with self.assertRaisesRegex(RuntimeError, 'unexpected'):
                chat.check('candidate')
