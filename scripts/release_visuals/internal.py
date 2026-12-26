"""Matched synthetic synced chats for the private Linux phone renderer.

Only the app paints the UI. This fixture supplies the same read-only loopback
inventory, transcript bytes and gestures to both unmodified builds. The map
and repo start scenes hold a synthetic start request open without fulfilling it.
The receipt scene returns a canned response to one fixed input, without a daemon.
The queue and review scenes can hold one fixed input open without acknowledging it.
"""
from __future__ import annotations

import base64
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
import os
from pathlib import Path
import subprocess
import threading
import time

MAP = ('map-hold', 'map-target', 'map-draft', 'map-typing')
BACKLOG = ('doom-backlog-menu', 'doom-backlog', 'doom-send')
REVIEW_EMPTY = ('doom-working', 'doom-resume')
REVIEW_UPDATES = ('doom-live', 'doom-resume', 'doom-advance')
REVIEW_TABS = ('doom-ready', 'doom-working', *REVIEW_UPDATES)
DOOM = ('doom-menu', 'doom-scroll', 'doom-exit', 'doom-alone', 'doom-toggle', 'doom-tap-exit', 'doom-priority',
        *BACKLOG, *REVIEW_TABS)
SIDEBAR = ('sidebar', 'swipe-tab', 'sidebar-closed', 'branch-search')
SANDBOX = ('sandbox-working', 'sandbox-sidebar')
SAVED = ('new-tab-saved', 'new-tab-saved-chats')
RANKED = (*SAVED, 'new-tab-ranked', 'new-tab-inline', 'new-tab-expanded')
REPOS = ('common-repos', 'repo-start', 'more-folders')
TAB_ACTIVITY = ('tab-activity', 'tab-activity-map')
WORKING_TABS = (320, 376, 432)  # Centers in the expanded second workspace at 2x.
IDLE_TAB = 488
TAB_SIGNALS = ('tab-signals', 'tab-phases', 'tab-focus', *TAB_ACTIVITY)
TAB_PLUS = ('tab-plus', 'tab-plus-map')
QUEUED = ('queued-inputs', 'queued-photo')
MERMAID_ZOOM = ('md-mermaid-zoom', 'md-mermaid-pan', 'md-mermaid-fit')
MERMAID_TAPS = ('md-mermaid-node', 'md-mermaid-edge', 'md-mermaid-line', 'md-mermaid-copy', 'md-mermaid-focus')
CAMERA_RECORDINGS = ('attachment-recording', 'attachment-recorded')
CAMERA_PREVIEWS = ('attachment-preview', 'attachment-snapshot', 'attachment-keyboard', *CAMERA_RECORDINGS)
EXECUTION = ('execution-mixed', 'execution-device', 'execution-idle', 'execution-empty',
             'execution-parked', 'execution-keyboard', 'execution-large')
ROUTE = ('route-cost', 'route-price-tap', 'route-keyboard', 'route-unknown', 'route-oauth', 'route-live',
         'route-running', 'route-unpriced', 'route-partial')
TURN_TIMERS = ('turn-working', 'turn-bash', 'turn-undated')
REFRESH_ROUTE = threading.Event()
DRAFT_PHOTOS = ('draft-portrait', 'draft-landscape', 'draft-zoom', 'draft-pan', 'draft-fit')
MEDIA_LOGIN = ('media-login', 'media-models')
MEDIA_SEND = ('media-submitted', *MEDIA_LOGIN)
MEDIA = ('media-draft', 'media-loading', *MEDIA_SEND)
MEDIA_TEXT = 'Describe this night sky'
STARTING = threading.Event()  # Each preview runs in its own fresh namespace.
RECEIPT = threading.Event()
COMBINED_FIRST = threading.Event()
COMBINED_HISTORY = threading.Event()
PENDING_INPUT = threading.Event()
REVIEW_LOADED = threading.Event()
REVIEW_OPEN = threading.Event()
REVIEW_POLL = threading.Event()
REVIEW_FINISHED = threading.Event()
QUEUE_INPUTS = ('Check the ferry times', 'Add a picnic stop by the lake')
REFRESH_PULL = ('mousemove', 380, 940, 'mousedown', 1, 'sleep', '0.08', 'mousemove', 380, 1010,
                'sleep', '0.09', 'mousemove', 380, 1400)
CONTROL = '/model auto-account'
DOCUMENT = {'name': 'routes.csv', 'text': 'trail,km\nPier,2\nRidge,5\n'}


