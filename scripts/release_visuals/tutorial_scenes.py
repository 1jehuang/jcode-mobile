"""Single-build website lessons. Positions are app points, times are frames.

The same sample drives the app's touch recognizer and the optional finger mark.
Only real rendered pixels are sampled, including during transitions.
"""
from dataclasses import dataclass
import os
from pathlib import Path
import sys
import time

if __name__ == '__main__' and __file__ == '/fixtures/tutorial_scenes.py':
    sys.path[:0] = ['/', '/fixtures']

if __package__:
    from . import gestures, phone, tutorial_project
else:
    import gestures, phone, tutorial_project


FPS = 30
SCALE = 3
DEVICE = (390, 844)
FULL = (0, 0, *DEVICE)
rest = gestures.rest


def point(x, y):
    return (x * SCALE, y * SCALE)


def tap(x, y, pause, *, down=4):
    return gestures.hold(down, *point(x, y)) + rest(pause)


def drag(start, end, duration, pause):
    return gestures.drag(duration, point(*start), point(*end)) + rest(pause)


def type_keys(text):
    # sim_keyboard.rs: touch the actual GPUI keys, not a text or typing overlay.
    keys = {' ': (186, 738)}
    for letters, left, pitch, top in [('qwertyuiop', 19, 39, 580), ('asdfghjkl', 36, 40, 631),
                                      ('zxcvbnm', 73, 40, 686)]:
        keys.update({letter: (left + i * pitch, top) for i, letter in enumerate(letters)})
    return sum((tap(*keys[c], 5 if c == ' ' else 3, down=2) for c in text), ())


@dataclass(frozen=True)
class Lesson:
    session: str
    samples: tuple
    poster: int
    # A useful frame must show more than finger motion or a blinking cursor.
    # Region to compare with the opening, in full device coordinates.
    change: tuple
    crop: tuple = FULL
    appearance: str = 'light'

    @property
    def pixels(self):
        return tuple(a * SCALE for a in self.crop)


# Start below the map so its own horizontal image gesture cannot compete.
DRAWER = drag((12, 590), (305, 590), 21, 39)
SCENES = {
    'sessions': Lesson('map', rest(18) + DRAWER + tap(119, 216, 55), 58,
                       (14, 145, 300, 206)),
    'switch': Lesson('map', rest(21) + drag((132, 545), (343, 545), 20, 43)
                     + drag((322, 457), (57, 457), 21, 44), 69, (23, 121, 302, 224)),
    'search': Lesson('map', rest(16) + tap(31, 70, 26) + tap(109, 65, 23) + type_keys('elev')
                     + rest(32) + tap(120, 178, 30) + tap(200, 409, 40), 105, (8, 61, 318, 265)),
    'message': Lesson('offline', rest(19) + tap(135, 754, 25) + type_keys(tutorial_project.FOLLOW_UP)
                      + rest(25) + tap(348, 738, 84) + tap(246, 291, 37), 108, (12, 444, 362, 314)),
    'photo': Lesson('map', rest(17) + tap(38, 757, 31) + tap(274, 705, 41)
                    + tap(36, 702, 46) + tap(182, 771, 34), 126, (28, 279, 335, 225)),
    'inspect': Lesson('map', rest(20) + tap(157, 239, 26) + tap(189, 730, 22)
                      + drag((344, 421), (22, 550), 26, 41) + tap(201, 728, 26)
                      + tap(183, 772, 25), 120, (24, 262, 335, 250)),
    'plan': Lesson('offline', rest(21) + tap(262, 141, 78) + tap(262, 141, 35),
                   62, (20, 190, 323, 207), appearance='dark'),
    'tests': Lesson('offline', rest(20) + tap(67, 478, 80) + tap(67, 478, 35),
                    66, (19, 493, 305, 146), appearance='dark'),
    'jump': Lesson('offline', rest(24) + drag((213, 231), (203, 602), 25, 56)
                   + tap(187, 693, 60), 87, (34, 445, 322, 273), appearance='dark'),
    'voice': Lesson('', rest(21) + drag((158, 751), (158, 476), 27, 76)
                    + tap(349, 687, 43), 87, (12, 661, 358, 145), (0, 446, 390, 396)),
    'git': Lesson('', rest(21) + tap(82, 343, 45) + tap(82, 428, 35)
                  + tap(78, 563, 48) + tap(78, 620, 33), 55, (15, 282, 360, 230),
                  (0, 96, 390, 546)),
}


def play(name):
    if __file__ != '/fixtures/tutorial_scenes.py' or not Path('/preview').is_file():
        raise RuntimeError('Run the tutorial recorder with a verified release')
    lesson = SCENES[name]
    size = point(*DEVICE)
    phone.start_display(*size)
    if name == 'voice':
        os.environ['JCODE_MOBILE_DRAFT'] = 'Check the route labels.'
        listener = tutorial_project.voice(phone)
    elif name == 'git':
        # Stock, local Git snapshot included in the app itself.
        os.environ['JCODE_MOBILE_DEMO'] = 'git'
    else:
        os.environ['JCODE_MOBILE_OPEN_URL'] = 'jcode://session/' + lesson.session
        loaded, sent = tutorial_project.serve(name, phone)
    app = phone.launch(*size)
    if lesson.session and not loaded[lesson.session].wait(6):
        raise RuntimeError('The project did not load')
    time.sleep(1.4)
    if name == 'switch':
        # Park an unsent follow-up in the second session, then swipe away and back.
        def click(x, y):
            phone._xdotool('mousemove', *point(x, y), 'click', 1, 'sleep', '.55')
        click(31, 70)
        click(116, 215)
        if not loaded['offline'].wait(3):
            raise RuntimeError('Could not open the second tab')
        click(158, 756)
        phone._xdotool('type', '--delay', 28, 'Check airplane mode')
        click(201, 274)
    gestures.record(lesson, lesson.pixels, app, phone._xdotool, fps=FPS)
    if name == 'voice':
        listener.close()
    if name == 'sessions' and not loaded['offline'].is_set():
        raise RuntimeError('Opening the selected computer session failed')
    if name == 'search' and not loaded['height'].is_set():
        raise RuntimeError('Search did not open the Elevation session')
    if name == 'message' and not sent.is_set():
        raise RuntimeError('The app did not send the expected follow-up')


if __name__ == '__main__':
    play(sys.argv[1])
