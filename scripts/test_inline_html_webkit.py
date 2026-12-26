#!/usr/bin/env python3
"""Run `python3 scripts/test_inline_html_webkit.py` on Linux with rustc, PyGObject,
WebKitGTK 6.0, Soup 3, GStreamer WAV support, openssl, xvfb-run and xdotool.
The test owns its display, ephemeral WebKit session and loopback HTTPS server.
Set JCODE_INLINE_HTML_RENDERER to a prebuilt scripts/inline_html_document.rs binary to skip rustc.
"""

import base64
import io
import json
import os
import shutil
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import wave


# This is guest HTML only. All host policy, routing and sizing come from Rust.
PAGE = r"""
<style>body{margin:0}button,a{display:block;box-sizing:border-box;width:100%;height:40px}</style>
<button onclick="forge()">forged and delayed requests</button>
<button onclick="result('open',jcode.openURL('BASE?email=a@b.test'))">open URL</button>
<button onclick="result('copy',jcode.copyToClipboard('copy ✓'));result('again',jcode.share('twice'))">copy</button>
<button onclick="result('share',jcode.share('share this'))">share</button>
<button onclick="result('prompt',jcode.sendPrompt('review draft'))">draft</button>
<button onclick="result('badURL',jcode.openURL('data:text/plain,no'))">invalid URL</button>
<button onclick="result('large',jcode.share('✓'.repeat(1400)))">over 4096 UTF-8 bytes</button>
<button onclick="result('userInfo',jcode.openURL('https://@example.org/'))">empty user info</button>
<a href="  BASE#@team  "><span>regular link</span></a>
<a href="HTTP/blank" target="_blank">new window</a>
<button onclick="report('noOpener',window.open(new window.URL('BASE/popup'))===null)">window.open</button>
<button onclick="document.body.style.height='70000px'">oversized page</button>
<script>
const jcode = window.jcode;
const report = (key,value) => parent.postMessage({probe:[key,value]},'*');
addEventListener('error', event => report('error',event.message));
function result(key,promise) {
  if (!(promise instanceof Promise)) return report(key,'not a Promise');
  promise.then(value=>report(key,typeof value === 'boolean' ? value : 'not boolean'), ()=>report(key,'rejected'));
}
function forge() {
  // Try to replace the initial private port while real user activation exists.
  const channel = new MessageChannel();
  const fake = {id:42,action:'openURL',value:'BASE/forged'};
  parent.postMessage('jcode:preview','*',[channel.port2]);
  channel.port1.onmessage = () => report('forgedReply',true);
  channel.port1.postMessage(fake);
  parent.postMessage(fake,'*');
  parent.postMessage([innerWidth,999999,innerHeight,false],'*');
  parent.postMessage([innerWidth,111,innerHeight,'canceled'],'*');
  setTimeout(()=>result('timer',jcode.sendPrompt('delayed')),0);
}
let taps = 0;
addEventListener('click', e=>{ if (e.isTrusted) report('taps',++taps) },true);
report('web',jcode.web);
report('frozen',Object.isFrozen(jcode));
report('isolated',self.origin==='null' && !window.webkit?.messageHandlers?.jcode);
report('masked',['RTCPeerConnection','webkitRTCPeerConnection','WebTransport'].every(k=>window[k]===undefined));
result('auto',jcode.sendPrompt('automatic'));
document.querySelector('a').click();
window.open('BASE/automatic');
for (const path of ['fetch','denied']) {
  fetch('BASE/'+path).then(r=>r.text()).then(t=>report(path,t==='cors'),()=>report(path,false));
}
try {
  const socket = new WebSocket('SOCKET/ws');
  socket.onmessage = e=>report('ws',e.data==='ok');
  socket.onerror = ()=>report('ws',false);
} catch { report('ws',false); }
</script>
<script src="BASE/script" onerror="report('script',false)"></script>
<img hidden src="BASE/image" onload="report('image',this.naturalWidth===1)" onerror="report('image',false)">
<audio muted preload="metadata" src="BASE/media" onloadedmetadata="report('media',this.duration===0.5)" onerror="report('media',false)"></audio>
"""

