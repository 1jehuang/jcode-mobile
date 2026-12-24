"""New announcements show a whole, regular phone. Published recipes stay reproducible."""
from pathlib import Path
import unittest
from unittest.mock import patch

if __package__:
    from . import phone, render
else:
    import phone, render


OLD, NEW = phone.LAST_CROPPED_BUILD, phone.LAST_CROPPED_BUILD + 1


class WholePhoneTests(unittest.TestCase):
    def scene(self, build, fixture, crop):
        return dict(before='build-1', after=f'build-{build}', fixture=fixture, draft='', appearance='light', crop=crop)

    def check(self, scene):
        pins = {scene['before']: dict(revision='1' * 40, staged=False), scene['after']: dict(revision='2' * 40)}
        render.validate(scene, pins, internal=True)

    def test_new_builds_reject_strips_and_small_screens(self):
        for fixture in ('execution-mixed', 'execution-keyboard', 'execution-large', 'relay-outage'):
            with self.subTest(fixture=fixture):
                self.check(self.scene(NEW, fixture, [0, 0, 780, 1688]))
                self.check(self.scene(NEW, fixture, [0, 0, 780, 1688]) | dict(focus=[0, 1378, 780, 254]))
                for crop in ([0, 1378, 780, 254], [0, 0, 640, 1136], [0, 0, 780, 1686]):
                    with self.assertRaisesRegex(ValueError, 'whole phone'):
                        self.check(self.scene(NEW, fixture, crop))
        self.check(self.scene(NEW, 'repo-ready', [0, 0, 880, 1912]))

    def test_published_recipes_keep_their_crops_and_screens(self):
        self.check(self.scene(OLD, 'execution-mixed', [0, 1378, 780, 254]))
        self.check(self.scene(OLD, 'execution-keyboard', [0, 280, 640, 386]))
        for fixture, size in phone.SIZES.items():
            self.assertEqual(phone.size(self.scene(OLD, fixture, [])), size)
            w, h = phone.size(self.scene(NEW, fixture, []))
            self.assertGreaterEqual((w, h), phone.REGULAR)
            self.assertGreaterEqual(h, phone.REGULAR[1])

    def test_the_app_and_private_display_share_the_regular_size(self):
        with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
            for build, size in ((OLD, '320x568'), (NEW, '390x844')):
                _, env = phone.sandbox(self.scene(build, 'execution-large', []), '/app', None)
                self.assertEqual(env['JCODE_MOBILE_SIZE'], size)


if __name__ == '__main__':
    unittest.main()