def _poster_png(*, banner=False, sheet=False, portrait=False):
    """A locally drawn travel poster, not a screenshot."""
    from PIL import Image, ImageDraw

    art = Image.new('RGB', (1280, 800), '#ffe5af')
    d = ImageDraw.Draw(art)
    for y in range(500):
        t = y / 500
        d.line((0, y, 1279, y), fill=(int(251 + 4*t), int(105 + 122*t), int(107 + 63*t)))
    d.ellipse((670, 90, 930, 350), '#fff4cd')
    d.polygon([(0, 250), (210, 313), (375, 185), (442, 236), (529, 154), (745, 358),
               (967, 210), (1059, 300), (1280, 140), (1280, 540), (0, 540)], '#c86069')
    d.polygon([(0, 310), (174, 178), (342, 305), (520, 227), (769, 438),
               (981, 320), (1125, 207), (1280, 266), (1280, 531), (0, 531)], '#744264')
    d.polygon([(0, 200), (183, 325), (391, 366), (680, 523), (907, 410),
               (1091, 394), (1280, 283), (1280, 580), (0, 580)], '#274965')
    d.rectangle((0, 510, 1280, 800), '#309794')
    for i in range(46):
        x, y, half = 798 + (i*31 % 93) - 46, 512 + i*6, 90 - (i*17 % 83)
        d.line((x-half, y, x+half, y), fill='#ffce85', width=4)
    d.polygon([(470, 559), (725, 559), (692, 584), (504, 584)], '#192d48')
    d.polygon([(594, 301), (594, 547), (455, 547)], '#fff5da')
    d.polygon([(606, 364), (711, 547), (606, 547)], '#ff8453')
    for x, y, size in [(14, 678, 400), (106, 704, 310), (204, 722, 229),
                       (270, 760, 160), (1089, 748, 206), (1180, 728, 304), (1255, 710, 442)]:
        for layer in range(4):
            w, top = size*(3+layer)//22, y-size+layer*size//5
            d.polygon([(x, top), (x-w, top+size//2), (x+w, top+size//2)], '#142f47')
    d.polygon([(0, 583), (623, 800), (0, 800)], '#142f47')
    d.polygon([(1280, 643), (830, 800), (1280, 800)], '#142f47')
    if portrait:
        # Keep the sail, sun and tips of both shores near the edges.
        art = art.crop((420, 0, 960, 800))
    if banner:
        art = art.crop((0, 250, 1280, 650))
    if sheet:
        # A bright print sheet exposes any dark seam at the pinned prompt.
        print_art = art.resize((552, 345))
        art = Image.new('RGB', (1280, 930), '#fffdf8')
        for x in (54, 674):
            for y in (80, 505):
                art.paste(print_art, (x, y))
    buf = io.BytesIO()
    art.save(buf, format='PNG')
    return buf.getvalue()


def illustration(*, banner=False, sheet=False):
    png = _poster_png(banner=banner, sheet=sheet)
    return {'media_type': 'image/png', 'data': base64.b64encode(png).decode('ascii')}


def _night_png(*, large):
    """Black edges blend into the dark composer unless the app frames them."""
    from PIL import Image, ImageDraw

    scale = 15 if large else 1
    art = Image.new('RGB', (336 * scale, 252 * scale), 'black')
    draw = ImageDraw.Draw(art)
    for x, y, size, color in [(167, 126, 74, '#ffdc87'), (200, 105, 69, 'black'),
                              (57, 89, 6, '#fff4cd'), (107, 202, 4, '#ffc96d'),
                              (255, 175, 5, '#fff4cd'), (267, 61, 7, '#ffc96d')]:
        draw.ellipse(tuple(v * scale for v in (x-size, y-size, x+size, y+size)), color)
    buf = io.BytesIO()
    art.save(buf, format='PNG')
    return buf.getvalue()


def _video(*, camera=False):
    """One second of silent, synthetic H.264, never a real file or recording."""
    return subprocess.check_output([
        'ffmpeg', '-v', 'error', '-nostdin', '-f', 'lavfi', '-i', 'testsrc2=size=160x90:rate=24',
        '-frames:v', '24', '-an', '-c:v', 'libx264', '-threads', '1', '-pix_fmt', 'yuv420p',
        '-bsf:v', 'filter_units=remove_types=6', '-fflags', '+bitexact', '-f', 'mov' if camera else 'mp4',
        '-movflags', 'frag_keyframe+empty_moov+default_base_moof', 'pipe:1'], timeout=10)


def messages(action):
    if action == 'version-label':
        return []  # Let the app render its own empty-chat panel after history loads.
    rows = []

    def add(role, text, **fields):
        rows.append(dict(seq=len(rows), role=role, text=text, **fields))

    def tool(name, inputs, result, **fields):
        key = f'call-{len(rows)}'
        add('assistant', '', tool_calls=[dict(id=key, name=name, input=inputs)])
        add('tool', '', tool_results=[dict(tool_use_id=key, content=result)], **fields)

    if action in TURN_TIMERS:
        add('user', 'Is the trail guide ready to publish?')
        add('assistant', 'The maps are ready. I still need to check the links in each guide.')
        add('user', 'Run the full link check on all the guides.')
        if action != 'turn-undated':
            # Keep the age mid-minute and distinct from the old 2s label so
            # the automatic change outline includes the whole first digit.
            start = time.time() - (197 * 60 + 30)
            rows[-1]['created_at'] = time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(start))
        if action == 'turn-bash':
            add('assistant', '', tool_calls=[dict(id='links', name='bash', input=dict(command='npm run check-links'))])
    elif action in (*EXECUTION, *ROUTE):
        add('user', 'Check the trail map before we publish it.')
        add('assistant', 'The trail names match the guide. The route checks passed.')
    elif action == 'control-receipt':
        add('user', 'Plan a morning at Pine Point.')
        add('system', 'Account quota exhausted.')
    elif action == 'chat-file':
        add('user', 'Which trail is shorter?\n\n[Attached files (JSON)]\n'
            + json.dumps([DOCUMENT], separators=(',', ':')))
        add('assistant', 'The Pier trail is shorter at 2 km.')
    elif action == 'chat-video':
        clip = dict(media_type='video/mp4', data=base64.b64encode(_video()).decode('ascii'))
        add('user', 'Can you show the clip again?', images=[clip])
        tool('read', {'file_path': 'sample.mp4'}, 'Video: sample.mp4 (video/mp4)', images=[clip])
        add('assistant', 'Here it is.')
    elif action == 'private-steps':
        # Identical suggestion text in each app. No real private window,
        # unlock, biometric input, action or return message is simulated.
        add('user', 'How can I get back to the shop?')
        add('assistant', 'Unlock the tab you left open on your phone.\n\n'
            '[Resume Private Firefox](jcode-private://step/resume)\n\n'
            'If you want to check the next section instead:\n\n'
            '[Review one scroll down](jcode-private://step/down)')
    elif action == 'review-link':
        add('user', 'Can I check the gear shop myself?')
        add('assistant', 'You can check the address before opening it.\n\n'
            '[Review the shop in Private Firefox](jcode-private://review/shop.example)')
    elif action == 'md-outline':
        add('user', 'Plan a morning at Pine Point.')
        add('assistant', '# Pine Point loop\n\n'
            'Take the **west trail** past *Cedar Cove*. '
            'Follow the ~~red~~ [blue blazes](https://example.org/trail).\n\n'
            '## Before you go\n\n'
            '- [x] Save the map\n'
            '- [ ] Pack lunch\n'
            '  - Fruit and cheese\n'
            '  - Water for two\n\n'
            '> **Tip:** The ferry fills up by noon.\n\n'
            '---\n\n'
            '1. Cross the bridge.  \n   Watch for bikes.\n'
            '2. Turn left at the pier.')
    elif action == 'md-code':
        add('user', 'Which walks are under 5 km?')
        add('assistant', '## Lake trails\n\n'
            '| Trail | Length | Grade |\n'
            '| :--- | ---: | :---: |\n'
            '| **Pier** | 2.0 km | Easy |\n'
            '| **Pine Point** | 4.2 km | Easy |\n'
            '| West ridge | 8.5 km | Hard |\n\n'
            '### Short walks\n\nSet `max_km` to 5.\n\n'
            '~~~python\n'
            'for trail in trails:\n'
            '    if trail.km < max_km:\n'
            '        print(trail.name)\n'
            '~~~')
    elif action == 'md-mermaid-fallback':
        add('user', 'Show me a flowchart and the message exchange.')
        add('assistant', '### Sync path\n\n```mermaid\nflowchart LR\n'
            'Phone --> Queue --> Cloud\n```\n\n### Messages\n\n'
            '```mermaid\nsequenceDiagram\nPhone->>Cloud: Sync\nCloud-->>Phone: Saved\n```')
    elif action in ('md-mermaid', 'md-mermaid-keyboard', *MERMAID_ZOOM, *MERMAID_TAPS):
        add('user', 'What happens if a check fails?')
        add('assistant', '### Build checks\n\n```mermaid\nflowchart TB\n'
            'A(Build) --> B[Lint]\nA --> C[Test]\nA --> D[Review]\n'
            'B --> E{All pass?}\nC --> E\nD --> E\n'
            'E -->|Yes| F(Ship)\nE -->|No| G[Fix]\nG --> A\n```\n\n'
            'Fix the issue, then rerun all three checks.')
    elif action == 'md-photo':
        add('user', 'Draw the lake at sunset.')
        add('assistant', '**Lake at sunset** with a lone sailboat framed by pines on the west shore.',
            images=[illustration()])
    elif action == 'md-multi':
        add('user', 'Show the poster and a banner crop.')
        add('assistant', '![Pine Point at sunset](poster.png)\n'
            '![A sailboat against the mountains](banner.png)\n\n'
            'Use the **wide crop** for the header and the *full poster* for print.',
            images=[illustration(), illustration(banner=True)])
    elif action in ('md-prompt', 'reply-prompt'):
        add('user', 'Which trail should I take for this view of the lake at sunset?', images=[illustration()])
        add('assistant', 'Follow the west trail to Pine Point.')
    elif action == 'prompt-glass':
        add('user', 'Show me a sheet of lake postcards and plan a weekend by the water.')
        add('assistant', '', images=[illustration(sheet=True)])
        for row in messages('glass-reply')[1:]:
            add(row['role'], row['text'])
    elif action in ('reply-image', 'image-label', 'tap-image', 'pan-image', 'fit-image'):
        add('user', 'Draw a sunset on an alpine lake.')
        output = dict(images=[illustration()])
        if action == 'image-label':
            output['display_text'] = '[Attached image associated with the preceding tool result: lake.png]'
        tool('image', {'prompt': 'Alpine lake at sunset'}, 'Generated image', **output)
        add('assistant', 'Warm skies, cool water and one tiny sailboat.')
    elif action == 'prompts':
        add('user', 'Plan a lakeside walk.')
        add('assistant', 'Start at the dock and follow the west shore.')
        add('user', 'Make it a loop with a picnic stop near the water.')
        add('assistant', 'Stop at Pine Point, then return through the meadow.')
    elif action == 'searches':
        add('user', 'Check the trail and ferry before we go.')
        tool('web_search', {'action': {'query': 'lake trail access', 'intent': 'Check trail conditions'}},
             'Searched: lake trail access\n\nWest trail open.')
        tool('web_search', {'query': ''}, 'Searched: lake ferry times\n\nLast ferry at 6 PM.')
        add('assistant', 'The west trail is open. The last ferry leaves at 6 PM.')
    elif action == 'edits':
        add('user', 'Update the trail guide and add a packing list.')
        tool('edit', {'path': 'guide.md'}, 'Edited guide.md: replaced 1 occurrence(s)\n'
             '1- North pier\n1+ West pier\n2+ Take the ferry\n3+ Walk to Pine Point')
        tool('write', {'path': 'packing.md'}, 'Created packing.md (8 lines):\n1+ Rain jacket\n...')
        add('assistant', 'I updated the route and added eight essentials.')
    elif action == 'citations':
        add('user', 'What causes the red glow at sunset?')
        add('assistant', 'Sunlight travels through more air at sunset. \ue200cite\ue202turn0view0\ue201 '
            'Shorter blue wavelengths scatter away, leaving warm reds and oranges.')
    elif action in ('voice', 'read-reply', 'reply-edge', 'glass-reply', *QUEUED, *SANDBOX):
        add('user', 'Plan a weekend by the lake.')
        add('assistant', '**Stop 1: Pine Ridge**\n\nFollow the marked trail beyond the old lookout. '
            'Bring a map, a windbreaker and plenty of water.\n\nAllow an hour for the walk and another '
            'half hour for lunch. Watch for herons at the edge of the lake.')
        add('assistant', '**Stop 2: Maple Cove**\n\nFrom the footbridge, look for the narrow path that '
            'follows the stream down to the cove.\n\nTake the ferry across the lake. The captain usually '
            'makes a short stop at Birch Island.')
        add('assistant', '**Stop 3: West Pier**\n\nWalk past the boat sheds to the end of the pier. '
            'The view here is worth the extra mile.\n\nBring a blanket and watch the sun set behind the ridge.')
        add('assistant', '**The next morning**\n\nHead back early for a different view from the water. '
            'Rent a canoe at the dock or take the first ferry to the island.\n\nFinish with brunch at the '
            'bakery across from the station before taking the train home.')
        if action == 'glass-reply':
            add('assistant', '**Return trip**\n\nThe last train leaves after sunset. Pick up your tickets '
                'at the station before heading to the pier. Keep a light jacket handy for the ferry ride.')
        if action in SANDBOX:
            # End on the user's question: a busy assistant with text is already responding.
            add('user', QUEUE_INPUTS[0])
    else:
        add('user', 'Where should we watch the sunset?')
        add('assistant', 'Try the west pier for a view across the lake.')
    return rows


def _scroll_messages(action, session):
    # Reuse the held reply, but give each neighboring chat its own history.
    if action in REVIEW_TABS:
        if action in REVIEW_EMPTY and session['title'] == 'Trail guide':
            # Keep the first prompt clear of the entry cue, and the running
            # timer below the still rather than beside Exit.
            rows = messages('voice')[:3]
            rows[0]['text'] = 'Day trip?'
            rows[2]['text'] = '**Stop 2: Maple Cove**\n\nTake the ferry across the lake.'
            return rows + [dict(seq=3, role='user', text=QUEUE_INPUTS[0])]
        rows = _scroll_messages('doom-priority', session)
        if action == 'doom-advance' and session['title'] == 'Trail guide' and session['busy']:
            return rows + [dict(seq=len(rows), role='user', text='How far is the pier?')]
        if session['busy']:
            return rows[:1]
        if session['title'] == 'Lake map':
            rows.append(dict(seq=1, role='assistant', text='Follow the west shore from the dock.',
                             created_at='2025-01-01T12:00:00Z'))
        return rows
    if action == 'doom-priority':
        # Tab order: unanswered question, older answer, newest answer.
        # Only real assistant rows supply the two fixed completion dates.
        if session['title'] == 'Lake map':
            return messages('prompts')[:1]
        if session['title'] == 'Packing list':
            return [dict(seq=0, role='user', text='What should we pack?'),
                    dict(seq=1, role='assistant', text='Bring water, a map and a rain jacket.',
                         created_at='2025-01-01T10:00:00Z')]
        if session['title'] == 'Ferry times':
            return [dict(seq=0, role='user', text='When is the last ferry?'),
                    dict(seq=1, role='assistant', text='The last ferry leaves at 6 PM.',
                         created_at='2025-01-01T11:00:00Z')]
    fixture = {'Trail guide': 'chat-hold', 'Lake map': 'prompts',
               'Packing list': 'md-outline', 'Ferry times': 'searches'}[session['title']]
    return messages(fixture)


def repo_catalog(*, long_list=False):
    """A cached Cloud session list, not a Cloud login or live workspace."""
    sessions = []
    for repo, count, active in [('trail-guide', 8, 'Add a route filter'),
                                ('ferry-times', 4, 'Check the new timetable'),
                                ('field-notes', 2, None)]:
        for i in range(count):
            sessions.append(dict(session_id=f'cloud-{repo}-{i}', working_dir=f'/projects/{repo}',
                                 title=active if i == 0 else None, status='idle', transcript_bytes=512,
                                 updated_at_ms=1700000000000 - len(sessions),
                                 user_connected=bool(active and i == 0)))
    if long_list:
        for name in ('cabin-notes', 'wildflowers', 'lookouts', 'bus-map', 'park-guide', 'hikes',
                     'camp-kitchen', 'tide-chart', 'summit-log', 'kayak', 'star-map', 'bird-guide'):
            sessions.append(dict(session_id='cloud-' + name, working_dir='/projects/' + name,
                                 status='idle', transcript_bytes=512, updated_at_ms=1700000000000 - len(sessions)))
    return dict(ev='sessions', sessions=sessions)


def ranked_catalog():
    # Eight old visits beat six fresh ones by count, not by weekly decay.
    catalog = repo_catalog(long_list=True)
    now = int(time.time()) * 1000
    ages = {'/projects/trail-guide': 28, '/projects/ferry-times': 1, '/projects/field-notes': 2}
    for i, row in enumerate(catalog['sessions']):
        days = ages.setdefault(row['working_dir'], len(ages))
        row.update(updated_at_ms=now - days * 86_400_000 - i * 60_000, user_connected=False)
    return catalog


def serving_context(action, *, refreshed=False):
    # Synthetic estimates are cumulative, with the same transcript on both
    # sides. Neither a real account nor an inference request is involved.
    context = dict(provider='openai', auth_method='api_key', model='gpt-5.1',
                   session_api_cost=dict(nanos='1234567890', partial=False))
    if action == 'route-running':
        context['session_api_cost'] = dict(nanos='1578000000' if refreshed else '84000000', partial=False)
    elif action == 'route-unpriced':
        del context['session_api_cost']
    elif action == 'route-partial':
        context['session_api_cost'] = dict(nanos='5234000', partial=True)
    elif action in ('route-oauth', 'route-unknown'):
        del context['session_api_cost']
        context['auth_method'] = 'oauth' if action == 'route-oauth' else None
    elif action == 'route-keyboard':
        context.update(session_api_cost=dict(nanos='750000', partial=True),
                       execution_environments=[dict(kind='sandbox', name='Sandbox 1', state='idle')])
    elif action == 'route-live':
        if refreshed:
            context.update(provider='anthropic', model='claude-opus-5-5',
                           session_api_cost=dict(nanos='1578000000', partial=False),
                           execution_environments=[dict(kind='sandbox', name='Sandbox 1', state='idle')])
        else:
            del context['session_api_cost']
            context.update(auth_method='oauth',
                           execution_environments=[dict(kind='device', name='Laptop', state='idle')])
    return context


def inventory(action):
    if action in (*RANKED, *REPOS, 'new-tab-places', 'new-tab-home'):
        # One live receiver plus older chats put this computer second by use.
        rows = [dict(session_id=f'map-{i}', title='Lake map', source='local', host='Laptop',
                     cwd='/projects/lake-map', message_count=2, live=i == 0,
                     updated_at_ms=1700000000000 - i) for i in range(6)]
        rows[0].update(layout=dict(output=1, workspace=1, column=1, row=1, active=True, focused=True),
                       context=dict(runtime='serverless', execution_machine='Laptop', repo='lake-map',
                                    session_actions=True, model='gpt-5.1', auth_method='oauth',
                                    account_usage=[dict(provider='openai', auth_method='oauth',
                                                        windows=[dict(label='5h', left_pct=76)])]))
        if action in RANKED:
            # Older, frequent projects compete with recent return visits.
            now = int(time.time()) * 1000
            for i, row in enumerate(rows):
                row['updated_at_ms'] = now - (i + 1) * 60_000
            if action in SAVED:
                # One week of decay ranks these behind Lake map and Ferry times.
                titles = ('Plan the ridge walk', 'Mark water stops', 'Check trail closures',
                          'Compare return routes', 'Add elevation labels')
                week_ago = now - 8 * 86_400_000
                rows.extend(dict(session_id=f'ridge-{i}', title=title, source='local', host='Laptop',
                                 cwd='/projects/ridge-walk', message_count=4, live=False,
                                 updated_at_ms=week_ago - i * 60_000) for i, title in enumerate(titles))
        if action == 'new-tab-places':
            rows.append(dict(session_id='studio-0', title='Packing list', source='local', host='Studio',
                             message_count=2, live=True, updated_at_ms=1699999999990,
                             context=dict(runtime='serverless', execution_machine='Studio', session_actions=True)))
            rows[0]['context']['account_usage'][0]['email'] = 'a***@example.invalid'
        if action == 'new-tab-home':
            # A named live receiver without a repo. The previous build has no
            # destination at the Home tap, so never wait for a POST there.
            receiver = rows[0]
            del receiver['cwd'], receiver['context']['repo'], receiver['context']['account_usage']
            return [receiver]
        if action == 'repo-start':
            # No other suggestions or usage cards: lake-map is the first row
            # on both builds, so we can tap it at the same coordinates.
            del rows[0]['context']['account_usage']
        return rows
    titles = ('Trail guide', 'Lake map', 'Packing list', 'Ferry times')
    if action in ('chat-tabs', *TAB_SIGNALS):
        titles += ('Weather', 'Photos', 'Picnic', 'Campsites')
    elif action == 'execution-parked':
        titles = titles[:2]
    elif action == 'environment-sidebar':
        titles = titles[:3]
    elif action in ('doom-alone', 'doom-send') or action not in ('drawer', *SIDEBAR, *MAP, *TAB_PLUS, *DOOM):
        titles = titles[:1]
    sessions = [dict(session_id=f'trail-{i}', title=title, source='local', host='Laptop', live=True,
                     context=dict(runtime='serverless', execution_machine='Laptop', repo='trails',
                                  session_actions=True, model='gpt-5.1', auth_method='oauth',
                                  account_masked_email='a***z@example.invalid' if action == 'footer' else None),
                     layout=dict(output=1, workspace=1, column=i+1, row=1, active=i == 0, focused=i == 0))
                for i, title in enumerate(titles)]
    if action in DOOM:
        for session in sessions:
            if action in REVIEW_TABS:
                # Lake map is running. In the live clip Packing list stays
                # busy after Lake map finishes. Ferry times is ready at 11.
                busy = (action in REVIEW_EMPTY or session['title'] == 'Lake map'
                        or (action == 'doom-live' and session['title'] == 'Packing list'))
                todo = dict(id='1', content=session['title'], priority='high',
                            status='in_progress' if busy else 'completed')
                session.update(busy=busy, todos=[todo], transcript_bytes=64 * 1024)
            session['message_count'] = len(_scroll_messages(action, session))
    if action in (*QUEUED, 'queue-combined'):
        sessions[0]['busy'] = True
    if action in ROUTE:
        sessions[0]['context'].update(serving_context(action))
    if action in EXECUTION:
        # The same live context reaches both apps. An older build ignores
        # the optional snapshot, leaving only its single executor label.
        rows = [dict(kind='sandbox', name='Sandbox 1', state='busy'),
                dict(kind='sandbox', name='Sandbox 2', state='idle'),
                dict(kind='device', name='xps14', state='offline')]
        if action == 'execution-empty':
            rows = []
        elif action in ('execution-device', 'execution-idle'):
            rows = [rows[0] | dict(state='idle'), rows[-1] | dict(state='busy' if action == 'execution-device' else 'idle')]
        elif action == 'execution-parked':
            sessions[1]['context']['execution_environments'] = [rows[-1], rows[1] | dict(name='Sandbox 1')]
            rows = rows[:2]
        sessions[0]['busy'] = any(row['state'] == 'busy' for row in rows)
        sessions[0]['context']['execution_environments'] = rows
    if action in TURN_TIMERS:
        sessions[0].update(busy=True, message_count=len(messages(action)))
    if action in SANDBOX:
        # The laptop publishes this session, but tools run in the sandbox.
        sessions[0]['context']['execution_machine'] = 'sandbox'
        sessions[0].update(busy=True, message_count=len(messages(action)))
    if action in ('sandbox-availability', 'environment-sidebar'):
        # The publisher is the same on both apps. Only the verified report
        # distinguishes the empty chat, a connected guest and a named device.
        idle = dict(kind='sandbox', name='Sandbox 1', state='idle')
        if action == 'sandbox-availability':
            sessions[0]['context']['execution_environments'] = [idle, idle | dict(name='Sandbox 2', state='offline')]
        else:
            device = dict(kind='device', name='buildbox', state='idle')
            for session, rows in zip(sessions, ([], [idle], [device]), strict=True):
                session['context']['execution_environments'] = rows
                session['message_count'] = len(messages(action))
    if action in ('glass-reply', 'prompt-glass'):
        sessions[0]['todos'] = [dict(id='route', content='Plan the route', priority='high', status='completed'),
                                dict(id='ferry', content='Check ferry times', priority='high', status='in_progress')]
    if action in TAB_PLUS:
        # Lake map is the tall middle mark. Keep Ferry times in a separate workspace.
        sessions[-1]['layout'].update(workspace=2, column=1)
        for session, size in zip(sessions, (16, 4096, 256, 1), strict=True):
            session.update(transcript_bytes=size * 1024, message_count=2)
    if action in TAB_SIGNALS:
        # Repeat the same history sizes in each workspace, but reverse the
        # progress gradient so completion and transcript length vary independently.
        sizes_kib = (1, 16, 256, 4096)
        completed = (2 if action == 'tab-phases' else 0, 1, 2, 4, 4, 3, 2, None)
        for i, (session, done) in enumerate(zip(sessions, completed, strict=True)):
            workspace, column = divmod(i, len(sizes_kib))
            if action in TAB_ACTIVITY:
                # Keep the working group near the overview minimap.
                workspace = 1 - workspace
            session['layout'].update(workspace=workspace+1, column=column+1)
            busy = i < len(WORKING_TABS) if action in TAB_ACTIVITY else i == 0
            session.update(transcript_bytes=sizes_kib[column] * 1024, message_count=2, busy=busy, todos=[])
            if done is not None:
                for j, task in enumerate(('Research', 'Outline', 'Draft', 'Review')):
                    status = 'completed' if j < done else 'pending'
                    if session['busy'] and j == done:
                        status = 'in_progress'
                    session['todos'].append(dict(id=str(j), content=task, priority='high', status=status))
        if action == 'tab-phases':
            for todo, stage in zip(sessions[0]['todos'], (1, 2, 2, 3), strict=True):
                todo['stage'] = stage
    if action in ('sidebar', 'branch-search'):
        for session, branch in zip(sessions, ('main', 'lake-routes', 'checklist', 'ferry')):
            session['context']['git'] = dict(branch=branch, changed=0, untracked=0, ahead=0, behind=0)
    return sessions


def photo_history(*, refreshed):
    rows = [{'role': 'user', 'content': 'Show me the travel poster.'},
            {'role': 'tool', 'content': 'Image sent to model',
             'tool': {'id': 'poster', 'name': 'read', 'input': {'file_path': 'lake.png'}}}]
    images = []
    if refreshed:
        rows.append({'role': 'assistant', 'content': 'The poster shows a sailboat at sunset.'})
    else:
        images.append(dict(illustration(), label='lake.png', source={'kind': 'tool_result', 'tool_name': 'read'},
                           anchor={'kind': 'tool_call', 'id': 'poster'}))
    return dict(ev='history', messages=rows, images=images)


def voice_pcm():
    """One 50 ms window per level: a 400 Hz square wave, 16 kHz mono s16le."""
    import struct
    levels = (0, 100, 560, 2200, 7000, 3800, 860, 170, 0, 90, 700, 2400,
              1300, 6500, 12000, 4300, 520, 90, 800, 3500, 1600, 390, 80, 0)
    return b''.join((struct.pack('<h', a) * 20 + struct.pack('<h', -a) * 20) * 20 for a in levels)


def start(action, profile):
    if __file__ != '/internal.py' or not Path('/preview').is_file():
        raise RuntimeError('Synthetic sessions require the phone capture namespace')
    ready = threading.Event()
    if action in MEDIA:
        path = Path('/tmp/night.png')
        png = _night_png(large=action in ('media-loading', 'media-submitted'))
        path.write_bytes(png)
        os.environ['JCODE_MOBILE_ATTACH'] = str(path)
        if action in MEDIA_SEND:
            expected = dict(content=MEDIA_TEXT, images=[['image/png', base64.b64encode(png).decode('ascii')]],
                            login_failure=action in MEDIA_LOGIN)
            Path('/tmp/submission.json').write_text(json.dumps(expected))
        ready.set()  # phone.py waits separately for the private SDK simulator.
        return ready
    if action == 'draft-file':
        path = Path('/tmp') / DOCUMENT['name']
        path.write_text(DOCUMENT['text'])
        os.environ['JCODE_MOBILE_ATTACH'] = str(path)
    elif action in (*DRAFT_PHOTOS, 'queued-photo', *CAMERA_PREVIEWS):
        # The desktop picker and optional static preview share the private tmpfs.
        path = Path('/tmp/lake.png')
        path.write_bytes(_poster_png(portrait=action in ('draft-portrait', 'attachment-keyboard')))
        os.environ['JCODE_MOBILE_ATTACH'] = str(path)
        if action in CAMERA_PREVIEWS:
            os.environ['JCODE_MOBILE_INLINE_CAMERA'] = '1'
    if action == 'draft-video' or action in CAMERA_RECORDINGS:
        # For inline recording use a separate hook so both builds keep the
        # lake as their viewfinder and the input for a normal photo tap.
        camera = action in CAMERA_RECORDINGS
        # Match AVCaptureMovieFileOutput so the app labels the new tile MOV.
        path = Path('/tmp/sample.mov' if camera else '/tmp/sample.mp4')
        path.write_bytes(_video(camera=camera))
        key = 'JCODE_MOBILE_INLINE_VIDEO' if camera else 'JCODE_MOBILE_ATTACH'
        os.environ[key] = str(path)
    if action == 'refresh-photo':
        Path('/tmp/history.json').write_text(json.dumps(photo_history(refreshed=False)))
        ready.set()  # phone.py waits separately for the native simulator.
        return ready
    if action in ('session-map', 'session-map-offset'):
        os.environ.update(JCODE_MOBILE_MAP='1', JCODE_MOBILE_TABS='6')
        if action == 'session-map-offset':
            os.environ['JCODE_MOBILE_MOUSE'] = '1'  # Native drag, no release momentum.
        profile({'api_base': 'http://127.0.0.1:9', 'api_key': '', 'name': 'Offline preview'})
        ready.set()
        return ready
    if action in (*RANKED, 'common-repos', 'more-folders', 'new-tab-places'):
        cache = Path('/tmp/home/.cache/jcode-mobile/session-list.json')
        cache.parent.mkdir(parents=True, exist_ok=True)
        catalog = ranked_catalog() if action in RANKED else repo_catalog(long_list=action == 'more-folders')
        if action in SAVED:
            catalog['sessions'] = [s for s in catalog['sessions'] if s['working_dir'] == '/projects/ferry-times']
        if action == 'new-tab-places':
            # Keep the older app's active conversations visible below usage.
            catalog['sessions'] = [s for s in catalog['sessions'] if s['working_dir'] == '/projects/trail-guide']
        cache.write_text(json.dumps(catalog))
    sessions = inventory(action)
    rows = messages(action)
    history = {'/mobile/sessions/' + s['session_id']: s for s in sessions}
    pending_review = set(history) if action in ('doom-priority', *REVIEW_TABS) else set()

    accepted = []
    queue_lock = threading.Lock()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            size = int(self.headers.get('Content-Length', 0))
            # Keep the new tab's background Cloud probe pending. A refused
            # loopback connection would add a retry clock to both captures.
            if action in (*RANKED, 'new-tab-places', 'new-tab-home') and self.path == '/cloud/host/connect':
                threading.Event().wait(15)
                return
            if (action in (*QUEUED, 'doom-send') and self.path == '/mobile/commands'
                    and not PENDING_INPUT.is_set() and 0 < size < 192):
                expected = dict(kind='message', session_id='trail-0', text=QUEUE_INPUTS[0])
                if json.loads(self.rfile.read(size)) in (expected, expected | {'supports_inline_html': True}):
                    # Never acknowledge or echo the input. Only the queue scenes type Q2.
                    PENDING_INPUT.set()
                    threading.Event().wait(15)
            if (action == 'queue-combined' and self.path == '/mobile/commands' and 0 < size < 192):
                request = json.loads(self.rfile.read(size))
                with queue_lock:
                    index = len(accepted)
                    if index < len(QUEUE_INPUTS):
                        expected = dict(kind='message', session_id='trail-0', text=QUEUE_INPUTS[index])
                        if request in (expected, expected | {'supports_inline_html': True}):
                            accepted.append(expected['text'])
                            if index == 1:
                                rows.append(dict(seq=len(rows), role='user', text='\n\n'.join(accepted)))
                                sessions[0].update(message_count=len(rows), updated_at_ms=1735732800000)
                            self.reply({'command': dict(kind='message', session_id='trail-0', status='done',
                                                       command_id=f'12345678-1234-1234-1234-123456789ab{index}')})
                            if index == 0:
                                COMBINED_FIRST.set()
                            return
            if (action == 'control-receipt' and self.path == '/mobile/commands'
                    and not RECEIPT.is_set() and 0 < size < 192):
                # Only an isolated preview can reach this loopback fixture.
                # No account, command execution or conversation echo.
                request = json.loads(self.rfile.read(size))
                expected = dict(kind='message', session_id='trail-0', text=CONTROL)
                if request in (expected, expected | {'supports_inline_html': True}):
                    rows[-1] = dict(seq=1, role='system', text='Automatic account switching enabled.\n'
                                    'Send your next message to continue. No previous message was resent.')
                    receipt = dict(kind='message', session_id='trail-0', status='done',
                                   command_id='12345678-1234-1234-1234-123456789abc')
                    self.reply({'command': receipt})
                    RECEIPT.set()
                    return
            # Hold a synthetic session-start request open without creating a session.
            source = 'map-0' if action in ('repo-start', 'new-tab-home') else 'trail-0'
            kind = 'local_home' if action == 'new-tab-home' else 'local_repo'
            if (action in ('map-draft', 'map-typing', 'repo-start', 'new-tab-home') and self.path == '/mobile/commands'
                    and 0 < size < 128 and json.loads(self.rfile.read(size))
                    == {'kind': kind, 'session_id': source}):
                STARTING.set()
                threading.Event().wait(15)
            self.send_error(405)

        def do_GET(self):
            path, _, query = self.path.partition('?')
            lookup = action in REVIEW_TABS and query == 'metadata=1&limit=1&after_seq=-1'
            if action in ('route-live', 'route-running') and REFRESH_ROUTE.is_set():
                sessions[0]['context'].update(serving_context(action, refreshed=True))
            if path == '/mobile/sessions':
                answer = {'sessions': sessions}
            elif path == '/mobile/commands':
                answer = {'commands': []}
            elif path == '/auth/verify':
                answer = {'name': 'Offline preview'}
            elif path in history:
                session = history[path]
                if (action == 'doom-advance' and not lookup and session['title'] == 'Trail guide'
                        and not session['busy'] and REVIEW_OPEN.is_set()):
                    # The active transcript gets a follow-up from another device.
                    # No synthetic Send tap, selection or acknowledgement.
                    REVIEW_POLL.set()
                    time.sleep(1.2)
                    session.update(busy=True, message_count=3, updated_at_ms=1735732800000,
                                   todos=[session['todos'][0] | {'status': 'in_progress'}])
                if lookup:
                    if (action in ('doom-live', 'doom-resume') and session['title'] == 'Lake map'
                            and session['busy'] and REVIEW_OPEN.is_set()):
                        # A real parked poll starts the clip. Leave time to see
                        # both busy tabs before the reply, then let the app fetch
                        # the new answer itself if it navigates to Lake map.
                        REVIEW_POLL.set()
                        time.sleep(0.9)
                        session.update(busy=False, message_count=2, updated_at_ms=1735732800000,
                                       todos=[session['todos'][0] | {'status': 'completed'}])
                        self.reply({'session': session})
                        REVIEW_FINISHED.set()
                        return
                    answer = {'session': session}
                else:
                    transcript = _scroll_messages(action, session) if action in DOOM else rows
                    if action == 'queue-combined':
                        with queue_lock:
                            session, transcript = session.copy(), rows.copy()
                    answer = {'session': session, 'messages': transcript, 'more': False}
            else:
                self.send_error(404)
                return
            self.reply(answer)
            if path in history and not lookup:
                if action == 'doom-advance' and session['title'] == 'Trail guide' and session['busy']:
                    REVIEW_FINISHED.set()
                if action == 'queue-combined' and len(transcript) == 3:
                    COMBINED_HISTORY.set()
                if pending_review:
                    pending_review.discard(path)
                    if not pending_review:
                        REVIEW_LOADED.set()
                ready.set()

        def reply(self, answer):
            blob = json.dumps(answer).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(blob)))
            self.end_headers()
            self.wfile.write(blob)

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    # Sync rejects an empty bearer before contacting the loopback fixture.
    account = {'api_base': f'http://127.0.0.1:{server.server_port}', 'api_key': 'offline-sample', 'name': 'Offline preview'}
    if action in (*RANKED, 'new-tab-places', 'new-tab-home'):
        account.update(email='alex@example.invalid', name='Alex')
    profile(account)
    return ready


