"""Reviewed touch timelines shared by the private phone and video compositor.

Each sample is a pressed position in native device pixels or None for finger up.
Interpolate *input*, never screenshots. No scene-supplied events or commands.
"""
from __future__ import annotations

from dataclasses import dataclass
import os
import sys
import time

FPS = 24
STALLED = 75


def rest(count):
    return (None,) * count


def hold(count, x, y):
    return ((x, y),) * count


def drag(count, start, end):
    points = []
    for i in range(count):
        t = i / (count - 1)
        t = t * t * (3 - 2 * t)
        points.append(tuple(round(a + t * (b - a)) for a, b in zip(start, end)))
    return tuple(points)


@dataclass(frozen=True)
class Timeline:
    fixtures: tuple[str, ...]
    samples: tuple[tuple[int, int] | None, ...]
    # The two clean stills come from the same instant, which can be mid-gesture.
    poster: int


OPEN_DRAWER = drag(16, (24, 670), (630, 670)) + rest(15)
REVIEW_TAPS = hold(2, 300, 334) + rest(3) + hold(2, 300, 334)
# Clear of the drawer and the reply on either layout. Pause at both ends
# so the measured 160 pt travel, not a fling, commits each move.
REVIEW_LEFT = hold(2, 548, 510) + drag(12, (548, 510), (228, 510)) + hold(2, 228, 510)
REVIEW_UP = hold(2, 536, 740) + drag(12, (536, 740), (536, 420)) + hold(2, 536, 420)
TIMELINES = {
    'observe': Timeline((), rest(72), 36),
    # Same footer point on both apps, safely below the editor and Send.
    'tap-environment': Timeline(('start-tab', 'sandbox-working'),
                                rest(12) + hold(3, 100, 1594) + rest(57), 33),
    # One Common repos row. Keep the poster inside the held start request,
    # then show the empty chat bind without tapping the editor or Send.
    'tap-repo': Timeline(('repo-open', 'atlas-open'), rest(16) + hold(3, 440, 554) + rest(89), 44),
    'tap-image': Timeline(('image-viewer',), rest(12) + hold(3, 250, 540) + rest(45), 44),
    'inspect-image': Timeline(('image-viewer',), rest(12) + hold(3, 250, 540) + rest(21)
                             + hold(3, 375, 1170) + rest(18) + drag(18, (520, 640), (230, 510))
                             + rest(32), 89),
    # Public hiking example. Copy the decision, then isolate the Yes label and
    # the line down to Try another. The keyboard variant has different targets.
    'trace-trail': Timeline(('trail-chart',), rest(14) + hold(3, 386, 570) + rest(24)
                            + hold(3, 604, 998) + rest(27) + hold(3, 258, 674) + rest(30)
                            + hold(3, 512, 604) + rest(37), 88),
    # Pan toward the first step. At the settled poster both its label and the
    # selected decision fit completely inside the zoomed reader.
    'zoom-trail': Timeline(('trail-chart',), rest(12) + hold(3, 386, 570) + rest(22)
                            + hold(3, 698, 998) + rest(13) + drag(18, (365, 520), (365, 744))
                            + rest(46) + hold(3, 698, 998) + rest(24), 106),
    'hold-draft': Timeline(('edit-menu',), rest(12) + hold(24, 510, 1494) + rest(36), 49),
    'swipe-tabs': Timeline(('six-tabs',), rest(12) + drag(14, (275, 550), (635, 550)) + rest(34), 44),
    'swipe-to-close': Timeline(('sidebar-closed', 'swipe-tab'), rest(12) + OPEN_DRAWER
                              + drag(15, (468, 482), (205, 482)) + hold(15, 205, 482) + rest(35), 65),
    'swipe-queued': Timeline(('queued-inputs', 'queued-photo'),
                            rest(12) + drag(16, (319, 1371), (99, 1371))
                            + hold(16, 99, 1371) + rest(36), 64),
    # Two photos in one answer: pick the wide crop, switch to the poster, then cancel.
    'reply-photos': Timeline(('md-multi',), rest(10)
                             + drag(16, (300, 924), (500, 924)) + hold(10, 500, 924) + rest(26)
                             + drag(16, (300, 508), (500, 508)) + hold(8, 500, 508) + rest(26)
                             + hold(3, 470, 1368) + rest(22), 50),
    'drawer-edge': Timeline(('drawer',), rest(12) + drag(16, (156, 670), (630, 670)) + rest(38), 50),
    'tap-pan-fit': Timeline(('reply-image', 'pan-image', 'fit-image'), rest(12) + hold(3, 290, 600)
                           + rest(17) + drag(16, (510, 600), (300, 600)) + rest(24)
                           + hold(3, 290, 600) + rest(33), 60),
    # One decision, its Copy button, the Yes label, then a point on the No return line.
    'trace-checks': Timeline(('md-mermaid',), rest(14) + hold(3, 402, 962) + rest(25)
                             + hold(3, 604, 1244) + rest(26) + hold(3, 402, 1054) + rest(31)
                             + hold(3, 618, 794) + rest(36), 90),
    # Center on the selected decision. Pan vertically within the diagram so the
    # same drag on the older code block never changes tabs. Fit stays in place.
    'zoom-checks': Timeline(('md-mermaid',), rest(12) + hold(3, 402, 962) + rest(20)
                            + hold(3, 698, 1244) + rest(25) + drag(20, (420, 560), (420, 898))
                            + rest(24) + hold(3, 698, 1244) + rest(34), 53),
    'hold-chat': Timeline(('chat-hold',), rest(12) + hold(24, 255, 360) + rest(36), 49),
    # Tap the sunset reply, then its position below the mode bar. The poster
    # is between the two pairs, after the first finger markers have faded.
    'double-tap-review': Timeline(('doom-toggle',), rest(12) + REVIEW_TAPS + rest(39)
                                  + hold(2, 300, 424) + rest(3) + hold(2, 300, 424) + rest(31), 38),
    # Keep the entry poster, then watch the 1.6 s cue disappear before moving
    # Trail guide to Backlog. Leave time to read the next Inbox chat.
    'defer-review': Timeline(('doom-toggle',), rest(12) + REVIEW_TAPS + rest(53)
                             + REVIEW_LEFT + rest(52), 38),
    # Already reviewing one chat. Pause on the empty Inbox, tap Show Backlog
    # halfway down the review panel (y=190..1620), then return the same chat.
    'restore-review': Timeline(('doom-alone',), rest(8) + REVIEW_LEFT + rest(32)
                               + hold(3, 390, 905) + rest(39) + REVIEW_LEFT[::-1] + rest(30), 40),
    # From the original tab: down to Lake map, up to return, tap Done.
    'swipe-sessions': Timeline(('doom-scroll',), rest(10)
                               + drag(14, (486, 420), (486, 740)) + rest(44)
                               + drag(14, (486, 740), (486, 420)) + rest(20)
                               + hold(3, 716, 234) + rest(18), 57),
    # Start in Trail guide. Pause on the first destination, then reverse.
    'swipe-ready': Timeline(('doom-ready', 'market-swipe'), rest(16) + REVIEW_UP + rest(48)
                            + REVIEW_UP[::-1] + rest(36), 52),
    # Both working tabs are visible before the parked Lake map poll returns.
    # Give the destination time to load its latest transcript before the poster.
    'swipe-live': Timeline(('doom-live', 'market-fresh'), rest(48) + REVIEW_UP + rest(56), 96),
    # No finger on the display. Allow the arriving chat's cue to fade.
    'review-update': Timeline(('doom-advance', 'doom-resume', 'market-followup', 'market-wait'), rest(108), 90),
    'tap-tab': Timeline(('tab-focus',), rest(12) + hold(3, 493, 142) + rest(45), 44),
    # Shared hit targets in both layouts: Picnic, then Weather in workspace 2.
    'tap-workspace': Timeline(('tab-focus',), rest(12) + hold(3, 466, 142) + rest(36)
                              + hold(3, 330, 142) + rest(36), 36),
    'attach-video': Timeline(('draft-video',), rest(12) + hold(3, 68, 1524) + rest(21)
                             + hold(3, 570, 1380) + rest(45), 65),
    # Start at the draft's Remove control, not during picker validation.
    # Only the Send button is tapped. The simulator withholds the response.
    'send-photo': Timeline(('media-submitted',), rest(8) + hold(2, 710, 1524) + rest(50), 16),
    # A single explicit Send, then enough time to see another real history poll.
    'send-text': Timeline(('same-chat-send', 'same-chat-uncertain', 'library-send', 'library-uncertain',
                           'same-chat-live', 'same-chat-interleave', 'same-chat-missed',
                           'same-chat-idle', 'same-chat-unconfirmed', 'same-chat-owner',
                           'library-live', 'library-interleave', 'library-missed'),
                          rest(16) + hold(3, 710, 1524) + rest(77), 84),
    # Press inside the viewfinder without obscuring the shutter's color with
    # the contact marker. Use the draft after lifting as the poster.
    'hold-shutter': Timeline(('attachment-recording',), rest(12) + hold(36, 540, 1143) + rest(36), 70),
}


