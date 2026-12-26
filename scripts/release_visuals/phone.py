"""Capture the unmodified Linux GPUI phone preview, never the user's display."""
from __future__ import annotations

import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

# Only named actions, never scene-supplied commands, environment, or URLs.
# Geometry is in points. X11 draws at 2x, including text and vector icons.
PUBLIC_ACTIVITY = {'studio-activity': (390, 844), 'studio-activity-large': (320, 568)}
PUBLIC_SYNC = {'synced-result': (390, 844), 'jump-status': (390, 844), 'image-viewer': (375, 667),
               'trail-chart': (390, 844), 'trail-keyboard': (390, 844), 'trail-syntax': (390, 844),
               **PUBLIC_ACTIVITY}
PUBLIC_REVIEW = {'market-swipe': 'swipe-ready', 'market-fresh': 'swipe-live',
                 'market-followup': 'review-update', 'market-wait': 'review-update'}
PUBLIC_CONTINUITY = {'library-reply': 'same-chat-finish', 'library-send': 'same-chat-send',
                     'library-uncertain': 'same-chat-uncertain', 'library-copy': 'same-chat-copy',
                     'library-live': 'same-chat-live', 'library-interleave': 'same-chat-interleave',
                     'library-missed': 'same-chat-missed', 'library-echo': 'same-chat-echo',
                     'library-paused': 'same-chat-paused', 'library-paused-large': 'same-chat-paused-large',
                     'library-loop': 'md-mermaid-loop', 'library-wire': 'md-mermaid-wire'}
PUBLIC_NEW_TAB = ('atlas-places', 'atlas-home', 'atlas-review')
DEVICES = {'six-tabs': (375, 812), 'connected-draft': (390, 844),
           'git-clean': (390, 844), 'edit-menu': (390, 844), **PUBLIC_SYNC,
           **dict.fromkeys((*PUBLIC_REVIEW, *PUBLIC_CONTINUITY, *PUBLIC_NEW_TAB), (390, 844)),
           'library-paused-large': (320, 568)}
MEDIA = ('media-draft', 'media-loading', 'media-submitted', 'media-login', 'media-models')
AUTH = {'auth-oauth': 'oauth', 'auth-api-key': 'api_key'}
SIMULATORS = ('connected-draft', 'refresh-photo', *MEDIA, *AUTH)
PRIVACY = ('privacy-sign-in', 'privacy-permission', 'privacy-settings')
# Physical pixels on the 390pt phone. Account is near the bottom of its
# row, just below the old Guide button. All five taps are inert on #127.
# The previous release recognizes the same todos prefix and opens Settings
# normally. The new one also seeds the named, synthetic GitHub panel state.
GITHUB = ('github', 'github-checking', 'github-connected', 'github-error')
SETTINGS_SECTIONS = {'settings-home': None, 'settings-account': 318, 'settings-devices': 380,
                     'settings-cloud': 484, 'settings-guide': 585, 'settings-saved': 318,
                     **dict.fromkeys(GITHUB)}
CLEAR_MENU = ('clear-menu', 'clear-confirm')
OFFLINE_SETTINGS = ('privacy-settings', 'ring-glasses', *(s for s in SETTINGS_SECTIONS if s != 'settings-saved'))
# Both sources need the native runner, even for a follow-up left in the editor.
TOOL_CHATS = ('same-chat-tool-start', 'same-chat-tool-running', 'same-chat-tool-results')
INTENT_CHATS = ('same-chat-intent-start', 'same-chat-intent-running', 'same-chat-intent-succeeded',
                'same-chat-intent-failed', 'same-chat-intent-fallback')
RECEIPT_CHATS = ('same-chat-receipt-sizes', 'same-chat-receipt-edit', 'same-chat-receipt-reopened')
FOLLOWUPS = {'same-chat-live': 'send-text', 'same-chat-interleave': 'send-text',
             'same-chat-missed': 'send-text', 'same-chat-idle': 'send-text',
             'same-chat-unconfirmed': 'send-text', 'same-chat-owner': 'send-text', 'same-chat-echo': None,
             'same-chat-paused': None, 'same-chat-paused-large': None,
             **dict.fromkeys((*TOOL_CHATS, *INTENT_CHATS, *RECEIPT_CHATS))}
MATCHED_CHATS = ('md-mermaid-loop', 'md-mermaid-wire')
CONTINUITY = {**dict.fromkeys(MATCHED_CHATS),
              'same-chat-active': None, 'same-chat-ready': None, 'same-chat-blocked': None,
              'same-chat-copy': None, 'same-chat-unknown': None, 'same-chat-waiting': None,
              'same-chat-finish': 'observe', 'same-chat-send': 'send-text', 'same-chat-uncertain': 'send-text',
              **FOLLOWUPS}
