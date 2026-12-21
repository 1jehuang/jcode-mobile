"""One synthetic computer chat and its private serverless history, never a real account."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import threading
import time
import uuid


SESSION = 'session_pine_cove'  # No embedded timestamp or changing age in the drawer.
TENANT = 'offline-preview'
TOKEN = 'synthetic-preview-only'
REVISION = '49189376-2980-4ca0-9726-8ee5c4da9532'
TURN = '39554b30-c232-4218-8258-39de7b372c47'
CAPABILITY = 'native.continuity.v1'
SEND = ('same-chat-send', 'same-chat-uncertain')
WITH_DRAFT = (*SEND, 'same-chat-ready', 'same-chat-blocked', 'same-chat-unknown', 'same-chat-waiting')
TRANSFER = dict(kind='transfer', session_id=SESSION, command_id=REVISION, status='queued')
BLOCKED = {'same-chat-blocked': 'legacy', 'same-chat-copy': 'legacy', 'same-chat-unknown': 'unknown_outcome'}
DRAFT = 'When is the last ferry?'
HISTORY = (
    ('user', 'Plan a day at Pine Cove.'),
    ('assistant', 'Take the morning ferry. The crossing takes 25 minutes and bikes ride free.'),
    ('user', 'Can we pick up lunch there?'),
    ('assistant', 'The market near the dock sells fresh bread and local cheese.'),
    ('user', 'Where can we walk from the dock?'),
    ('assistant', 'Follow the lake path past the boathouse. It’s a mile to the west pier.'),
    ('user', 'How long is the walk?'),
    ('assistant', 'Allow 20 minutes each way.'),
    ('user', 'Is there a good spot for a picnic?'),
)
PARTIAL = 'There are tables by the west pier.'
ANSWER = PARTIAL + ' The pines keep them shady all afternoon.'
REPLY = 'The last ferry leaves Pine Cove at 6 PM.'


def _private():
    if (__file__ != '/fixtures/continuity.py' or not Path('/preview').is_file()
            or os.environ.get('JCODE_TEST_SESSION') != '1'):
        raise RuntimeError('Same-chat fixtures require the private phone sandbox')


class Chat:
    def __init__(self, action):
        if action not in (*WITH_DRAFT, 'same-chat-copy', 'same-chat-active', 'same-chat-finish'):
            raise ValueError('Unknown same-chat fixture')
        self.action = action
        self.ready = threading.Event()
        self.recording = threading.Event()
        self.poll = threading.Event()
        self.finished = False
        self.lock = threading.Lock()
        self.states = set()
        self.sent = None
        self.reads_after_send = 0
        self.invalid = False
        rows = HISTORY if action in ('same-chat-active', 'same-chat-finish') else (*HISTORY, ('assistant', ANSWER))
        # The last computer sync never changes, even when the hosted reply arrives.
        self.messages = [dict(seq=i, role=role, text=text) for i, (role, text) in enumerate(rows)]
        self.session = dict(session_id=SESSION, title='Pine Cove', host='Laptop', source='local', runtime='serverless',
                            live=False, busy=False, pending_delivery=action == 'same-chat-waiting',
                            cwd='/projects/pine-cove', message_count=len(rows), transcript_bytes=1024)

    def page(self, metadata):
        if self.recording.is_set():
            with self.lock:
                if not self.finished:
                    # Start recording on a real poll. Release the same relay row on
                    # both builds. Only the native reader can see the new reply.
                    self.poll.set()
                    time.sleep(.85)
                    self.finished = True
        if metadata:
            return dict(session=self.session)
        self.ready.set()
        return dict(session=self.session, messages=self.messages, more=False)

    def snapshot(self, known):
        with self.lock:
            view = dict(tenant_id=TENANT, session_id=SESSION, revision=REVISION, provider='openai')
            if self.action in BLOCKED:
                self.states.add('blocked')
                return view | dict(state='blocked', reason=BLOCKED[self.action])
            active = self.action == 'same-chat-active' or (self.action == 'same-chat-finish' and not self.finished)
            rows = [*HISTORY, ('assistant', PARTIAL if active else ANSWER)]
            if active:
                view.update(state='active', active_turn_id=TURN, cursor='a' * 64)
            else:
                view.update(state='ready', revision=TURN, cursor='b' * 64)
            if self.sent:
                self.reads_after_send += 1
                if self.action == 'same-chat-send':
                    rows.extend([('user', DRAFT), ('assistant', REPLY)])
                    view.update(revision=self.sent, cursor='c' * 64)
            self.states.add(view['state'])
            if known != view['cursor']:
                view['history'] = dict(ev='history', session_id=SESSION,
                                       messages=[dict(role=r, content=t) for r, t in rows])
            return view

    def submit(self, body, turn=None):
        # A tap may reach the legacy transfer endpoint OR the same-chat endpoint,
        # never both. No transfer, provider call or real command is executed.
        with self.lock:
            if self.action not in SEND or self.sent:
                self.invalid = True
                raise ValueError('Unexpected or repeated submission')
            if turn is None:
                if body != dict(kind='transfer', session_id=SESSION, text=DRAFT):
                    raise ValueError('Unexpected transfer')
                self.sent = 'transfer'
            else:
                issued = uuid.UUID(turn)
                if (str(issued) != turn or issued.version != 4 or turn in (REVISION, TURN)
                        or body != dict(session_id=SESSION, revision=TURN, content=DRAFT)):
                    raise ValueError('Unexpected native turn')
                self.sent = turn
        if self.action == 'same-chat-uncertain':
            return 503, {}  # No acceptance receipt, and no turn ID in later reads.
        if turn is None:
            return 200, dict(command=TRANSFER)
        return 202, dict(session_id=SESSION, tenant_id=TENANT, turn_id=turn)

    def interact(self, touch, interact):
        _private()
        if self.action == 'same-chat-copy':
            interact('sidebar', touch)  # Reveal the separate option. Never tap it.
        elif self.action == 'same-chat-finish':
            self.recording.set()
            if not self.poll.wait(4):
                raise RuntimeError('Missing computer poll during same-chat preview')
        elif self.action in WITH_DRAFT:
            touch('mousemove', 240, 1524, 'click', 1, 'sleep', '0.25', 'type', DRAFT)
            touch('sleep', '0.35', 'mousemove', 400, 800, 'click', 1, 'sleep', '0.35')

    def check(self):
        # The debug runner writes a marker inside private tmpfs. It never
        # changes the requests served, input sequence or pixels on either side.
        native = Path('/tmp/expect-continuity').is_file()
        expected = {'ready'}
        if self.action in BLOCKED:
            expected = {'blocked'}
        elif self.action == 'same-chat-active':
            expected = {'active'}
        elif self.action == 'same-chat-finish':
            expected = {'active', 'ready'}
            if not self.finished:
                raise RuntimeError('Missing same-chat reply transition')
        if self.invalid or self.states != (expected if native else set()):
            raise RuntimeError('Unexpected same-chat fixture traffic or missing native history')
        if self.action in SEND:
            if not self.sent or (self.sent == 'transfer') == native:
                raise RuntimeError('Send did not reach the expected private endpoint')
            if native and self.reads_after_send < 2:
                raise RuntimeError('Missing follow-up polls after the single native submission')


def start(action, profile):
    _private()
    chat = Chat(action)

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def reply(self, status, value):
            data = json.dumps(value).encode()
            self.send_response(status)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            path, _, query = self.path.partition('?')
            if self.server is relay:
                if path == '/v1/auth/verify':
                    return self.reply(200, dict(name='Offline preview'))
                if path == '/v1/mobile/sessions':
                    return self.reply(200, dict(sessions=[chat.session]))
                if path == '/v1/mobile/sessions/' + SESSION:
                    return self.reply(200, chat.page('metadata=1' in query or query == 'limit=1&after_seq=-1'))
                queued = chat.sent == 'transfer' and action == 'same-chat-send'
                if path == '/v1/mobile/commands':
                    return self.reply(200, dict(commands=[TRANSFER] if queued else []))
                if path == '/v1/mobile/commands/' + REVISION and queued:
                    return self.reply(200, dict(command=TRANSFER))
                if path == '/v1/cloud/execution':
                    return self.reply(200, dict(enabled=True))
            elif path == '/health':
                return self.reply(200, dict(ok=True, capabilities=[CAPABILITY]))
            elif (path == '/v1/sessions/' + SESSION + '/continuity'
                  and self.headers.get('X-Jcode-Continuity-View') == 'mobile'
                  and self.headers.get('X-Jcode-Tenant-Grant') in ('preview-openai', 'preview-anthropic')):
                return self.reply(200, chat.snapshot(self.headers.get('X-Jcode-Continuity-Known')))
            self.send_error(404)

        def do_POST(self):
            try:
                size = int(self.headers.get('Content-Length', 0))
                if not 0 < size <= 512:
                    raise ValueError('Unexpected payload')
                body = json.loads(self.rfile.read(size))
                if self.server is gateway and self.path == '/v1/auth/exchange':
                    for provider in ('anthropic', 'openai'):
                        if body == dict(account_token=TOKEN, provider=provider, credentials={}):
                            return self.reply(200, dict(tenant_id=TENANT, provider=provider, grant='preview-' + provider,
                                                        expires_in=3600, imported_providers=0, stored_providers=['openai']))
                if self.headers.get('Authorization') == 'Bearer ' + TOKEN:
                    if self.server is relay and self.path == '/v1/mobile/commands':
                        return self.reply(*chat.submit(body))
                    if (self.server is gateway and self.path == '/v1/mobile/native-turn'
                            and self.headers.get('X-Jcode-Tenant-Grant') == 'preview-openai'
                            and self.headers.get('X-Jcode-Capabilities') == CAPABILITY):
                        return self.reply(*chat.submit(body, self.headers.get('X-Jcode-Turn-Id', '')))
            except ValueError:
                pass
            chat.invalid = True
            self.send_error(405)

    relay = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    gateway = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    for server in (relay, gateway):
        threading.Thread(target=server.serve_forever, daemon=True).start()
    os.environ.update(JCODE_CONTINUITY_GATEWAY_PORT=str(gateway.server_port),
                      JCODE_CONTINUITY_RELAY_PORT=str(relay.server_port), JCODE_CONTINUITY_TOKEN=TOKEN,
                      JCODE_MOBILE_OPEN_URL='jcode://session/' + SESSION)
    profile(dict(api_base=f'http://127.0.0.1:{relay.server_port}/v1', api_key=TOKEN, name='Offline preview'))
    return chat
