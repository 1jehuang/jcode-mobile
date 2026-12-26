"""Check signed preview evidence and fixture isolation without a GUI or network."""
import base64
from collections import Counter
import io
import json
from pathlib import Path
import plistlib
import shutil
import tempfile
import unittest
from unittest.mock import Mock, patch

from PIL import Image

if __package__:
    from . import internal, phone, previews, render
else:
    import internal
    import phone
    import previews
    import render


class InternalTests(unittest.TestCase):
    def setUp(self):
        # The public checkout contains the tooling, not private release pins.
        # Exercise every named interaction even when there are no local recipes.
        self.pins = {version: {key: digit * size for key, size in previews.PIN_LENGTHS.items()}
                     | {'staged': False, 'ipa_sha256': digit * 64}
                     for version, digit in [('build-1', 'a'), ('build-2', 'b')]}
        self.scene = dict(before='build-1', after='build-2', appearance='light',
                          draft='', crop=[0, 0, 500, 300], fixture='reply-image')

    def test_computer_turn_timers(self):
        from datetime import datetime, timezone

        for action in ('turn-working', 'turn-bash', 'turn-undated'):
            with self.subTest(action=action):
                self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
                session, = internal.inventory(action)
                self.assertEqual((session['source'], session['host']), ('local', 'Laptop'))
                self.assertTrue(session['live'] and session['busy'])
                self.assertNotIn('agents', session)
                self.assertNotIn('agents', session['context'])
                touch = Mock()
                internal.interact(action, touch)
                touch.assert_not_called()
                snapshots = []
                for now in (1800000000, 1800086400):
                    with patch.object(internal.time, 'time', return_value=now):
                        rows = internal.messages(action)
                    self.assertEqual(session['message_count'], len(rows))
                    prompt = next(row for row in reversed(rows) if row['role'] == 'user')
                    if action != 'turn-undated':
                        expected = datetime.fromtimestamp(now - 11850, timezone.utc)
                        self.assertEqual(prompt.pop('created_at'), expected.strftime('%Y-%m-%dT%H:%M:%SZ'))
                    self.assertFalse(any('created_at' in row for row in rows))
                    if action == 'turn-bash':
                        self.assertIs(rows[-2], prompt)
                        self.assertEqual(rows[-1]['role'], 'assistant')
                        call, = rows[-1]['tool_calls']
                        self.assertEqual(call['name'], 'bash')
                        self.assertTrue(call['input']['command'])
                        self.assertFalse(any(row.get('tool_results') for row in rows))
                    else:
                        self.assertIs(rows[-1], prompt)
                    snapshots.append(rows)
                self.assertEqual(*snapshots)

    def test_private_inputs_never_validate_as_public_and_vice_versa(self):
        self.assertFalse(set(phone.INTERNAL_DEVICES) & set(phone.DEVICES))
        self.pins['build-2']['testflight_ordinal'] = '9'
        with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
            for fixture in phone.INTERNAL_DEVICES:
                scene = self.scene | dict(fixture=fixture)
                if video := phone.CONTINUITY.get(fixture):
                    scene.update(video=video, crop=[0, 1300, 780, 360])
                with self.subTest(fixture=fixture):
                    render.validate(scene, self.pins, internal=True)
                    with self.assertRaisesRegex(ValueError, 'public release time'):
                        render.validate(scene, self.pins)
                    for changes in ({'published_at': '2026-12-19T01:00:00Z'}, {'draft': 'changed'},
                                    {'fixture': 'jump-status'}, {'api_base': 'http://localhost'}):
                        with self.assertRaises(ValueError):
                            render.validate(scene | changes, self.pins, internal=True)
                    args, env = phone.sandbox(scene, '/app', '/simulator')
                    self.assertIn('--unshare-all', args)
                    self.assertIn('/internal.py', args)
                    self.assertNotIn('/fixtures/public_sync.py', args)
                    self.assertNotIn('JCODE_MOBILE_SEND', env)
                    self.assertNotIn('JCODE_MOBILE_USE_CLI_ACCOUNT', env)
                    self.assertEqual('/simulator' in args, fixture in ('refresh-photo', *phone.MEDIA, *phone.AUTH))
                    self.assertNotIn('MOBILE_PREVIEW_METHOD', env)
                    self.assertEqual('/Info.plist' in args, fixture == 'version-label')
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.start('refresh-photo', self.fail)

    def test_live_route_scenes_change_only_the_serving_context(self):
        for action in internal.ROUTE:
            self.assertIn(action, phone.INTERNAL_DEVICES)
            self.assertEqual(internal.messages(action), internal.messages('execution-empty'))
            session, = internal.inventory(action)
            self.assertTrue(session['live'])
            context = session['context']
            self.assertEqual(context['auth_method'] == 'api_key' and action != 'route-unpriced',
                             'session_api_cost' in context)
            self.assertIsNone(context['account_masked_email'])
        before = internal.serving_context('route-live')
        after = internal.serving_context('route-live', refreshed=True)
        for key in ('provider', 'model', 'auth_method', 'execution_environments', 'session_api_cost'):
            self.assertNotEqual(before.get(key), after.get(key))
        self.assertTrue(internal.serving_context('route-keyboard')['session_api_cost']['partial'])
        start = internal.serving_context('route-running')
        finish = internal.serving_context('route-running', refreshed=True)
        self.assertNotEqual(start.pop('session_api_cost'), finish.pop('session_api_cost'))
        self.assertEqual(start, finish)

    def test_execution_previews_vary_live_context_not_transcript_or_real_accounts(self):
        for action in internal.EXECUTION:
            with self.subTest(fixture=action):
                self.assertIn(action, phone.INTERNAL_DEVICES)
                self.assertEqual(internal.messages(action), internal.messages('execution-empty'))
                sessions = internal.inventory(action)
                self.assertEqual(len(sessions), 2 if action == 'execution-parked' else 1)
                for session in sessions:
                    self.assertTrue(session['live'])
                    self.assertEqual(session['context']['runtime'], 'serverless')
                    rows = session['context']['execution_environments']
                    self.assertEqual(rows == [], action == 'execution-empty')
                    self.assertEqual(session.get('busy', False), any(row['state'] == 'busy' for row in rows))
                    self.assertTrue(all(set(row) == {'kind', 'name', 'state'} for row in rows))
        rows = internal.inventory('execution-mixed')[0]['context']['execution_environments']
        self.assertEqual([(row['name'], row['state']) for row in rows],
                         [('Sandbox 1', 'busy'), ('Sandbox 2', 'idle'), ('xps14', 'offline')])

    def test_execution_review_recipes_need_real_build_pins_and_private_fixtures(self):
        templates = json.loads((previews.ROOT / 'docs/examples/execution-environments.json').read_bytes())
        self.assertEqual(tuple(item['fixture'] for item in templates), internal.EXECUTION)
        old, new = self.scene['after'], f'build-{phone.LAST_CROPPED_BUILD + 1}'
        self.scene['after'] = new
        self.pins[new] = self.pins[old]
        with tempfile.TemporaryDirectory() as tmp, patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
            folder = Path(tmp) / self.scene['after']
            folder.mkdir()
            paths = []
            for item in templates:
                self.assertFalse({'before', 'after', 'published_at'} & item.keys())
                action = item['fixture']
                scene = item | {side: self.scene[side] for side in ('before', 'after')}
                path = folder / f'{action}.json'
                path.write_text(json.dumps(scene))
                paths.append(path)
                _, env = phone.sandbox(scene, '/app', None)
                self.assertEqual(env['JCODE_MOBILE_KEYBOARD'], '1' if action == 'execution-keyboard' else '0')
                self.assertEqual(env.get('JCODE_MOBILE_TEXT_SCALE'), '1.8' if action == 'execution-large' else None)
                touch = Mock()
                with patch.dict(phone.os.environ, JCODE_MOBILE_SIZE=env['JCODE_MOBILE_SIZE']):
                    internal.interact(action, touch)
                if action == 'execution-parked':
                    self.assertIn('mousedown', touch.call_args.args)
                    self.assertNotIn('mouseup', touch.call_args.args)
                elif action == 'execution-keyboard':
                    touch.assert_called_once_with('mousemove', 260, 1524, 'click', 1)
                else:
                    touch.assert_not_called()
            self.assertEqual(len(render.recipes(paths, self.pins, internal=True)), len(templates))
            with self.assertRaisesRegex(ValueError, 'Both internal builds'):
                render.recipes(paths, {}, internal=True)

    def test_image_label_only_adds_the_attachment_note_to_the_tool_row(self):
        self.assertEqual(phone.INTERNAL_DEVICES['image-label'], phone.INTERNAL_DEVICES['reply-image'])
        rows = internal.messages('image-label')
        tool, caption = rows[-2:]
        self.assertEqual(tool['role'], 'tool')
        self.assertEqual(tool.pop('display_text'),
                         '[Attached image associated with the preceding tool result: lake.png]')
        self.assertTrue(tool['images'][0]['data'])
        self.assertEqual(caption['role'], 'assistant')
        self.assertTrue(caption['text'])
        self.assertEqual(rows, internal.messages('reply-image'))
        internal.interact('image-label', self.fail)

    def test_attachment_menu_and_file_scenes_have_only_offline_input(self):
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.start('draft-file', self.fail)
        self.assertEqual(internal.messages('draft-file'), internal.messages('attachment-menu'))
        prompt = internal.messages('chat-file')[0]
        self.assertEqual(json.loads(prompt['text'].split('\n\n[Attached files (JSON)]\n')[1]), [internal.DOCUMENT])
        touch = Mock()
        internal.interact('attachment-menu', touch)
        touch.assert_called_once_with('mousemove', 68, 1524, 'click', 1)
        touch.reset_mock()
        internal.interact('draft-file', touch)
        touch.assert_called_once_with('mousemove', 68, 1524, 'click', 1, 'sleep', '0.7',
                                      'mousemove', 630, 1380, 'click', 1)
        internal.interact('chat-file', self.fail)

    def test_attachment_preview_only_adds_the_private_lake_camera_input(self):
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.start('attachment-preview', self.fail)
        self.assertEqual(internal.inventory('attachment-preview'), internal.inventory('attachment-menu'))
        self.assertEqual(internal.messages('attachment-preview'), internal.messages('attachment-menu'))
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.object(internal, 'ThreadingHTTPServer'))
        self.enterContext(patch.object(internal.threading, 'Thread'))
        for action in ('attachment-menu', 'attachment-preview', 'attachment-snapshot', 'attachment-keyboard'):
            with (self.subTest(action=action), patch.dict(internal.os.environ, {}, clear=True),
                  patch.object(Path, 'write_bytes', autospec=True) as write):
                self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
                keyboard = action == 'attachment-keyboard'
                with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                    _, env = phone.sandbox(self.scene | dict(fixture=action), '/app', None)
                self.assertEqual(env['JCODE_MOBILE_KEYBOARD'], '1' if keyboard else '0')
                internal.start(action, Mock())
                touch = Mock()
                internal.interact(action, touch)
                if action == 'attachment-snapshot':
                    self.assertEqual(touch.call_count, 2)
                    self.assertEqual(touch.call_args_list[0].args, ('mousemove', 68, 1524, 'click', 1))
                    touch.assert_called_with('sleep', '0.8', 'mousemove', 692, 1143, 'click', 1, 'sleep', '0.7')
                else:
                    touch.assert_called_once_with('mousemove', 68, 920 if keyboard else 1524, 'click', 1)
                if action == 'attachment-menu':
                    write.assert_not_called()
                    self.assertEqual(dict(internal.os.environ), {})
                else:
                    write.assert_called_once()
                    path, png = write.call_args.args
                    self.assertEqual(path, Path('/tmp/lake.png'))
                    if keyboard:
                        with Image.open(io.BytesIO(png), formats=['PNG']) as art:
                            self.assertEqual(art.size, (540, 800))
                            art.verify()
                    else:
                        self.assertEqual(png, base64.b64decode(internal.illustration()['data']))
                    self.assertEqual(dict(internal.os.environ), {
                        'JCODE_MOBILE_ATTACH': '/tmp/lake.png', 'JCODE_MOBILE_INLINE_CAMERA': '1',
                    })

    @unittest.skipUnless(shutil.which('ffmpeg'), 'FFmpeg required')
    def test_camera_holds_keep_the_photo_input_and_add_a_separate_private_mov(self):
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.object(internal, 'ThreadingHTTPServer'))
        self.enterContext(patch.object(internal.threading, 'Thread'))
        lake, clip = internal._poster_png(), internal._video(camera=True)
        self.assertEqual(clip[4:12], b'ftypqt  ')
        for action in ('attachment-recording', 'attachment-recorded', 'draft-video'):
            with (self.subTest(action=action), patch.dict(internal.os.environ, {}, clear=True),
                  patch.object(Path, 'write_bytes', autospec=True) as write):
                self.assertEqual(internal.inventory(action), internal.inventory('attachment-preview'))
                self.assertEqual(internal.messages(action), internal.messages('attachment-preview'))
                internal.start(action, Mock())
                if action == 'draft-video':
                    write.assert_called_once_with(Path('/tmp/sample.mp4'), internal._video())
                    self.assertEqual(dict(internal.os.environ), {'JCODE_MOBILE_ATTACH': '/tmp/sample.mp4'})
                else:
                    self.assertEqual([call.args for call in write.call_args_list], [
                        (Path('/tmp/lake.png'), lake), (Path('/tmp/sample.mov'), clip)])
                    self.assertEqual(dict(internal.os.environ), {
                        'JCODE_MOBILE_ATTACH': '/tmp/lake.png', 'JCODE_MOBILE_INLINE_CAMERA': '1',
                        'JCODE_MOBILE_INLINE_VIDEO': '/tmp/sample.mov',
                    })

    def test_camera_hold_stills_require_painted_lake_and_only_lift_for_the_draft(self):
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.open_viewfinder(self.fail)
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.object(internal.time, 'sleep'))
        lake = self.enterContext(patch.object(internal, '_lake_visible', return_value=False))
        steps = [('mousemove', 68, 1524, 'click', 1, 'sleep', '0.8'),
                 ('mousemove', 540, 1143, 'mousedown', 1), ('sleep', '1.5', 'mouseup', 1)]
        touch = Mock()
        with self.assertRaisesRegex(RuntimeError, 'camera preview'):
            internal.interact('attachment-recorded', touch)
        self.assertEqual(lake.call_count, 30)
        touch.assert_called_once_with(*steps[0])
        for action, count in [('attachment-recording', 2), ('attachment-recorded', 3)]:
            with self.subTest(action=action):
                touch.reset_mock()
                lake.side_effect = [False, True]
                internal.interact(action, touch)
                lake.assert_called_with((72, 944, 628, 1324))
                self.assertEqual([call.args for call in touch.call_args_list], steps[:count])

    @unittest.skipUnless(shutil.which('ffmpeg'), 'FFmpeg required')
    def test_video_tiles_use_the_same_private_clip_on_both_builds(self):
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.start('draft-video', self.fail)
        self.assertFalse(any('images' in row for row in internal.messages('draft-video')))
        prompt, call, result, _ = internal.messages('chat-video')
        self.assertEqual(prompt['images'], result['images'])
        self.assertEqual(result['tool_results'][0]['tool_use_id'], call['tool_calls'][0]['id'])
        clip, = prompt['images']
        self.assertEqual(clip['media_type'], 'video/mp4')
        video = base64.b64decode(clip['data'], validate=True)
        self.assertEqual(video[4:8], b'ftyp')
        self.assertLess(len(video), 1024 * 1024)
        self.assertEqual(video, internal._video())
        touch = Mock()
        internal.interact('draft-video', touch)
        touch.assert_called_once_with('mousemove', 68, 1524, 'click', 1, 'sleep', '0.7',
                                      'mousemove', 570, 1380, 'click', 1)
        internal.interact('chat-video', self.fail)

    def test_control_receipt_requires_the_private_preview_and_no_existing_echo(self):
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.interact('control-receipt', self.fail)
        self.assertEqual([row['role'] for row in internal.messages('control-receipt')], ['user', 'system'])
        self.assertNotIn(internal.CONTROL, str(internal.messages('control-receipt')))

    def test_draft_photos_use_only_the_private_picker_not_transcript_images(self):
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.start('draft-portrait', self.fail)
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.object(internal, 'ThreadingHTTPServer'))
        self.enterContext(patch.object(internal.threading, 'Thread'))
        poster = base64.b64decode(internal.illustration()['data'])
        for action in (*internal.DRAFT_PHOTOS, 'queued-photo'):
            with (self.subTest(action=action), patch.dict(internal.os.environ, {}, clear=True),
                  patch.object(Path, 'write_bytes', autospec=True) as write):
                self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
                self.assertFalse(any('images' in row for row in internal.messages(action)))
                internal.start(action, Mock())
                self.assertEqual(dict(internal.os.environ), {'JCODE_MOBILE_ATTACH': '/tmp/lake.png'})
                write.assert_called_once()
                target, png = write.call_args.args
                self.assertEqual(target, Path('/tmp/lake.png'))
                if action == 'draft-portrait':
                    with Image.open(io.BytesIO(png), formats=['PNG']) as art:
                        self.assertEqual(art.size, (540, 800))
                        art.verify()
                else:
                    self.assertEqual(png, poster)

    def test_draft_gestures_tap_a_painted_thumbnail_then_zoom_pan_and_refit(self):
        self.enterContext(patch.dict(internal.os.environ, {'DISPLAY': ':1'}))
        grab = self.enterContext(patch('PIL.ImageGrab.grab', return_value=Image.new('RGB', (112, 112), '#309794')))
        self.enterContext(patch.object(internal.time, 'sleep'))
        steps = [('mousemove', 68, 1524, 'click', 1, 'sleep', '0.7',
                  'mousemove', 570, 1380, 'click', 1, 'sleep', '0.5'),
                 ('mousemove', 88, 1368, 'click', 1, 'sleep', '0.5'),
                 ('mousemove', 390, 844, 'click', 1, 'sleep', '0.5'),
                 ('mousemove', 540, 844, 'mousedown', 1, 'sleep', '0.08', 'mousemove', 470, 844,
                  'sleep', '0.08', 'mousemove', 220, 844, 'sleep', '0.3', 'mouseup', 1),
                 ('sleep', '0.5', 'mousemove', 390, 844, 'click', 1)]
        for action, count in [('draft-portrait', 2), ('draft-landscape', 2), ('draft-zoom', 3),
                              ('draft-pan', 4), ('draft-fit', 5)]:
            with self.subTest(action=action):
                touch = Mock()
                internal.interact(action, touch)
                grab.assert_called_with(bbox=(32, 1312, 144, 1424), xdisplay=':1')
                self.assertEqual([call.args for call in touch.call_args_list], steps[:count])
        blank = Image.new('RGB', (112, 112))
        grab.side_effect = [blank, grab.return_value]
        internal.interact('draft-landscape', Mock())
        grab.side_effect = None
        grab.return_value = blank
        touch = Mock()
        with self.assertRaisesRegex(RuntimeError, 'draft thumbnail'):
            internal.interact('draft-fit', touch)
        touch.assert_called_once_with(*steps[0])

    def test_tab_focus_taps_the_third_tab_in_the_second_workspace(self):
        self.assertEqual(phone.INTERNAL_DEVICES['tab-focus'], phone.INTERNAL_DEVICES['tab-signals'])
        sessions = internal.inventory('tab-focus')
        self.assertEqual(sessions, internal.inventory('tab-signals'))
        picnic, = [s for s in sessions if s['title'] == 'Picnic']
        self.assertEqual((picnic['layout']['workspace'], picnic['layout']['column']), (2, 3))
        touch = Mock()
        internal.interact('tab-signals', self.fail)
        internal.interact('tab-focus', touch)
        touch.assert_called_once_with('mousemove', 493, 142, 'click', 1)

    def test_working_tabs_visit_each_chat_and_verify_the_map_before_recording(self):
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.interact('tab-activity', self.fail)
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]))
        self.enterContext(patch.dict(internal.os.environ, {'DISPLAY': ':7'}))
        grab = self.enterContext(patch('PIL.ImageGrab.grab'))
        line = Image.new('RGB', (8, 14), 'black')
        line.paste('white', (0, 4, 8, 8))
        cell = Image.new('RGB', (8, 8), '#4e849f')
        chats = internal.inventory('tab-activity')
        self.assertEqual([s['title'] for s in chats if s['live'] and s['busy']],
                         ['Trail guide', 'Lake map', 'Packing list'])
        self.assertEqual([s['layout']['workspace'] for s in chats[:4]], [2]*4)
        for action in internal.TAB_ACTIVITY:
            self.assertEqual(internal.inventory(action), chats)
            scene = self.scene | dict(fixture=action, crop=[228, 90, 320, 108])
            for option, reduced in [({}, '1'), ({'video': 'observe'}, '0')]:
                render.validate(scene | option, self.pins, internal=True)
                _, env = phone.sandbox(scene | option, '/app', None)
                self.assertEqual(env['JCODE_MOBILE_REDUCE_MOTION'], reduced)
            touch = Mock()
            grab.side_effect = [line, line, line, cell]
            internal.interact(action, touch)
            steps = [call.args for call in touch.call_args_list]
            self.assertEqual(steps[:3], [('mousemove', x, 142, 'click', 1, 'sleep', '0.5')
                                         for x in (376, 432, 320)])
            if action == 'tab-activity-map':
                self.assertIn('mousedown', steps[3])
                self.assertEqual(steps[3][-7:], ('mousemove', 136, 984, 'click', 1, 'sleep', '1.2'))
                grab.assert_called_with(bbox=(630, 320, 638, 328), xdisplay=':7')
            else:
                self.assertEqual(len(steps), 3)
        grab.side_effect = [cell]
        with self.assertRaisesRegex(RuntimeError, 'selected working tab'):
            internal.interact('tab-activity', Mock())
        grab.side_effect = [line]*4
        with self.assertRaisesRegex(RuntimeError, 'session map'):
            internal.interact('tab-activity-map', Mock())

    def test_doom_scroll_chats_and_matched_return_to_the_original_tab(self):
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.object(internal.threading, 'Thread'))
        server = self.enterContext(patch.object(internal, 'ThreadingHTTPServer'))
        sessions = internal.inventory('doom-menu')
        self.assertEqual(sessions, internal.inventory('doom-scroll'))
        self.assertEqual([s['title'] for s in sessions if s['layout']['focused']], ['Trail guide'])
        self.assertEqual(sessions[1]['title'], 'Lake map')
        for action in ('doom-menu', 'doom-scroll', 'doom-exit', 'doom-alone'):
            with self.subTest(action=action):
                rows_expected = sessions[:1] if action == 'doom-alone' else sessions
                self.assertEqual(internal.inventory(action), rows_expected)
                self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
                internal.start(action, Mock())
                address, handler = server.call_args.args
                self.assertEqual(address, ('127.0.0.1', 0))
                examples = ('chat-hold', 'prompts', 'md-outline', 'searches')
                for session, example in zip(rows_expected, examples[:len(rows_expected)], strict=True):
                    self.assertTrue(session['live'] and not session.get('busy'))
                    req = Mock(path='/mobile/sessions/' + session['session_id'] + '?limit=100')
                    handler.do_GET(req)
                    rows = internal.messages(example)
                    self.assertEqual(session['message_count'], len(rows))
                    req.reply.assert_called_once_with(dict(session=session, messages=rows, more=False))
                touch, expected = Mock(), Mock()
                internal.interact(action, touch)
                internal.interact('chat-hold' if action == 'doom-menu' else 'map-hold', expected)
                if action != 'doom-menu':
                    expected('mousemove', 312 if action == 'doom-alone' else 228, 140, 'click', 1, 'sleep', '0.5')
                if action == 'doom-exit':
                    internal.interact('chat-hold', expected)
                self.assertEqual(touch.call_args_list, expected.call_args_list)

    def test_review_taps_use_the_sunset_reply_with_and_without_the_mode_bar(self):
        for action, y in [('doom-toggle', 334), ('doom-tap-exit', 424)]:
            with self.subTest(action=action):
                self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
                self.assertEqual(internal.inventory(action), internal.inventory('doom-scroll'))
                touch, expected = Mock(), Mock()
                internal.interact(action, touch)
                if action == 'doom-tap-exit':
                    internal.interact('doom-scroll', expected)
                expected('mousemove', 300, y, 'click', '--repeat', 2, '--delay', 200, 1)
                self.assertEqual(touch.call_args_list, expected.call_args_list)

    def test_backlog_stills_defer_then_hold_the_next_message_and_choose_row_six(self):
        for action in ('doom-backlog-menu', 'doom-backlog'):
            self.assertEqual(internal.inventory(action), internal.inventory('doom-toggle'))
            self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
        menu, switch, enter = Mock(), Mock(), Mock()
        internal.interact('doom-backlog-menu', menu)
        internal.interact('doom-backlog', switch)
        internal.interact('doom-toggle', enter)
        tap, settle, swipe, press = [call.args for call in menu.call_args_list]
        self.assertEqual(tap, enter.call_args.args)
        self.assertEqual(settle, ('sleep', '2.1'))
        self.assertEqual(swipe[:5], ('mousemove', 548, 510, 'mousedown', 1))
        self.assertEqual(swipe[-9:], ('mousemove', 228, 510, 'sleep', '0.12', 'mouseup', 1, 'sleep', '1.9'))
        self.assertEqual(press, ('mousemove', 255, 334, 'mousedown', 1, 'sleep', '0.9', 'mouseup', 1))
        self.assertEqual(switch.call_args_list[:-1], menu.call_args_list)
        # Native row center: 14 pt below the hold + 5 pt inset + 5.5 rows.
        y = press[2] + 2 * (14 + 5 + 5 * 44 + 22)
        switch.assert_called_with('sleep', '0.35', 'mousemove', 151, y, 'click', 1)

    def test_backlog_send_uses_the_single_chat_button_and_requires_the_held_post(self):
        action = 'doom-send'
        self.assertEqual(internal.inventory(action), internal.inventory('doom-alone'))
        self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.interact(action, self.fail)
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        pending = self.enterContext(patch.object(internal.PENDING_INPUT, 'wait', return_value=False))
        with self.assertRaisesRegex(RuntimeError, 'review input'):
            internal.interact(action, Mock())
        pending.return_value = True
        touch, menu = Mock(), Mock()
        internal.interact(action, touch)
        internal.interact('doom-backlog-menu', menu)
        self.assertEqual(touch.call_args_list[:3], menu.call_args_list[:3])
        self.assertEqual([call.args for call in touch.call_args_list[3:]], [
            ('mousemove', 390, 905, 'click', 1, 'sleep', '1.9'),
            ('mousemove', 240, 1524, 'click', 1, 'sleep', '0.25', 'type', internal.QUEUE_INPUTS[0]),
            ('sleep', '0.35', 'mousemove', 710, 1524, 'click', 1)])
        pending.assert_called_with(timeout=3)

    def test_review_priority_loads_dated_answers_then_swipes_once_from_the_original_chat(self):
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.object(internal.threading, 'Thread'))
        server = self.enterContext(patch.object(internal, 'ThreadingHTTPServer'))
        loaded = self.enterContext(patch.object(internal, 'REVIEW_LOADED', internal.threading.Event()))
        action = 'doom-priority'
        self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
        sessions = internal.inventory(action)
        self.assertEqual([s['title'] for s in sessions], ['Trail guide', 'Lake map', 'Packing list', 'Ferry times'])
        self.assertEqual([s['layout']['column'] for s in sessions], [1, 2, 3, 4])
        self.assertEqual([s['layout']['focused'] for s in sessions], [True, False, False, False])
        internal.start(action, Mock())
        _, handler = server.call_args.args
        chats = []
        for session in sessions:
            self.assertFalse(loaded.is_set())
            self.assertTrue(session['live'] and not session.get('busy'))
            req = Mock(path='/mobile/sessions/' + session['session_id'] + '?limit=100')
            handler.do_GET(req)
            rows = req.reply.call_args.args[0]['messages']
            self.assertEqual(session['message_count'], len(rows))
            chats.append(rows)
        self.assertTrue(loaded.is_set())
        original, unanswered, older, newer = chats
        self.assertEqual(original, internal.messages('chat-hold'))
        self.assertEqual(unanswered, [dict(seq=0, role='user', text='Plan a lakeside walk.')])
        for rows in (older, newer):
            self.assertEqual([row['role'] for row in rows], ['user', 'assistant'])
            self.assertTrue(rows[-1]['text'] and not rows[-1].get('tool_calls'))
        self.assertEqual([older[-1]['created_at'], newer[-1]['created_at']],
                         ['2025-01-01T10:00:00Z', '2025-01-01T11:00:00Z'])
        self.assertIn('6 PM', newer[-1]['text'])
        touch, expected = Mock(), Mock()
        internal.interact(action, touch)
        for x in (284, 340, 396, 228):
            expected('mousemove', x, 140, 'click', 1, 'sleep', '0.5')
        internal.interact('doom-scroll', expected)
        expected('mousemove', 486, 420, 'mousedown', 1, 'sleep', '0.08', 'mousemove', 486, 480,
                 'sleep', '0.08', 'mousemove', 486, 900, 'sleep', '0.15', 'mouseup', 1)
        self.assertEqual(touch.call_args_list, expected.call_args_list)
        with patch.object(loaded, 'wait', return_value=False), self.assertRaisesRegex(RuntimeError, 'review chats'):
            internal.interact(action, Mock())

    def test_tab_plus_and_map_share_the_middle_laptop_tab_and_header_plus(self):
        sessions = internal.inventory('tab-plus')
        self.assertEqual(sessions, internal.inventory('tab-plus-map'))
        self.assertTrue(all(s['host'] == 'Laptop' and s['live'] for s in sessions))
        self.assertEqual([(s['title'], s['layout']['workspace'], s['layout']['column']) for s in sessions],
                         [('Trail guide', 1, 1), ('Lake map', 1, 2), ('Packing list', 1, 3), ('Ferry times', 2, 1)])
        self.assertEqual(max(sessions, key=lambda s: s['transcript_bytes'])['title'], 'Lake map')

        def gestures(action):
            self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
            touch = Mock()
            internal.interact(action, touch)
            return [call.args for call in touch.call_args_list]

        opened = [('mousemove', 246, 142, 'click', 1, 'sleep', '0.5')] + gestures('start-tab')
        self.assertEqual(gestures('tab-plus'), opened)
        trail = ('sleep', '0.5', 'mousemove', 114, 142, 'click', 1, 'sleep', '0.5')
        self.assertEqual(gestures('tab-plus-map'), opened + [trail] + gestures('map-hold'))

    def test_tab_signals_use_the_same_header_and_plan_crop_in_both_appearances(self):
        for fixture, appearance in [('tab-signals', 'dark'), ('tab-phases', 'light')]:
            with self.subTest(fixture=fixture, appearance=appearance):
                scene = self.scene | dict(fixture=fixture, appearance=appearance, crop=[0, 82, 780, 260])
                render.validate(scene, self.pins, internal=True)
                with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                    args, env = phone.sandbox(scene, '/app', None)
                self.assertEqual(args[-1], fixture)
                self.assertEqual(env['JCODE_MOBILE_APPEARANCE'], appearance)
                self.assertEqual(env['JCODE_MOBILE_SIZE'], '390x844')

    def test_glass_reply_scrolls_a_long_answer_under_an_active_plan(self):
        session, = internal.inventory('glass-reply')
        self.assertEqual([t['status'] for t in session['todos']], ['completed', 'in_progress'])
        self.assertNotIn('todos', internal.inventory('read-reply')[0])
        rows = internal.messages('glass-reply')
        self.assertEqual(rows[:-1], internal.messages('read-reply'))
        self.assertEqual(rows[-1]['role'], 'assistant')
        touch = Mock()
        internal.interact('glass-reply', touch)
        touch.assert_called_once_with('mousemove', 380, 545, 'click', '--repeat', 2, '--delay', 30, 4)

    def test_prompt_glass_scrolls_from_the_top_over_a_bright_photo(self):
        self.assertEqual(internal.inventory('prompt-glass'), internal.inventory('glass-reply'))
        rows = internal.messages('prompt-glass')
        self.assertEqual([row['seq'] for row in rows], list(range(len(rows))))
        self.assertEqual([row['role'] for row in rows[:2]], ['user', 'assistant'])
        self.assertFalse(rows[1]['text'])
        with Image.open(io.BytesIO(base64.b64decode(rows[1]['images'][0]['data']))) as sheet:
            self.assertEqual(sheet.size, (1280, 930))
            self.assertEqual(sheet.getpixel((640, 465)), (255, 253, 248))
        touch = Mock()
        internal.interact('prompt-glass', touch)
        touch.assert_called_once_with('mousemove', 380, 815, 'click', '--repeat', 32, '--delay', 20, 4,
                                      'sleep', '0.4', 'click', '--repeat', 3, '--delay', 40, 5)

    def test_markdown_scenes_use_the_standard_phone_without_gestures_or_scaling(self):
        with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
            for fixture in ('md-outline', 'md-code', 'md-photo', 'md-multi', 'md-prompt',
                            'md-mermaid', 'md-mermaid-fallback'):
                with self.subTest(fixture=fixture):
                    self.assertEqual(phone.INTERNAL_DEVICES[fixture], (390, 844))
                    _, env = phone.sandbox(self.scene | {'fixture': fixture}, '/app', None)
                    self.assertNotIn('JCODE_MOBILE_TEXT_SCALE', env)
                    internal.interact(fixture, self.fail)
                    rows = internal.messages(fixture)
                    self.assertEqual([(r['seq'], r['role']) for r in rows], [(0, 'user'), (1, 'assistant')])

    def test_mermaid_comparisons_only_change_the_gesture(self):
        base = internal.messages('md-mermaid')
        self.assertIn('```mermaid\nflowchart TB', base[1]['text'])
        self.assertNotIn('images', base[1])
        for action in (*internal.MERMAID_ZOOM, *internal.MERMAID_TAPS):
            self.assertEqual(internal.messages(action), base)
            self.assertEqual(phone.INTERNAL_DEVICES[action], phone.INTERNAL_DEVICES['md-mermaid'])
            touch = Mock()
            internal.interact(action, touch)
            self.assertEqual(touch.call_count, 2 if action in {
                'md-mermaid-pan', 'md-mermaid-fit', 'md-mermaid-copy', 'md-mermaid-focus'} else 1)
        mixed = internal.messages('md-mermaid-fallback')[1]['text']
        self.assertIn('```mermaid\nflowchart LR', mixed)
        self.assertIn('```mermaid\nsequenceDiagram', mixed)

    def test_mermaid_keyboard_changes_only_reader_height(self):
        plain, keyboard = 'md-mermaid', 'md-mermaid-keyboard'
        self.assertEqual(internal.messages(plain), internal.messages(keyboard))
        self.assertEqual(phone.INTERNAL_DEVICES[plain], phone.INTERNAL_DEVICES[keyboard])
        with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
            for fixture, visible in ((plain, '0'), (keyboard, '1')):
                internal.interact(fixture, self.fail)
                _, env = phone.sandbox(self.scene | {'fixture': fixture}, '/app', None)
                self.assertEqual(env['JCODE_MOBILE_KEYBOARD'], visible)
                self.assertNotIn('JCODE_MOBILE_TEXT_SCALE', env)

    def test_markdown_preserves_nested_blocks_and_code_whitespace(self):
        outline = internal.messages('md-outline')[1]['text']
        self.assertTrue(outline.startswith('# '))
        self.assertRegex(outline, r'\*\*[^*]+\*\* .* \*[^*]+\*')
        for token in ('\n## ', '~~', '](https://', '- [x] ', '- [ ] ',
                      '\n  - ', '\n> ', '\n\n---\n\n', '\n1. ', '  \n   ', '\n2. '):
            self.assertIn(token, outline)
        code = internal.messages('md-code')[1]['text']
        self.assertIn('\n| :--- | ---: | :---: |\n', code)
        self.assertIn('`max_km`', code)
        self.assertRegex(code, r'\n~~~python\nfor .*\n    if .*\n        print.*\n~~~$')

    def test_wrapping_captions_share_the_photo_row_on_either_side(self):
        question, photo = internal.messages('md-photo')
        prompt, answer = internal.messages('md-prompt')
        self.assertNotIn('images', question)
        self.assertNotIn('images', answer)
        self.assertEqual(len(photo['images']), 1)
        self.assertEqual(photo['images'], prompt['images'])
        self.assertRegex(photo['text'], r'^\*\*.+\*\*.{40,}$')
        self.assertRegex(prompt['text'], r'^[^.!?\n]{40,}\?$')

    def test_two_local_images_have_distinct_captions_before_the_rich_reply(self):
        _, reply = internal.messages('md-multi')
        captions, body = reply['text'].split('\n\n')
        poster, banner = captions.splitlines()
        self.assertNotEqual(poster.partition(']')[0], banner.partition(']')[0])
        sizes = []
        for image, line, name in zip(reply['images'], (poster, banner), ('poster', 'banner'), strict=True):
            self.assertRegex(line, rf'^!\[[^\]]+\]\({name}\.png\)$')
            self.assertEqual(image['media_type'], 'image/png')
            with Image.open(io.BytesIO(base64.b64decode(image['data'], validate=True)), formats=['PNG']) as art:
                sizes.append(art.size)
                art.verify()
        self.assertEqual(sizes, [(1280, 800), (1280, 400)])
        self.assertIn('**wide crop**', body)
        self.assertIn('*full poster*', body)

    def test_tab_phases_only_changes_the_focused_plan(self):
        sessions = internal.inventory('tab-phases')
        original = internal.inventory('tab-signals')
        plan = sessions[0].pop('todos')
        original[0].pop('todos')
        self.assertEqual(sessions, original)
        self.assertEqual([(t['stage'], t['status']) for t in plan],
                         [(1, 'completed'), (2, 'completed'), (2, 'in_progress'), (3, 'pending')])

    def test_tab_signals_pair_history_sizes_across_linked_workspaces(self):
        sessions = internal.inventory('tab-signals')
        self.assertEqual({(s['host'], s['layout']['output']) for s in sessions}, {('Laptop', 1)})
        self.assertEqual([s['layout']['workspace'] for s in sessions], [1] * 4 + [2] * 4)
        self.assertEqual([s['transcript_bytes'] for s in sessions], [1024, 16384, 262144, 4194304] * 2)
        self.assertTrue(all(s['live'] and s['message_count'] > 0 for s in sessions))
        for i, session in enumerate(sessions):
            self.assertEqual(session['layout']['focused'], i == 0)
            self.assertEqual(session['layout']['active'], i == 0)
            self.assertEqual(session['busy'], i == 0)
        self.assertEqual(sessions[0]['todos'][0]['status'], 'in_progress')
        plans = [s['todos'] for s in sessions]
        self.assertEqual([(sum(t['status'] == 'completed' for t in plan), len(plan)) for plan in plans],
                         [(0, 4), (1, 4), (2, 4), (4, 4), (4, 4), (3, 4), (2, 4), (0, 0)])
        # The previous header recipe must still see its original single workspace.
        original = internal.inventory('chat-tabs')
        self.assertEqual(len(original), 8)
        self.assertTrue(all(s['layout']['workspace'] == 1 and 'transcript_bytes' not in s
                            and 'todos' not in s and 'busy' not in s for s in original))

    def signed_records(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (root / 'docs').mkdir()
        pins = {v: {k: x for k, x in pin.items() if k != 'staged'} for v, pin in self.pins.items()}
        (root / 'sources.json').write_text(json.dumps(pins))
        record = root / 'docs/TESTFLIGHT.md'
        self.enterContext(patch.object(previews, 'ROOT', root))
        self.enterContext(patch.object(previews, 'INTERNAL_SCENES', root))
        staged = '- **Signed for internal testing.**'
        confirmed = '- **Internal only.** `IN_BETA_TESTING`, no external groups.'

        def section(version, status, extra=''):
            pin = pins[version]
            return (f"## Build {version[6:]}\n{status}\n- Signed Mobile `{pin['revision']}`, "
                    f"Jcode `{pin['jcode_revision']}`, IPA SHA-256 `{pin['ipa_sha256']}`.{extra}\n")

        return record, pins, section, confirmed, staged

    def test_signed_after_requires_exact_sources_and_confirmed_baseline(self):
        scene = self.scene
        old, new = scene['before'], scene['after']
        record, pins, section, confirmed, staged = self.signed_records()
        text = section(old, confirmed) + section(new, staged)
        record.write_text(text)
        self.assertTrue(previews.internal_sources()[new]['staged'])
        record.write_text(section(old, staged) + section(new, staged))
        with self.assertRaisesRegex(ValueError, 'baseline'):
            render.validate(scene, previews.internal_sources(), internal=True)
        for invalid in (text.replace(staged, confirmed + ' Public Beta'),
                        text.replace(staged, ''), text.replace('no external groups', 'one external group'),
                        *(text.replace(pins[new][k], 'invalid') for k in ('revision', 'jcode_revision', 'ipa_sha256'))):
            record.write_text(invalid)
            with self.assertRaisesRegex(ValueError, 'internal-only'):
                previews.internal_sources()

    def test_later_public_release_preserves_the_exact_signed_internal_baseline(self):
        record, pins, section, _, staged = self.signed_records()
        old, new = self.scene['before'], self.scene['after']
        bid = '11111111-2222-4333-8444-555555555555'
        revision = pins[old]['revision']
        status = (f'- **Internal only.** At 09:02:29 UTC Apple confirmed iOS 1.0 build `{bid}` as '
                  '`VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups.')
        initial = section(old, status, ' JcodeTestFlightOrdinal `112`.').replace(
            '## Build 1', '## Build 1, example, December 21, 2026 (UTC)')
        promotion = ('- **External release.** At 12:13:14 UTC on December 21, 2026, App Store Connect '
                     'confirmed Public Beta membership and external `IN_BETA_TESTING` '
                     f'for build `{bid}`, mobile source `{revision}`.\n')
        next_build = section(new, staged)
        record.write_text(initial + next_build)
        before = previews.internal_sources()
        record.write_text(initial + promotion + next_build)
        self.assertEqual(previews.internal_sources(), before)
        self.assertEqual(before[old]['testflight_ordinal'], '112')
        render.validate(self.scene, previews.internal_sources(), internal=True)

        # Even with a verified promotion the internal ledger cannot be used as public pins.
        with (patch.object(previews, 'SCENES', previews.INTERNAL_SCENES),
              self.assertRaisesRegex(ValueError, 'Invalid source pins')):
            previews.sources()
        public = record.parent / 'public'
        public.mkdir()
        self.enterContext(patch.object(previews, 'SCENES', public))
        public_pin = {k: pins[old][k] for k in previews.PIN_LENGTHS}
        (public / 'sources.json').write_text(json.dumps({old: public_pin}))
        self.assertEqual(previews.sources(), {old: public_pin})
        self.assertNotIn('ipa_sha256', previews.sources()[old])
        labeled = previews.sources(labels=True)[old]
        self.assertEqual(labeled, public_pin | {'display_ordinal': '112'})
        self.assertEqual(previews._linux_pin(labeled), public_pin)
        for invalid in ('`0112`', '`112` JcodeTestFlightOrdinal `113`', '`unknown`'):
            record.write_text(initial.replace('`112`', invalid) + promotion + next_build)
            with self.assertRaisesRegex(ValueError, 'JcodeTestFlightOrdinal'):
                previews.sources(labels=True)
        record.write_text(initial.replace(' JcodeTestFlightOrdinal `112`.', '') + promotion + next_build)
        self.assertEqual(previews.sources(labels=True), {old: public_pin})

        for wrong in (promotion.replace(bid, '99999999-2222-4333-8444-555555555555'),
                      promotion.replace(revision, pins[new]['revision']),
                      promotion.replace('12:13:14', '09:02:29'), promotion.replace('21,', '20,'),
                      promotion.replace('12:13:14', '25:00:00'), promotion + promotion,
                      promotion.replace('**External release.** ', ''),
                      promotion.replace('external `IN_BETA_TESTING`', 'external `IN_BETA_REVIEW`')):
            with self.subTest(wrong=wrong):
                record.write_text(initial + wrong + next_build)
                with self.assertRaises(ValueError):
                    previews.internal_sources()
                with self.assertRaises(ValueError):
                    previews.sources()
        for wrong in (initial.replace(status, staged), initial.replace('no external', 'one external'),
                      initial.replace(revision, 'invalid'), initial.replace(bid, 'invalid'),
                      initial + f'- Signed Mobile `{pins[new]["revision"]}`.\n',
                      initial.replace('IPA SHA-256', 'wrong digest'), initial.replace('Jcode `', 'other `')):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                record.write_text(wrong + promotion + next_build)
                previews.internal_sources()

    def test_version_label_uses_only_the_signed_ordinal_of_each_build(self):
        record, _, section, confirmed, staged = self.signed_records()
        scene = self.scene | {'fixture': 'version-label'}
        old, new = scene['before'], scene['after']
        marker = ' JcodeTestFlightOrdinal `128`.'
        for before in ('', ' JcodeTestFlightOrdinal `127`.'):
            record.write_text(section(old, confirmed, before) + section(new, staged, marker))
            pins = previews.internal_sources()
            render.validate(scene, pins, internal=True)
            expected = {'CFBundleVersion': '1'}
            if before:
                expected['JcodeTestFlightOrdinal'] = '127'
            self.assertEqual(plistlib.loads(previews.installed_plist(scene, 'before', pins)), expected)
            after = previews.installed_plist(scene, 'after', pins)
            self.assertTrue(after.startswith(b'<?xml'))
            self.assertEqual(plistlib.loads(after), {'CFBundleVersion': '2', 'JcodeTestFlightOrdinal': '128'})
            with self.assertRaisesRegex(ValueError, 'shared inputs'):
                render.validate(scene | {'testflight_ordinal': '1'}, pins, internal=True)
        malformed = ('0', '012', '-2', '１２', '1.0', '1234567890', '42 ', '<string>1</string>')
        for invalid in ('', '\n' + marker, marker * 2, *(marker.replace('128', x) for x in malformed)):
            with self.subTest(invalid=invalid), self.assertRaisesRegex(ValueError, 'JcodeTestFlightOrdinal'):
                record.write_text(section(old, confirmed, marker) + section(new, staged, invalid))
                render.validate(scene, previews.internal_sources(), internal=True)
        for build in ('build-0', 'build-01', 'build-12345678901'):
            with self.subTest(build=build), self.assertRaisesRegex(ValueError, 'build number'):
                previews.installed_plist(scene | {'before': build}, 'before', pins)
        pins[old]['testflight_ordinal'] = 127
        with self.assertRaisesRegex(ValueError, 'JcodeTestFlightOrdinal'):
            render.validate(scene, pins, internal=True)

    def test_version_label_mounts_xml_beside_preview_without_touching_artifacts(self):
        scene = self.scene | {'fixture': 'version-label'}
        self.assertEqual(internal.messages('version-label'), [])
        internal.interact('version-label', self.fail)
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        binary = root / 'jcode-mobile'
        binary.write_bytes(b'unchanged')
        xml = previews.installed_plist(scene, 'before', self.pins)
        with (patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]),
              patch.object(phone.subprocess, 'run', side_effect=RuntimeError('no GUI')) as launch):
            with self.assertRaisesRegex(ValueError, 'plist'):
                phone.capture(scene, binary)
            launch.assert_not_called()
            with self.assertRaisesRegex(RuntimeError, 'no GUI'):
                phone.capture(scene, binary, xml)
        args = launch.call_args.args[0]
        index = args.index('/Info.plist')
        self.assertEqual(args[index - 2:index], ['--ro-bind-data', '0'])
        index = args.index('/preview')
        self.assertEqual(args[index - 2:index], ['--ro-bind', str(binary)])
        self.assertEqual(launch.call_args.kwargs['input'], xml)
        self.assertEqual(list(root.iterdir()), [binary])
        self.assertEqual(binary.read_bytes(), b'unchanged')

    def test_voice_signal_uses_24_fixed_pcm_windows_and_never_releases(self):
        import struct
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            phone._start_mic('voice-signal')
        self.assertEqual(phone.INTERNAL_DEVICES['voice-signal'], phone.INTERNAL_DEVICES['voice'])
        frames = list(struct.iter_unpack('<800h', internal.voice_pcm()))
        self.assertEqual(len(frames), 24)
        self.assertEqual(max(map(abs, frames[0])), 0)
        self.assertGreater(max(map(abs, frames[14])), 10000)
        self.assertTrue(all(sum(frame) == 0 for frame in frames))
        touch = Mock()
        phone._interact_mic('voice-signal', touch)
        self.assertIn('mousedown', touch.call_args.args)
        self.assertNotIn('mouseup', touch.call_args.args)

    def test_mic_stills_keep_separate_audiences_and_fixed_inputs(self):
        for prefix, private in (('voice', True), ('dictation', False)):
            for state in ('starting', 'starting-large', 'auto', 'off'):
                action = f'{prefix}-{state}'
                scene = self.scene | dict(fixture=action)
                if not private:
                    scene.update(published_at='2026-12-20T00:00:00Z')
                with self.subTest(action=action), patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                    render.validate(scene, self.pins, internal=private)
                    for change in (dict(draft=' '), dict(video='observe'), dict(samples=1)):
                        with self.assertRaises(ValueError):
                            render.validate(scene | change, self.pins, internal=private)
                    args, env = phone.sandbox(scene, '/app', None)
                    self.assertEqual('/internal.py' in args, private)
                    self.assertEqual(env['JCODE_MOBILE_KEYBOARD'], '0')
                    self.assertEqual(env.get('JCODE_MOBILE_TEXT_SCALE'), '1.8' if state == 'starting-large' else None)
                    self.assertEqual(env.get('JCODE_MOBILE_DEMO'), 'todos' if state in ('auto', 'off') else None)
                    self.assertFalse({'DISPLAY', 'JCODE_MOBILE_SEND', 'JCODE_MOBILE_USE_CLI_ACCOUNT'} & env.keys())

    def test_wait_for_first_sample_holds_the_signal_gesture_with_an_empty_open_pipe(self):
        signal = Mock()
        phone._interact_mic('voice-signal', signal)
        for action in ('voice-starting', 'voice-starting-large', 'dictation-starting', 'dictation-starting-large'):
            with self.subTest(action=action), self.assertRaisesRegex(RuntimeError, 'namespace'):
                phone._start_mic(action)
            with (patch.object(phone, '__file__', '/phone.py'), patch.object(Path, 'is_file', return_value=True),
                  patch.object(Path, 'mkdir'), patch.object(Path, 'chmod'), patch.object(Path, 'write_bytes') as pcm,
                  patch.object(Path, 'write_text') as reader, patch.dict(phone.os.environ, PATH='/bin'),
                  patch('socket.create_server') as server, patch('atexit.register'), patch.object(phone, '_profile')):
                phone._start_mic(action)
                server.assert_called_once_with(('127.0.0.1', 0))
                pcm.assert_called_once_with(b'')
                self.assertIn('exec sleep 15', reader.call_args.args[0])
                self.assertEqual(phone.os.environ['PATH'], '/tmp/audio:/bin')
            touch = Mock()
            phone._interact_mic(action, touch)
            self.assertEqual(touch.call_args_list, signal.call_args_list)

    def test_mic_settings_use_the_signed_out_footer_and_only_off_taps_the_baseline_gap(self):
        for prefix in ('voice', 'dictation'):
            auto, off = Mock(), Mock()
            for state, touch in (('auto', auto), ('off', off)):
                action = f'{prefix}-{state}'
                with patch.object(phone, '_profile', self.fail), patch('socket.create_server', self.fail):
                    phone._start_mic(action)
                with patch.object(phone, '_wait_mic_row') as ready:
                    phone._interact_mic(action, touch)
                    self.assertEqual(ready.call_count, 2)
            self.assertEqual(auto.call_count, 2)
            self.assertEqual(auto.call_args.args[-5:], ('mousemove', 200, 1568, 'click', 1))
            self.assertEqual(off.call_args_list[:-1], auto.call_args_list)
            self.assertEqual(off.call_args.args[-5:], ('mousemove', 390, 1252, 'click', 1))

    def test_github_previews_use_only_offline_settings(self):
        self.enterContext(patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]))
        for action in phone.GITHUB:
            scene = dict(self.scene, fixture=action, crop=[0, 0, 780, 1688])
            render.validate(scene, self.pins, internal=True)
            args, env = phone.sandbox(scene, Path('/preview'), None)
            self.assertIn('--unshare-all', args)
            self.assertEqual(env['JCODE_MOBILE_DEMO'], f'todos-{action}')
            self.assertEqual(env['JCODE_MOBILE_DIAGNOSTICS_OFF'], '1')
            self.assertNotIn('JCODE_MOBILE_OPEN_URL', env)
            self.assertNotIn(action, phone.DEVICES)

    def test_settings_disclosures(self):
        for action, y in [('settings-home', None), ('settings-account', 318), ('settings-guide', 585),
                          *((name, None) for name in phone.GITHUB),
                          ('settings-devices', 380), ('settings-cloud', 484),
                          ('clear-menu', None), ('clear-confirm', 1360)]:
            with (self.subTest(action=action), patch.object(phone, 'start_display'),
                  patch.object(phone, 'launch') as launch, patch.object(phone.time, 'sleep'),
                  patch.object(phone, '_profile', self.fail), patch.object(phone, '_xdotool') as touch,
                  patch.object(phone, '_wait_mic_row') as ready, patch('PIL.ImageGrab.grab') as grab,
                  patch.dict(phone.os.environ, DISPLAY=':private', JCODE_MOBILE_SIZE='390x844')):
                launch.return_value.poll.return_value = None
                grab.return_value.convert.return_value.getextrema.return_value = (0, 255)
                phone._inside(action)
                expected = Mock()
                if action.startswith('clear-'):
                    ready.assert_not_called()
                    expected('mousemove', 360, 142, 'mousedown', 1, 'sleep', '0.9', 'mouseup', 1)
                    if y is not None:
                        expected('sleep', '0.7', 'mousemove', 180, y, 'click', 1)
                else:
                    ready.assert_called_with(137, (63, 116), (394, 444))
                    phone._open_settings(expected)
                    if y is not None:
                        expected('mousemove', 390, y, 'click', 1)
                self.assertEqual(touch.call_args_list, expected.call_args_list)

    def test_unsettled_settings_never_taps_the_mic_toggle(self):
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            phone._wait_mic_row(1568, (140, 220))
        touch = Mock()
        with (patch.object(phone, '__file__', '/phone.py'), patch.object(Path, 'is_file', return_value=True),
              patch.object(phone.time, 'monotonic', side_effect=[0, 1, 2, 3, 8]), patch.object(phone.time, 'sleep'),
              patch.dict(phone.os.environ, DISPLAY=':private'), patch('PIL.ImageGrab.grab') as grab):
            grab.return_value = Image.new('L', (780, 10), 255)
            grab.return_value.putpixel((160, 5), 0)  # The footer is ready.
            grab.return_value.putpixel((34, 5), 0)  # A single edge is not the settled screen.
            with self.assertRaisesRegex(RuntimeError, 'did not settle'):
                phone._interact_mic('voice-off', touch)
            self.assertEqual(touch.call_count, 2)
            self.assertEqual(grab.call_args.kwargs['xdisplay'], ':private')

    def test_fitted_and_offset_maps_use_the_same_six_app_cards_without_a_server(self):
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.object(internal, 'ThreadingHTTPServer', side_effect=AssertionError('server')))
        for action in ('session-map', 'session-map-offset'):
            with self.subTest(action=action), patch.dict(internal.os.environ, {}, clear=True):
                self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
                profile, touch = Mock(), Mock()
                self.assertTrue(internal.start(action, profile).is_set())
                profile.assert_called_once_with({'api_base': 'http://127.0.0.1:9', 'api_key': '',
                                                 'name': 'Offline preview'})
                settings = {'JCODE_MOBILE_MAP': '1', 'JCODE_MOBILE_TABS': '6'}
                internal.interact(action, touch)
                if action == 'session-map':
                    touch.assert_not_called()
                else:
                    settings['JCODE_MOBILE_MOUSE'] = '1'
                    touch.assert_called_once_with('mousemove', 710, 910, 'mousedown', 1, 'sleep', '0.1',
                                                  'mousemove', 518, 630, 'sleep', '0.2', 'mouseup', 1)
                self.assertEqual(dict(internal.os.environ), settings)

    def test_common_repos_includes_repeat_cloud_use_and_a_live_computer(self):
        catalog = internal.repo_catalog()
        self.assertEqual(catalog['ev'], 'sessions')
        cloud = catalog['sessions']
        laptop = internal.inventory('common-repos')
        self.assertEqual(len({s['session_id'] for s in cloud + laptop}), len(cloud + laptop))
        self.assertEqual(sum(s['user_connected'] for s in cloud), 2)
        self.assertFalse(any(s['status'] == 'running' for s in cloud))
        counts = Counter(s['working_dir'] for s in cloud) + Counter(s['cwd'] for s in laptop)
        self.assertEqual(counts.most_common(), [('/projects/trail-guide', 8), ('/projects/lake-map', 6),
                                                ('/projects/ferry-times', 4), ('/projects/field-notes', 2)])
        receiver, = [s for s in laptop if s['source'] == 'local' and s['live']]
        self.assertTrue(receiver['context']['session_actions'])
        self.assertEqual((receiver['host'], receiver['cwd']), ('Laptop', '/projects/lake-map'))
        self.assertTrue(receiver['context']['account_usage'][0]['windows'])
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.start('common-repos', self.fail)
        touch = Mock()
        internal.interact('common-repos', touch)
        touch.assert_called_once_with('mousemove', 830, 140, 'click', 1)

    def test_ranked_folders_share_recent_history_and_regular_phone(self):
        now = 1_800_000_000
        with patch.object(internal.time, 'time', return_value=now):
            laptop = internal.inventory('new-tab-ranked')
            for action in set(internal.RANKED) - set(internal.SAVED):
                self.assertNotIn(action, phone.DEVICES)
                self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
                self.assertEqual(internal.inventory(action), laptop)
            cloud = internal.ranked_catalog()['sessions']
        old = [s for s in cloud if s['working_dir'] == '/projects/trail-guide']
        self.assertGreater(len(old), len(laptop))
        self.assertGreater(len({s['working_dir'] for s in cloud}), 7)
        self.assertTrue(all(s['updated_at_ms'] <= now * 1000 - 28 * 86_400_000 for s in old))
        self.assertTrue(all(0 < now * 1000 - s['updated_at_ms'] < 3_600_000 for s in laptop))
        self.assertFalse(any(s['user_connected'] for s in cloud))

    def test_saved_folder_opens_only_after_second_tap(self):
        with patch.object(internal.time, 'time', return_value=1_800_000_000):
            rows = internal.inventory('new-tab-saved')
            self.assertEqual(rows, internal.inventory('new-tab-saved-chats'))
        saved = [s for s in rows if s['cwd'] == '/projects/ridge-walk']
        self.assertEqual(len({s['title'] for s in saved}), 5)
        self.assertTrue(all(s['host'] == 'Laptop' and s['source'] == 'local' and not s['live']
                            and s['message_count'] > 0 for s in saved))
        self.assertTrue(any(s['live'] for s in rows))
        opened, chats = Mock(), Mock()
        internal.interact('new-tab-saved', opened)
        internal.interact('new-tab-saved-chats', chats)
        opened.assert_called_once_with('mousemove', 730, 140, 'click', 1)
        self.assertEqual(chats.call_args_list[:-1], opened.call_args_list)
        chats.assert_called_with('sleep', '0.75', 'mousemove', 650, 812, 'click', 1)

    def test_ranked_folders_scroll_before_inline_tap_then_show_extra_rows(self):
        touch = Mock()
        internal.interact('new-tab-expanded', touch)
        opened, scroll, tap, more = touch.call_args_list
        self.assertEqual(opened.args, ('mousemove', 730, 140, 'click', 1))
        self.assertEqual((scroll.args[-1], tap.args[-1], more.args[-1]), (5, 1, 5))
        for action, expected in [('new-tab-ranked', [opened]), ('new-tab-inline', [opened, scroll])]:
            touch.reset_mock()
            internal.interact(action, touch)
            self.assertEqual(touch.call_args_list, expected)

    def test_private_steps_only_show_inert_suggestions(self):
        self.assertEqual(phone.INTERNAL_DEVICES['private-steps'], (390, 844))
        self.assertNotIn('private-steps', phone.DEVICES)
        prompt, answer = internal.messages('private-steps')
        self.assertEqual(prompt['role'], 'user')
        self.assertIn('](jcode-private://step/resume)', answer['text'])
        self.assertIn('](jcode-private://step/down)', answer['text'])
        self.assertNotIn('ticket', answer['text'])
        internal.interact('private-steps', self.fail)

    def test_review_suggestion_is_only_chat_text_without_a_tap(self):
        prompt, answer = internal.messages('review-link')
        self.assertEqual(prompt['role'], 'user')
        self.assertIn('](jcode-private://review/shop.example)', answer['text'])
        internal.interact('review-link', self.fail)

    def test_new_tab_places_and_home_use_private_receivers_and_real_taps(self):
        for action in ('new-tab-places', 'new-tab-home'):
            self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
            self.assertNotIn(action, phone.DEVICES)
            with self.assertRaisesRegex(RuntimeError, 'namespace'):
                internal.start(action, self.fail)
            rows = internal.inventory(action)
            live = [row for row in rows if row['live']]
            receiver = live[0]
            self.assertEqual((receiver['session_id'], receiver['host']), ('map-0', 'Laptop'))
            self.assertTrue(receiver['context']['session_actions'])
            touch = Mock()
            internal.interact(action, touch)
            taps = [call.args for call in touch.call_args_list]
            self.assertEqual(taps[0], ('mousemove', 730, 140, 'click', 1))
            if action == 'new-tab-places':
                self.assertEqual(len(taps), 1)
                self.assertEqual([row['host'] for row in live], ['Laptop', 'Studio'])
                self.assertNotIn('cwd', live[1])
                self.assertTrue(live[1]['context']['session_actions'])
                self.assertEqual(receiver['cwd'], '/projects/lake-map')
                usage = receiver['context']['account_usage']
                self.assertEqual([row['email'] for row in usage], ['a***@example.invalid'])
            else:
                self.assertEqual(rows, [receiver])
                self.assertNotIn('cwd', receiver)
                self.assertNotIn('account_usage', receiver['context'])
                self.assertEqual(taps[1:], [('sleep', '0.75', 'mousemove', 390, 610, 'click', 1)])

    def test_repo_gestures_page_or_type_without_sending(self):
        self.assertEqual(internal.REPOS, phone.REPOS)
        catalog = internal.repo_catalog(long_list=True)['sessions']
        self.assertGreater(len({row['working_dir'] for row in catalog}), 12)
        receiver, = [s for s in internal.inventory('repo-start') if s['live']]
        self.assertEqual(receiver['session_id'], 'map-0')
        self.assertNotIn('account_usage', receiver['context'])
        for action in ('more-folders', 'repo-start'):
            with self.assertRaisesRegex(RuntimeError, 'namespace'):
                internal.start(action, self.fail)
            touch = Mock()
            internal.interact(action, touch)
            self.assertEqual(touch.call_args_list[0].args, ('mousemove', 830, 140, 'click', 1))
            gestures = [item for call in touch.call_args_list for item in call.args]
            self.assertNotIn('Return', gestures)
            self.assertEqual('type' in gestures, action == 'repo-start')
            self.assertEqual(gestures[-1], 5 if action == 'more-folders' else 1)

    def test_environment_sidebar_and_idle_guests_are_not_inferred_from_the_publisher(self):
        for name in ('sandbox-availability', 'environment-sidebar'):
            self.assertEqual(phone.INTERNAL_DEVICES[name], (390, 844))
        sessions = internal.inventory('environment-sidebar')
        self.assertEqual([s['host'] for s in sessions], ['Laptop'] * 3)
        empty, guest, device = [s['context']['execution_environments'] for s in sessions]
        self.assertEqual(empty, [])
        self.assertEqual(guest, [dict(kind='sandbox', name='Sandbox 1', state='idle')])
        self.assertEqual(device, [dict(kind='device', name='buildbox', state='idle')])
        session, = internal.inventory('sandbox-availability')
        self.assertEqual(session['context']['execution_environments'],
                         [*guest, dict(kind='sandbox', name='Sandbox 2', state='offline')])
        self.assertEqual(internal.messages('environment-sidebar'), internal.messages('sandbox-availability'))
        original, activity = Mock(), Mock()
        internal.interact('sidebar', original)
        internal.interact('environment-sidebar', activity)
        self.assertEqual(original.call_args_list, activity.call_args_list)

    def test_sandbox_composer_and_sidebar_share_one_live_turn_before_the_reply(self):
        for action in ('sandbox-working', 'sandbox-sidebar'):
            self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
        session, = internal.inventory('sandbox-working')
        rows = internal.messages('sandbox-working')
        self.assertEqual(internal.inventory('sandbox-sidebar'), [session])
        self.assertEqual(internal.messages('sandbox-sidebar'), rows)
        self.assertTrue(session['live'] and session['busy'] and session['layout']['focused'])
        self.assertEqual((session['source'], session['host']), ('local', 'Laptop'))
        context = session['context']
        self.assertEqual((context['runtime'], context['execution_machine']), ('serverless', 'sandbox'))
        self.assertEqual(session['message_count'], len(rows))
        self.assertEqual(rows[:-1], internal.messages('read-reply'))
        self.assertEqual(rows[-1], dict(seq=len(rows) - 1, role='user', text=internal.QUEUE_INPUTS[0]))
        internal.interact('sandbox-working', self.fail)
        sidebar, sandbox = Mock(), Mock()
        internal.interact('sidebar', sidebar)
        internal.interact('sandbox-sidebar', sandbox)
        self.assertEqual(sandbox.call_args_list, sidebar.call_args_list)

    def test_pull_refresh_holds_the_standard_drag_without_reconnecting(self):
        self.assertEqual(phone.INTERNAL_DEVICES['pull-refresh'], phone.INTERNAL_DEVICES['refresh-photo'])
        touch = Mock()
        internal.interact('pull-refresh', touch)
        touch.assert_called_once_with('mousemove', 380, 940, 'mousedown', 1, 'sleep', '0.08',
                                      'mousemove', 380, 1010, 'sleep', '0.09', 'mousemove', 380, 1400)

    def test_refresh_starts_with_a_visible_photo_then_replays_its_same_tool_without_bytes(self):
        before = internal.photo_history(refreshed=False)
        after = internal.photo_history(refreshed=True)
        self.assertEqual(before['ev'], after['ev'])
        self.assertEqual(before['messages'], after['messages'][:-1])
        self.assertEqual(before['images'][0]['anchor']['id'], before['messages'][-1]['tool']['id'])
        self.assertTrue(before['images'][0]['data'])
        self.assertEqual(after['images'], [])
        self.assertEqual(after['messages'][-1]['role'], 'assistant')

    def test_media_scenes_require_the_private_picker_and_use_the_exact_generated_photo(self):
        self.assertEqual(phone.MEDIA, internal.MEDIA)
        for action in internal.MEDIA:
            with self.assertRaisesRegex(RuntimeError, 'namespace'):
                internal.interact(action, self.fail)
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.dict(internal.os.environ, {}, clear=True))
        self.enterContext(patch.object(internal, '_wait_for_ink'))
        for action in internal.MEDIA:
            with self.subTest(action=action), patch.object(Path, 'write_bytes') as write, \
                    patch.object(Path, 'write_text') as submit:
                self.assertTrue(internal.start(action, self.fail).is_set())
                self.assertEqual(internal.os.environ, {'JCODE_MOBILE_ATTACH': '/tmp/night.png'})
                data, = write.call_args.args
                with Image.open(io.BytesIO(data), formats=['PNG']) as image:
                    large = action in ('media-loading', 'media-submitted')
                    self.assertEqual(image.size, (5040, 3780) if large else (336, 252))
                    self.assertEqual(image.getpixel((0, 0)), (0, 0, 0))
                touch = Mock()
                internal.interact(action, touch)
                steps = [call.args for call in touch.call_args_list]
                sending = action in internal.MEDIA_SEND
                self.assertEqual(steps.count(('mousemove', 710, 1524, 'click', 1)), int(sending))
                self.assertEqual(steps[-1][-4:] == (340, 524, 'click', 1), action == 'media-models')
                if not sending:
                    submit.assert_not_called()
                    continue
                body, = submit.call_args.args
                self.assertLess(len(body), 250 * 1024)  # Leave room for SDK fields under LIMIT.
                self.assertEqual(json.loads(body), dict(content=internal.MEDIA_TEXT,
                    images=[['image/png', base64.b64encode(data).decode('ascii')]],
                    login_failure=action in ('media-login', 'media-models')))

    def test_auth_preview_waits_for_the_empty_chat_and_passive_read_without_sending(self):
        account = dict(api_base='http://127.0.0.1:9876', email='preview@example.invalid')
        for action, method in [('auth-oauth', 'oauth'), ('auth-api-key', 'api_key')]:
            with (self.subTest(action=action), patch.object(phone, 'start_display'), patch.object(phone.time, 'sleep'),
                  patch.object(phone, '_xdotool', self.fail), patch.object(phone, '_profile') as profile,
                  patch.object(phone, 'launch') as launch, patch.object(phone.subprocess, 'Popen') as start,
                  patch.object(phone, '_wait_stage') as wait, patch('PIL.ImageGrab.grab') as grab,
                  patch.dict(phone.os.environ, DISPLAY=':private', JCODE_MOBILE_SIZE='390x844', clear=True)):
                start.return_value.stdout.readline.return_value = json.dumps(dict(account=account))
                launch.return_value.poll.return_value = None
                grab.return_value.convert.return_value.getextrema.return_value = (0, 255)
                phone._inside(action)
                profile.assert_called_once_with(account)
                self.assertEqual(start.call_args.args[0][:3], ['/fixture', '--history-size', '0'])
                self.assertEqual(start.call_args.kwargs['env']['MOBILE_PREVIEW_METHOD'], method)
                self.assertNotIn('MOBILE_PREVIEW_METHOD', phone.os.environ)
                self.assertEqual([call.args[1] for call in wait.call_args_list],
                                 ['api_create', 'api_runtime', 'api_history', 'auth_poll'])

    def test_media_and_auth_simulators_are_private_variants_of_the_baseline_only(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        examples = root / 'crates/jcode-mobile-core/examples'
        examples.mkdir(parents=True)
        stock = examples / (previews.FIXTURE + '.rs')
        stock.write_text('unexpected simulator')
        for example in (previews.MEDIA_FIXTURE, previews.AUTH_FIXTURE):
            with self.assertRaisesRegex(ValueError, 'simulator'):
                previews._simulator_example(root, example)
        original = (previews.ROOT / 'crates/jcode-mobile-core/examples' / stock.name).read_text()
        stock.write_text(original)
        for example in (previews.MEDIA_FIXTURE, previews.AUTH_FIXTURE):
            previews._simulator_example(root, example)
        self.assertEqual(stock.read_text(), original)
        variant = (examples / (previews.MEDIA_FIXTURE + '.rs')).read_text()
        self.assertIn(previews.MEDIA_REQUEST, variant)
        self.assertNotIn('session_exec-', variant)
        self.assertLess(variant.index('message_accepted'), variant.index('invalid_request'))
        self.assertLess(variant.index('invalid_request'), variant.index('turn_done'))
        auth = (examples / (previews.AUTH_FIXTURE + '.rs')).read_text()
        self.assertNotIn('"send_message"', auth)
        self.assertIn('"sessions":[]', auth)
        self.assertIn('"ev":"model_info"', auth)
        self.assertIn('"auth_method":std::env::var("MOBILE_PREVIEW_METHOD")', auth)
        poll = auth.split('"runtime_command" if')[1].split('"get_history" =>')[0]
        self.assertIn('req["args"] == json!(["mobile_session"])', poll)
        self.assertIn('"mobile_session":true, "session_id":sid, "provider":"openai", "model":"gpt-5.1"', poll)
        self.assertNotIn('auth_method', poll)
        self.enterContext(patch.object(previews, 'internal_sources', return_value=self.pins))
        prepare = self.enterContext(patch.object(previews, 'prepare'))
        paths = []
        folder = root / self.scene['after']
        folder.mkdir()
        for fixture in (*phone.MEDIA, *phone.AUTH):
            recipe = self.scene | dict(fixture=fixture, title='Night', caption='Caption',
                                       alt_before='Before', alt_after='After')
            if fixture in phone.AUTH:
                with self.assertRaisesRegex(ValueError, 'stills'):
                    render.validate(recipe | dict(video='observe'), self.pins, internal=True)
            path = folder / f'{fixture}.json'
            path.write_text(json.dumps(recipe))
            paths.append(str(path))
        render.main(['--internal', '--prepare', '--jcode', 'sibling', '--artifacts', 'bins', *paths])
        prepare.assert_called_once_with(Path('bins'), Path('sibling'),
            {'build-1', 'build-2', previews.MEDIA_PREFIX + 'build-1', previews.AUTH_PREFIX + 'build-1'}, self.pins)

    def test_media_stills_reject_blank_or_mistimed_thumbnails(self):
        frame = Image.new('RGB', (780, 1688), 'black')
        with self.assertRaisesRegex(RuntimeError, 'loading state'):
            internal.check_media('media-loading', frame)
        frame.putpixel((80, 1368), (255, 255, 255))
        internal.check_media('media-loading', frame)
        with self.assertRaisesRegex(RuntimeError, 'loading state'):
            internal.check_media('media-draft', frame)
        with Image.open(io.BytesIO(internal._night_png(large=False))) as art:
            frame.paste(art.resize((112, 84)), (32, 1326))
            frame.paste(art.resize((192, 144)), (80, 222))
        internal.check_media('media-draft', frame)
        internal.check_media('media-login', frame)
        for action in ('media-loading', 'media-submitted'):
            with self.assertRaisesRegex(RuntimeError, 'loading state'):
                internal.check_media(action, frame)

    def test_only_the_held_submission_can_record_the_matched_send(self):
        scene = self.scene | dict(fixture='media-submitted', video='send-photo', crop=[0, 196, 780, 1428])
        render.validate(scene, self.pins, internal=True)
        plan = render.gestures.timeline('send-photo', scene['fixture'], scene['crop'])
        self.assertEqual([p for p in plan.samples if p], [(710, 1524)] * 2)
        self.assertLess(max(i for i, p in enumerate(plan.samples) if p), plan.poster)
        for change in (dict(fixture='media-login'), dict(fixture='media-draft'),
                       dict(video='observe'), dict(crop=[0, 196, 780, 500])):
            with self.assertRaises(ValueError):
                render.validate(scene | change, self.pins, internal=True)

    def test_queue_combined_done_then_one_history_echo(self):
        action = 'queue-combined'
        self.assertEqual(phone.INTERNAL_DEVICES[action], (390, 844))
        with self.assertRaises(RuntimeError):
            internal.interact(action, self.fail)
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.object(internal.threading, 'Thread'))
        for name in ('COMBINED_FIRST', 'COMBINED_HISTORY'):
            self.enterContext(patch.object(internal, name, internal.threading.Event()))
        server = self.enterContext(patch.object(internal, 'ThreadingHTTPServer'))
        internal.start(action, Mock())
        address, handler = server.call_args.args
        self.assertEqual(address, ('127.0.0.1', 0))

        def post(text, **extra):
            body = json.dumps(dict(kind='message', session_id='trail-0', text=text) | extra).encode()
            req = Mock(path='/mobile/commands', headers={'Content-Length': str(len(body))}, rfile=io.BytesIO(body))
            handler.do_POST(req)
            return req

        def history():
            req = Mock(path='/mobile/sessions/trail-0')
            handler.do_GET(req)
            return req.reply.call_args.args[0]

        first, second = internal.QUEUE_INPUTS
        post(second).send_error.assert_called_once_with(405)
        post(first, session_id='trail-1').send_error.assert_called_once_with(405)
        one = post(first).reply.call_args.args[0]['command']
        self.assertTrue(internal.COMBINED_FIRST.is_set())
        self.assertEqual(history()['messages'], internal.messages(action))
        self.assertFalse(internal.COMBINED_HISTORY.is_set())
        post(first).send_error.assert_called_once_with(405)
        two = post(second, supports_inline_html=True).reply.call_args.args[0]['command']
        self.assertNotEqual(one['command_id'], two['command_id'])
        for receipt in (one, two):
            self.assertEqual(receipt['status'], 'done')
            self.assertEqual(receipt['session_id'], 'trail-0')
        self.assertFalse(internal.COMBINED_HISTORY.is_set())
        post(second).send_error.assert_called_once_with(405)
        result = history()
        self.assertTrue(internal.COMBINED_HISTORY.is_set())
        self.assertEqual(result['messages'], internal.messages(action) + [
            dict(seq=2, role='user', text=first + '\n\n' + second)])
        self.assertEqual(result['session']['message_count'], 3)
        self.assertEqual(history(), result)

    def test_queue_holds_only_the_first_fixed_input_without_echoing_a_message(self):
        action = 'queued-inputs'
        session, = internal.inventory(action)
        self.assertTrue(session['busy'] and session['live'])
        self.assertEqual(internal.messages(action), internal.messages('read-reply'))
        for text in internal.QUEUE_INPUTS:
            self.assertNotIn(text, str(internal.messages(action)))
        self._check_held_input(action, session)

    def test_backlog_holds_only_the_same_fixed_input_without_echo_or_receipt(self):
        action = 'doom-send'
        session, = internal.inventory(action)
        self.assertTrue(session['live'] and not session.get('busy'))
        self.assertEqual(internal.messages(action), internal.messages('chat-hold'))
        self._check_held_input(action, session)

    def _check_held_input(self, action, session):
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.object(internal.threading, 'Thread'))
        pending = self.enterContext(patch.object(internal, 'PENDING_INPUT', internal.threading.Event()))
        event = self.enterContext(patch.object(internal.threading, 'Event'))
        server = self.enterContext(patch.object(internal, 'ThreadingHTTPServer'))
        internal.start(action, Mock())
        address, handler = server.call_args.args
        self.assertEqual(address, ('127.0.0.1', 0))
        first = dict(kind='message', session_id=session['session_id'], text=internal.QUEUE_INPUTS[0])

        def post(data):
            body = json.dumps(data).encode()
            req = Mock(path='/mobile/commands', headers={'Content-Length': str(len(body))}, rfile=io.BytesIO(body))
            handler.do_POST(req)
            req.send_error.assert_called_once_with(405)
            req.reply.assert_not_called()

        for change in ({'session_id': 'trail-1'}, {'kind': 'send'}, {'text': internal.QUEUE_INPUTS[1]}, {'extra': 1}):
            post(first | change)
        self.assertFalse(pending.is_set())
        event.return_value.wait.assert_not_called()
        for data in (first, first | {'supports_inline_html': True}):
            pending.clear()
            event.reset_mock()
            post(data)
            self.assertTrue(pending.is_set())
            post(data)
            event.return_value.wait.assert_called_once_with(15)
        req = Mock(path='/mobile/sessions/' + session['session_id'])
        handler.do_GET(req)
        self.assertEqual(req.reply.call_args.args[0]['messages'], internal.messages(action))

    def test_queue_setup_requires_a_pending_post_and_the_painted_second_input(self):
        action = 'queued-inputs'
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.interact(action, self.fail)
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.dict(internal.os.environ, {'DISPLAY': ':1'}))
        pending = self.enterContext(patch.object(internal, 'PENDING_INPUT'))
        grab = self.enterContext(patch('PIL.ImageGrab.grab', return_value=Image.new('RGB', (92, 30))))
        touch = Mock()
        pending.wait.return_value = False
        with self.assertRaisesRegex(RuntimeError, 'first input'):
            internal.interact(action, touch)
        self.assertEqual(touch.call_count, 2)
        grab.assert_not_called()
        pending.wait.return_value = True
        with self.assertRaisesRegex(RuntimeError, 'second queued input'):
            internal.interact(action, Mock())
        grab.return_value.putpixel((0, 0), (255, 255, 255))
        touch.reset_mock()
        internal.interact(action, touch)
        grab.assert_called_with(bbox=(460, 1356, 552, 1386), xdisplay=':1')
        steps = [call.args for call in touch.call_args_list]
        self.assertEqual([step[-1] for step in steps if 'type' in step], list(internal.QUEUE_INPUTS))
        self.assertEqual(steps[1::2], [('sleep', '0.35', 'mousemove', 710, 1524, 'click', 1)] * 2)

    def test_queue_photo_selects_the_lake_only_for_q2_after_q1_is_pending(self):
        action = 'queued-photo'
        self.assertEqual(internal.messages(action), internal.messages('queued-inputs'))
        self.assertEqual(internal.inventory(action), internal.inventory('queued-inputs'))
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.interact(action, self.fail)
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.dict(internal.os.environ, {'DISPLAY': ':1'}))
        pending = self.enterContext(patch.object(internal.PENDING_INPUT, 'wait', return_value=False))
        thumb = Image.new('RGB', (112, 112), '#309794')
        tail = Image.new('RGB', (92, 30))
        tail.putpixel((0, 0), (255, 255, 255))
        grab = self.enterContext(patch('PIL.ImageGrab.grab', side_effect=[thumb, tail, thumb]))
        touch = Mock()
        with self.assertRaisesRegex(RuntimeError, 'first input'):
            internal.interact(action, touch)
        self.assertEqual(touch.call_count, 2)
        grab.assert_not_called()
        touch.reset_mock()
        pending.return_value = True
        internal.interact(action, touch)
        steps = [call.args for call in touch.call_args_list]
        self.assertEqual([steps[0][-1], steps[3][-1]], list(internal.QUEUE_INPUTS))
        self.assertEqual(steps[1], steps[4])
        self.assertEqual(steps[2], ('mousemove', 68, 1524, 'click', 1, 'sleep', '0.7',
                                    'mousemove', 570, 1380, 'click', 1, 'sleep', '0.5'))
        self.assertEqual([call.kwargs['bbox'] for call in grab.call_args_list],
                         [(32, 1312, 144, 1424), (460, 1356, 552, 1386), (84, 1222, 276, 1342)])
        grab.side_effect = [thumb, tail, tail]
        with self.assertRaisesRegex(RuntimeError, 'lake did not paint above'):
            internal.interact(action, Mock())

    def test_only_the_requested_gap_can_be_held_and_no_command_succeeds(self):
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.object(internal.threading, 'Thread'))
        self.enterContext(patch.object(internal.threading, 'Event'))
        started = self.enterContext(patch.object(internal, 'STARTING'))
        server = self.enterContext(patch.object(internal, 'ThreadingHTTPServer'))
        request = {'kind': 'local_repo', 'session_id': 'trail-0'}
        for action, data, hold in [('sidebar', request, False), ('map-draft', request, True),
                                   ('doom-menu', request, False), ('doom-scroll', request, False),
                                   ('tab-plus', request | {'session_id': 'trail-1'}, False),
                                   ('tab-plus-map', request | {'session_id': 'trail-1'}, False),
                                   ('map-typing', request, True), ('map-typing', request | {'kind': 'send'}, False),
                                   ('map-draft', request | {'session_id': 'trail-1'}, False)]:
            with self.subTest(action=action, body=data):
                started.reset_mock()
                internal.start(action, Mock())
                address, handler = server.call_args.args
                self.assertEqual(address, ('127.0.0.1', 0))
                body = json.dumps(data).encode()
                req = Mock(path='/mobile/commands', headers={'Content-Length': str(len(body))}, rfile=io.BytesIO(body))
                handler.do_POST(req)
                self.assertEqual(started.set.called, hold)
                req.send_error.assert_called_once_with(405)
                req.send_response.assert_not_called()

    def test_canned_history_changes_only_a_new_example_in_the_disposable_source(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        examples = root / 'crates/jcode-mobile-core/examples'
        examples.mkdir(parents=True)
        stock = examples / (previews.FIXTURE + '.rs')
        stock.write_text('unrecognized simulator')
        with self.assertRaisesRegex(ValueError, 'simulator'):
            previews._photo_example(root)
        arm = '"get_history" => { self.state.stage("api_history"); } "list_models" => {}'
        stock.write_text(arm)
        previews._photo_example(root)
        self.assertEqual(stock.read_text(), arm)
        self.assertIn(previews.PHOTO_REPLY, (examples / (previews.PHOTO_FIXTURE + '.rs')).read_text())
