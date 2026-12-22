"""Run instrumentation with a loopback-only, per-build HTTPS/WSS fixture."""
import base64
import hashlib
import io
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import ssl
import subprocess
import sys
import threading
import time
import wave


class Fixture(BaseHTTPRequestHandler):
    paths = set()
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def do_GET(self):
        self.paths.add(self.path)
        if 'Referer' in self.headers or 'Cookie' in self.headers:
            self.paths.add('unexpected request credentials or referrer')
        if self.path == '/web/socket':
            key = self.headers['Sec-WebSocket-Key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11'
            self.send_response(101)
            self.send_header('Upgrade', 'websocket')
            self.send_header('Connection', 'Upgrade')
            self.send_header('Sec-WebSocket-Accept', base64.b64encode(hashlib.sha1(key.encode()).digest()).decode())
            self.end_headers()
            self.wfile.write(b'\x81\x02ok\x88\x00')  # text frame, normal close
            self.close_connection = True
            return
        if self.path == '/web/slow.js':
            time.sleep(9)  # Longer than the offline card's size-report timeout.
            mime, body = 'application/javascript', b'window.loaded = true'
        elif self.path == '/web/art.svg':
            mime = 'image/svg+xml'
            body = b'<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12"/>'
        elif self.path == '/web/tone.wav':
            data = io.BytesIO()
            with wave.open(data, 'wb') as out:
                out.setparams((1, 1, 8000, 800, 'NONE', ''))
                out.writeframes(bytes([128]) * 800)
            mime, body = 'audio/wav', data.getvalue()
        elif self.path == '/web/cookies':
            mime, body = 'text/plain', b'isolated'
        else:
            mime, body = 'text/plain', b'ok'
        self.send_response(200)
        self.send_header('Content-Type', mime)
        self.send_header('Content-Length', str(len(body)))
        if self.path in ('/web/set-cookie', '/web/cookies'):
            self.send_header('Access-Control-Allow-Origin', 'null')
            self.send_header('Access-Control-Allow-Credentials', 'true')
            if self.path == '/web/set-cookie':
                self.send_header('Set-Cookie', 'fixture=blocked; SameSite=None; Secure; Path=/')
        elif self.path != '/web/private':
            self.send_header('Access-Control-Allow-Origin', '*')
        self.end_headers()
        self.wfile.write(body)


def run(stage, adb, target):
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(stage / 'res/raw/fixture.crt', stage / 'key.pem')
    with ThreadingHTTPServer(('127.0.0.1', 0), Fixture) as server:
        server.socket = tls.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        port = int(subprocess.check_output([*adb, 'reverse', 'tcp:0', f'tcp:{server.server_port}']))
        try:
            subprocess.run([*adb, 'shell', 'am', 'instrument', '-w', '-r', '-e', 'port', str(port), target],
                           check=True, timeout=120)
        finally:
            subprocess.run([*adb, 'reverse', '--remove', f'tcp:{port}'], check=True)
            server.shutdown()
    expected = {'/web/' + name for name in ('slow.js', 'art.svg', 'tone.wav', 'fetch', 'private', 'socket',
                                           'set-cookie', 'cookies')}
    expected.update(('/actions/fetch', '/reader/fetch'))
    if Fixture.paths != expected:
        raise SystemExit(f'Unexpected network traffic: missing={expected - Fixture.paths}, extra={Fixture.paths - expected}')


if __name__ == '__main__':
    run(Path(sys.argv[1]), sys.argv[2:-1], sys.argv[-1])
