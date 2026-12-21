"""Synthetic, offline proof of the gesture, raw-capture and encoded-MP4 contracts."""
from contextlib import redirect_stderr
import io
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

from PIL import Image, ImageDraw

if __package__:
    from . import common, gestures, phone, previews, render, video
else:
    import common
    import gestures
    import phone
    import previews
    import render
    import video


class GestureTests(unittest.TestCase):
    def test_video_reader_stays_in_the_private_display_and_preserves_rgb(self):
        crop = (11, 21, 3, 2)
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            gestures._reader(crop)
        self.enterContext(patch.object(gestures, '__file__', '/fixtures/gestures.py'))
        self.enterContext(patch.object(gestures.os.path, 'isfile', return_value=True))
        self.enterContext(patch.dict(gestures.os.environ, {'DISPLAY': ':27'}))
        with patch.dict('sys.modules', {'gi': None}), patch('PIL.ImageGrab.grab') as fallback:
            gestures._reader(crop)()
            fallback.assert_called_once_with(xdisplay=':27', bbox=(11, 21, 14, 23))

        gdk = Mock()
        self.enterContext(patch.dict('sys.modules', {'gi': Mock(), 'gi.repository': Mock(Gdk=gdk)}))
        root = gdk.get_default_root_window.return_value
        root.get_display.return_value.get_name.return_value = ':28'
        root.get_scale_factor.return_value = 1
        with self.assertRaisesRegex(RuntimeError, 'private X11'):
            gestures._reader(crop)
        root.get_display.return_value.get_name.return_value = ':27'
        buf = gdk.pixbuf_get_from_window.return_value
        buf.get_width.return_value = 3
        buf.get_height.return_value = 2
        buf.get_n_channels.return_value = 3
        buf.get_bits_per_sample.return_value = 8
        buf.get_rowstride.return_value = 12
        buf.get_pixels.return_value = bytes(range(9)) + b'pad' + bytes(range(9, 18))
        grab = gestures._reader(crop)
        self.assertEqual(grab().tobytes(), bytes(range(18)))
        gdk.pixbuf_get_from_window.assert_called_once_with(root, *crop)
        # The 3x recorder bypasses Pillow, but must emit exactly the same
        # bytes, including when the last row has no trailing padding.
        packed = gestures._reader(crop, packed=True)
        self.assertEqual(packed(), bytes(range(18)))
        buf.get_rowstride.return_value = 9
        buf.get_pixels.return_value = bytes(range(18))
        self.assertEqual(packed(), bytes(range(18)))
        buf.get_n_channels.return_value = 4
        with self.assertRaisesRegex(RuntimeError, 'RGB crop'):
            grab()

    def test_only_named_matching_gestures_inside_the_crop(self):
        scene = common.load(previews.SCENES / 'build-1796813801/image-detail.json', 'mobile')
        pins = previews.sources()
        render.validate(scene, pins)
        for value in [None, 'tap-tab', 'open-file', [], {'timeline': []}]:
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, 'reviewed video gesture'):
                render.validate(scene | dict(video=value), pins)
        for crop in ([0, 0, 750, 900], [0, 0, 318, 1100]):
            with self.assertRaisesRegex(ValueError, 'crop'):
                gestures.timeline(scene['video'], scene['fixture'], crop)
        for name, plan in gestures.TIMELINES.items():
            self.assertTrue(24 <= len(plan.samples) <= 144)
            self.assertIn(plan.poster, range(len(plan.samples)))
            self.assertIsNone(plan.samples[-1])
            self.assertEqual(any(plan.samples), name not in ('observe', 'review-update'), name)
            for action in plan.fixtures:
                w, h = phone.SIZES[action]
                self.assertIs(gestures.timeline(name, action, [0, 0, w*2, h*2]), plan)
        with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
            args, env = phone.sandbox(scene, '/app', None)
        self.assertEqual(env['JCODE_MOBILE_REDUCE_MOTION'], '0')
        self.assertEqual(args[-5:], [scene['video'], *map(str, scene['crop'])])
        self.assertIn('/fixtures/gestures.py', args)
        self.assertNotIn('DISPLAY', env)

    def test_flowchart_timelines_stay_in_the_reader_and_show_clean_posters(self):
        crop = [0, 292, 780, 1100]
        trace = gestures.timeline('trace-checks', 'md-mermaid', crop)
        zoom = gestures.timeline('zoom-checks', 'md-mermaid', crop)
        self.assertEqual([p for p in trace.samples if p][::3],
                         [(402, 962), (604, 1244), (402, 1054), (618, 794)])
        self.assertEqual([p for p in zoom.samples if p][3:],
                         [(698, 1244)] * 3 + list(gestures.drag(20, (420, 560), (420, 898)))
                         + [(698, 1244)] * 3)
        for name, plan in (('trace-checks', trace), ('zoom-checks', zoom)):
            self.assertFalse(any(plan.samples[plan.poster-6:plan.poster+7]))
            with self.assertRaisesRegex(ValueError, 'gesture'):
                gestures.timeline(name, 'md-mermaid-keyboard', crop)
            with self.assertRaisesRegex(ValueError, 'crop'):
                gestures.timeline(name, 'md-mermaid', [0, 292, 780, 900])

    def test_environment_tap_stays_below_input_with_the_explanation_visible_at_poster(self):
        crop = [0, 92, 780, 1550]
        plan = gestures.timeline('tap-environment', 'start-tab', crop)
        self.assertIs(plan, gestures.timeline('tap-environment', 'sandbox-working', crop))
        self.assertEqual([p for p in plan.samples if p], [(100, 1594)] * 3)
        self.assertIsNone(plan.samples[plan.poster])
        self.assertAlmostEqual((plan.poster - 15) / gestures.FPS, .75)
        with self.assertRaisesRegex(ValueError, 'reviewed video gesture'):
            gestures.timeline('tap-environment', 'execution-keyboard', crop)

    def test_trail_timelines_use_only_the_full_reader_and_preserve_clean_posters(self):
        crop = [0, 292, 780, 772]
        for name in ('trace-trail', 'zoom-trail'):
            with self.subTest(name=name):
                path = gestures.timeline(name, 'trail-chart', crop)
                self.assertEqual(len(path.samples), 6 * gestures.FPS)
                self.assertFalse(any(path.samples[path.poster-6:path.poster+7]))
                self.assertFalse(any(path.samples[-gestures.FPS:]))
                touches = [p for p in path.samples if p]
                self.assertEqual(touches[:3], [(386, 570)] * 3)
                if name == 'trace-trail':
                    self.assertEqual(touches[3::3], [(604, 998), (258, 674), (512, 604)])
                else:
                    self.assertEqual(touches.count((698, 998)), 6)
                    self.assertEqual(touches[6:-3], list(gestures.drag(18, (365, 520), (365, 744))))
                    lifted = max(i for i, p in enumerate(path.samples) if p and p[0] == 365)
                    self.assertGreaterEqual(path.poster - 6 - lifted, gestures.FPS)
                for other in ('trail-keyboard', 'trail-syntax'):
                    with self.assertRaises(ValueError):
                        gestures.timeline(name, other, crop)

    def test_camera_hold_shows_the_shutter_then_the_released_draft(self):
        crop = [0, 882, 780, 748]
        plan = gestures.timeline('hold-shutter', 'attachment-recording', crop)
        self.assertEqual(plan.fixtures, ('attachment-recording',))
        self.assertIn('attachment-recording', phone.INTERNAL_DEVICES)
        self.assertEqual(plan.samples, gestures.rest(12) + gestures.hold(36, 540, 1143) + gestures.rest(36))
        self.assertEqual(36 / gestures.FPS, 1.5)
        self.assertIn(plan.poster, range(48 + 6, len(plan.samples) - 6))
        with self.assertRaisesRegex(ValueError, 'reviewed video gesture'):
            gestures.timeline('hold-shutter', 'attachment-preview', crop)
        with self.assertRaisesRegex(ValueError, 'entire gesture'):
            gestures.timeline('hold-shutter', 'attachment-recording', [0, 1286, 780, 344])

    def test_queue_swipe_holds_110_points_left_of_q2_before_lifting(self):
        crop = [0, 1242, 780, 332]
        plan = gestures.timeline('swipe-queued', 'queued-inputs', crop)
        self.assertEqual(phone.INTERNAL_DEVICES['queued-inputs'], (390, 844))
        self.assertIs(gestures.timeline('swipe-queued', 'queued-photo', [0, 1204, 780, 370]), plan)
        self.assertEqual(plan.samples[:12], gestures.rest(12))
        drag = plan.samples[12:28]
        self.assertEqual(drag[0], (319, 1371))
        self.assertEqual(drag[-1], (319 - 110 * 2, 1371))
        self.assertTrue(all(x0 > x1 and y0 == y1 for (x0, y0), (x1, y1) in zip(drag, drag[1:])))
        self.assertEqual(plan.samples[28:44], gestures.hold(16, *drag[-1]))
        self.assertEqual(plan.samples[44:], gestures.rest(36))
        self.assertGreater(plan.poster, 44)
        with self.assertRaisesRegex(ValueError, 'reviewed video gesture'):
            gestures.timeline('swipe-queued', 'read-reply', crop)
        with self.assertRaisesRegex(ValueError, 'entire gesture'):
            gestures.timeline('swipe-queued', 'queued-inputs', [100, 1242, 680, 332])

    def test_photo_reply_selects_second_then_first_and_cancels_without_sending(self):
        crop = [0, 192, 780, 1392]
        plan = gestures.timeline('reply-photos', 'md-multi', crop)
        self.assertEqual(plan.samples[10:26], gestures.drag(16, (300, 924), (500, 924)))
        self.assertIn(plan.poster, range(36 + 6, 62 - 6))
        self.assertEqual(plan.samples[62:78], gestures.drag(16, (300, 508), (500, 508)))
        self.assertEqual(plan.samples[112:115], gestures.hold(3, 470, 1368))
        self.assertEqual(plan.samples[115:], gestures.rest(22))
        with self.assertRaisesRegex(ValueError, 'reviewed video gesture'):
            gestures.timeline('reply-photos', 'reply-prompt', crop)

    def test_workspace_taps_picnic_then_weather_with_picnic_poster(self):
        plan = gestures.timeline('tap-workspace', 'tab-focus', [0, 90, 780, 110])
        self.assertEqual(plan.fixtures, ('tab-focus',))
        self.assertEqual(len(plan.samples), 90)
        contacts = [(i, point) for i, point in enumerate(plan.samples) if point]
        self.assertEqual(contacts, [(i, (466, 142)) for i in range(12, 15)]
                         + [(i, (330, 142)) for i in range(51, 54)])
        # Keep the entire poster callout between taps.
        self.assertIn(plan.poster, range(15 + 6, 51 - 6))

    def test_review_double_taps_have_a_clean_entry_poster_before_exit(self):
        crop = [0, 94, 780, 422]
        plan = gestures.timeline('double-tap-review', 'doom-toggle', crop)
        self.assertEqual(plan.fixtures, ('doom-toggle',))
        self.assertEqual(len(plan.samples), 4 * gestures.FPS)
        presses = [(i, point) for i, point in enumerate(plan.samples) if point and not plan.samples[i-1]]
        self.assertEqual(presses, [(12, (300, 334)), (17, (300, 334)), (58, (300, 424)), (63, (300, 424))])
        self.assertEqual(sum(bool(p) for p in plan.samples), 8)
        self.assertIn(plan.poster, range(19 + 12, 58 - 6))
        self.assertFalse(any(plan.samples[plan.poster-6:plan.poster+7]))
        with self.assertRaisesRegex(ValueError, 'reviewed video gesture'):
            gestures.timeline('double-tap-review', 'doom-tap-exit', crop)

    def test_review_entry_fades_before_the_deliberate_left_swipe(self):
        crop = [0, 94, 780, 944]
        plan = gestures.timeline('defer-review', 'doom-toggle', crop)
        old = gestures.timeline('double-tap-review', 'doom-toggle', crop)
        self.assertEqual(plan.samples[:58], old.samples[:58])
        self.assertEqual(plan.poster, old.poster)
        self.assertLess((plan.poster + 6 - 19) / gestures.FPS, 1.3)
        swipe_at = next(i for i, point in enumerate(plan.samples) if i >= 19 and point)
        self.assertGreater((swipe_at - 19) / gestures.FPS, 1.6)
        left = plan.samples[72:88]
        self.assertEqual((left[0], left[-1]), ((548, 510), (228, 510)))
        self.assertTrue(all(x0 >= x1 and y0 == y1 for (x0, y0), (x1, y1) in zip(left, left[1:])))
        self.assertGreaterEqual(left[0][0] - left[-1][0], 120 * 2)
        self.assertEqual(plan.samples[88:], gestures.rest(52))
        with self.assertRaisesRegex(ValueError, 'reviewed video gesture'):
            gestures.timeline('defer-review', 'doom-alone', crop)

    def test_single_chat_uses_the_empty_inbox_button_then_swipes_right(self):
        crop = [0, 94, 780, 1032]
        plan = gestures.timeline('restore-review', 'doom-alone', crop)
        left = gestures.timeline('defer-review', 'doom-toggle', crop).samples[72:88]
        center_y = (47 + 48) + (844 - 34)  # Midpoint at 2x, between the tabs and home bar.
        self.assertEqual(plan.samples, gestures.rest(8) + left + gestures.rest(32)
                         + gestures.hold(3, 390, center_y) + gestures.rest(39) + left[::-1] + gestures.rest(30))
        self.assertIn(plan.poster, range(24 + 6, 56 - 6))
        with self.assertRaisesRegex(ValueError, 'reviewed video gesture'):
            gestures.timeline('restore-review', 'doom-toggle', crop)
        with self.assertRaisesRegex(ValueError, 'entire gesture'):
            gestures.timeline('restore-review', 'doom-alone', [0, 94, 780, 720])

    def test_session_swipes_return_after_the_lake_map_poster_then_exit(self):
        crop = [0, 94, 780, 1526]
        plan = gestures.timeline('swipe-sessions', 'doom-scroll', crop)
        self.assertEqual(plan.fixtures, ('doom-scroll',))
        down = gestures.drag(14, (486, 420), (486, 740))
        self.assertEqual(plan.samples[10:24], down)
        self.assertEqual(plan.samples[68:82], down[::-1])
        self.assertEqual(plan.samples[102:105], gestures.hold(3, 716, 234))
        self.assertEqual(sum(bool(p) for p in plan.samples), 3 + 2 * len(down))
        self.assertIn(plan.poster, range(24 + 6, 68 - 6))
        with self.assertRaisesRegex(ValueError, 'reviewed video gesture'):
            gestures.timeline('swipe-sessions', 'map-hold', crop)

    def test_only_stalls_retry_once_and_discard_partial_frames(self):
        scene = dict(video='observe', fixture='six-tabs')
        for statuses in [[gestures.STALLED, 0], [gestures.STALLED, gestures.STALLED], [1]]:
            frames = io.BytesIO()
            pending = iter(statuses)

            def run(*args, stdout, **kw):
                self.assertEqual(stdout.getvalue(), b'')
                status = next(pending)
                stdout.write(b'incomplete frame' if status else b'new')
                return subprocess.CompletedProcess(args, status, stderr=b'stopped')

            with patch.object(phone, 'sandbox', return_value=([], {})), redirect_stderr(io.StringIO()), \
                    patch.object(subprocess, 'run', side_effect=run) as launch:
                if statuses[-1]:
                    with self.assertRaisesRegex(RuntimeError, 'stopped'):
                        phone.capture(scene, '/app', frames=frames)
                else:
                    phone.capture(scene, '/app', frames=frames)
                    self.assertEqual(frames.getvalue(), b'new')
                self.assertEqual(launch.call_count, len(statuses))

    def test_replay_tolerates_boundary_jitter_but_not_lost_motion(self):
        black, white = [Image.new('RGB', video.SAMPLE, c) for c in ('black', 'white')]
        first = [black]*10 + [white]*8 + [black]*6
        video._replay(first, [black]*12 + [white]*8 + [black]*4, 'test')
        for changed in [[black]*24, [white]*24, first[:-1], first[:12] + [black] + first[13:]]:
            with self.assertRaises(ValueError):
                video._replay(first, changed, 'test')

    def test_working_tabs_need_local_motion_on_each_bar_in_both_halves(self):
        def record(crop, centers=(320, 376, 432), *, phase=0, stop=24):
            raw = io.BytesIO()
            for i in range(24):
                frame = Image.new('RGB', crop[2:], 'white')
                idle = 488 - crop[0]
                frame.paste('gray', (idle-4, 24, idle+4, 76))
                for j, center in enumerate(centers):
                    x = center - crop[0]
                    y = 36 + (min(i, stop) + phase + 3*j) % 12
                    frame.paste('black', (x-1, y, x+1, y+4))
                raw.write(frame.tobytes())
            return raw

        crop = [228, 90, 320, 108]
        for area in (crop, [252, 90, 528, 360]):
            self.assertFalse(video._tab_motion(record(area, stop=0), area, 24, 'before'))
            for phase in (0, 5):
                self.assertTrue(video._tab_motion(record(area, phase=phase), area, 24, 'after'))
            for stray in (348, 488):  # Gap between bars, then the idle tab.
                with self.assertRaisesRegex(ValueError, 'Unexpected motion'):
                    video._tab_motion(record(area, (320, 376, 432, stray)), area, 24, 'after')
        for raw in (record(crop, stop=0), record(crop, stop=12), record(crop, (320, 432))):
            with self.assertRaisesRegex(ValueError, 'repeated motion'):
                video._tab_motion(raw, crop, 24, 'after')
        with self.assertRaisesRegex(ValueError, 'Unexpected motion'):
            video._tab_motion(record(crop), crop, 24, 'before')
        for clipped in ([328, 90, 320, 108], [228, 90, 232, 108]):
            with self.assertRaisesRegex(ValueError, 'Include all three'):
                video._tab_motion(record(clipped), clipped, 24, 'after')

    def test_labels_require_evidence_and_preserve_revision(self):
        pin = dict(revision='1234abcd' + '0'*32)
        with patch.object(previews, '_app_version', return_value='1.0'):
            self.assertEqual(video._label('build-99', pin), 'v1.0 Build 99 · 1234abcd')
            for key in ['display_ordinal', 'testflight_ordinal']:
                self.assertEqual(video._label('build-99', pin | {key: '8'}), 'v1.0 #8 · 1234abcd')
                with self.assertRaisesRegex(ValueError, 'ordinal'):
                    video._label('build-99', pin | {key: '08'})
        with patch.object(previews, '_app_version', return_value=None):
            self.assertEqual(video._label('build-99', pin), 'Build 99 · 1234abcd')


class RecordingTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.path = self.root / 'build-2/timed.json'
        self.path.parent.mkdir()
        self.scene = dict(before='build-1', after='build-2', fixture='reply-image', video='observe',
                          appearance='light', draft='', crop=[40, 50, 321, 111], title='Motion',
                          caption='Watch the block move.', alt_before='Still block', alt_after='Moving block')
        self.path.write_text(json.dumps(self.scene))
        self.pins = {f'build-{i}': dict(revision=str(i)*40) for i in (1, 2)}
        self.enterContext(patch.object(previews, '_app_version', return_value='1.0'))
        self.calls = []
        self.moving = True

    def frame(self, side, i):
        image = Image.new('RGB', (321, 111), 'white')
        x = 20 if side == 'before' else 100 + (i if self.moving else 0)
        ImageDraw.Draw(image).rectangle((x, 30, x+40, 70), fill='black')
        return image

    def capture(self, scene, side, *, frames):
        self.calls.append(side)
        self.assertEqual(scene, self.scene)
        for i in range(len(gestures.TIMELINES['observe'].samples)):
            frames.write(self.frame(side, i).tobytes())
        return None, dict(self.pins[scene[side]], sha256=side[0]*64, log='never-export')

    def test_missing_frames_and_motion_fail_without_publishing_a_pair(self):
        with self.assertRaisesRegex(ValueError, 'Incomplete before'):
            video.render(self.path, self.root, lambda *a, **k: (None, {}), self.pins)
        self.moving = False
        with self.assertRaisesRegex(ValueError, 'No visible app motion'):
            video.render(self.path, self.root, self.capture, self.pins)
        self.assertFalse(self.path.with_suffix('').exists())

    @unittest.skipUnless(shutil.which('ffmpeg') and shutil.which('ffprobe'), 'FFmpeg required')
    def test_real_encode_replay_and_unmarked_posters_are_bound_to_metadata(self):
        folder = video.render(self.path, self.root, self.capture, self.pins)
        self.assertEqual(self.calls, ['before', 'before', 'after', 'after'])
        self.assertEqual({f.name for f in folder.iterdir()}, video.FILES)
        data = json.loads((folder / 'comparison.json').read_bytes())
        self.assertEqual(data['source']['renderer'], 'gpui-phone-preview-linux')
        self.assertEqual(data['source']['size'], [780, 1688])
        self.assertNotIn('never-export', str(data))
        clip = data['video']
        self.assertEqual((clip['fps'], clip['frames'], clip['poster']), (24, 72, 36))
        self.assertEqual((clip['width'] % 2, clip['height'] % 2), (0, 0))
        for side in common.SIDES:
            with Image.open(folder / f'{side}.webp') as poster:
                self.assertEqual(poster.tobytes(), self.frame(side, clip['poster']).tobytes())
        movie = folder / video.MOVIE
        order = subprocess.check_output(['ffprobe', '-v', 'error', '-show_entries', 'stream=has_b_frames',
                                         '-of', 'csv=p=0', movie], timeout=12)
        self.assertEqual(order.strip(), b'0')
        before = {f: f.stat().st_mtime_ns for f in folder.iterdir()}
        self.assertEqual(video.render(self.path, self.root, self.capture, self.pins, check=True), folder)
        self.assertEqual(before, {f: f.stat().st_mtime_ns for f in folder.iterdir()})
        movie.write_bytes(movie.read_bytes() + b'changed')
        with self.assertRaisesRegex(ValueError, 'Out of date'):
            video.render(self.path, self.root, self.capture, self.pins, check=True)
        self.assertTrue(movie.read_bytes().endswith(b'changed'))

    def test_colored_outlines_only_surround_the_reviewed_instant(self):
        plan = gestures.TIMELINES['observe']
        streams = {s: io.BytesIO(b''.join(self.frame(s, i).tobytes() for i in range(len(plan.samples))))
                   for s in common.SIDES}
        positions = video._layout((321, 111))[1]
        for i, card in enumerate(video._compose(self.scene, self.pins, plan, streams, [[6, 6, 50, 20]])):
            for (x, y), ink in zip(positions, ['#d43c4b', '#09885a']):
                color = ink if abs(i - plan.poster) <= 6 else 'white'
                self.assertEqual(card.getpixel((x+6, y+6)), Image.new('RGB', (1, 1), color).getpixel((0, 0)))