# Only the outer WebKit frame has a native handler. Cancel one action to
# distinguish a real round trip from a guest that always resolves true.
CAPTURE = """
(() => {
  // Retain this wrapper in the listener. WebKit can collect and recreate it.
  const handlers = window.webkit.messageHandlers;
  addEventListener('message', e=>{
    if (e.source === frames[0] && e.data?.probe) handlers.probe.postMessage(e.data.probe);
  });
  Object.defineProperty(handlers, 'jcode', {value:{
    async postMessage(text) {
      handlers.probe.postMessage(['native',text]);
      return JSON.parse(text).action !== 'share';
    }
  }});
})();
"""


def endpoint(Soup, certificate, hits):
    audio = io.BytesIO()
    with wave.open(audio, 'wb') as wav:
        wav.setparams((1, 1, 8000, 0, 'NONE', ''))
        wav.writeframes(b'\x80' * 4000)
    assets = {
        '/script': ('text/javascript', b"report('script',true)"),
        '/image': ('image/gif', base64.b64decode('R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==')),
        '/fetch': ('text/plain', b'cors'),
        '/denied': ('text/plain', b'cors'),
        '/media': ('audio/wav', audio.getvalue()),
    }

    def respond(server, message, path, query):
        hits.add(path)
        if path not in assets:
            message.set_status(404, None)
            return
        mime, data = assets[path]
        # Both fetches reach the server in a live preview. Only one is readable.
        if path == '/fetch' and message.get_request_headers().get_one('Origin') == 'null':
            message.get_response_headers().append('Access-Control-Allow-Origin', '*')
        message.set_status(200, None)
        message.set_response(mime, Soup.MemoryUse.COPY, data)

    def websocket(server, message, path, connection):
        hits.add(path)
        connection.send_text('ok')

    server = Soup.Server(tls_certificate=certificate)
    server.add_handler(None, respond)
    server.add_websocket_handler('/ws', None, None, websocket)
    server.listen_local(0, Soup.ServerListenOptions.HTTPS | Soup.ServerListenOptions.IPV4_ONLY)
    return server


