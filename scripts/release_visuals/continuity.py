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
COMMAND = '968b9bd0-b3b5-482e-8426-54b0dfa33884'
TURN_PATH = f'/v1/sessions/{SESSION}/turns/{TURN}'
CAPABILITY = 'native.continuity.v1'
LIVE, INTERLEAVE, MISSED, ECHO = 'same-chat-live', 'same-chat-interleave', 'same-chat-missed', 'same-chat-echo'
IDLE, UNCONFIRMED, OWNER = 'same-chat-idle', 'same-chat-unconfirmed', 'same-chat-owner'
HOSTED = (INTERLEAVE, IDLE, MISSED, UNCONFIRMED, OWNER)
ACTIVE_SEND = (LIVE, *HOSTED)
WORKING = ('same-chat-active', 'same-chat-finish', *ACTIVE_SEND)
FOLLOWUPS = (*ACTIVE_SEND, ECHO)
PAUSED = ('same-chat-paused', 'same-chat-paused-large')
TOOL_START, TOOL_RUNNING, TOOL_RESULTS = 'same-chat-tool-start', 'same-chat-tool-running', 'same-chat-tool-results'
TOOLS = (TOOL_START, TOOL_RUNNING, TOOL_RESULTS)
INTENT_START, INTENT_RUNNING = 'same-chat-intent-start', 'same-chat-intent-running'
INTENT_SUCCEEDED, INTENT_FAILED = 'same-chat-intent-succeeded', 'same-chat-intent-failed'
INTENT_FALLBACK = 'same-chat-intent-fallback'
INTENTS = (INTENT_START, INTENT_RUNNING, INTENT_SUCCEEDED, INTENT_FAILED, INTENT_FALLBACK)
RECEIPT_SIZES, RECEIPT_EDIT = 'same-chat-receipt-sizes', 'same-chat-receipt-edit'
RECEIPT_REOPENED = 'same-chat-receipt-reopened'
RECEIPTS = (RECEIPT_SIZES, RECEIPT_EDIT, RECEIPT_REOPENED)
INTENT_HEADER = 'X-Jcode-Phone-Tool-Intents'
METRICS_HEADER = 'X-Jcode-Phone-Tool-Metrics'
CONTINUITY_PATH = f'/v1/sessions/{SESSION}/continuity'
READ_ONLY = (*PAUSED, *TOOLS, *INTENTS, *RECEIPTS)
LOOP, WIRE = 'md-mermaid-loop', 'md-mermaid-wire'
SEND = ('same-chat-send', 'same-chat-uncertain')
WITH_DRAFT = (*SEND, *FOLLOWUPS, *PAUSED,
              'same-chat-ready', 'same-chat-blocked', 'same-chat-unknown', 'same-chat-waiting')
TRANSFER = dict(kind='transfer', session_id=SESSION, command_id=REVISION, status='queued')
BLOCKED = {'same-chat-blocked': 'legacy', 'same-chat-copy': 'legacy',
           **dict.fromkeys(('same-chat-unknown', *PAUSED), 'unknown_outcome')}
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


def _mobile_grant(headers, cache):
    grant = headers.get('X-Jcode-Tenant-Grant')
    if (headers.get('X-Jcode-Continuity-View') == 'mobile' and headers.get('Cache-Control') == cache
            and 'Authorization' not in headers and 'X-Jcode-Turn-Id' not in headers
            and grant in ('preview-openai', 'preview-anthropic')):
        return grant


