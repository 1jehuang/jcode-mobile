"""Sample project for the website tour. Only the unmodified Mobile app draws UI.

This speaks the computer sync protocol on private loopback. There is no agent,
workspace, network account or real microphone. Only one exact message is accepted.
"""
import base64
import io
import json
import math
import os
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

TITLES = {
    'map': 'Trail map', 'offline': 'Cache fix', 'height': 'Elevation',
    'search': 'Trail search', 'saved': 'Saved hikes', 'units': 'Distance units',
}
FOLLOW_UP = 'run tests'


def trail_map():
    """The sample project's map.png, not a screenshot or an app overlay."""
    from PIL import Image, ImageDraw, ImageFont
    paper = Image.new('RGB', (960, 720), '#faf9f5')
    pen = ImageDraw.Draw(paper)
    # Topographic ridges with a common, smoothly warped coordinate system.
    for x in range(0, 960, 80):
        pen.line((x, 0, x, 720), '#e6e5df')
        pen.line((0, x, 960, x), '#e6e5df')
    for r in range(20, 1220, 20):
        ring = []
        for i in range(361):
            a = math.radians(i)
            x, y = 295 + r * math.cos(a), 185 + .8 * r * math.sin(a)
            ring.append((x + 40 * math.sin(y / 79) - 23 * math.sin(x / 95 + y / 30),
                         y + 65 * math.sin(x / 91) + 21 * math.cos(x / 23 + y / 84)))
        pen.line(ring, '#93958f' if r % 100 == 0 else '#c0c2bc', 2)
    route = [(134, 558), (238, 552), (296, 489), (436, 462), (354, 417), (211, 406),
             (188, 345), (277, 309), (434, 314), (540, 251), (672, 273), (725, 153)]
    for ink, width in [('white', 22), ('#151515', 9)]:
        pen.line(route, ink, width, joint='curve')
    face = ImageFont.truetype('/fixtures/mono.ttf', 34)
    for (x, y), name in [(route[0], 'Trailhead'), (route[-1], 'Pine Ridge')]:
        pen.ellipse((x-16, y-16, x+16, y+16), 'white', '#151515', 8)
        pen.text((x, y + (45 if name == 'Trailhead' else -45)), name, '#111111',
                 font=face, anchor='mm', stroke_width=6, stroke_fill='white')
    data = io.BytesIO()
    paper.save(data, 'PNG')
    return data.getvalue()


def question(text):
    return dict(role='user', text=text)


def answer(text):
    return dict(role='assistant', text=text)


def tests(*, running=False):
    call = dict(id='tests', name='bash', input={'command': 'cargo test offline'})
    rows = [dict(role='assistant', text='', display_text='', tool_calls=[call])]
    if not running:
        output = ('running 3 tests\ntest offline::cold_start ... ok\ntest offline::open_route ... ok\n'
                  'test offline::no_network ... ok\n\ntest result: ok. 3 passed; 0 failed')
        rows += [dict(role='tool', text='', display_text='',
                      tool_results=[dict(tool_use_id='tests', content=output)]),
                 answer('All three passed. Opening a saved route made **zero network requests**.')]
    return rows


def project(png):
    image = dict(media_type='image/png', data=base64.b64encode(png).decode('ascii'))
    return {
        'map': [question('Show me the Pine Ridge trail.'),
                dict(role='assistant', text='', images=[image]),
                answer('**Pine Ridge**\n\nThe route climbs 380 m over 4.2 km. I moved both labels clear of the trail.'),
                question('Can I use it offline?'),
                answer('Yes. Save the hike before you leave and the map travels with it.')],
        'offline': [question('Saved hikes go blank in airplane mode.'),
                    answer('The map waits for a new download even when a copy is on disk.'),
                    question('Use the saved copy first.'),
                    answer('Updated `open_route` to check the cache before it asks the server.\n\n'
                           '```rust\nif let Some(map) = cache.get(id) {\n    return Ok(map);\n}\n```\n\n'
                           'I added a regression test for airplane mode.')],
        'height': [question('How steep is Pine Ridge?'),
                   answer('## Elevation profile\n\nThe trail starts at **640 m** and tops out at **1,020 m**.\n\n'
                          '- Trailhead: 640 m\n- Creek crossing: 690 m\n- Lookout: 910 m\n- Pine Ridge: 1,020 m'),
                   question('Which part is steepest?'),
                   answer('The kilometer after the creek. It accounts for 220 m of the total climb.')],
        'search': [question('Find hikes by landmark.'), answer('Search now includes ridges and creek crossings.')],
        'saved': [question('Sort hikes by date.'), answer('The most recently saved hike appears first.')],
        'units': [question('Add a miles option.'), answer('The map and route list now use the same units.')],
    }


def voice(phone):
    """Feed the Linux meter paced, artificial PCM, never connect a mic or transcribe."""
    import socket
    from internal import voice_pcm
    if __file__ != '/fixtures/tutorial_project.py' or not Path('/preview').is_file():
        raise RuntimeError('Voice requires a private phone namespace')
    source = Path('/tmp/pcm')
    source.mkdir()
    (source / 'levels').write_bytes(voice_pcm())  # Same 50 ms windows as Discord.
    reader = source / 'parec'
    reader.write_text('#!/usr/bin/python3 -I\nimport time,os\n'
                      'data = open("/tmp/pcm/levels", "rb").read()\n'
                      'for n in range(6):\n    for i in range(0, len(data), 1600):\n'
                      '        os.write(1, data[i:i+1600])\n        time.sleep(.05)\n')
    reader.chmod(0o700)
    os.environ['PATH'] = f"{source}:{os.environ['PATH']}"
    # Hold the relay handshake open on private loopback, as in the Discord meter fixture.
    listener = socket.create_server(('127.0.0.1', 0))
    phone._profile(dict(api_base=f'https://127.0.0.1:{listener.getsockname()[1]}',
                        api_key='offline-sample', name='Trail guide'))
    return listener


