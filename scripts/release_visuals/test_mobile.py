"""Local acceptance tests. Never build, start a display, or call a release service."""
from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

if __package__:
    from . import common, phone, previews, render
else:
    import common
    import phone
    import previews
    import render


class MobileTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.pins = previews.sources()
        self.tabs = previews.SCENES / 'build-1796813801/session-tabs.json'
        self.scene = common.load(self.tabs, 'mobile')

    def test_all_recipes_validate_offline_and_resolve_distinct_releases(self):
        paths = sorted(previews.SCENES.glob('*/*.json'))
        with patch('subprocess.run', side_effect=AssertionError('not offline')):
            pairs = render.recipes(paths, self.pins)
        self.assertTrue({'connected-draft', 'git-clean', 'six-tabs', 'edit-menu'}
                        <= {s['fixture'] for _, s in pairs if 'fixture' in s})
        self.assertEqual(self.pins[self.scene['after']]['revision'], 'c10e4d4d8c3a770156cd0e6b788bd6c78c3731ee')
        self.assertEqual(self.scene['published_at'], '2026-12-09T11:06:32Z')
        with self.assertRaisesRegex(ValueError, 'Duplicate'):
            render.recipes([self.tabs, self.tabs], self.pins)
        other = self.root / self.tabs.parent.name / 'another.json'
        other.parent.mkdir()
        other.write_text(json.dumps(self.scene | {'published_at': '2026-12-09T12:00:00Z'}))
        with self.assertRaisesRegex(ValueError, 'publication time'):
            render.recipes([self.tabs, other], self.pins)

    def test_rejects_private_unpinned_or_side_specific_inputs(self):
        for change in [dict(appearance='auto'), dict(before='build-1'), dict(fixture='shell'),
                       dict(draft='user@example.invalid'), dict(draft='/home/demo'),
                       dict(draft='not a blank tab'), dict(published_at=None), dict(crop=[0, 0, 751, 200]),
                       dict(after_crop=[0, 0, 100, 100]), dict(env={'JCODE_MOBILE_SEND': 'no'}),
                       dict(command='invalid')]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                render.validate(self.scene | change, self.pins)
        repeated = dict(self.pins)
        repeated[self.scene['before']] = repeated[self.scene['after']]
        with self.assertRaisesRegex(ValueError, 'different mobile source'):
            render.validate(self.scene, repeated)

    def test_public_verification_and_source_must_belong_to_the_same_section(self):
        pin = self.pins[self.scene['before']]
        (self.root / 'sources.json').write_text(json.dumps({'build-12': pin}))
        (self.root / 'docs').mkdir()
        record = self.root / 'docs/TESTFLIGHT.md'
        public = 'Public Beta confirmed, external `IN_BETA_TESTING`.'
        source = f"Mobile source `{pin['revision']}`."
        with patch.object(previews, 'ROOT', self.root), patch.object(previews, 'SCENES', self.root):
            record.write_text(f'## Build 12\n{public}\n{source}')
            self.assertEqual(previews.sources(), {'build-12': pin})
            for text in (public, source, 'Public Beta, internal `IN_BETA_TESTING`.\n' + source,
                         public + '\n' + source.replace(pin['revision'], 'e' * 40)):
                record.write_text(f'## Build 12\n{text}\n## Build 123\n{public}\n{source}')
                with self.assertRaisesRegex(ValueError, 'external Public Beta'):
                    previews.sources()

    def test_private_namespace_has_no_host_home_display_or_send_hooks(self):
        host = {'HOME': '/home/real', 'DISPLAY': ':500', 'WAYLAND_DISPLAY': 'other',
                'JCODE_MOBILE_USE_CLI_ACCOUNT': '1', 'JCODE_MOBILE_SEND': 'do not send',
                'DISCORD_RELEASE_WEBHOOK': 'do not inherit'}
        scenes = render.recipes(sorted(previews.SCENES.glob('*/*.json')), self.pins)
        with patch.dict(os.environ, host), patch.object(Path, 'glob', return_value=[Path('/usr/lvp.json')]):
            for _, scene in scenes:
                if 'performance' in scene:
                    continue  # No executable or sandbox for measured graphics.
                args, env = phone.sandbox(scene, '/app', '/server')
                self.assertEqual(args[0], 'bwrap')
                for flag in ('--unshare-all', '--die-with-parent', '--tmpfs', '--new-session'):
                    self.assertIn(flag, args)
                self.assertNotIn('/home/real', args)
                self.assertEqual(env['HOME'], '/tmp/home')
                self.assertFalse((host.keys() - {'HOME'}) & env.keys())
                self.assertEqual('/server' in args, scene['fixture'] == 'connected-draft')
                self.assertEqual(env['GPUI_X11_SCALE_FACTOR'], '2')
                self.assertEqual(env['JCODE_MOBILE_DRAFT'], scene['draft'])

    def test_hosted_only_preparation_receipts_and_cache_validation(self):
        version = previews.FIXTURE_SOURCE
        pin = self.pins[version].copy()
        lock = self.root / 'lock'
        lock.write_bytes(b'resolved')
        pin['lock_sha256'] = common.sha256(lock)
        calls = []

        def archive(repo, revision, dest, *paths):
            dest.mkdir()
            rev = pin['gpui_revision']
            (dest / 'Cargo.toml').write_text(f'[workspace.dependencies]\ngpui.rev="{rev}"\ngpui_platform.rev="{rev}"')
            (dest / 'Cargo.lock').write_bytes(lock.read_bytes())

        def hosted(command, *, cwd, check):
            self.assertTrue(check)
            self.assertEqual(command[:3], ['justrust', 'build', '--remote'])
            calls.append(command)
            binary = cwd / 'target/debug' / ('examples' if '--example' in command else '') / command[-1]
            binary.parent.mkdir(parents=True, exist_ok=True)
            binary.write_bytes(command[-1].encode())

        with (patch.object(previews, '_archive', archive), patch('subprocess.run', hosted),
              redirect_stdout(io.StringIO())):
            for _ in range(2):  # The second preparation verifies and reuses the cache.
                previews.prepare(self.root, self.root, [version], {version: pin})
            self.assertEqual(len(calls), 2)
            self.assertEqual(calls[0][3:], ['--bin', 'jcode-mobile'])
            self.assertEqual(calls[1][3:], ['-p', 'jcode-mobile-core', '--example', previews.FIXTURE])
            runner = previews.CONTINUITY_PREFIX + 'build-2'
            for _ in range(2):
                previews.prepare(self.root, self.root, [runner], {'build-2': pin})
            self.assertEqual(len(calls), 3)
            self.assertEqual(calls[2][3:], ['-p', previews.APP, '--example', previews.CONTINUITY_FIXTURE])
            binary, _ = previews.verified(self.root, runner, pin, previews.CONTINUITY_FIXTURE)
            binary.write_bytes(b'changed')
            with self.assertRaisesRegex(ValueError, 'hosted build receipt'):
                previews.prepare(self.root, self.root, [runner], {'build-2': pin})
            wrong = pin | {'lock_sha256': '0' * 64}
            with self.assertRaisesRegex(ValueError, 'resolved Cargo.lock'):
                previews.prepare(self.root, self.root, ['build-1'], {'build-1': wrong})
            self.assertFalse((self.root / 'build-1').exists())
        with self.assertRaisesRegex(ValueError, 'source mismatch'):
            previews.verified(self.root, version, wrong)
        for name in (previews.APP, previews.FIXTURE):
            (self.root / version / name).write_bytes(b'changed')
            with self.assertRaisesRegex(ValueError, 'hosted build receipt'):
                previews.verified(self.root, version, pin, name)

    def test_check_never_prepares_missing_binaries(self):
        output = self.root / 'out'
        with patch('subprocess.run', side_effect=AssertionError('unexpected subprocess')), \
                redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            render.main(['--check', '--artifacts', str(self.root), '--output', str(output), str(self.tabs)])
        self.assertFalse(output.exists())

    def test_testflight_visuals_entrypoint_without_packages_or_credentials(self):
        script = previews.ROOT / 'scripts/testflight_release.py'

        def invoke(*args):
            # No site packages, executable search, user profile, network credentials or real state.
            return subprocess.run([sys.executable, '-B', '-S', script, '--visuals', *args],
                                  cwd=self.root, env={'HOME': str(self.root), 'PATH': ''},
                                  text=True, capture_output=True, timeout=10)

        result = invoke('1796452647')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('draft-menu', result.stdout)
        self.assertIn('git-status', result.stdout)
        self.assertNotIn('session-tabs', result.stdout)
        self.assertIn('Offline Mobile review for build 1796452647', result.stdout)
        self.assertNotIn('Linux GPUI', result.stdout)
        for args in (('1796452647', '--execute'), ('1796452647', '--pending'),
                     ('1796452647', '--state-dir', ''), ('1',), ('../',)):
            with self.subTest(args=args):
                self.assertEqual(invoke(*args).returncode, 2)
        self.assertEqual(list(self.root.iterdir()), [])


if __name__ == '__main__':
    unittest.main()