def exercise(web):
    import gi
    gi.require_version('WebKit', '6.0')
    gi.require_version('Gtk', '4.0')
    gi.require_version('Soup', '3.0')
    from gi.repository import Gio, GLib, Gtk, Soup, WebKit

    home = Path.home()
    certificate = Gio.TlsCertificate.new_from_files(str(home / 'cert.pem'), str(home / 'key.pem'))
    hits, titles, navigations, requests, reports = set(), set(), [], [], {}
    server = endpoint(Soup, certificate, hits)
    base = f'https://127.0.0.1:{server.get_uris()[0].get_port()}'
    http = base.replace('https:', 'http:')
    page = PAGE.replace('BASE', base).replace('HTTP', http).replace('SOCKET', base.replace('https:', 'wss:'))
    command = [home / 'render'] + ([] if web else ['--offline'])
    document = subprocess.check_output(command, input=page, encoding='utf-8')

    def observe(manager, value):
        key, result = json.loads(value.to_json(0))
        if key == 'native':
            requests.append(result)
        else:
            reports[key] = result

    def policy(view, decision, kind):
        if isinstance(decision, WebKit.NavigationPolicyDecision):
            uri = decision.get_navigation_action().get_request().get_uri()
            if uri not in ('about:blank', 'about:srcdoc') or kind == WebKit.PolicyDecisionType.NEW_WINDOW_ACTION:
                navigations.append(uri)
                decision.ignore()
                return True
        return False

    session = WebKit.NetworkSession.new_ephemeral()
    session.allow_tls_certificate_for_host(certificate, '127.0.0.1')
    session.set_proxy_settings(WebKit.NetworkProxyMode.NO_PROXY, None)
    view = WebKit.WebView(network_session=session)
    view.get_settings().set_hardware_acceleration_policy(WebKit.HardwareAccelerationPolicy.NEVER)
    manager = view.get_user_content_manager()
    manager.connect('script-message-received::probe', observe)
    manager.register_script_message_handler('probe', None)
    manager.add_script(WebKit.UserScript.new(CAPTURE, WebKit.UserContentInjectedFrames.TOP_FRAME,
                                             WebKit.UserScriptInjectionTime.START, None, None))
    view.connect('decide-policy', policy)
    view.connect('notify::title', lambda v, p: titles.add(v.get_title()))
    slot = Gtk.Fixed()
    view.set_size_request(400, 540)
    slot.put(view, 0, 0)
    window = Gtk.Window(decorated=False, default_width=400, default_height=540, child=slot)
    window.present()
    view.load_html(document, None)

    def wait_for(predicate):
        deadline = time.monotonic() + 10
        while not predicate():
            if navigations or 'error' in reports or time.monotonic() > deadline:
                raise AssertionError(f'{web=} {reports=} {requests=} {titles=} {hits=} {navigations=}')
            GLib.MainContext.default().iteration(False)
            time.sleep(0.002)

    def tap(row):
        subprocess.run(['xdotool', 'mousemove', '32', str(40 * row + 20), 'click', '1'], check=True)
        wait_for(lambda: reports.get('taps') == row + 1)

    resources = {'script', 'fetch', 'image', 'media', 'ws'}
    expected = dict.fromkeys(resources, web) | {
        'auto': False, 'web': web, 'isolated': True, 'masked': True, 'denied': False, 'frozen': True,
    }
    wait_for(lambda: expected.keys() <= reports.keys() and titles)
    assert reports['web'] is web and reports == expected and not requests, (reports, requests)
    assert titles == {'jc-size:400:480'}, titles

    # Wait for each round trip, not just the browser's initial click dispatch.
    buttons = ('timer', 'open', 'copy', 'share', 'prompt', 'badURL', 'large', 'userInfo')
    for row, result in enumerate(buttons):
        tap(row)
        wait_for(lambda: result in reports)
    for link in range(3):
        tap(len(buttons) + link)
        wait_for(lambda: len(requests) == 5 + link)
    tap(len(buttons) + 3)
    wait_for(lambda: 'jc-size:400:65535' in titles)
    expected.update(taps=12, timer=False, open=True, copy=True, again=False, share=False,
                    prompt=True, badURL=False, large=False, userInfo=False, noOpener=True)
    assert reports == expected, reports
    assert hits == ({'/' + name for name in resources | {'denied'}} if web else set()), hits
    assert titles == {'jc-size:400:480', 'jc-size:400:65535'}, titles
    assert not navigations and view.get_uri() == 'about:blank', navigations
    native = [json.loads(text) for text in requests]
    assert all(type(req['id']) is int and req['id'] > 0 for req in native), native
    assert len({req['id'] for req in native}) == len(native), native
    assert [(req['action'], req['value']) for req in native] == [
        ('openURL', base + '?email=a@b.test'), ('copyToClipboard', 'copy ✓'), ('share', 'share this'),
        ('sendPrompt', 'review draft'), ('openURL', base + '#@team'), ('openURL', http + '/blank'),
        ('openURL', base + '/popup'),
    ], native
    if web:
        # Follow each published size like a native card. A fixed-size browser
        # alone won't expose a relative-height page repeatedly shrinking itself.
        sizes = []

        def fit(view, _):
            title = view.get_title() or ''
            if title.startswith('jc-size:400:'):
                height = int(title.split(':')[-1])
                sizes.append(height)
                view.set_size_request(400, max(64, min(540, height)))

        def load_card(page):
            view.set_size_request(400, 540)
            wait_for(lambda: view.get_height() == 540)
            sizes.clear()
            view.load_html(subprocess.check_output(command, input=page, encoding='utf-8'), None)

        view.connect('notify::title', fit)
        for style, footer, initial in [
            ('80vh', 0, 432),
            ('calc(1200px - 100vh)', 0, 660),
            ('100vh;transition:height .2s linear', 40, 580),
            ('100vh;transition:height .35s linear', 8, 548),
            ('100vh;transition:height .25s linear .1s', 40, 580),
            ('100vh;transition:height 1s linear', 40, 580),
        ]:
            # Wait through multiple reporting intervals, then shrink and grow
            # the content. In the last case the first edit cancels a transition.
            page = f'''<style>body{{margin:0}}</style><main style="height:{style}"></main>
              <footer style="height:{footer}px"></footer><script>
              addEventListener('resize', () => setTimeout(() => {{
                const main = document.querySelector('main');
                main.style.cssText = 'height:150px';
                setTimeout(() => main.style.height = '300px', 300);
              }}, 600), {{once:true}});
              </script>'''
            load_card(page)
            wait_for(lambda: view.get_height() == 300 + footer)
            assert sizes == [initial, 150 + footer, 300 + footer], sizes

        # Rotate before the iframe has acknowledged its new height. The first
        # measurement at the new width is a reflow, not a resize echo.
        load_card('''<style>body{margin:0}main{height:100vh;transition:height .5s linear}
          @media(max-width:350px){main{height:150px;transition:none}}</style>
          <main></main><footer style="height:40px"></footer>''')
        wait_for(lambda: view.get_title() == 'jc-size:400:580')
        view.set_size_request(320, 540)
        wait_for(lambda: view.get_title() == 'jc-size:320:190')

    # Check computed guest styles, not just the presence of CSS in srcdoc.
    probe = '''<style>:where(button){color:rgb(1,2,3)}</style><button>Test</button>
      <script>
      const body = getComputedStyle(document.body);
      parent.postMessage({probe:['theme', [body.backgroundColor, body.color,
        getComputedStyle(document.querySelector('button')).color]]}, '*');
      </script>'''
    white, ink = 'rgb(255, 255, 255)', 'rgb(17, 17, 17)'
    for flags, bg, fg in [(['--light'], white, ink), ([], ink, white)]:
        reports.pop('theme', None)
        view.load_html(subprocess.check_output(command + flags, input=probe, encoding='utf-8'), None)
        wait_for(lambda: 'theme' in reports)
        assert reports['theme'] == [bg, fg, 'rgb(1, 2, 3)'], reports['theme']
    window.destroy()
    server.disconnect()
    print(f'WebKit {web=}: network, activation, links, replies, bounded sizing and themes passed')