class Chat:
    title, folder = 'Pine Cove', 'pine-cove'
    history, partial, answer, draft, reply = HISTORY, PARTIAL, ANSWER, DRAFT, REPLY

    diagram = (
        'Delivery route', 'deliveries',
        'How does a delivery round work?',
        '### Delivery loop\n\n```mermaid\n'
        'flowchart TD\nA[Take order] --> B[Check address]\nB --> C{Nearby?}\n'
        'C -->|No| D[Book courier]\nC -->|Yes| E[Plan route]\nE --> F[Load van]\n'
        'F --> G[Drive]\nG --> H[Park]\nH --> I{Drop off?}\nI -->|Desk| J[Reception]\n'
        'I -->|Door| K[Ring bell]\nI -->|Box| L[Locker]\nJ --> M[Log delivery]\n'
        'K --> M\nL --> M\nD --> N[Next order]\nM --> N\nN --> A\n'
        '```',
    )
    wire = (
        'File actions', 'file-actions',
        'Show the edit and save steps.',
        '```mermaid\nflowchart TD; A[File]; B[Read]; C((Sync)); D[Save]; E(Edit); '
        'F(Send); A --> C; A --> D; A --> B; E ==> D; A --> F\n```',
    )

    def __init__(self, action):
        if action in (LOOP, WIRE):
            data = self.diagram if action == LOOP else self.wire
            self.title, self.folder, question, self.answer = data
            self.history = (('user', question),)
        elif action not in (*WITH_DRAFT, RECEIPT_REOPENED,
                            'same-chat-copy', 'same-chat-active', 'same-chat-finish'):
            raise ValueError('Unknown same-chat fixture')
        self.action = action
        self.ready = threading.Event()
        self.recording = threading.Event()
        self.poll = threading.Event()
        self.finished = False
        self.lock = threading.Lock()
        self.states = set()
        self.sent = None
        self.command = None
        self.active_history = threading.Event()
        self.draft_ready = False
        self.preflight = False
        self.relay_checked = False
        self.progress_polls = 0
        self.evidence_seen = False
        self.reads_after_send = 0
        self.invalid = False
        # The reopened phone still starts from the same computer sync as the live edit.
        rows = self.history if action in (*WORKING, RECEIPT_REOPENED) else (*self.history, ('assistant', self.answer))
        if action == ECHO:
            # Type the last prompt for real. Only the gateway will echo it.
            rows, self.draft = self.history[:-1], self.history[-1][1]
        # The last computer sync never changes, even when the hosted reply arrives.
        self.messages = [dict(seq=i, role=role, text=text) for i, (role, text) in enumerate(rows)]
        self.session = dict(session_id=SESSION, title=self.title, host='Laptop', source='local', runtime='serverless',
                            live=action in (LIVE, IDLE, ECHO, *PAUSED), busy=action == LIVE,
                            pending_delivery=action == 'same-chat-waiting',
                            cwd='/projects/' + self.folder, message_count=len(rows), transcript_bytes=1024)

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
            active = (self.action in WORKING and not self.finished
                      or self.action == ECHO and self.session['busy'])
            rows = [*self.history, ('assistant', self.partial if active else self.answer)]
            if active:
                view.update(state='active', active_turn_id=TURN, cursor='a' * 64)
            elif self.action == ECHO:
                rows = self.history[:-1]
                view.update(state='ready', cursor='b' * 64)
            else:
                view.update(state='ready', revision=TURN, cursor='b' * 64)
            if self.sent:
                self.reads_after_send += 1
                if self.action == 'same-chat-send':
                    rows.extend([('user', self.draft), ('assistant', self.reply)])
                    view.update(revision=self.sent, cursor='c' * 64)
            self.states.add(view['state'])
            if self.action == OWNER and self.preflight:
                # The checkpoint still exists after the failed owner check.
                self.evidence_seen = True
            if known != view['cursor']:
                view['history'] = dict(ev='history', session_id=SESSION,
                                       messages=[dict(role=r, content=t) for r, t in rows])
                if active:
                    self.active_history.set()
                if self.sent and ((self.action == ECHO and active)
                                  or (self.action in (MISSED, UNCONFIRMED) and not active)):
                    self.evidence_seen = True
            return view

    def interleave(self, body):
        with self.lock:
            client = body.get('client_id') if isinstance(body, dict) else None
            if (self.action not in HOSTED or self.action == OWNER or not self.relay_checked or self.sent
                    or not isinstance(client, str) or client in (REVISION, TURN, COMMAND)
                    or str(uuid.UUID(client, version=4)) != client
                    or body != dict(content=self.draft, display_role='user', client_id=client)):
                raise ValueError('Unexpected or repeated interleave')
            self.sent = client
            if self.action == MISSED:
                self.finished = True
                return 409, dict(error=dict(code='turn_finished', message='This turn has finished.'))
            return 202, dict(queued=True)

    def progress(self, grant):
        with self.lock:
            if (self.action not in HOSTED or not self.active_history.is_set() or not self.draft_ready
                    or self.command or self.finished):
                raise ValueError('Unexpected progress request')
            if not self.sent:
                if self.preflight or grant != 'preview-openai':
                    raise ValueError('Unexpected or repeated owner check')
                self.preflight = True
                if self.action == OWNER:
                    return 404, dict(error=dict(code='turn_not_found'))
                return 200, dict(seq=1, events=[])

            # Let two real polls display the queued draft. The third sees either
            # an exact, content-free mobile receipt or a completed history with
            # no proof. Never insert a sent row into the active transcript.
            if self.reads_after_send <= self.progress_polls:
                raise ValueError('Expected a fresh active read before progress')
            self.progress_polls += 1
            if self.progress_polls <= 2:
                if self.action == UNCONFIRMED and self.progress_polls == 2:
                    self.finished = True
                return 200, dict(seq=1, events=[])
            self.evidence_seen = True
            return 200, dict(seq=2, events=[dict(kind='interleaved', display_role='user', client_ids=[self.sent])])

    def submit(self, body, turn=None):
        # A tap may reach the legacy transfer endpoint OR the same-chat endpoint,
        # never both. No transfer, provider call or real command is executed.
        with self.lock:
            if self.action in (LIVE, IDLE, ECHO):
                expected = dict(kind='message', session_id=SESSION, text=self.draft)
                if isinstance(body, dict) and body.get('supports_inline_html') is True:
                    expected['supports_inline_html'] = True
                if self.sent or self.preflight or not self.draft_ready or turn is not None or body != expected:
                    raise ValueError('Unexpected or repeated computer message')
                self.sent = COMMAND
                self.command = dict(kind='message', session_id=SESSION, command_id=COMMAND,
                                    status='done' if self.action == ECHO else 'queued')
                return 200, dict(command=self.command)
            if self.action not in SEND or self.sent:
                self.invalid = True
                raise ValueError('Unexpected or repeated submission')
            if turn is None:
                if body != dict(kind='transfer', session_id=SESSION, text=self.draft):
                    raise ValueError('Unexpected transfer')
                self.sent = 'transfer'
            else:
                issued = uuid.UUID(turn)
                if (str(issued) != turn or issued.version != 4 or turn in (REVISION, TURN)
                        or body != dict(session_id=SESSION, revision=TURN, content=self.draft)):
                    raise ValueError('Unexpected native turn')
                self.sent = turn
        if self.action == 'same-chat-uncertain':
            return 503, {}  # No acceptance receipt, and no turn ID in later reads.
        if turn is None:
            return 200, dict(command=TRANSFER)
        return 202, dict(session_id=SESSION, tenant_id=TENANT, turn_id=turn)

    def interact(self, touch):
        _private()
        if self.action == WIRE:
            # Midpoint of Edit → Save in the 2x phone preview. A nearby
            # transparent button for the last edge used to intercept this tap.
            touch('mousemove', 491, 459, 'click', 1, 'sleep', '0.35')
        elif self.action == 'same-chat-copy':
            # Open the drawer on both versions without tapping the copy option.
            touch('mousemove', 24, 670, 'mousedown', 1, 'sleep', '0.09', 'mousemove', 125, 670,
                  'sleep', '0.09', 'mousemove', 630, 670, 'sleep', '0.25', 'mouseup', 1, 'sleep', '0.5')
        elif self.action == 'same-chat-finish':
            self.recording.set()
            if not self.poll.wait(4):
                raise RuntimeError('Missing computer poll during same-chat preview')
        elif self.action in WITH_DRAFT:
            # The idle computer is already usable on #117 without a hosted
            # read. Both sides wait for its transcript, not a version switch.
            if self.action in ACTIVE_SEND and self.action != IDLE and not self.active_history.wait(6):
                raise RuntimeError('Missing active history before Send')
            editor, dismiss = 1524, 800
            if self.action == 'same-chat-paused-large':
                # Regular phones add a home bar below the editor. Older recipes used 320x568.
                small = os.environ.get('JCODE_MOBILE_SIZE', '320x568') == '320x568'
                editor, dismiss = (1008, 440) if small else (1492, 800)
            touch('mousemove', 240, editor, 'click', 1, 'sleep', '0.25', 'type', self.draft)
            touch('sleep', '0.35', 'mousemove', 400, dismiss, 'click', 1, 'sleep', '0.35')
            self.draft_ready = True
            if self.action == ECHO:
                touch('mousemove', 710, 1524, 'click', 1)
                if not self.active_history.wait(6):
                    raise RuntimeError('No gateway echo after computer message')

    def check(self, source=None):
        # The debug runner writes a marker inside private tmpfs. It never
        # changes the requests served, input sequence or pixels on either side.
        native = Path('/tmp/expect-continuity').is_file()
        if self.action in FOLLOWUPS:
            idle_relay = self.action == IDLE and source == 'baseline'
            if (self.invalid or not native or not self.draft_ready or not self.ready.is_set()
                    or (not idle_relay and not self.active_history.is_set())
                    or source not in ('baseline', 'candidate')):
                raise RuntimeError('Missing verified active history or unexpected follow-up traffic')
            if source == 'baseline' and not idle_relay and self.action != ECHO:
                if self.sent or self.preflight:
                    raise RuntimeError('Baseline Send was not disabled')
            elif self.action == OWNER:
                if self.sent or not self.preflight or not self.evidence_seen:
                    raise RuntimeError('Expected a failed owner check and a fresh read without a post')
            else:
                computer = idle_relay or self.action in (LIVE, ECHO)
                if not self.sent or bool(self.command) != computer or not self.evidence_seen:
                    raise RuntimeError('Expected one follow-up and its receipt or finished history on the correct route')
            return
        expected = {'ready'}
        if self.action in (LOOP, WIRE):
            if not native or not self.ready.is_set() or self.sent:
                raise RuntimeError('Expected a read-only flowchart in the native chat preview')
        elif self.action in PAUSED:
            # Both runners have the reader. #117 never asks about an idle
            # computer before Send. Neither side should submit this draft.
            if (not native or source not in ('baseline', 'candidate') or not self.ready.is_set()
                    or not self.draft_ready or self.sent):
                raise RuntimeError('Missing verified idle chat or unsent draft')
            expected = {'blocked'} if source == 'candidate' else set()
        elif self.action in BLOCKED:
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