CONTINUITY_ACTIONS = CONTINUITY.keys() | PUBLIC_CONTINUITY.keys()
FOLLOWUP_ACTIONS = {name for name in CONTINUITY_ACTIONS if PUBLIC_CONTINUITY.get(name, name) in FOLLOWUPS}
INTERNAL_DEVICES = dict.fromkeys((
    'version-label', 'session-map-offset', 'voice-signal', *MEDIA, *CONTINUITY, *PRIVACY,
    'sandbox-working', 'sandbox-sidebar', 'pull-refresh',
    'sandbox-availability', 'environment-sidebar',
    'draft-video', 'chat-video',
    'attachment-menu', 'attachment-preview', 'attachment-snapshot', 'attachment-keyboard',
    'attachment-recording', 'attachment-recorded', 'draft-file', 'chat-file',
    'md-outline', 'md-code', 'md-photo', 'md-multi', 'md-prompt', 'prompt-glass', 'reply-prompt',
    'md-mermaid', 'md-mermaid-keyboard', 'md-mermaid-fallback',
    'md-mermaid-zoom', 'md-mermaid-pan', 'md-mermaid-fit',
    'md-mermaid-node', 'md-mermaid-edge', 'md-mermaid-line', 'md-mermaid-copy', 'md-mermaid-focus',
    'draft-portrait', 'draft-landscape', 'draft-zoom', 'draft-pan', 'draft-fit', 'control-receipt',
    'reply-image', 'image-label', 'tap-image', 'pan-image', 'fit-image', 'chat-tabs', 'prompts', 'searches',
    'edits', 'citations', 'footer', 'chat-hold', 'session-map', 'drawer', 'voice', 'refresh-photo',
    'sidebar', 'swipe-tab', 'sidebar-closed', 'branch-search', 'map-hold', 'map-target', 'map-draft',
    'read-reply', 'reply-edge', 'glass-reply', 'start-tab', 'map-typing', 'tab-signals', 'tab-phases', 'tab-focus',
    'tab-plus', 'tab-plus-map', 'tab-activity', 'tab-activity-map', 'queued-inputs', 'queued-photo', 'queue-combined',
    'doom-menu', 'doom-scroll', 'doom-exit', 'doom-alone', 'doom-toggle', 'doom-tap-exit', 'doom-priority',
    'doom-backlog-menu', 'doom-backlog', 'doom-send',
    'doom-ready', 'doom-working', 'doom-live', 'doom-resume', 'doom-advance',
    'execution-mixed', 'execution-device', 'execution-idle', 'execution-empty', 'execution-parked',
    'route-cost', 'route-price-tap', 'route-oauth', 'route-unknown', 'route-live', *AUTH,
    'turn-working', 'turn-bash', 'turn-undated',
    'route-running', 'route-unpriced', 'route-partial',
    'new-tab-ranked', 'new-tab-inline', 'new-tab-expanded', 'new-tab-saved', 'new-tab-saved-chats',
    'new-tab-places', 'new-tab-home', 'review-link', 'private-steps', 'ring-glasses', *SETTINGS_SECTIONS, *CLEAR_MENU,
), (390, 844))
INTERNAL_LARGE_TEXT = ('execution-large', 'same-chat-paused-large')
INTERNAL_DEVICES.update(dict.fromkeys(('execution-keyboard', 'route-keyboard', *INTERNAL_LARGE_TEXT), (320, 568)))
LARGE_TEXT = (*INTERNAL_LARGE_TEXT, 'studio-activity-large', 'library-paused-large',
              'voice-starting-large', 'dictation-starting-large')
