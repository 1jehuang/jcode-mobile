"""Fixed, read-only synced sessions inside the private phone namespace."""
import base64
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import threading


STUDIO = ('studio-activity', 'studio-activity-large')


def snapshot(action):
    session = dict(session_id='preview', source='local', title='Release notes', live=True,
                   busy=action == 'jump-status')
    if action == 'synced-result':
        # Older synced snapshots contain tool output without structured call data.
        messages = [dict(role='user', text='Run the library tests.'),
                    dict(role='tool', text='test result: ok. 3 passed; 0 failed')]
    elif action == 'jump-status':
        messages = [dict(role='user', text='Check the release notes.'),
                    dict(role='assistant', text='I’ll review the changes and run the tests.'),
                    dict(role='user', text='Which features need tests?'),
                    dict(role='assistant', text='\n'.join(f'- {name}' for name in (
                        'Session tabs', 'Search', 'Shared links', 'Local sessions', 'New chats',
                        'Long drafts', 'Markdown', 'Code blocks', 'Lists', 'Tool results',
                        'Files', 'Photos', 'Select all', 'Copy', 'Cut', 'Paste', 'Send',
                        'Keyboard shortcuts', 'Voice messages', 'Git status'))),
                    dict(role='user', text='Run the tests.'),
                    dict(role='assistant', text='🔧 bash: cargo test', display_text='', tool_calls=[
                        dict(id='tests', name='bash', input=dict(command='cargo test'))])]
    elif action in STUDIO:
        # Display-only facts from the live context, not a hosted chat or a tool run.
        session.update(title='Poster studio', host='Studio', busy=True, context=dict(
            runtime='serverless', execution_machine='Studio', repo='posters', model='gpt-5.2', auth_method='oauth',
            execution_environments=[dict(kind='device', name='Press', state='busy'),
                                    dict(kind='sandbox', name='Sandbox 3', state='idle'),
                                    dict(kind='device', name='Proof', state='offline')]))
        messages = [dict(role='user', text='Check the poster margins.'),
                    dict(role='assistant', text='I’ll compare the print and screen layouts.')]
    elif action in ('trail-chart', 'trail-keyboard'):
        messages = [dict(role='user', text='How do we choose a trail?'),
                    dict(role='assistant', text=(
                        '### Hiking plan\n\n```mermaid\nflowchart TD\n'
                        'A[Pick a trail] --> B{Open?}\nB -->|Yes| C[Pack lunch]\n'
                        'C --> D[Go hiking]\nB -->|No| E[Try another]\nE --> B\n```'))]
    elif action == 'trail-syntax':
        messages = [dict(role='user', text='Show the route and our check-in.'),
                    dict(role='assistant', text=(
                        '### Route\n\n```mermaid\nflowchart LR\nCabin --> Lake --> Ridge\n```\n\n'
                        '### Check-in\n\n```mermaid\nsequenceDiagram\n'
                        'Lee->>Sam: At the lake\nSam-->>Lee: See you soon\n```'))]
    elif action == 'image-viewer':
        icon = Path('/icon.png').read_bytes()
        if hashlib.sha256(icon).hexdigest() != '41acb36df334869f37df6dc1d354211b3a3373cf78b9eefb0963a977378c000f':
            raise ValueError('Expected the original Mobile icon shared by both public builds')
        messages = [dict(role='user', text='Show me the app icon.'),
                    dict(role='assistant', text='', images=[dict(
                        media_type='image/png', data=base64.b64encode(icon).decode('ascii'))])]
    else:
        raise ValueError('Unknown linked session')
    return dict(session=session, messages=[dict(seq=i, **msg) for i, msg in enumerate(messages)], more=False)


def start(action, profile):
    # Only phone.py in the private mount namespace can start this loopback server.
    if __file__ != '/fixtures/public_sync.py' or not Path('/preview').is_file():
        raise RuntimeError('Linked sessions require the private phone sandbox')
    page = snapshot(action)
    ready = threading.Event()
    # Old snapshots predate session metadata and the optional tail protocol.
    # Trail and studio examples use newer clients, with a complete two-row page.
    lookup = {'/mobile/sessions/preview?limit=1&after_seq=-1'}
    transcript = {'/mobile/sessions/preview?after_seq=-1'}
    studio = action in STUDIO
    current = studio or action in ('trail-chart', 'trail-keyboard', 'trail-syntax')
    if current:
        meta = '/mobile/sessions/preview?metadata=1&limit=1&after_seq=-1'
        lookup.update((meta, meta + '&live_tail=1&prompt_hint=1'))
        transcript.add('/mobile/sessions/preview?after_seq=-1&tail=1&prompt_hint=1')

    class Session(BaseHTTPRequestHandler):
        def do_GET(self):
            if studio and self.path == '/auth/verify':
                body = dict(name='Offline preview')
            elif studio and self.path == '/mobile/commands?receipt=1':
                body = dict(commands=[])
            elif (current and self.path == '/mobile/sessions') or (
                    studio and self.path == '/mobile/sessions?limit=500&include_live=1'):
                body = dict(sessions=[page['session']])
            elif self.path in lookup:
                body = dict(session=page['session'])
            elif self.path in transcript:
                body = page
            else:
                self.send_error(404)
                return
            data = json.dumps(body).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            if body is page:
                ready.set()

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(('127.0.0.1', 0), Session)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    # The studio pins reject empty bearer values before reaching loopback.
    profile(dict(api_key='studio-preview-only' if studio else '', name='Offline preview',
                 api_base=f'http://127.0.0.1:{server.server_port}'))
    return ready


def interact(action, xdotool):
    if action == 'synced-result':
        xdotool('mousemove', 60, 325, 'click', 1)  # Expand the same output.
    elif action == 'image-viewer':
        xdotool('mousemove', 250, 540, 'click', 1)  # Tap the inline image.
    elif action == 'jump-status':
        # Scroll all the way back so the position is independent of event timing.
        xdotool('mousemove', 410, 750, 'click', '--repeat', 35, '--delay', 15, 4)
