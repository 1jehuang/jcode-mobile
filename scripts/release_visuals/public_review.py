"""Read-only public gallery fixtures for a morning at the market.

The phone gets only synthetic local sessions. The same real poll triggers a
new question or answer on either revision, without tapping a destination.
"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import threading
import time


CHATS = (
    ('Market', 'Where should we meet?', 'Meet at the clock tower.', '08:00'),
    ('Bakery', 'Best loaf?', 'Try the rosemary sourdough.', '11:00'),
    ('Flowers', 'Which flowers last?', 'Pick carnations or mums.', '09:00'),
    ('Bus', 'Next bus?', 'The next bus leaves at noon.', '10:00'),
)


class Market:
    def __init__(self, action):
        if action not in ('market-swipe', 'market-fresh', 'market-followup', 'market-wait'):
            raise ValueError('Unknown market review')
        self.action = action
        self.ready = threading.Event()
        self.loaded = [threading.Event() for _ in CHATS]
        self.entered = threading.Event()
        self.poll = threading.Event()
        self.updated = threading.Event()
        self._update_lock = threading.Lock()
        self.sessions = []
        for i, (name, _, _, _) in enumerate(CHATS):
            busy = action == 'market-wait' or i == 1 or (action == 'market-fresh' and i == 2)
            self.sessions.append(dict(
                session_id=f'market-{i}', title=name, source='local', host='Notebook', live=True,
                layout=dict(output=1, workspace=1, column=i+1, row=1, active=i == 0, focused=i == 0),
                context=dict(runtime='serverless', execution_machine='Notebook', session_actions=True),
                transcript_bytes=2048, message_count=1 if busy else 2, busy=busy,
                todos=[dict(id='item', content=name, priority='high', status='in_progress' if busy else 'completed')]))

    def page(self, index, metadata):
        followup = index == 0 and self.action == 'market-followup'
        arrival = index == 1 and self.action in ('market-fresh', 'market-wait')
        if self.entered.is_set() and ((followup and not metadata) or (arrival and metadata)):
            # Only the triggering poll waits. A second poll cannot replay the
            # change, and unrelated sessions stay responsive during the hold.
            with self._update_lock:
                if not self.updated.is_set():
                    self.poll.set()
                    time.sleep(1.2)
                    session = self.sessions[index]
                    status = 'in_progress' if followup else 'completed'
                    self.sessions[index] = session | dict(
                        busy=followup, updated_at_ms=1735729200000, message_count=3 if followup else 2,
                        todos=[session['todos'][0] | {'status': status}])
                    self.updated.set()
        session = self.sessions[index]
        if metadata:
            return dict(session=session)
        _, question, answer, date = CHATS[index]
        rows = [dict(seq=0, role='user', text=question)]
        if not session['busy'] or followup:
            rows.append(dict(seq=1, role='assistant', text=answer, created_at=f'2025-01-01T{date}:00Z'))
        if followup and session['busy']:
            rows.append(dict(seq=2, role='user', text='Is the tower near the market?'))
        return dict(session=session, messages=rows, more=False)

    def enter(self, touch):
        # Warm the transcripts on both builds before entering on Market.
        for x in (284, 340, 396, 228):
            touch('mousemove', x, 140, 'click', 1, 'sleep', '0.5')
        if not all(event.wait(2) for event in self.loaded):
            raise RuntimeError('Missing market transcript')
        touch('mousemove', 340, 760, 'click', '--repeat', 2, '--delay', 200, 1, 'sleep', '2.1')
        self.entered.set()
        if self.action != 'market-swipe' and not self.poll.wait(5):
            raise RuntimeError('Missing market review poll')


def start(action, profile):
    if __file__ != '/fixtures/public_review.py' or not Path('/preview').is_file():
        raise RuntimeError('Market sessions require the private phone sandbox')
    market = Market(action)
    paths = {'/mobile/sessions/' + row['session_id']: i for i, row in enumerate(market.sessions)}

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            path, _, query = self.path.partition('?')
            if path == '/mobile/sessions':
                body = dict(sessions=market.sessions)
            elif path in paths:
                body = market.page(paths[path], query == 'metadata=1&limit=1&after_seq=-1')
            elif path == '/mobile/commands':
                body = dict(commands=[])
            elif path == '/auth/verify':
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
            if 'messages' in body:
                market.loaded[paths[path]].set()
                market.ready.set()

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    profile(dict(api_key='', name='Offline preview', api_base=f'http://127.0.0.1:{server.server_port}'))
    return market