class ToolChat(Chat):
    """One active turn, projected as the old or new mobile gateway would return it."""
    history = (
        ('user', 'Help me put together a guide to Pine Cove.'),
        ('assistant', 'The draft covers the ferry, the market and the lake trail.'),
        ('user', 'Add the trail map near the top.'),
        ('assistant', 'The map is right below the introduction.'),
        ('user', 'Can you check if the map is current?'),
    )
    partial = 'I’ll check the date on the trail map.'

    def __init__(self, action, source):
        if action not in TOOLS or source not in ('baseline', 'candidate'):
            raise ValueError('Expected a verified tool preview source')
        super().__init__('same-chat-active')
        self.source = source
        role = {TOOL_START: 'tool_start', TOOL_RUNNING: 'tool_running', TOOL_RESULTS: 'tool'}[action]
        self.steps = [dict(role='assistant', content=self.partial),
                      dict(role=role, tool=dict(id='map', name='read'), content='')]
        if action == TOOL_RESULTS:
            self.steps.extend([
                dict(role='assistant', content='It’s from last spring. I’ll look for a newer map.'),
                dict(role='tool_failed', tool=dict(id='search', name='web_search'), content=''),
                dict(role='assistant', content='The search failed. I’ll check the park bulletin next.'),
            ])

    def snapshot(self, known):
        view = super().snapshot(known)
        if 'history' in view:
            # The old gateway only joined the public commentary. Neither
            # projection includes arguments, results or private reasoning.
            rows = view['history']['messages']
            if self.source == 'baseline':
                rows[-1]['content'] = ' '.join(s['content'] for s in self.steps if s['role'] == 'assistant')
            else:
                rows[-1:] = self.steps
        return view

    def check(self, source=None):
        super().check(source)
        if (source != self.source or not self.ready.is_set() or not self.active_history.is_set()
                or self.sent or self.finished):
            raise RuntimeError('Expected read-only active tool history from the verified source')