def main():
    scratch = os.environ.get('JCODE_SCRATCH_DIR')
    if scratch:
        # Keep WebKitGTK's bus-proxy socket below the Unix path limit.
        scratch = Path(scratch)
        scratch.mkdir(mode=0o700, exist_ok=True)
    scripts = Path(__file__).resolve().parent
    with tempfile.TemporaryDirectory(dir=scratch) as home:
        if renderer := os.environ.get('JCODE_INLINE_HTML_RENDERER'):
            shutil.copy(renderer, home + '/render')
        else:
            subprocess.run(['rustc', '--edition=2024', scripts / 'inline_html_document.rs',
                            '-o', home + '/render'], env={**os.environ, 'TMPDIR': home}, check=True)
        # Never import GTK or send input on the caller's display or desktop bus.
        env = dict(PATH=os.environ['PATH'], HOME=home, TMPDIR=home, XDG_RUNTIME_DIR=home,
                   GDK_BACKEND='x11', GTK_A11Y='none', GSK_RENDERER='cairo', GIO_USE_VFS='local',
                   DBUS_SESSION_BUS_ADDRESS='unix:path=' + home + '/no-bus')
        subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
                        '-subj', '/CN=127.0.0.1', '-addext', 'subjectAltName=IP:127.0.0.1',
                        '-keyout', 'key.pem', '-out', 'cert.pem'],
                       cwd=home, env=env, check=True, stderr=subprocess.PIPE)
        run = subprocess.run(['xvfb-run', '-a', '-s', '-screen 0 800x640x24', sys.executable, '-Bc',
                              'from test_inline_html_webkit import exercise; exercise(False); exercise(True)'],
                             cwd=scripts, env=env, stderr=subprocess.PIPE, text=True)
        if run.returncode:
            sys.exit(run.stderr or f'xvfb-run exited {run.returncode}')


if __name__ == '__main__':
    main()
