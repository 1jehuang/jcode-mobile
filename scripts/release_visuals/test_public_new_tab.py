"""Offline public new-tab comparisons."""
import io
import json
from pathlib import Path
import unittest
from unittest.mock import Mock, call, patch

if __package__:
    from . import phone, public_new_tab as atlas, render
else:
    import phone, public_new_tab as atlas, render


class PublicNewTabTests(unittest.TestCase):
    def test_public_only_stills(self):
        pins = {'build-1': dict(revision='1'*40, staged=False), 'build-2': dict(revision='2'*40)}
        for action in ('atlas-places', 'atlas-home', 'atlas-review'):
            scene = dict(before='build-1', after='build-2', appearance='dark', fixture=action,
                         crop=[0, 0, 780, 1688], draft='')
            with self.assertRaises(ValueError):
                render.validate(scene, pins, internal=True)
            scene.update(published_at='2026-12-21T00:00:00Z')
            render.validate(scene, pins)
            for change in (dict(draft=' '), dict(video='observe'), dict(fixture='new-tab-home')):
                with self.assertRaises(ValueError):
                    render.validate(scene | change, pins)
            self.assertEqual(phone.size(scene), (390, 844))
            with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
                args, env = phone.sandbox(scene, '/app', None)
            self.assertIn('--unshare-all', args)
            self.assertIn('/fixtures/public_new_tab.py', args)
            self.assertNotIn('/internal.py', args)
            self.assertEqual(env['JCODE_MOBILE_KEYBOARD'], '0')
            touch = Mock()
            atlas.interact(action, touch)
            taps = [] if action == 'atlas-review' else [call('mousemove', 730, 140, 'click', 1)]
            if action == 'atlas-home':
                taps.append(call('sleep', '0.75', 'mousemove', 390, 610, 'click', 1))
            self.assertEqual(touch.call_args_list, taps)

    def test_destinations(self):
        places = atlas.inventory('atlas-places')
        self.assertEqual([s['host'] for s in places if s['live']], ['Studio', 'Laptop'])
        self.assertEqual(places[0]['cwd'], '/projects/city-atlas')
        home, = atlas.inventory('atlas-home')
        self.assertNotIn('cwd', home)
        self.assertNotIn('repo', home['context'])
        with self.assertRaises(ValueError):
            atlas.inventory('new-tab-home')

    def test_only_home_start_is_held(self):
        profile = Mock()
        with (patch.object(atlas, '__file__', '/fixtures/public_new_tab.py'),
              patch.object(Path, 'is_file', return_value=True), patch.object(atlas, 'threading') as threads,
              patch.object(atlas, 'ThreadingHTTPServer') as server):
            atlas.start('atlas-home', profile)
            address, handler = server.call_args.args
            self.assertEqual(address, ('127.0.0.1', 0))
            self.assertEqual(profile.call_args.args[0]['email'], 'sam@example.invalid')
            for kind, receiver in [('send', 'atlas-0'), ('local_home', 'routes'), ('local_home', 'atlas-0')]:
                body = json.dumps(dict(kind=kind, session_id=receiver)).encode()
                request = Mock(path='/mobile/commands', headers={'Content-Length': len(body)}, rfile=io.BytesIO(body))
                handler.do_POST(request)
                request.send_error.assert_called_once_with(405)
                self.assertEqual(threads.Event.return_value.wait.called, (kind, receiver) == ('local_home', 'atlas-0'))