class IntentChat(Chat):
    """Both phones see the same live calls. Only the mobile GET can opt into their purposes."""
    history = (
        ('user', 'Help me plan a trip to Pine Cove.'),
        ('assistant', 'The train stops a short walk from the ferry.'),
        ('user', 'I’ll have a stroller with me.'),
        ('assistant', 'There’s a ramp at the ferry dock.'),
        ('user', 'Is there a lift at the station?'),
    )
    partial = 'I’ll look for a step-free route.'

    def __init__(self, action):
        if action not in INTENTS:
            raise ValueError('Unknown live tool intent fixture')
        super().__init__('same-chat-active')
        self.stage = action
        self.headers_seen = set()

    def snapshot(self, known, *, intents=None):
        # Check the actual request, including conditional polls. The source
        # receipt is used only after capture, never to pick a response.
        self.headers_seen.add(intents)
        view = super().snapshot(known)
        if 'history' not in view:
            return view

        def call(role, call_id, name, intent=None):
            tool = dict(id=call_id, name=name)
            if intents == '1' and intent:
                tool['input'] = dict(intent=intent)
                if role == 'tool':
                    role = 'tool_succeeded'
            return dict(role=role, tool=tool, content='')

        rows = view['history']['messages']
        role = {INTENT_START: 'tool_start', INTENT_RUNNING: 'tool_running'}.get(self.stage, 'tool')
        rows.append(call(role, 'map', 'read', 'Check the station map'))
        if self.stage in (INTENT_FAILED, INTENT_FALLBACK):
            rows.extend([
                dict(role='assistant', content='The lift is by the west exit. I’ll check for closures.'),
                call('tool_failed', 'alerts', 'web_search', 'Find lift alerts'),
            ])
        if self.stage == INTENT_FALLBACK:
            rows.extend([
                dict(role='assistant', content='The search failed. I’ll try the station guide.'),
                call('tool_running', 'guide', 'read'),  # No stated intent on either phone.
            ])
        return view

    def check(self, source=None):
        super().check(source)
        if (not self.ready.is_set() or not self.active_history.is_set() or self.sent or self.finished
                or self.headers_seen != {'baseline': {None}, 'candidate': {'1'}}.get(source)):
            raise RuntimeError('Expected read-only live tool history with the verified phone’s opt-in')