REPOS = ('common-repos', 'repo-start', 'more-folders')
INTERNAL_DEVICES.update(dict.fromkeys(REPOS, (440, 956)))
INTERNAL_REPO_OPEN = ('repo-open', 'repo-typing', 'repo-ready', 'repo-failed', 'repo-cloud')
PUBLIC_REPO_OPEN = ('atlas-open', 'atlas-typing', 'atlas-ready', 'atlas-failed', 'atlas-cloud')
REPO_OPEN = (*INTERNAL_REPO_OPEN, *PUBLIC_REPO_OPEN)
INTERNAL_DEVICES.update(dict.fromkeys(INTERNAL_REPO_OPEN, (440, 956)))
DEVICES.update(dict.fromkeys(PUBLIC_REPO_OPEN, (440, 956)))
INTERNAL_RELAY = ('relay-outage', 'relay-advice')
PUBLIC_RELAY = ('garden-outage', 'garden-advice')
RELAY = (*INTERNAL_RELAY, *PUBLIC_RELAY)
INTERNAL_DEVICES.update(dict.fromkeys(INTERNAL_RELAY, (375, 667)))
DEVICES.update(dict.fromkeys(PUBLIC_RELAY, (375, 667)))
INTERNAL_MIC = ('voice-starting', 'voice-starting-large', 'voice-auto', 'voice-off')
PUBLIC_MIC = ('dictation-starting', 'dictation-starting-large', 'dictation-auto', 'dictation-off')
MIC = (*INTERNAL_MIC, *PUBLIC_MIC)
MIC_SETTINGS = tuple(name for name in MIC if name.endswith(('-auto', '-off')))
INTERNAL_DEVICES.update(dict.fromkeys(INTERNAL_MIC, (390, 844)))
DEVICES.update(dict.fromkeys(PUBLIC_MIC, (390, 844)))
SIZES = DEVICES | INTERNAL_DEVICES
REGULAR = (390, 844)
# Published recipes through this build keep their original screens, so --check
# still reproduces them. Every later comparison shows a whole, regular phone.
LAST_CROPPED_BUILD = 1798139701


def whole_phone(scene):
    build = re.fullmatch('build-([0-9]+)', scene.get('after', ''))
    return bool(build) and int(build[1]) > LAST_CROPPED_BUILD


def size(scene):
    w, h = SIZES[scene['fixture']]
    return (max(w, REGULAR[0]), max(h, REGULAR[1])) if whole_phone(scene) else (w, h)



def private_phone(binary, size, *, appearance, scale=2, draft='', motion=True):
    """Shared boundary for comparisons and single-build tutorials, never a host display."""
    w, h = size
    icds = sorted(Path('/usr/share/vulkan/icd.d').glob('lvp_icd*.json'))
    if not icds:
        raise RuntimeError('Install the Mesa lavapipe Vulkan driver for software rendering')
    env = {
        'PATH': '/usr/bin:/bin', 'HOME': '/tmp/home', 'USER': 'preview', 'LANG': 'C.UTF-8',
        'XDG_RUNTIME_DIR': '/tmp/runtime', 'XDG_DATA_HOME': '/tmp/data',
        'VK_DRIVER_FILES': str(icds[0]), 'LIBGL_ALWAYS_SOFTWARE': '1', 'LP_NUM_THREADS': '4',
        'GPUI_X11_SCALE_FACTOR': str(scale), 'JCODE_MOBILE_SIZE': f'{w}x{h}',
        'JCODE_MOBILE_FRAMELESS': '1', 'JCODE_MOBILE_REDUCE_MOTION': '0' if motion else '1',
        'JCODE_MOBILE_APPEARANCE': appearance, 'JCODE_MOBILE_DRAFT': draft,
    }
    args = ['bwrap', '--unshare-all', '--die-with-parent', '--new-session',
            '--ro-bind', '/usr', '/usr', '--symlink', 'usr/bin', '/bin',
            '--proc', '/proc', '--dev', '/dev', '--tmpfs', '/tmp',
            '--dir', '/tmp/home', '--dir', '/tmp/runtime', '--chdir', '/tmp/home',
            '--ro-bind', str(binary), '/preview', '--ro-bind', str(Path(__file__).resolve()), '/phone.py']
    for system in ('/lib', '/lib64', '/etc/fonts', '/etc/ld.so.cache', '/etc/X11'):
        args.extend(['--ro-bind-try', system, system])
    return args, env