def work_plan():
    def item(name, state):
        return dict(name=name, status=state)
    plan = dict(plan={'user_intention': 'Make saved hikes work offline'}, phases=[
        dict(phase=1, lanes=[dict(lane='maps', items=[item('Read saved routes', 'completed'),
                                                    item('Check the cache first', 'completed')])]),
        dict(phase=2, lanes=[dict(lane='tests', items=[item('Test airplane mode', 'in_progress'),
                                                       item('Test an empty cache', 'pending')]),
                             dict(lane='guide', items=[item('Update the trail guide', 'pending')])]),
    ])
    return [question('Make saved hikes work without signal.'),
            dict(role='assistant', text='', display_text='', tool_calls=[dict(id='plan', name='todo', input=plan)]),
            dict(role='tool', text='', display_text='', tool_results=[dict(tool_use_id='plan', content='Plan updated')]),
            answer('The app now opens a saved map before it tries the network. I’ll check both a saved hike and a new one.'),
            question('What happens on a first visit?'),
            answer('Without a local copy, the guide asks you to connect and save the hike first.')]


def serve(clip, phone):
    if __file__ != '/fixtures/tutorial_project.py' or not Path('/preview').is_file():
        raise RuntimeError('Tutorials require a private phone namespace')
    # Warm recent projects through the exact cache event read by this build.
    cache = Path('/tmp/home/.cache/jcode-mobile/session-list.json')
    cache.parent.mkdir(parents=True, exist_ok=True)
    saved = [dict(session_id=f'cloud-{i}', title=title, working_dir='/projects/trail-guide',
                  status='idle', transcript_bytes=3200,
                  updated_at_ms=round(time.time() * 1000) - 3600000 * (i+1))
             for i, title in enumerate(('Elevation labels', 'Print a trail guide', 'Guide cover'))]
    cache.write_text(json.dumps(dict(ev='sessions', sessions=saved)))
    png = trail_map()
    pages = project(png)
    if clip == 'photo':
        Path('/tmp/map.png').write_bytes(png)
        os.environ['JCODE_MOBILE_ATTACH'] = '/tmp/map.png'
        pages['map'] = [question('I have a new map for the guide.'),
                        answer('Send the map and I’ll check the labels against the trail.\n\n'
                               '## Map review\n\n- Look for labels on top of the route.\n'
                               '- Check the start and finish markers.\n- Test the map at phone size.')]
    if clip == 'plan':
        pages['offline'] = work_plan()
    if clip == 'tests':
        pages['offline'] += [question('Test the fix.'), *tests()]
    if clip == 'jump':
        pages['offline'] += [question('What should I try on the trail?'),
                             answer('## Field checks\n\n' + '\n'.join('- ' + text for text in (
                                 'Save a route before leaving.', 'Turn on airplane mode.', 'Reopen the app.',
                                 'Find the hike by name.', 'Open the saved map.', 'Zoom in on the trailhead.',
                                 'Check the distance and elevation.', 'Follow the route to the lookout.',
                                 'Return to the list of hikes.', 'Open the route again.'))),
                             question('Check the offline tests now.'),
                             answer('I’ll run the cache and network checks together.'), *tests(running=True)]
    now = round(time.time() * 1000)
    sessions = {key: dict(session_id=key, title=title, host='Laptop', cwd='/trails',
                          source='local', live=True, busy=key == 'offline' and clip == 'jump',
                          updated_at_ms=now - (i+1)*120000)
                for i, (key, title) in enumerate(TITLES.items())}
    history = {'/mobile/sessions/' + key: key for key in sessions}
    loaded = {key: threading.Event() for key in sessions}
    sent = threading.Event()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def reply(self, data):
            body = json.dumps(data).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            path = self.path.partition('?')[0]
            if path == '/mobile/sessions':
                self.reply(dict(sessions=list(sessions.values())))
            elif path == '/auth/verify':
                self.reply(dict(name='Trail guide'))
            elif path == '/mobile/commands':
                self.reply(dict(commands=[]))
            elif path in history:
                key = history[path]
                messages = [dict(seq=i, **msg) for i, msg in enumerate(pages[key])]
                self.reply(dict(session=sessions[key], messages=messages, more=False))
                if 'limit=1&' not in self.path:
                    loaded[key].set()
            else:
                self.send_error(404)

        def do_POST(self):
            size = int(self.headers.get('Content-Length', 0))
            expected = dict(kind='message', session_id='offline', text=FOLLOW_UP)
            if (clip != 'message' or self.path != '/mobile/commands' or sent.is_set()
                    or not 0 < size < 192 or json.loads(self.rfile.read(size)) != expected):
                self.send_error(405)
                return
            sent.set()
            pages['offline'] += [question(FOLLOW_UP), *tests()]
            self.reply(dict(command=dict(kind='message', session_id='offline', status='done',
                                         command_id='11111111-1111-4111-8111-111111111111')))

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    phone._profile(dict(api_base=f'http://127.0.0.1:{server.server_port}', api_key='', name='Trail guide', email='Trail guide'))
    return loaded, sent