class ReceiptChat(Chat):
    """Same tool calls on two intent-aware phones, opt-in metrics only on finished calls."""
    history = (
        ('user', 'Help me update the Pine Cove guide.'),
        ('assistant', 'Let’s start with the ferry page.'),
        ('user', 'What’s new this summer?'),
        ('assistant', 'There are two more evening sailings.'),
        ('user', 'Add the times and check the links.'),
    )
    partial = 'I’ll update the guide and test the links.'
    answer = 'I added both sailings, but the link check timed out.'

    def __init__(self, action):
        if action not in RECEIPTS:
            raise ValueError('Unknown tool receipt fixture')
        # Open the saved chat from a fresh launch, not a cached live turn.
        super().__init__(action if action == RECEIPT_REOPENED else 'same-chat-active')
        self.stage = action
        self.headers_seen = set()
        self.history_served = False

    def snapshot(self, known, *, intents=None, metrics=None):
        self.headers_seen.add((intents, metrics))
        view = super().snapshot(known)
        if 'history' not in view:
            return view
        self.history_served = True
        opted = intents == metrics == '1'

        def call(call_id, name, intent, *, size=None, output=None, failed=False, changes=None, **arguments):
            tool = dict(id=call_id, name=name)
            if self.stage == RECEIPT_REOPENED:
                # Committed calls keep their actual input and result. Only the failure role changes.
                tool['input'] = dict(intent=intent, **arguments)
                return dict(role='tool_error' if failed and opted else 'tool', tool=tool, content=output)
            if output is not None:
                size = len(output.encode())
            role = 'tool_failed' if failed else 'tool'
            if size is None:
                role = 'tool_running'
            if intents == '1':
                tool['input'] = dict(intent=intent)
                if role == 'tool':
                    role = 'tool_succeeded'
                if opted and size is not None:
                    tool['input']['output_bytes'] = size
                    if changes and name == 'edit' and not failed:
                        tool['input']['changes'] = changes
            return dict(role=role, tool=tool, content='')

        rows = view['history']['messages']
        if self.stage == RECEIPT_SIZES:
            rows[-1]['content'] = 'I’ll check the summer timetable first.'
            rows.extend([
                call('guide', 'read', 'Read the guide', size=6400),
                call('times', 'read', 'Check ferry times', size=16000),
                call('routes', 'read', 'Compare routes', size=48000),
                call('stops', 'read', 'Check the stops'),
            ])
        else:
            edit = call('summer', 'edit', 'Add sailings', file_path='guide.md',
                        old_string='Last boat at 5 PM', new_string='Evening boats:\n6 PM\n8 PM', changes=[3, 1],
                        output='Edited guide.md: replaced 1 occurrence(s)\n\nFile diff:\n```diff\n'
                               '@@ -1 +1,3 @@\n-Last boat at 5 PM\n+Evening boats:\n+6 PM\n+8 PM\n```')
            check = call('links', 'bash', 'Test the links', command='check-links guide.md', failed=True,
                         output='Link check timed out after 30 seconds.')
            if self.stage == RECEIPT_REOPENED:
                rows[-1:-1] = [dict(role='assistant', content=self.partial), edit, check]
            else:
                rows.extend([edit, check])
        return view

    def check(self, source=None):
        super().check(source)
        expected = {'baseline': {('1', None)}, 'candidate': {('1', '1')}}
        if (not self.ready.is_set() or not self.history_served or self.sent or self.finished
                or self.headers_seen != expected.get(source)):
            raise RuntimeError('Expected read-only tool history with the verified phone’s metrics opt-in')