def sandbox(scene, binary, fixture):
    action = scene['fixture']
    if action in (*PRIVACY, 'ring-glasses', *SETTINGS_SECTIONS, *CLEAR_MENU) and (scene['draft'] or 'video' in scene):
        raise ValueError('Settings and privacy previews require stills with an empty draft')
    args, env = private_phone(binary, size(scene), appearance=scene['appearance'],
                              draft=scene['draft'], motion='video' in scene)
    if action in INTERNAL_DEVICES:
        args.extend(['--ro-bind', str(Path(__file__).resolve().with_name('internal.py')), '/internal.py'])
    if action in RELAY:
        args.extend(['--ro-bind', str(Path(__file__).resolve().with_name('relay.py')), '/fixtures/relay.py'])
        env.update(JCODE_MOBILE_OPEN_URL='jcode://session/preview', JCODE_MOBILE_KEYBOARD='0')
        if action.endswith('-advice'):
            # Keep the native tip legible without sampling live glass blur.
            env['JCODE_MOBILE_REDUCE_TRANSPARENCY'] = '1'
    if action in CONTINUITY_ACTIONS:
        args.extend(['--ro-bind', str(Path(__file__).resolve().with_name('continuity.py')), '/fixtures/continuity.py'])
        env.update(JCODE_TEST_SESSION='1', JCODE_HOME='/tmp/home/.jcode', TMPDIR='/tmp', JCODE_MOBILE_KEYBOARD='0')
    if action == 'version-label':
        # Bubblewrap consumes stdin into a read-only file beside /preview.
        # No file is ever placed in the shared hosted artifact directory.
        args.extend(['--ro-bind-data', '0', '/Info.plist'])
    if action in SIMULATORS:
        if fixture is None:
            raise ValueError('Missing verified simulator')
        args.extend(['--ro-bind', str(fixture), '/fixture'])
    if action in (*REPOS, 'new-tab-ranked', 'new-tab-inline', 'new-tab-expanded', 'new-tab-saved', 'new-tab-saved-chats'):
        env['JCODE_MOBILE_TEXT_SCALE'] = '0.8'
    if action in LARGE_TEXT:
        env['JCODE_MOBILE_TEXT_SCALE'] = '1.8'
    if action in REPO_OPEN:
        args.extend(['--ro-bind', str(Path(__file__).resolve().with_name('repo_open.py')), '/fixtures/repo_open.py'])
        env.update(JCODE_MOBILE_TEXT_SCALE='0.8', JCODE_MOBILE_KEYBOARD='1' if 'video' in scene else '0',
                   JCODE_MOBILE_REDUCE_TRANSPARENCY='1', JCODE_MOBILE_DIAGNOSTICS_OFF='1')
    elif action in INTERNAL_DEVICES or action in PUBLIC_MIC or action == 'connected-draft':
        env['JCODE_MOBILE_KEYBOARD'] = '1' if action in (
            'attachment-keyboard', 'execution-keyboard', 'route-keyboard', 'md-mermaid-keyboard') else '0'
    elif action in PUBLIC_REVIEW:
        helper = Path(__file__).resolve().with_name('public_review.py')
        args.extend(['--ro-bind', str(helper), '/fixtures/public_review.py'])
        env['JCODE_MOBILE_KEYBOARD'] = '0'
    elif action in PUBLIC_NEW_TAB:
        helper = Path(__file__).resolve().with_name('public_new_tab.py')
        args.extend(['--ro-bind', str(helper), '/fixtures/public_new_tab.py'])
        env['JCODE_MOBILE_KEYBOARD'] = '0'
    elif action in PUBLIC_SYNC:
        script = Path(__file__).resolve()
        args.extend(['--ro-bind', str(script.with_name('public_sync.py')), '/fixtures/public_sync.py'])
        if action == 'image-viewer':
            icon = script.parents[2] / 'ios-res/Icons.xcassets/AppIcon.appiconset/AppIcon.png'
            args.extend(['--ro-bind', str(icon), '/icon.png'])
        env.update(JCODE_MOBILE_OPEN_URL='jcode://session/preview',
                   JCODE_MOBILE_KEYBOARD='1' if action == 'trail-keyboard' else '0')
    elif action == 'six-tabs':
        env.update(JCODE_MOBILE_TABS='6', JCODE_MOBILE_TEXT_SCALE='0.84')
    elif action in ('git-clean', 'edit-menu'):
        env['JCODE_MOBILE_DEMO'] = 'git-clean' if action == 'git-clean' else 'todos'
    if action in PRIVACY or action == 'settings-saved':
        env['JCODE_MOBILE_DIAGNOSTICS_OFF'] = '1'
    if action == 'privacy-permission':
        env['JCODE_MOBILE_PREVIEW_AI_PERMISSION'] = '1'
    if action in MIC_SETTINGS or action in OFFLINE_SETTINGS or action in CLEAR_MENU:
        env['JCODE_MOBILE_DEMO'] = 'todos'  # Offline phone mode, no profile.
    if action in GITHUB:
        env.update(JCODE_MOBILE_DEMO=f'todos-{action}', JCODE_MOBILE_DIAGNOSTICS_OFF='1')
    command = ['/usr/bin/python3', '-I', '/phone.py', action]
    if 'video' in scene:
        args.extend(['--ro-bind', str(Path(__file__).resolve().with_name('gestures.py')), '/fixtures/gestures.py'])
        command.extend([scene['video'], *map(str, scene['crop'])])
    return [*args, *command], env