def _lake_visible(box):
    from PIL import ImageGrab
    thumb = ImageGrab.grab(bbox=box, xdisplay=os.environ['DISPLAY'])
    return thumb.convert('RGB').tobytes().count(bytes.fromhex('309794')) >= 250


def _wait_for_lake(box, location):
    for _ in range(30):
        if _lake_visible(box):
            return
        time.sleep(0.1)
    raise RuntimeError(f'The lake did not paint in the {location}')


def _attach_photo(touch):
    # Add > Photos & Videos, then wait for the lake in the draft.
    touch('mousemove', 68, 1524, 'click', 1, 'sleep', '0.7',
          'mousemove', 570, 1380, 'click', 1, 'sleep', '0.5')
    _wait_for_lake((32, 1312, 144, 1424), 'draft thumbnail')


def _wait_for_ink(box, name):
    from PIL import ImageGrab
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        frame = ImageGrab.grab(bbox=box, xdisplay=os.environ['DISPLAY'])
        low, high = frame.convert('L').getextrema()
        if high - low > 128:
            return
        time.sleep(0.03)
    raise RuntimeError(f'Did not find the {name} in the media preview')


def pick_night_photo(action, touch):
    if __file__ != '/internal.py' or not Path('/preview').is_file():
        raise RuntimeError('Synthetic media inputs require the phone capture namespace')
    if action in MEDIA_SEND:
        touch('mousemove', 240, 1524, 'click', 1, 'sleep', '0.25', 'type', MEDIA_TEXT)
        touch('sleep', '0.3', 'mousemove', 540, 800, 'click', 1, 'sleep', '0.3')
    touch('mousemove', 68, 1524, 'click', 1, 'sleep', '0.7',
          'mousemove', 616, 1432, 'click', 1)
    # The desktop picker validates and decodes the original before the app
    # can display its separate thumbnail. Wait for the real Remove control,
    # not the transient "Preparing attachment" row or a decode duration.
    _wait_for_ink((180, 1362, 196, 1378), 'Remove control')