def timeline(name, action, crop):
    plan = TIMELINES.get(name) if isinstance(name, str) else None
    if not plan or (plan.fixtures and action not in plan.fixtures):
        raise ValueError('Expected a reviewed video gesture for this fixture')
    x, y, w, h = crop
    if w < 320 or h < 100:
        raise ValueError('Use a larger crop for a legible video')
    if any(p and not (x <= p[0] < x+w and y <= p[1] < y+h) for p in plan.samples):
        raise ValueError('The video crop must include the entire gesture')
    return plan


def _reader(crop, *, packed=False):
    """Read only the reviewed rectangle from phone.py's private Xvfb."""
    from PIL import Image, ImageGrab

    if __file__ != '/fixtures/gestures.py' or not os.path.isfile('/preview'):
        raise RuntimeError('Video requires the private phone capture namespace')
    display = os.environ['DISPLAY']
    x, y, w, h = crop
    # Pillow opens a new X connection and transfers the entire phone even
    # with a bbox. On busy hosts that can take longer than one frame.
    try:
        import gi
        gi.require_version('Gdk', '3.0')
        from gi.repository import Gdk
    except (ImportError, ValueError):
        return lambda: ImageGrab.grab(xdisplay=display, bbox=(x, y, x+w, y+h))

    root = Gdk.get_default_root_window()
    if root is None or root.get_scale_factor() != 1 or root.get_display().get_name() != display:
        raise RuntimeError('Expected the native private X11 display')

    def grab():
        buf = Gdk.pixbuf_get_from_window(root, x, y, w, h)
        if not buf or (buf.get_width(), buf.get_height(), buf.get_n_channels(), buf.get_bits_per_sample()) != (w, h, 3, 8):
            raise RuntimeError('Expected an unscaled RGB crop from Xvfb')
        # At 3×, avoid two extra nine-megabyte RGB copies and a full greyscale
        # pass on the touch thread. Never include row padding in the stream.
        if packed:
            rgb = buf.get_pixels()
            stride = buf.get_rowstride()
            if stride == 3*w:
                return rgb
            view = memoryview(rgb)
            return b''.join(view[y*stride:y*stride + 3*w] for y in range(h))
        return Image.frombytes('RGB', (w, h), buf.get_pixels(), 'raw', 'RGB', buf.get_rowstride(), 1)

    return grab