def capture(scene, binary, fixture=None, *, frames=None):
    from PIL import Image

    args, env = sandbox(scene, binary, fixture)
    if scene['fixture'] in FOLLOWUP_ACTIONS:
        if fixture not in ('baseline', 'candidate'):
            raise ValueError('Missing verified follow-up preview source')
        env['JCODE_VISUAL_CHECK_SOURCE'] = fixture
    stdin = {'stdin': subprocess.DEVNULL}
    if scene['fixture'] == 'version-label':
        if not isinstance(fixture, bytes):
            raise ValueError('Missing installed plist for version label')
        stdin = {'input': fixture}
    if ('video' in scene) != (frames is not None):
        raise ValueError('Video capture requires a private frame file')
    output = run_capture(args, env, frames, **stdin)
    if frames is not None:
        return
    with Image.open(io.BytesIO(output), formats=['PNG']) as frame:
        if frame.size != tuple(v * 2 for v in size(scene)):
            raise ValueError('Unexpected native phone dimensions')
        return frame.convert('RGB')


def run_capture(args, env, frames, **stdin):
    if frames is not None:
        if __package__:
            from .gestures import STALLED
        else:
            from gestures import STALLED
    for attempt in range(2):
        result = subprocess.run(args, env=env, **stdin, stdout=frames or subprocess.PIPE,
                                stderr=subprocess.PIPE, timeout=40)
        if frames is None or result.returncode != STALLED or attempt:
            break
        print('Discarding stalled recording and retrying from a fresh launch', file=sys.stderr)
        frames.seek(0)
        frames.truncate()
    if result.returncode:
        raise RuntimeError('Private phone preview failed: ' + result.stderr.decode(errors='replace')[-1000:])
    return result.stdout


def _profile(account):
    # This path only exists in the new mount namespace. Never load a host profile.
    path = Path('/tmp/data/jcode-mobile/account.json')
    path.parent.mkdir(mode=0o700, parents=True)
    path.write_text(json.dumps(account))


def _xdotool(*args):
    return subprocess.check_output(['xdotool', *map(str, args)], text=True, timeout=12).strip()


def _start_privacy_home():
    """The old app restores Home. The gated app need not fetch anything."""
    if __file__ != '/phone.py' or not Path('/preview').is_file():
        raise RuntimeError('Restored login requires the phone capture namespace')
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
    import threading

    # A saved answer avoids the empty chat's development build label. No
    # prompt, provider, deep link, or action to allow sharing on either side.
    home = dict(session_id='home', title='Home', source='local', host='Laptop', live=True, message_count=1,
                context=dict(repo='Home', session_actions=True),
                layout=dict(output=1, workspace=1, column=1, row=1, active=True, focused=True))
    replies = {'/auth/verify': dict(name='Offline preview'), '/mobile/commands': dict(commands=[]),
               '/mobile/sessions': dict(sessions=[home]),
               '/mobile/sessions/home': dict(session=home, more=False,
                                             messages=[dict(seq=0, role='assistant', text='The lake map is ready.')])}
    reads = set()
    invalid = threading.Event()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def send_error(self, *args):
            invalid.set()  # Includes unsupported methods, in particular any POST.
            super().send_error(*args)

        def do_GET(self):
            path = self.path.partition('?')[0]
            if path not in replies:
                self.send_error(404)
                return
            data = json.dumps(replies[path]).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            reads.add(path)

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    _profile(dict(api_base=f'http://127.0.0.1:{server.server_port}', api_key='offline-sample', name='Offline preview'))

    def check():
        if invalid.is_set() or (reads and '/mobile/sessions/home' not in reads):
            raise RuntimeError('Expected a gated login or read-only Home history')

    return check


def _start_mic(action):
    if action in MIC_SETTINGS:
        return  # Use the stock offline demo, not an account or a voice connection.
    if __file__ != '/phone.py' or not Path('/preview').is_file():
        raise RuntimeError('Synthetic audio requires the phone capture namespace')
    import atexit
    import socket
    # With no PCM, cat writes zero bytes. Sleep keeps stdout open instead of EOF.
    pcm = b''
    if action == 'voice-signal':
        import runpy
        pcm = runpy.run_path('/internal.py')['voice_pcm']()
    source = Path('/tmp/audio')
    source.mkdir()
    (source / 'sample').write_bytes(pcm)
    reader = source / 'parec'
    reader.write_text('#!/bin/sh\ncat /tmp/audio/sample && exec sleep 15\n')
    reader.chmod(0o700)
    os.environ['PATH'] = f"{source}:{os.environ['PATH']}"
    # Hold setup pending on private loopback. No handshake or transcription.
    listener = socket.create_server(('127.0.0.1', 0))
    atexit.register(listener.close)
    _profile(dict(api_base=f'https://127.0.0.1:{listener.getsockname()[1]}',
                  api_key='offline-sample', name='Offline preview'))


