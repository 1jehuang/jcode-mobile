"""Tap one repo and hold the real start request on private loopback during input."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import threading
import time
from urllib.parse import parse_qs


RECEIPT = '12345678-1234-1234-1234-123456789abc'


class RepoOpen:
    def __init__(self, action, clip):
        audience, _, self.scene = action.partition('-')
        if self.scene not in ('open', 'typing', 'ready', 'failed', 'cloud') or (clip and self.scene != 'open'):
            raise ValueError('Unknown repo opening scene')
        if audience == 'repo':
            name, host, self.draft = 'lake-map', 'Laptop', 'Add a boat launch'
            rows = ('What is on the lake map?', 'The shore and the fishing pier.')
        elif audience == 'atlas':
            name, host, self.draft = 'city-atlas', 'Studio', 'Mark the bike paths'
            rows = ('What does the city atlas show?', 'The parks and the river.')
        else:
            raise ValueError('Unknown repo opening audience')
        self.clip = clip
        self.cloud = self.scene == 'cloud'
        self.picking = threading.Event()
        # A single live receiver and its older chats make one Common repos row.
        self.sessions = [dict(session_id=f'{name}-{i}', source='local', host=host, cwd='/projects/' + name,
                              title=name.replace('-', ' ').capitalize(), message_count=len(rows),
                              live=i == 0, updated_at_ms=1700000000000 - i) for i in range(6)]
        self.source = self.sessions[0]
        self.source.update(layout=dict(output=1, workspace=1, column=1, row=1, active=True, focused=True),
                           context=dict(runtime='serverless', execution_machine=host, repo=name,
                                        session_actions=True, model='gpt-5.1', auth_method='oauth'))
        self.messages = [dict(seq=i, role='assistant' if i else 'user', text=text) for i, text in enumerate(rows)]
        self.target = dict(session_id=name + '-new', source='local', host=host, cwd=self.source['cwd'],
                           live=True, message_count=0, context=self.source['context'])
        self.request = dict(kind='local_repo', session_id=self.source['session_id'])
        self.ready = threading.Event()
        self.started = threading.Event()
        self.release = threading.Event()
        self.finished = threading.Event()
        self.lock = threading.Lock()
        self.invalid = False
        self.queued = False
        self.succeeded = False

    def cloud_catalog(self):
        # Outrank the computer row with a cached Cloud folder. No live workspace.
        folder = 'trail-guide' if self.source['host'] == 'Laptop' else 'metro-map'
        return dict(ev='sessions', sessions=[
            dict(session_id=f'cloud-{folder}-{i}', working_dir='/projects/' + folder,
                 status='idle', transcript_bytes=512, updated_at_ms=1700000000000 - i)
            for i in range(8)])

    def interact(self, touch):
        touch('mousemove', 830, 140, 'click', 1, 'sleep', '0.9')
        if self.clip:
            return  # The recorded tap-repo timeline presses the row itself.
        self.picking.set()
        touch('mousemove', 440, 554, 'click', 1)
        if not self.started.wait(4):
            raise RuntimeError('The repo tap did not request the expected destination')
        if self.scene != 'open':
            # No editor tap, prefilled draft or Send. Type during the same
            # pending POST even when the older app has no focused editor.
            touch('sleep', '0.38', 'type', '--delay', 25, self.draft)
        if self.scene in ('ready', 'failed'):
            time.sleep(.28)
            self.release.set()
            if not self.finished.wait(5):
                raise RuntimeError('No empty history bind or rejected start')

    def check(self):
        complete = self.clip or self.scene in ('ready', 'failed')
        if (self.invalid or not self.started.is_set() or self.queued != complete
                or self.finished.is_set() != complete):
            raise RuntimeError('Expected a pending Cloud probe or one computer start, without a send')


def start(action, profile, *, clip):
    if __file__ != '/fixtures/repo_open.py' or not Path('/preview').is_file():
        raise RuntimeError('Repo starts require the private phone sandbox')
    repo = RepoOpen(action, clip)
    if repo.cloud:
        cache = Path('/tmp/home/.cache/jcode-mobile/session-list.json')
        cache.parent.mkdir(parents=True, exist_ok=True)
        cache.write_text(json.dumps(repo.cloud_catalog()))
    command = dict(repo.request, command_id=RECEIPT)

    class Handler(BaseHTTPRequestHandler):
        def reply(self, **body):
            data = json.dumps(body).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            path, _, query = self.path.partition('?')
            if path == '/auth/verify':
                self.reply(name='Offline preview')
            elif path == '/mobile/sessions':
                self.reply(sessions=repo.sessions)
            elif path == '/mobile/commands':
                self.reply(commands=[])
            elif path == '/mobile/sessions/' + repo.source['session_id']:
                self.reply(session=repo.source, messages=repo.messages, more=False)
                repo.ready.set()
            elif path == '/mobile/commands/' + RECEIPT and repo.queued:
                if repo.scene == 'failed':
                    self.reply(command=dict(command, status='failed',
                                            error='The computer could not start this session.'))
                    repo.finished.set()
                else:
                    repo.succeeded = True
                    self.reply(command=dict(command, status='done', result_session_id=repo.target['session_id']))
            elif path == '/mobile/sessions/' + repo.target['session_id'] and repo.succeeded:
                # Neither a receipt nor a metadata-only read proves an empty history bind.
                params = parse_qs(query)
                if params.get('metadata') == ['1'] and params.get('live_tail') != ['1']:
                    self.reply(session=repo.target)
                else:
                    self.reply(session=repo.target, messages=[], more=False, revision='a' * 64, older=False,
                               unchanged='if_window' in params)
                    if 'if_window' not in params:
                        repo.finished.set()
            else:
                self.send_error(404)

        def do_POST(self):
            try:
                body = json.loads(self.rfile.read(int(self.headers.get('Content-Length', 0))))
            except ValueError:
                body = None
            if self.path == '/cloud/host/connect' and isinstance(body, dict) and body.keys() == {'public_key'}:
                if repo.cloud:
                    if repo.picking.is_set():
                        repo.started.set()
                        if not repo.release.wait(12):
                            repo.invalid = True
                            return
                    self.send_error(404)
                    return
                # New tab also probes Cloud. Never connect it or show a retry
                # error while the local repo row is waiting for the tap.
                repo.started.wait(6)
                self.send_error(404)
                return
            with repo.lock:
                if (repo.cloud or self.path != '/mobile/commands' or body != repo.request
                        or not repo.ready.is_set() or repo.started.is_set()):
                    repo.invalid = True
                    self.send_error(400)
                    return
                repo.started.set()
            if clip:
                time.sleep(2)  # Past the connecting poster, well before the last frame.
            elif not repo.release.wait(12):
                repo.invalid = True
                return
            repo.queued = True
            self.reply(command=dict(command, status='queued'))

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    profile(dict(api_key='offline-sample', name='Offline preview',
                 api_base=f'http://127.0.0.1:{server.server_port}'))
    return repo