class LibraryChat(Chat):
    """Separate public editorial inputs. Same transport, timing and controls on both sides."""
    title, folder = 'Book club', 'book-club'
    diagram = (
        title, folder,
        'How do we handle book returns?',
        '### Book returns\n\n```mermaid\n'
        'flowchart TD\nA[Scan book] --> B[Review holds]\nB --> C{On hold?}\n'
        'C -->|No| D[Reshelve]\nC -->|Yes| E[Find reader]\nE --> F[Send note]\n'
        'F --> G[Wait]\nG --> H[Pack]\nH --> I{Pickup?}\nI -->|Desk| J[Checkout]\n'
        'I -->|Door| K[Deliver]\nI -->|Box| L[Locker]\nJ --> M[Log loan]\n'
        'K --> M\nL --> M\nD --> N[Next book]\nM --> N\nN --> A\n'
        '```',
    )
    # Keep all six labels four letters long so the same tap hits the same stroke.
    wire = (
        title, folder,
        'Show the book catalog actions.',
        '```mermaid\nflowchart TD; A[Book]; B[Read]; C((Sync)); D[Save]; E(Edit); '
        'F(Lend); A --> C; A --> D; A --> B; E ==> D; A --> F\n```',
    )
    history = (
        ('user', 'Help me plan a book club at the library.'),
        ('assistant', 'Pick a short story everyone can read in a week.'),
        ('user', 'How many people should I invite?'),
        ('assistant', 'Start with six readers. Everyone gets time to talk.'),
        ('user', 'How long should we meet?'),
        ('assistant', 'Plan for an hour, including time to pick the next book.'),
        ('user', 'What should I bring?'),
        ('assistant', 'Bring pencils and a stack of index cards.'),
        ('user', 'How do we start the discussion?'),
    )
    partial = 'Ask each reader to pick a line.'
    answer = partial + ' Take turns sharing why it stood out.'
    draft = 'What if two people pick the same line?'
    reply = 'Ask what each person noticed about it.'

    def __init__(self, action):
        super().__init__(action)
        if action in PAUSED:
            # Keep the draft and alert together even at 1.8x text on the narrow phone.
            self.draft = 'Who reads next?'