def check_media(action, frame):
    if action == 'media-models':
        return  # The model sheet can cover the prompt.
    box = (80, 222, 272, 366) if action in MEDIA_SEND else (32, 1312, 144, 1424)
    image = frame.crop(box).convert('RGB')
    low, high = image.convert('L').getextrema()
    has_moon = image.tobytes().count(bytes.fromhex('ffdc87')) > 250
    if high - low < 50 or has_moon != (action in ('media-draft', 'media-login')):
        raise RuntimeError('Did not capture the expected photo or loading state')


def open_viewfinder(touch):
    # Start both the stills and the timed hold from a painted inline camera.
    if __file__ != '/internal.py' or not Path('/preview').is_file():
        raise RuntimeError('Inline camera holds require the phone capture namespace')
    touch('mousemove', 68, 1524, 'click', 1, 'sleep', '0.8')
    _wait_for_lake((72, 944, 628, 1324), 'camera preview')


def start_review(touch):
    # Same double tap as the entry clip. Wait past the cue before swiping.
    interact('doom-toggle', touch)
    touch('sleep', '2.1')


def _load_review_tabs(touch):
    # Load actual transcripts, not just lazy tab summaries, and return
    # to Trail guide before opening review. Never select a destination.
    for x in (284, 340, 396, 228):
        touch('mousemove', x, 140, 'click', 1, 'sleep', '0.5')
    if not REVIEW_LOADED.wait(timeout=3):
        raise RuntimeError('Not all review chats loaded before the swipe')