def _interact_mic(action, touch):
    if action not in MIC_SETTINGS:
        # Keep the pull held. Never release to send.
        touch('mousemove', 372, 1522, 'mousedown', 1, 'sleep', '0.08', 'mousemove', 372, 1495,
              'sleep', '0.08', 'mousemove', 372, 1280)
        return
    _open_settings(touch)
    if action.endswith('-off'):
        # Inside Auto, but in the gap above New session on the previous layout.
        touch('mousemove', 390, 1252, 'click', 1)


def _open_settings(touch, *, sections=False):
    # Open the drawer from its left edge and tap the account footer.
    touch('mousemove', 24, 670, 'mousedown', 1, 'sleep', '0.09', 'mousemove', 125, 670,
          'sleep', '0.09', 'mousemove', 630, 670, 'sleep', '0.25', 'mouseup', 1)
    _wait_mic_row(1568, (140, 220))
    if sections:
        # Wait for the footer avatar and label after the drawer animation.
        _wait_mic_row(1568, (46, 70), (140, 220))
    touch('mousemove', 200, 1568, 'click', 1)
    if sections:
        # Only the back label and centered title survive the list redesign.
        _wait_mic_row(137, (63, 116), (394, 444))
        return
    # Both edges of Opening tab must be in place before capturing or tapping.
    _wait_mic_row(1074, (32, 35), (745, 748))


def _wait_mic_row(y, *columns):
    if __file__ != '/phone.py' or not Path('/preview').is_file():
        raise RuntimeError('Settings require the phone capture namespace')
    from PIL import ImageGrab
    # Navigation can take longer on a busy software renderer. Check only
    # shared controls in the private display, never the mic label itself.
    deadline = time.monotonic() + 5
    time.sleep(.5)
    while time.monotonic() < deadline:
        row = ImageGrab.grab(bbox=(0, y, 780, y + 10), xdisplay=os.environ['DISPLAY']).convert('L')
        ranges = (row.crop((left, 0, right, 10)).getextrema() for left, right in columns)
        if all(high - low > 36 for low, high in ranges):
            return
        time.sleep(.1)
    raise RuntimeError('The Settings screen did not settle')


def _wait_stage(fixture, stage):
    deadline = time.monotonic() + 8
    while f'"{stage}"' not in Path('/tmp/stages').read_text():
        if fixture.poll() is not None or time.monotonic() > deadline:
            raise RuntimeError(f'Private simulator did not reach {stage}')
        time.sleep(.05)


def start_display(w, h):
    if __file__ != '/phone.py' or not Path('/preview').is_file():
        raise RuntimeError('Display requires the private phone capture namespace')
    os.umask(0o077)
    os.chmod('/tmp/runtime', 0o700)
    # Both X11 transports (abstract socket and /tmp) are private to this run.
    server = subprocess.Popen(['Xvfb', '-displayfd', '1', '-screen', '0', f'{w}x{h}x24',
                               '-nolisten', 'tcp', '-noreset'], stdout=subprocess.PIPE, text=True)
    number = server.stdout.readline().strip()
    if not number.isdigit():
        raise RuntimeError('Private Xvfb did not start')
    os.environ['DISPLAY'] = ':' + number


def launch(w, h):
    app = subprocess.Popen(['/preview'], stdout=subprocess.DEVNULL)
    window = _xdotool('search', '--sync', '--all', '--onlyvisible', '--pid', app.pid,
                      '--class', '^jcode-mobile$')
    if not window.isdigit():
        raise RuntimeError('Expected one GPUI phone window')
    _xdotool('windowmove', window, 0, 0, 'windowfocus', window)
    geometry = dict(row.split('=') for row in _xdotool('getwindowgeometry', '--shell', window).splitlines())
    if [int(geometry[k]) for k in ('X', 'Y', 'WIDTH', 'HEIGHT')] != [0, 0, w, h]:
        raise RuntimeError('GPUI did not fill the private display')
    return app


