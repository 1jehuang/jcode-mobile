"""Public city atlas examples, served only in the isolated phone namespace."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import threading


def inventory(action):
    studio = dict(session_id='atlas-0', title='City atlas', source='local', host='Studio', live=True,
                  updated_at_ms=1700000000000, message_count=2,
                  layout=dict(output=1, workspace=1, column=1, row=1, active=True, focused=True),
                  context=dict(runtime='serverless', execution_machine='Studio', session_actions=True,
                               model='gpt-5.1', auth_method='oauth'))
    if action in ('atlas-home', 'atlas-review'):
        return [studio]  # No cwd, repo or usage card at the old build's tap location.
    if action != 'atlas-places':
        raise ValueError('Unknown public new tab')
    studio['cwd'] = '/projects/city-atlas'
    studio['context'].update(repo='city-atlas', account_usage=[dict(
        provider='openai', auth_method='oauth', email='s***@example.invalid',
        windows=[dict(label='5h', left_pct=68)])])
    older = [dict(session_id=f'atlas-{i}', title='City atlas', source='local', host='Studio',
                  cwd=studio['cwd'], live=False, message_count=2, updated_at_ms=1700000000000 - i)
             for i in range(1, 6)]
    laptop = dict(session_id='routes', title='Bike routes', source='local', host='Laptop', live=True,
                  message_count=2, updated_at_ms=1699999999990,
                  context=dict(runtime='serverless', execution_machine='Laptop', session_actions=True))
    return [studio, *older, laptop]


def interact(action, touch):
    if action == 'atlas-review':
        return  # Show the suggestion in the original chat. Never open it.
    touch('mousemove', 730, 140, 'click', 1)
    if action == 'atlas-home':
        # The same tap hits blank space on the earlier build. Never wait for a receipt.
        touch('sleep', '0.75', 'mousemove', 390, 610, 'click', 1)


def start(action, profile):
    if __file__ != '/fixtures/public_new_tab.py' or not Path('/preview').is_file():
        raise RuntimeError('New tabs require the private phone sandbox')
    sessions = inventory(action)
    if action == 'atlas-places':
        cache = Path('/tmp/home/.cache/jcode-mobile/session-list.json')
        cache.parent.mkdir(parents=True, exist_ok=True)
        cache.write_text(json.dumps(dict(ev='sessions', sessions=[
            dict(session_id=f'metro-{i}', working_dir='/projects/metro-map', status='idle',
                 transcript_bytes=512, updated_at_ms=1700000000000 - i) for i in range(8)])))
    ready = threading.Event()
    history = {'/mobile/sessions/' + s['session_id']: s for s in sessions}
    messages = [dict(seq=0, role='user', text='What does the atlas show?'),
                dict(seq=1, role='assistant', text='Parks and bike routes.')]
    if action == 'atlas-review':
        messages[0]['text'] = 'Where can I check the printed atlas?'
        messages[1]['text'] = ('Check the suggested address first.\n\n'
                               '[Review the shop in Private Firefox](jcode-private://review/books.example)')

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            path = self.path.partition('?')[0]
            if path in history:
                body = dict(session=history[path], messages=messages, more=False)
            elif path == '/mobile/sessions':
                body = dict(sessions=sessions)
            elif path == '/mobile/commands':
                body = dict(commands=[])
            elif path == '/auth/verify':
                body = dict(name='Sam')
            else:
                return self.send_error(404)
            data = json.dumps(body).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            if path in history:
                ready.set()

        def do_POST(self):
            size = int(self.headers.get('Content-Length', 0))
            if self.path == '/cloud/host/connect':
                threading.Event().wait(15)  # Avoid introducing a retry timer on loopback.
                return
            if (action == 'atlas-home' and self.path == '/mobile/commands' and 0 < size < 128
                    and json.loads(self.rfile.read(size)) == dict(kind='local_home', session_id='atlas-0')):
                threading.Event().wait(15)  # Keep the start pending, never create or send.
            self.send_error(405)

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    profile(dict(api_key='offline-sample', name='Sam', email='sam@example.invalid',
                 api_base=f'http://127.0.0.1:{server.server_port}'))
    return ready
