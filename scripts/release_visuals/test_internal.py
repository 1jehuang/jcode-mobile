"""Check signed preview evidence and fixture isolation without a GUI or network."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

if __package__:
    from . import internal, phone, previews, render
else:
    import internal
    import phone
    import previews
    import render


class InternalTests(unittest.TestCase):
    def setUp(self):
        self.pins = previews.internal_sources()
        self.scenes = render.recipes(sorted(previews.INTERNAL_SCENES.glob('*/*.json')), self.pins, internal=True)

    def test_private_inputs_never_validate_as_public_and_vice_versa(self):
        self.assertFalse(set(phone.INTERNAL_DEVICES) & set(phone.DEVICES))
        with patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
            for path, scene in self.scenes:
                with self.subTest(path=path):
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
        scene = self.scenes[0][1]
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

    def test_refresh_starts_with_a_visible_photo_then_replays_its_same_tool_without_bytes(self):
        before = internal.photo_history(refreshed=False)
        after = internal.photo_history(refreshed=True)
        self.assertEqual(before['ev'], after['ev'])
        self.assertEqual(before['messages'], after['messages'][:-1])
        self.assertEqual(before['images'][0]['anchor']['id'], before['messages'][-1]['tool']['id'])
        self.assertTrue(before['images'][0]['data'])
        self.assertEqual(after['images'], [])
        self.assertEqual(after['messages'][-1]['role'], 'assistant')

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