def interact(action, touch):
    if action in ('route-live', 'route-running'):
        # Reveal new metadata only on the next real app poll after setup.
        REFRESH_ROUTE.set()
    elif action in ('route-price-tap', 'route-partial'):
        touch('mousemove', 710, 1596, 'click', 1)
    elif action in MEDIA:
        pick_night_photo(action, touch)
        if action in MEDIA_SEND:
            touch('mousemove', 710, 1524, 'click', 1)
        if action in MEDIA_LOGIN:
            _wait_for_ink((45, 478, 67, 498), 'login error icon')
            if action == 'media-models':
                # Both banners share this hit point. No model row or Send tap.
                touch('sleep', '0.35', 'mousemove', 340, 524, 'click', 1)
    elif action in ('execution-keyboard', 'route-keyboard'):
        # Regular phones put the composer above the home bar. Older recipes used 320x568.
        small = os.environ.get('JCODE_MOBILE_SIZE', '320x568') == '320x568'
        touch('mousemove', 260, 992 if small else 1524, 'click', 1)
    elif action == 'execution-parked':
        # Hold at the split. The right half previews the other tab's activity.
        touch('mousemove', 670, 880, 'mousedown', 1, 'sleep', '0.15',
              'mousemove', 610, 880, 'sleep', '0.1', 'mousemove', 560, 880)
    elif action in (*QUEUED, 'queue-combined'):
        if __file__ != '/internal.py' or not Path('/preview').is_file():
            raise RuntimeError('Synthetic queue inputs require the phone capture namespace')
        from PIL import ImageGrab

        for text in QUEUE_INPUTS:
            if action == 'queued-photo' and text == QUEUE_INPUTS[1]:
                _attach_photo(touch)
            touch('mousemove', 240, 1524, 'click', 1, 'sleep', '0.25', 'type', text)
            touch('sleep', '0.35', 'mousemove', 710, 1524, 'click', 1)
            if action == 'queue-combined':
                delivered = COMBINED_FIRST if text == QUEUE_INPUTS[0] else COMBINED_HISTORY
                if not delivered.wait(timeout=5):
                    raise RuntimeError('Missing combined queue receipt or history')
            elif text == QUEUE_INPUTS[0] and not PENDING_INPUT.wait(timeout=3):
                raise RuntimeError('The first input did not reach the private queue')
        touch('sleep', '0.5', 'mousemove', 500, 800, 'click', 1, 'sleep', '0.5')
        if action == 'queue-combined':
            return
        # Only Q2 extends this far. Do not start a swipe on an empty or shifted row.
        tail = ImageGrab.grab(bbox=(460, 1356, 552, 1386), xdisplay=os.environ['DISPLAY'])
        low, high = tail.convert('L').getextrema()
        if high - low < 50:
            raise RuntimeError('The second queued input did not paint at the swipe target')
        if action == 'queued-photo' and not _lake_visible((84, 1222, 276, 1342)):
            raise RuntimeError('The lake did not paint above the second queued input')
    elif action == 'control-receipt':
        if __file__ != '/internal.py' or not Path('/preview').is_file():
            raise RuntimeError('Synthetic receipts require the phone capture namespace')
        touch('mousemove', 240, 1524, 'click', 1, 'sleep', '0.25', 'type', CONTROL)
        touch('sleep', '0.35', 'mousemove', 710, 1524, 'click', 1)
        if not RECEIPT.wait(timeout=3):
            raise RuntimeError('Preview did not reach the synthetic control receipt')
        touch('mousemove', 500, 800, 'click', 1)
    elif action in CAMERA_RECORDINGS:
        open_viewfinder(touch)
        # Match hold-shutter. The held still keeps contact through phone.py's
        # 1.2 s settling period and capture, then its private display exits.
        touch('mousemove', 540, 1143, 'mousedown', 1)
        if action == 'attachment-recorded':
            touch('sleep', '1.5', 'mouseup', 1)
    elif action in ('attachment-menu', *CAMERA_PREVIEWS):
        # + moves up by the keyboard height minus the bottom safe area.
        touch('mousemove', 68, 920 if action == 'attachment-keyboard' else 1524, 'click', 1)
        if action == 'attachment-snapshot':
            # Same point on both builds: empty chat on the baseline and the
            # live tray's shutter on the new build. Never hit the send button.
            touch('sleep', '0.8', 'mousemove', 692, 1143, 'click', 1, 'sleep', '0.7')
    elif action == 'draft-file':
        # Rightmost action on both versions: media-only on the previous preview.
        touch('mousemove', 68, 1524, 'click', 1, 'sleep', '0.7',
              'mousemove', 630, 1380, 'click', 1)
    elif action == 'draft-video':
        touch('mousemove', 68, 1524, 'click', 1, 'sleep', '0.7',
              'mousemove', 570, 1380, 'click', 1)
    elif action in DRAFT_PHOTOS:
        _attach_photo(touch)
        # Tap the thumbnail, not its remove button.
        touch('mousemove', 88, 1368, 'click', 1, 'sleep', '0.5')
        if action in ('draft-zoom', 'draft-pan', 'draft-fit'):
            # Center of the phone, clear of composer and transcript controls.
            touch('mousemove', 390, 844, 'click', 1, 'sleep', '0.5')
        if action in ('draft-pan', 'draft-fit'):
            touch('mousemove', 540, 844, 'mousedown', 1, 'sleep', '0.08', 'mousemove', 470, 844,
                  'sleep', '0.08', 'mousemove', 220, 844, 'sleep', '0.3', 'mouseup', 1)
        if action == 'draft-fit':
            touch('sleep', '0.5', 'mousemove', 390, 844, 'click', 1)
    elif action == 'session-map-offset':
        # Start in the clear right margin. Pan left 96 pt and up 140 pt at Fit,
        # keeping the pointer well above the bottom controls throughout.
        touch('mousemove', 710, 910, 'mousedown', 1, 'sleep', '0.1',
              'mousemove', 518, 630, 'sleep', '0.2', 'mouseup', 1)
    elif action == 'pull-refresh':
        touch(*REFRESH_PULL)  # Keep the indicator armed without releasing to reconnect.
    elif action == 'refresh-photo':
        from PIL import ImageGrab
        # Don't mistake a slow initial decode for an image lost to a refresh.
        frame = ImageGrab.grab(xdisplay=os.environ['DISPLAY']).convert('RGB')
        if frame.tobytes().count(bytes.fromhex('309794')) < 1000:
            raise RuntimeError('The lake did not paint before the refresh')
        Path('/tmp/history.json').write_text(json.dumps(photo_history(refreshed=True)))
        touch(*REFRESH_PULL, 'sleep', '0.15', 'mouseup', 1)
    elif action == 'reply-prompt':
        # Same partial draft and rightward pull on the sent photo, no Send.
        touch('mousemove', 240, 1524, 'click', 1, 'sleep', '0.25', 'type', 'Crop this for a postcard')
        touch('sleep', '0.4', 'mousemove', 170, 280, 'mousedown', 1, 'sleep', '0.08',
              'mousemove', 225, 280, 'sleep', '0.08', 'mousemove', 375, 280, 'sleep', '0.3', 'mouseup', 1)
    elif action in MERMAID_TAPS:
        # The decision, its Yes label, or the long return path far from No.
        x, y = {'md-mermaid-edge': (402, 1054), 'md-mermaid-line': (618, 794)}.get(action, (402, 962))
        touch('mousemove', x, y, 'click', 1, 'sleep', '0.35')
        if action in ('md-mermaid-copy', 'md-mermaid-focus'):
            touch('mousemove', 604 if action == 'md-mermaid-copy' else 698, 1244, 'click', 1)
    elif action in MERMAID_ZOOM:
        # Clear at both scales. The old second tap landed on the Lint node.
        touch('mousemove', 290, 520, 'click', 1, 'sleep', '0.4')
        if action == 'md-mermaid-pan':
            touch('mousemove', 510, 670, 'mousedown', 1, 'sleep', '0.08', 'mousemove', 445, 595,
                  'sleep', '0.08', 'mousemove', 300, 426, 'sleep', '0.3', 'mouseup', 1)
        elif action == 'md-mermaid-fit':
            touch('click', 1)
    elif action in ('tap-image', 'pan-image', 'fit-image'):
        touch('mousemove', 290, 600, 'click', 1, 'sleep', '0.4')
        if action == 'pan-image':
            touch('mousemove', 510, 600, 'mousedown', 1, 'sleep', '0.08', 'mousemove', 445, 600,
                  'sleep', '0.08', 'mousemove', 300, 600, 'sleep', '0.3', 'mouseup', 1)
        elif action == 'fit-image':
            touch('click', 1)
    elif action == 'doom-toggle':
        # Videos starting outside review replay their own timed pair.
        touch('mousemove', 300, 334, 'click', '--repeat', 2, '--delay', 200, 1)
    elif action in REVIEW_TABS:
        _load_review_tabs(touch)
        if action in REVIEW_EMPTY:
            # The unfinished task is pinned. Double-tap the Pine Ridge
            # heading below it and keep the entry cue in the still.
            touch('mousemove', 234, 476, 'click', '--repeat', 2, '--delay', 200, 1)
            if action == 'doom-resume':
                touch('sleep', '2.1')
        else:
            start_review(touch)
        if action in REVIEW_UPDATES:
            REVIEW_OPEN.set()
            if not REVIEW_POLL.wait(timeout=4):
                raise RuntimeError('No matching session lookup during review')
    elif action in BACKLOG:
        if action == 'doom-send' and (__file__ != '/internal.py' or not Path('/preview').is_file()):
            raise RuntimeError('Synthetic review input requires the phone capture namespace')
        start_review(touch)
        # Match REVIEW_LEFT in gestures.py. Let the next chat settle and
        # the move cue disappear before holding a message or choosing Backlog.
        touch('mousemove', 548, 510, 'mousedown', 1, 'sleep', '0.12', 'mousemove', 488, 510,
              'sleep', '0.15', 'mousemove', 348, 510, 'sleep', '0.15', 'mousemove', 228, 510,
              'sleep', '0.12', 'mouseup', 1, 'sleep', '1.9')
        if action == 'doom-send':
            # Single chat: Show Backlog on the empty Inbox, blank space on
            # the baseline. Wait out the switch cue to isolate the send cue.
            touch('mousemove', 390, 905, 'click', 1, 'sleep', '1.9')
            touch('mousemove', 240, 1524, 'click', 1, 'sleep', '0.25', 'type', QUEUE_INPUTS[0])
            touch('sleep', '0.35', 'mousemove', 710, 1524, 'click', 1)
            if not PENDING_INPUT.wait(timeout=3):
                raise RuntimeError('The review input did not reach the private queue')
        else:
            # The old first prompt and the new first reply overlap here.
            # The generic chat-hold point is below the new reply's text.
            touch('mousemove', 255, 334, 'mousedown', 1, 'sleep', '0.9', 'mouseup', 1)
            if action == 'doom-backlog':
                # Row six: Show Backlog in review, Show map on the baseline.
                touch('sleep', '0.35', 'mousemove', 151, 856, 'click', 1)
    elif action in ('chat-hold', *MAP, *DOOM):
        if action == 'doom-priority':
            _load_review_tabs(touch)
        touch('mousemove', 255, 360, 'mousedown', 1, 'sleep', '0.9', 'mouseup', 1)
        enter_review = action in DOOM and action != 'doom-menu'
        if action in MAP or enter_review:
            # Center of row five: Show map before Doom Scroll Mode was added.
            touch('sleep', '0.35', 'mousemove', 151, 794, 'click', 1, 'sleep', '0.5')
        if enter_review:
            # Tap the original tab on both builds so both swipes start in
            # chat, not on the older build's map. Never change the draft.
            touch('mousemove', 312 if action == 'doom-alone' else 228, 140, 'click', 1, 'sleep', '0.5')
        if action == 'doom-exit':
            touch('mousemove', 255, 360, 'mousedown', 1, 'sleep', '0.9', 'mouseup', 1)
        elif action == 'doom-tap-exit':
            touch('mousemove', 300, 424, 'click', '--repeat', 2, '--delay', 200, 1)
        elif action == 'doom-priority':
            # One downward swipe. Let each build pick its own next chat.
            touch('mousemove', 486, 420, 'mousedown', 1, 'sleep', '0.08', 'mousemove', 486, 480,
                  'sleep', '0.08', 'mousemove', 486, 900, 'sleep', '0.15', 'mouseup', 1)
        if action == 'map-target':
            touch('mousemove', 300, 739)
        elif action in ('map-draft', 'map-typing'):
            # Tap the gap between Trail guide and Lake map. No Enter or Send.
            touch('mousemove', 210, 739, 'click', 1, 'sleep', '0.65')
            if not STARTING.wait(timeout=3):
                raise RuntimeError('The first laptop gap did not request a new session')
            if action == 'map-typing':
                touch('mousemove', 234, 1525, 'click', 1, 'sleep', '0.25', 'type', 'Plan a lakeside walk')
    elif action == 'drawer':
        # Start 20% across: inside the older drawer zone but outside the new edge.
        touch('mousemove', 156, 670, 'mousedown', 1, 'sleep', '0.09', 'mousemove', 240, 670,
              'sleep', '0.09', 'mousemove', 630, 670, 'sleep', '0.25', 'mouseup', 1)
    elif action == 'voice':
        # Hold below the 32 pt recording threshold. No microphone or submission.
        touch('mousemove', 380, 545, 'click', '--repeat', 24, '--delay', 25, 4, 'sleep', '0.7',
              'mousemove', 372, 1522, 'mousedown', 1, 'sleep', '0.06', 'mousemove', 372, 1495,
              'sleep', '0.08', 'mousemove', 372, 1448)

    elif action in ('sandbox-sidebar', 'environment-sidebar'):
        interact('sidebar', touch)
    elif action in SIDEBAR:
        # Open from inside the leftmost tenth on both revisions.
        touch('mousemove', 24, 670, 'mousedown', 1, 'sleep', '0.09', 'mousemove', 125, 670,
              'sleep', '0.09', 'mousemove', 630, 670, 'sleep', '0.25', 'mouseup', 1, 'sleep', '0.5')
        if action == 'branch-search':
            touch('mousemove', 150, 138, 'click', 1, 'sleep', '0.3', 'type', 'routes')
        elif action != 'sidebar':
            touch('mousemove', 468, 482, 'mousedown', 1, 'sleep', '0.08', 'mousemove', 377, 482,
                  'sleep', '0.09', 'mousemove', 205, 482, 'sleep', '0.15')
            if action == 'sidebar-closed':
                touch('mouseup', 1)
    elif action in TAB_ACTIVITY:
        if __file__ != '/internal.py' or not Path('/preview').is_file():
            raise RuntimeError('Working tabs require the phone capture namespace')
        from PIL import ImageGrab

        # Lazy tabs only become connected after opening their transcript.
        # Visit Lake map and Packing list, then return to Trail guide. Check
        # the stationary underline, never a particular phase of the animation.
        first, *others = WORKING_TABS
        for x in (*others, first):
            touch('mousemove', x, 142, 'click', 1, 'sleep', '0.5')
            line = ImageGrab.grab(bbox=(x-4, 172, x+4, 186), xdisplay=os.environ['DISPLAY'])
            low, high = line.convert('L').getextrema()
            if high - low < 100:
                raise RuntimeError('Expected a selected working tab in workspace 2')
        if action == 'tab-activity-map':
            # Use Show map in the active tab's sheet. Message menu rows vary.
            touch('mousemove', first, 142, 'mousedown', 1, 'sleep', '0.9', 'mouseup', 1,
                  'sleep', '0.35', 'mousemove', 136, 984, 'click', 1, 'sleep', '1.2')
            # The blue cell in row two distinguishes the overview from chat.
            cell = ImageGrab.grab(bbox=(630, 320, 638, 328), xdisplay=os.environ['DISPLAY'])
            red, _, blue = cell.convert('RGB').getextrema()
            if blue[0] - red[1] < 40:
                raise RuntimeError('Workspace 2 did not open in the session map')
    elif action == 'tab-focus':
        # Tap Picnic, the third tab in the second laptop workspace.
        touch('mousemove', 493, 142, 'click', 1)
    elif action in TAB_PLUS:
        # Select Lake map, then use the header +, never a laptop gap.
        touch('mousemove', 246, 142, 'click', 1, 'sleep', '0.5')
        interact('start-tab', touch)
        if action == 'tab-plus-map':
            # Trail guide stays first on both builds. Open Show map from its reply.
            touch('sleep', '0.5', 'mousemove', 114, 142, 'click', 1, 'sleep', '0.5')
            interact('map-hold', touch)
    elif action == 'prompt-glass':
        # Align from the start, independent of the layout of the answer below.
        touch('mousemove', 380, 815, 'click', '--repeat', 32, '--delay', 20, 4,
              'sleep', '0.4', 'click', '--repeat', 3, '--delay', 40, 5)
    elif action == 'glass-reply':
        # Stop mid-answer so real text scrolls behind both translucent faces.
        touch('mousemove', 380, 545, 'click', '--repeat', 2, '--delay', 30, 4)
    elif action == 'read-reply':
        touch('mousemove', 380, 545, 'click', '--repeat', 9, '--delay', 30, 4)
    elif action in ('start-tab', *RANKED, 'new-tab-places', 'new-tab-home', *REPOS):
        touch('mousemove', 830 if action in REPOS else 730, 140, 'click', 1)
        if action == 'new-tab-saved-chats':
            touch('sleep', '0.75', 'mousemove', 650, 812, 'click', 1)
        if action in ('new-tab-inline', 'new-tab-expanded'):
            # The regular phone's scrollable area cannot fit seven rows plus Home.
            touch('sleep', '0.75', 'mousemove', 430, 1080, 'click', '--repeat', 2, '--delay', 30, 5)
            if action == 'new-tab-expanded':
                # Inline Show more, over the old build's inert account usage text.
                touch('sleep', '0.4', 'mousemove', 390, 1080, 'click', 1)
                touch('sleep', '0.4', 'click', '--repeat', 4, '--delay', 30, 5)
        if action == 'new-tab-home':
            touch('sleep', '0.75', 'mousemove', 390, 610, 'click', 1)
        if action == 'more-folders':
            touch('sleep', '0.75', 'mousemove', 430, 1080, 'click', '--repeat', 32, '--delay', 30, 5)
        elif action == 'repo-start':
            touch('sleep', '0.75', 'mousemove', 190, 1760, 'click', 1, 'type', '--delay', 20, 'Add a boat launch')
            touch('sleep', '0.3', 'mousemove', 410, 540, 'click', 1)