def start(action, profile, *, library=False, tool_source=None):
    _private()
    if action in TOOLS and not library:
        chat = ToolChat(action, tool_source)
    elif action in INTENTS and not library:
        chat = IntentChat(action)
    elif action in RECEIPTS and not library:
        chat = ReceiptChat(action)
    else:
        chat = LibraryChat(action) if library else Chat(action)

    def has_tool_headers(headers):
        return (action in (*INTENTS, *RECEIPTS) and INTENT_HEADER in headers
                or action in RECEIPTS and METRICS_HEADER in headers)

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
            if has_tool_headers(self.headers) and (self.server is not gateway or self.path != CONTINUITY_PATH):
                chat.invalid = True
                return self.send_error(404)
            if self.server is relay:
                if path == '/v1/auth/verify':
                    return self.reply(200, dict(name='Offline preview'))
                if path == '/v1/mobile/sessions':
                    return self.reply(200, dict(sessions=[chat.session]))
                if path == '/v1/mobile/sessions/' + SESSION:
                    if (query == 'metadata=1&limit=1&after_seq=-1'
                            and self.headers.get('Authorization') == 'Bearer ' + TOKEN
                            and self.headers.get('Cache-Control') == 'no-cache, no-store'):
                        with chat.lock:
                            if chat.preflight and not chat.sent and action != OWNER:
                                chat.relay_checked = True
                    return self.reply(200, chat.page('metadata=1' in query or query == 'limit=1&after_seq=-1'))
                command = TRANSFER if chat.sent == 'transfer' and action == 'same-chat-send' else chat.command
                if path == '/v1/mobile/commands':
                    return self.reply(200, dict(commands=[command] if command else []))
                if command and path == '/v1/mobile/commands/' + command['command_id']:
                    if action in (LIVE, IDLE):
                        if query != 'receipt=1' or self.headers.get('Authorization') != 'Bearer ' + TOKEN:
                            chat.invalid = True
                            return self.send_error(404)
                        chat.evidence_seen = True
                    return self.reply(200, dict(command=command))
                if path == '/v1/cloud/execution':
                    return self.reply(200, dict(enabled=True))
            elif path == '/health':
                capabilities = [CAPABILITY]
                if action in FOLLOWUPS:
                    capabilities.append('turns.progress.v1')
                return self.reply(200, dict(ok=True, capabilities=capabilities))
            elif (action in FOLLOWUPS and self.path == TURN_PATH + '/progress'
                  and (grant := _mobile_grant(self.headers, 'no-cache, no-store'))):
                try:
                    return self.reply(*chat.progress(grant))
                except ValueError:
                    pass
            elif (path == CONTINUITY_PATH
                  and self.headers.get('X-Jcode-Continuity-View') == 'mobile'
                  and self.headers.get('X-Jcode-Tenant-Grant') in ('preview-openai', 'preview-anthropic')):
                if action not in READ_ONLY or (not query and _mobile_grant(self.headers, 'no-cache, no-store')):
                    known = self.headers.get('X-Jcode-Continuity-Known')
                    if action in INTENTS:
                        return self.reply(200, chat.snapshot(known, intents=self.headers.get(INTENT_HEADER)))
                    if action in RECEIPTS:
                        return self.reply(200, chat.snapshot(known, intents=self.headers.get(INTENT_HEADER),
                                                            metrics=self.headers.get(METRICS_HEADER)))
                    return self.reply(200, chat.snapshot(known))
            if action in READ_ONLY and path.endswith('/continuity'):
                chat.invalid = True
            # Even an unsuccessful /result read would try to claim the original
            # stream. A later correct receipt must not rescue that comparison.
            if action in (*FOLLOWUPS, *READ_ONLY) and ('/turns/' in path or path.endswith(('/progress', '/result'))
                                                       or path.startswith('/v1/mobile/commands/')):
                chat.invalid = True
            self.send_error(404)

        def do_POST(self):
            if has_tool_headers(self.headers):
                chat.invalid = True
                return self.send_error(405)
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
                if (self.server is gateway and self.path == TURN_PATH + '/interleave'
                        and _mobile_grant(self.headers, 'no-store') == 'preview-openai'):
                    return self.reply(*chat.interleave(body))
                if self.headers.get('Authorization') == 'Bearer ' + TOKEN:
                    if self.server is relay and self.path == '/v1/mobile/commands':
                        self.reply(*chat.submit(body))
                        if action == ECHO:
                            # Only the completed command starts this hosted turn.
                            # Preserve the old transcript and the idle row already served.
                            with chat.lock:
                                chat.session = chat.session | dict(busy=True)
                        return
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