def _inside(action, video=None, *coordinates):
    from PIL import ImageGrab

    # Never expose the receipt-derived source to the app. Only the tool
    # fixtures need it to project the same events as two gateway versions.
    source = os.environ.pop('JCODE_VISUAL_CHECK_SOURCE', None)
    # The host chose the size with the recipe. The app reads the same variable.
    w, h = (int(v) * 2 for v in os.environ['JCODE_MOBILE_SIZE'].split('x'))
    start_display(w, h)
    ready = internal = None
    mic = action in MIC or action == 'voice-signal'
    if action in PRIVACY or action in OFFLINE_SETTINGS or action in CLEAR_MENU or action == 'settings-saved':
        if action in ('privacy-permission', 'settings-saved'):
            check_privacy = _start_privacy_home()
        if action == 'settings-saved':
            # Only the private namespace's new profile. Never press Use defaults.
            saved = Path('/tmp/data/jcode-mobile/prefs.json')
            original = json.dumps(dict(default_dir='/projects/lake-map', mobile_tab_only=True))
            with saved.open('x') as f:
                f.write(original)
    elif mic:
        _start_mic(action)
    elif action in RELAY:
        sys.path.insert(0, '/fixtures')
        import relay
        link = relay.start(action, _profile, recover=video == 'observe')
        ready = link.ready
    elif action in REPO_OPEN:
        sys.path.insert(0, '/fixtures')
        import repo_open
        repo = repo_open.start(action, _profile, clip=video == 'tap-repo')
        ready = repo.ready
    elif action in PUBLIC_NEW_TAB:
        sys.path.insert(0, '/fixtures')
        import public_new_tab
        ready = public_new_tab.start(action, _profile)
    elif action in PUBLIC_SYNC:
        sys.path.insert(0, '/fixtures')  # Only the read-only helper is mounted here.
        import public_sync
        ready = public_sync.start(action, _profile)
    elif action in PUBLIC_REVIEW:
        sys.path.insert(0, '/fixtures')
        import public_review
        market = public_review.start(action, _profile)
        ready = market.ready
    elif action in CONTINUITY_ACTIONS:
        sys.path.insert(0, '/fixtures')
        import continuity
        chat = continuity.start(PUBLIC_CONTINUITY.get(action, action), _profile, library=action in PUBLIC_CONTINUITY,
                                tool_source=source if action in TOOL_CHATS else None)
        # The computer page alone has no tool cards. Wait for the actual native read.
        ready = chat.active_history if action in INTENT_CHATS else chat.ready
    elif action in INTERNAL_DEVICES and action not in AUTH:
        import runpy
        internal = runpy.run_path('/internal.py')
        ready = internal['start'](action, _profile)
    if action == 'six-tabs':
        # The historical TABS hook checks for a profile, even for blank tabs.
        # Empty key, unserved loopback, no requests to an actual service.
        _profile({'api_key': '', 'name': 'Offline preview', 'api_base': 'http://127.0.0.1:9'})
    if action in SIMULATORS:
        # Only the private simulator receives the synthetic method. The app
        # learns it over the wire, never through its environment or profile.
        env = dict(os.environ, MOBILE_PREVIEW_METHOD=AUTH[action]) if action in AUTH else None
        # A short exchange keeps the empty-chat dev version out of the clip.
        history_size = '2' if video == 'send-photo' else '0'
        fixture = subprocess.Popen(['/fixture', '--history-size', history_size, '--duration-secs', '30',
                                    '--log', '/tmp/stages'], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env)
        account = json.loads(fixture.stdout.readline())['account']
        if not (re.fullmatch(r'http://127\.0\.0\.1:[0-9]+', account['api_base']) and
                account['email'].endswith('@example.invalid')):
            raise ValueError('Expected the loopback-only simulator fixture')
        _profile(account)
    app = launch(w, h)
    if ready is not None and not ready.wait(timeout=8):
        raise RuntimeError('Synthetic chat did not load')
    if action in AUTH:
        for stage in ('api_create', 'api_runtime', 'api_history', 'auth_poll'):
            _wait_stage(fixture, stage)
    elif action in ('connected-draft', *MEDIA):
        _wait_stage(fixture, 'api_history')
    elif action == 'refresh-photo':
        _wait_stage(fixture, 'photo_initial')
    # Let software rendering settle before starting the matched interaction.
    time.sleep(1.4)
    if action in CONTINUITY_ACTIONS:
        chat.interact(_xdotool)
    if action in RELAY:
        link.interact(_xdotool)
    if action in REPO_OPEN:
        repo.interact(_xdotool)
    if video is not None:
        sys.path.insert(0, '/fixtures')
        import gestures
        crop = tuple(map(int, coordinates))
        plan = gestures.timeline(video, action, crop)
        if video == 'hold-shutter':
            internal['open_viewfinder'](_xdotool)
        if video == 'restore-review':
            internal['start_review'](_xdotool)
        if video == 'send-photo':
            internal['pick_night_photo'](action, _xdotool)
        if action in ('queued-inputs', 'queued-photo', 'doom-scroll', 'doom-ready', 'doom-live', 'doom-resume', 'doom-advance',
                      'start-tab', 'pull-refresh',
                      'tab-activity', 'tab-activity-map', 'route-live', 'route-running'):
            # Complete the identical setup on both builds before recording.
            internal['interact'](action, _xdotool)
        if action in ('start-tab', 'pull-refresh'):
            # Observe the spinner after the tab transition or held pull settles.
            time.sleep(0.5)
        if action == 'doom-scroll':
            # Row five opened the map on older builds. Let the return to
            # chat finish painting before frame zero, just as for stills.
            time.sleep(1.2)
        if action in PUBLIC_REVIEW:
            market.enter(_xdotool)
        gestures.record(plan, crop, app, _xdotool)
        if action in REPO_OPEN:
            repo.check()
        if action in RELAY:
            link.check()
        if action in CONTINUITY_ACTIONS:
            chat.check(source)
        if action in PUBLIC_REVIEW and action != 'market-swipe' and not market.updated.is_set():
            raise RuntimeError('No live update during market review')
        if (internal is not None and action in internal['REVIEW_UPDATES']
                and not internal['REVIEW_FINISHED'].is_set()):
            raise RuntimeError('Did not deliver the session update during review')
        if video == 'send-photo':
            _wait_stage(fixture, 'photo_submitted')
        return
    if action in CLEAR_MENU:
        # Long-press the sole active tab in the signed-out todos demo.
        _xdotool('mousemove', 360, 142, 'mousedown', 1, 'sleep', '0.9', 'mouseup', 1)
        if action == 'clear-confirm':
            # Disabled New session in home on #127. Never accept the confirmation.
            _xdotool('sleep', '0.7', 'mousemove', 180, 1360, 'click', 1)
    elif action in SETTINGS_SECTIONS:
        _open_settings(_xdotool, sections=True)
        y = SETTINGS_SECTIONS[action]
        if y is not None:
            _xdotool('mousemove', 390, y, 'click', 1)
    elif action == 'ring-glasses':
        _open_settings(_xdotool)  # Capture the default Off row. Never tap the switch.
    elif action == 'privacy-settings':
        _open_settings(_xdotool)
        # Scroll to the bottom on both layouts. Do not press any account button.
        _xdotool('mousemove', 390, 650, 'click', '--repeat', 12, '--delay', 55, 5)
    elif mic:
        _interact_mic(action, _xdotool)
    elif internal is not None:
        internal['interact'](action, _xdotool)
        if action == 'refresh-photo':
            _wait_stage(fixture, 'photo_refresh')
        if action == 'media-submitted':
            _wait_stage(fixture, 'photo_submitted')
        if action in ('media-login', 'media-models'):
            _wait_stage(fixture, 'login_failure')
    elif action == 'git-clean':
        _xdotool('mousemove', 210, 1320, 'click', 1)  # Dismiss the stock Git panel.
    elif action == 'edit-menu':
        _xdotool('mousemove', 510, 1494, 'mousedown', 1, 'sleep', '0.95', 'mouseup', 1)
    elif action in PUBLIC_NEW_TAB:
        public_new_tab.interact(action, _xdotool)
    elif action in PUBLIC_SYNC:
        public_sync.interact(action, _xdotool)
    # Capture the stack change well before the cue starts fading at 1.3 s.
    settle = 0.7 if action in ('doom-backlog', 'doom-send', 'doom-working') else 1.2
    time.sleep(0.15 if action in ('media-loading', 'media-submitted') else settle)
    frame = ImageGrab.grab(xdisplay=os.environ['DISPLAY'])
    if action in ('privacy-permission', 'settings-saved'):
        check_privacy()
    if action == 'settings-saved' and saved.read_text() != original:
        raise RuntimeError('Inspecting settings changed a saved preference')
    if action in REPO_OPEN:
        repo.check()
    if action in RELAY:
        link.check()
    if action in CONTINUITY_ACTIONS:
        chat.check(source)
    if action in MEDIA:
        internal['check_media'](action, frame)
    low, high = frame.convert('L').getextrema()
    if app.poll() is not None or high - low < 50:
        raise RuntimeError('Preview exited or did not paint')
    frame.save(sys.stdout.buffer, 'PNG')
    # The private PID namespace and tmpfs are torn down on exit, including timeout.


if __name__ == '__main__':
    if __file__ != '/phone.py' or not Path('/preview').is_file():
        raise SystemExit('Use render.py to create a private capture namespace')
    _inside(*sys.argv[1:])