def record(plan, crop, app, touch, *, fps=FPS):
    """Run only on phone.py's private display. Stream unmarked crops, not full screens."""
    from PIL import Image, ImageGrab

    grab = _reader(crop, packed=crop[2] * crop[3] >= 2_000_000)
    previous = None
    start = time.monotonic()
    for i, point in enumerate(plan.samples):
        deadline = start + i / fps
        time.sleep(max(0, deadline - time.monotonic()))
        if point != previous:
            if point is None:
                touch('mouseup', 1)
            elif previous is None:
                touch('mousemove', *point, 'mousedown', 1)
            else:
                touch('mousemove', *point)
        previous = point
        # Give GPUI time to paint after delivering this sample. Do not silently
        # time-stretch a stalled preview, or pass a blank display off as motion.
        time.sleep(max(0, deadline + .5 / fps - time.monotonic()))
        frame = grab()
        if isinstance(frame, bytes):
            # Sample actual RGB triplets. If the grid is inconclusive, use
            # the full image as usual. The same contrast bound still applies.
            step = 127 * 3
            size = len(frame) // step
            sample = Image.merge('RGB', [Image.frombytes('L', (size, 1), frame[c::step][:size])
                                         for c in range(3)])
            low, high = sample.convert('L').getextrema()
            if high - low < 50:
                low, high = Image.frombytes('RGB', crop[2:], frame).convert('L').getextrema()
        else:
            low, high = frame.convert('L').getextrema()
        if high - low < 50:  # A valid crop can be empty during a transition.
            low, high = ImageGrab.grab(xdisplay=os.environ['DISPLAY']).convert('L').getextrema()
        if app.poll() is not None or high - low < 50:
            raise RuntimeError('Preview exited or did not paint while recording')
        if time.monotonic() - deadline > 3 / fps:
            print(f'Phone preview stalled at frame {i}. Retry on an idle host.', file=sys.stderr)
            raise SystemExit(STALLED)
        sys.stdout.buffer.write(frame if isinstance(frame, bytes) else frame.tobytes())
