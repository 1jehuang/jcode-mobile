"""A real cached transcript, a lost relay read and optionally its successful retry."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import struct
import threading
import time


SESSION = '/mobile/sessions/preview?'
META = SESSION + 'metadata=1&limit=1&after_seq=-1'
TAIL = SESSION + 'after_seq=-1&tail=1&prompt_hint=1'
REVISION = 'a' * 64
POLL = TAIL + '&if_window=' + REVISION


class Relay:
    def __init__(self, action, recover):
        self.advice = action.endswith('-advice')
        self.recover = recover
        self.ready = threading.Event()
        self.poll = threading.Event()
        self.release = threading.Event()
        self.failed = threading.Event()
        self.retried = threading.Event()
        self.invalid = False
        if action in ('relay-outage', 'relay-advice'):
            title, self.draft = 'Notes', 'Try tags too.'
            rows = ('What should the notes list show?', 'Show the title and edit date. Put recent notes first.',
                    'Can I group notes?', 'Group them by project and keep a section for loose notes.',
                    'How should search work?', 'Match titles first, then highlight matching words in the note.')
        elif action in ('garden-outage', 'garden-advice'):
            title, self.draft = 'Garden', 'Add parsley too.'
            rows = ('What can grow in a window box?', 'Try basil and chives in a sunny spot. Use a box with drainage holes.',
                    'What about mint?', 'Give mint its own pot so it has room to spread.',
                    'How often should I water?', 'Check the soil each morning. Water when the top feels dry.')
        else:
            raise ValueError('Unknown relay scene')
        self.session = dict(session_id='preview', source='local', title=title, host='Studio',
                            cwd='/' + title.lower(), live=True, busy=False, message_count=len(rows))
        self.messages = [dict(seq=i, role='assistant' if i % 2 else 'user', text=text)
                         for i, text in enumerate(rows)]

    def interact(self, touch):
        # Type and leave the draft unfocused, never Send. Hold the first
        # conditional read until the exact same setup has finished on both apps.
        # Regular phones add a home bar below both controls. Older recipes used 375x667.
        small = os.environ.get('JCODE_MOBILE_SIZE', '375x667') == '375x667'
        touch('mousemove', 200, 1238 if small else 1524, 'click', 1, 'sleep', '0.25', 'type', self.draft)
        touch('sleep', '0.3', 'mousemove', 380, 925, 'click', 1, 'sleep', '0.3')
        if not self.poll.wait(5):
            raise RuntimeError('No conditional poll for the cached chat')
        self.release.set()
        if not self.recover:
            if not self.failed.wait(2):
                raise RuntimeError('Missing relay read failure')
            # Together with the normal 1.2s still settle, sample between real
            # one-second ticks, after another automatic attempt has failed.
            if self.advice:
                # Let the older app's short folder toast expire. The newer
                # six-second advice is still open at the same instant.
                time.sleep(.4)
                touch('mousemove', *((695, 1166) if small else (725, 1452)), 'click', 1, 'sleep', '0.8')
            else:
                time.sleep(1.3)

    def check(self):
        if self.invalid or not self.failed.is_set() or not self.retried.is_set():
            raise RuntimeError('Expected a lost relay read and an automatic retry, without a send')


def start(action, profile, *, recover):
    if __file__ != '/fixtures/relay.py' or not Path('/preview').is_file():
        raise RuntimeError('Relay sessions require the private phone sandbox')
    link = Relay(action, recover)

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path == '/mobile/sessions':
                body = dict(sessions=[link.session])
            elif self.path in (META, META + '&live_tail=1&prompt_hint=1'):
                body = dict(session=link.session)
            elif self.path == TAIL and not link.failed.is_set():
                body = dict(session=link.session, messages=link.messages, revision=REVISION,
                            more=False, older=False, unchanged=False)
            elif self.path == POLL and link.ready.is_set():
                link.poll.set()
                if not link.release.wait(8):
                    link.invalid = True
                    return
                if not link.failed.is_set() or not recover:
                    if recover:
                        time.sleep(.25)  # Start observe on the connected chat.
                    # Reset only this loopback GET. The real client classifies
                    # the transport failure, tracks its age and retries.
                    self.connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack('ii', 1, 0))
                    self.connection.close()
                    if link.failed.is_set():
                        link.retried.set()
                    link.failed.set()
                    return
                body = dict(session=link.session, messages=[], revision=REVISION,
                            more=False, older=False, unchanged=True)
            elif self.path == '/mobile/commands':
                body = dict(commands=[])
            elif self.path == '/auth/verify':
                body = dict(name='Offline preview')
            else:
                self.send_error(404)
                return
            data = json.dumps(body).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            if self.path == TAIL:
                link.ready.set()
            elif self.path == POLL:
                link.retried.set()

        def do_POST(self):
            link.invalid = True
            self.send_error(405)

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    # Newer readers reject an empty key before the loopback request.
    profile(dict(api_key='offline-sample', name='Offline preview', api_base=f'http://127.0.0.1:{server.server_port}'))
    return link
