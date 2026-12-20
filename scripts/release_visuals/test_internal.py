"""Check signed preview evidence and fixture isolation without a GUI or network."""
from collections import Counter
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import internal, phone, previews, render
else:
    import internal
    import phone
    import previews
    import render


class InternalTests(unittest.TestCase):
    def setUp(self):
        # The public checkout contains the tooling, not private release pins.
        # Exercise every named interaction even when there are no local recipes.
        self.pins = {version: {key: digit * size for key, size in previews.PIN_LENGTHS.items()}
                     | {'staged': False, 'ipa_sha256': digit * 64}
                     for version, digit in [('build-1', 'a'), ('build-2', 'b')]}
        self.scene = dict(before='build-1', after='build-2', appearance='light',
                          draft='', crop=[0, 0, 500, 300], fixture='reply-image')

    def test_private_inputs_never_validate_as_public_and_vice_versa(self):
        self.assertFalse(set(phone.INTERNAL_DEVICES) & set(phone.DEVICES))
        with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
            for fixture in phone.INTERNAL_DEVICES:
                scene = self.scene | dict(fixture=fixture)
                with self.subTest(fixture=fixture):
                    render.validate(scene, self.pins, internal=True)
                    with self.assertRaisesRegex(ValueError, 'public release time'):
                        render.validate(scene, self.pins)
                    for changes in ({'published_at': '2026-12-19T01:00:00Z'}, {'draft': 'changed'},
                                    {'fixture': 'jump-status'}, {'api_base': 'http://localhost'}):
                        with self.assertRaises(ValueError):
                            render.validate(scene | changes, self.pins, internal=True)
                    args, env = phone.sandbox(scene, '/app', '/simulator')
                    self.assertIn('--unshare-all', args)
                    self.assertIn('/internal.py', args)
                    self.assertNotIn('/fixtures/public_sync.py', args)
                    self.assertNotIn('JCODE_MOBILE_SEND', env)
                    self.assertNotIn('JCODE_MOBILE_USE_CLI_ACCOUNT', env)
                    self.assertEqual('/simulator' in args, scene['fixture'] == 'refresh-photo')
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.start('refresh-photo', self.fail)

    def test_signed_after_requires_exact_sources_and_confirmed_baseline(self):
        scene = self.scene
        old, new = scene['before'], scene['after']
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (root / 'docs').mkdir()
        pins = {v: {k: x for k, x in self.pins[v].items() if k != 'staged'} for v in (old, new)}
        (root / 'sources.json').write_text(json.dumps(pins))
        record = root / 'docs/TESTFLIGHT.md'
        self.enterContext(patch.object(previews, 'ROOT', root))
        self.enterContext(patch.object(previews, 'INTERNAL_SCENES', root))
        staged = '- **Signed for internal testing.**'
        confirmed = '- **Internal only.** `IN_BETA_TESTING`, no external groups.'

        def section(version, status):
            pin = pins[version]
            return (f"## Build {version[6:]}\n{status}\n- Signed Mobile `{pin['revision']}`, "
                    f"Jcode `{pin['jcode_revision']}`, IPA SHA-256 `{pin['ipa_sha256']}`.\n")

        text = section(old, confirmed) + section(new, staged)
        record.write_text(text)
        self.assertTrue(previews.internal_sources()[new]['staged'])
        record.write_text(section(old, staged) + section(new, staged))
        with self.assertRaisesRegex(ValueError, 'baseline'):
            render.validate(scene, previews.internal_sources(), internal=True)
        for invalid in (text.replace(staged, confirmed + ' Public Beta'),
                        text.replace(staged, ''), text.replace('no external groups', 'one external group'),
                        *(text.replace(pins[new][k], 'invalid') for k in ('revision', 'jcode_revision', 'ipa_sha256'))):
            record.write_text(invalid)
            with self.assertRaisesRegex(ValueError, 'internal-only'):
                previews.internal_sources()

    def test_common_repos_includes_repeat_cloud_use_and_a_live_computer(self):
        catalog = internal.repo_catalog()
        self.assertEqual(catalog['ev'], 'sessions')
        cloud = catalog['sessions']
        laptop = internal.inventory('common-repos')
        self.assertEqual(len({s['session_id'] for s in cloud + laptop}), len(cloud + laptop))
        self.assertEqual(sum(s['user_connected'] for s in cloud), 2)
        self.assertFalse(any(s['status'] == 'running' for s in cloud))
        counts = Counter(s['working_dir'] for s in cloud) + Counter(s['cwd'] for s in laptop)
        self.assertEqual(counts.most_common(), [('/projects/trail-guide', 8), ('/projects/lake-map', 6),
                                                ('/projects/ferry-times', 4), ('/projects/field-notes', 2)])
        receiver, = [s for s in laptop if s['source'] == 'local' and s['live']]
        self.assertTrue(receiver['context']['session_actions'])
        self.assertEqual((receiver['host'], receiver['cwd']), ('Laptop', '/projects/lake-map'))
        self.assertTrue(receiver['context']['account_usage'][0]['windows'])
        with self.assertRaisesRegex(RuntimeError, 'namespace'):
            internal.start('common-repos', self.fail)
        touch = Mock()
        internal.interact('common-repos', touch)
        touch.assert_called_once_with('mousemove', 830, 140, 'click', 1)

    def test_repo_gestures_page_or_type_without_sending(self):
        self.assertEqual(internal.REPOS, phone.REPOS)
        catalog = internal.repo_catalog(long_list=True)['sessions']
        self.assertGreater(len({row['working_dir'] for row in catalog}), 12)
        receiver, = [s for s in internal.inventory('repo-start') if s['live']]
        self.assertEqual(receiver['session_id'], 'map-0')
        self.assertNotIn('account_usage', receiver['context'])
        for action in ('more-folders', 'repo-start'):
            with self.assertRaisesRegex(RuntimeError, 'namespace'):
                internal.start(action, self.fail)
            touch = Mock()
            internal.interact(action, touch)
            self.assertEqual(touch.call_args_list[0].args, ('mousemove', 830, 140, 'click', 1))
            gestures = [item for call in touch.call_args_list for item in call.args]
            self.assertNotIn('Return', gestures)
            self.assertEqual('type' in gestures, action == 'repo-start')
            self.assertEqual(gestures[-1], 5 if action == 'more-folders' else 1)

    def test_refresh_starts_with_a_visible_photo_then_replays_its_same_tool_without_bytes(self):
        before = internal.photo_history(refreshed=False)
        after = internal.photo_history(refreshed=True)
        self.assertEqual(before['ev'], after['ev'])
        self.assertEqual(before['messages'], after['messages'][:-1])
        self.assertEqual(before['images'][0]['anchor']['id'], before['messages'][-1]['tool']['id'])
        self.assertTrue(before['images'][0]['data'])
        self.assertEqual(after['images'], [])
        self.assertEqual(after['messages'][-1]['role'], 'assistant')

    def test_only_the_requested_gap_can_be_held_and_no_command_succeeds(self):
        self.enterContext(patch.object(internal, '__file__', '/internal.py'))
        self.enterContext(patch.object(Path, 'is_file', return_value=True))
        self.enterContext(patch.object(internal.threading, 'Thread'))
        self.enterContext(patch.object(internal.threading, 'Event'))
        started = self.enterContext(patch.object(internal, 'STARTING'))
        server = self.enterContext(patch.object(internal, 'ThreadingHTTPServer'))
        request = {'kind': 'local_repo', 'session_id': 'trail-0'}
        for action, data, hold in [('sidebar', request, False), ('map-draft', request, True),
                                   ('map-typing', request, True), ('map-typing', request | {'kind': 'send'}, False),
                                   ('map-draft', request | {'session_id': 'trail-1'}, False)]:
            with self.subTest(action=action, body=data):
                started.reset_mock()
                internal.start(action, Mock())
                address, handler = server.call_args.args
                self.assertEqual(address, ('127.0.0.1', 0))
                body = json.dumps(data).encode()
                req = Mock(path='/mobile/commands', headers={'Content-Length': str(len(body))}, rfile=io.BytesIO(body))
                handler.do_POST(req)
                self.assertEqual(started.set.called, hold)
                req.send_error.assert_called_once_with(405)
                req.send_response.assert_not_called()

    def test_canned_history_changes_only_a_new_example_in_the_disposable_source(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        examples = root / 'crates/jcode-mobile-core/examples'
        examples.mkdir(parents=True)
        stock = examples / (previews.FIXTURE + '.rs')
        stock.write_text('unrecognized simulator')
        with self.assertRaisesRegex(ValueError, 'simulator'):
            previews._photo_example(root)
        arm = '"get_history" => { self.state.stage("api_history"); } "list_models" => {}'
        stock.write_text(arm)
        previews._photo_example(root)
        self.assertEqual(stock.read_text(), arm)
        self.assertIn(previews.PHOTO_REPLY, (examples / (previews.PHOTO_FIXTURE + '.rs')).read_text())
