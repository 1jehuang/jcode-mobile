"""Offline contract tests. The actual app replay is tutorials.py --check."""
from contextlib import redirect_stderr, redirect_stdout
from dataclasses import replace
import hashlib
import io
import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

from PIL import Image

if __package__:
    from . import tutorials as tour
else:
    import tutorials as tour


class Recipes(unittest.TestCase):
    def test_offline_preflight_and_reviewed_pixels(self):
        with patch('subprocess.run', side_effect=AssertionError), redirect_stdout(io.StringIO()):
            tour.main(['--validate'])
        self.assertEqual(len(tour.SCENES), 11)
        self.assertEqual((tour.SCALE, tour.FPS), (3, 30))
        for name, lesson in tour.SCENES.items():
            with self.subTest(name=name):
                self.assertEqual(lesson.pixels[2], 1170)
                if name not in ('voice', 'git'):
                    self.assertEqual(lesson.pixels, (0, 0, 1170, 2532))
                self.assertEqual(lesson.appearance == 'dark', name in ('plan', 'tests', 'jump'))
                self.assertRegex(tour.recipe(name), r'^[0-9a-f]{64}$')

    def test_gesture_crop_and_clean_representative_frame(self):
        lesson = tour.SCENES['switch']
        for bad in (dict(crop=(0, 0, 388, 500)), dict(change=(0, 0, 390, 845)),
                    dict(crop=(0, 0, 389, 844)), dict(poster=22), dict(poster=41),
                    dict(samples=(None,) * 138), dict(appearance='system')):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                tour.validate(replace(lesson, **bad))

    def test_no_host_capture_or_arbitrary_cli_input(self):
        with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
            args, env = tour.sandbox('voice', Path('/trusted/app'))
        self.assertIn('--unshare-all', args)
        self.assertNotIn('DISPLAY', env)
        self.assertEqual(env['GPUI_X11_SCALE_FACTOR'], '3')
        self.assertEqual(args[-4:], ['/usr/bin/python3', '-I', '/fixtures/tutorial_scenes.py', 'voice'])
        with self.assertRaisesRegex(RuntimeError, 'verified release'):
            tour.tutorial_scenes.play('voice')
        for args in (['--scene', '../other'], ['--validate', '--release-dir', 'private'],
                     ['--check'], ['--output', 'web', '--artifacts', 'web/bins'],
                     ['--prepare', '--jcode', 'other']):
            with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                tour.main(args)


class Replay(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.out = self.root / 'public'
        self.artifacts = self.root / 'private'
        self.proof = tour.tutorial_build.source(tour.BUILD) | {'sha256': 'a'*64}
        self.binary = self.artifacts / 'phone'
        self.checked = self.enterContext(patch.object(tour.tutorial_build, 'verified',
                                                      return_value=(self.binary, self.proof)))
        self.enterContext(patch.object(tour, 'sandbox', return_value=([], {})))
        lesson = tour.tutorial_scenes.Lesson('map', (None,)*15 + ((84, 90),)*4 + (None,)*71,
                                              40, (5, 5, 24, 24), (0, 0, 48, 64))
        self.enterContext(patch.dict(tour.SCENES, sample=lesson))
        size = lesson.pixels[2:]
        self.before = Image.new('RGB', size, 'white').tobytes()
        self.after = Image.new('RGB', size, '#262626').tobytes()
        self.raw = self.before * 16 + self.after * 74
        self.capture = self.enterContext(patch.object(tour.phone, 'run_capture', side_effect=self.write))

    def write(self, args, env, stream, **kwargs):
        stream.write(self.raw)

    def render(self, check=False):
        return tour.render('sample', self.artifacts, self.out, check=check)

    def test_reject_truncation_and_marker_only_motion_before_encoding(self):
        for self.raw, reason in [(b'', 'incomplete'), (self.before*90, 'no meaningful motion')]:
            with self.assertRaisesRegex(ValueError, reason):
                self.render()
            self.assertFalse(list(self.out.iterdir()))

    def test_changed_binary_or_second_take_never_promoted(self):
        self.checked.side_effect = [(self.binary, self.proof), (self.binary, {})]
        with self.assertRaisesRegex(ValueError, 'changed'):
            self.render()
        self.checked.side_effect = None
        def alternate(*args, **kwargs):
            self.write(*args, **kwargs)
            self.raw = self.before * 38 + self.after * 52
        self.capture.side_effect = alternate
        with self.assertRaisesRegex(ValueError, 'Unstable'):
            self.render()
        self.assertFalse(list(self.out.iterdir()))

    def test_no_extra_outputs_or_symlinks(self):
        self.out.mkdir()
        folder = self.out / 'sample'
        folder.symlink_to(self.root, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, 'directory'):
            self.render()
        folder.unlink()
        folder.mkdir()
        (folder / 'unexpected').touch()
        with self.assertRaisesRegex(ValueError, 'three reviewed'):
            self.render()
        self.capture.assert_not_called()

    @unittest.skipUnless(shutil.which('ffmpeg') and shutil.which('ffprobe'), 'requires ffmpeg')
    def test_real_h264_and_lossless_poster_replay_then_read_only_tamper_check(self):
        dest = self.render()
        self.assertEqual(self.capture.call_count, 2)
        record = json.loads((dest / tour.RECORD).read_bytes())
        self.assertEqual(record['source'], self.proof)
        self.assertEqual(record['video']['frames'], 90)
        self.assertNotIn(str(self.root), json.dumps(record))
        with Image.open(dest / tour.POSTER) as img:
            self.assertEqual(img.tobytes(), self.after)
        def state():
            return {p.name: (p.stat().st_mtime_ns, hashlib.sha256(p.read_bytes()).hexdigest())
                    for p in dest.iterdir()}
        original = state()
        with patch.object(tour.video, '_encode', side_effect=AssertionError):
            self.render(check=True)
        self.assertEqual(state(), original)
        self.assertEqual(self.capture.call_count, 4)
        for name in (tour.MOVIE, tour.POSTER, tour.RECORD):
            path = dest / name
            data = path.read_bytes()
            path.write_bytes(b'{}' if name == tour.RECORD else data + b'!')
            with self.assertRaisesRegex(ValueError, 'altered'):
                self.render(check=True)
            path.write_bytes(data)
        self.assertEqual(self.capture.call_count, 4)
