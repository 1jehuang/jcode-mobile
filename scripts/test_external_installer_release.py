"""Offline Linux installer tests. No credentials, real services or release commands."""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


@unittest.skipUnless(sys.platform.startswith('linux'), 'Linux user units')
class ExternalInstallerTests(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.state = self.home / '.local/share/jcode-mobile/testflight-announcements'
        self.current = self.home / '.local/share/jcode-mobile-release-tools/current'
        self.units = self.home / '.config/systemd/user'
        self.wrapper = self.home / '.local/bin/jcode-mobile-external-beta'
        self.archive = self.home / 'archive'
        scripts = Path(__file__).resolve().parent
        shutil.copytree(scripts / 'systemd', self.archive / 'systemd')
        self.installer = shutil.copy(scripts / 'install-release-announcer.sh', self.archive)
        for name in ('asc', 'asc_public_beta', 'testflight_release', 'testflight_watch',
                     'discord_gallery', 'discord_media'):
            (self.archive / f'{name}.py').touch()
        (self.archive / 'post_discord_release.py').write_text(
            'def load_webhook(): return "stub"\ndef webhook_url(url): return url\n')
        (self.archive / 'testflight_external.py').write_text(
            'import sys\nif __name__ == "__main__": print(*sys.argv[1:])\n')

        # No PATH fallback to the real systemctl, even if the stub is missing.
        self.env = {'HOME': str(self.home), 'PATH': str(self.home)}
        for name in 'bash dirname mkdir mktemp install mv cmp ln cat chmod rm touch'.split():
            (self.home / name).symlink_to(shutil.which(name))
        stub = self.home / 'systemctl'
        stub.write_text('#!/bin/sh\necho "$*" >> "$HOME/calls"\n')
        stub.chmod(0o700)

    def install(self, revision, *args):
        subprocess.run(['bash', self.installer, revision * 40, *args], env=self.env, check=True)
        calls = self.home / 'calls'
        self.assertEqual(calls.read_text().splitlines(), [
            '--user daemon-reload', '--user enable --now jcode-mobile-discord.timer',
            '--user is-active jcode-mobile-discord.timer'])
        calls.unlink()

    def test_watcher_gets_guarded_units_but_enablement_is_operator_owned(self):
        self.install('a')
        self.assertFalse(self.state.exists())
        service = (self.units / 'jcode-mobile-external.service').read_text().splitlines()
        root = '%h/.local/share/jcode-mobile/testflight-announcements'
        self.assertIn(f'ConditionPathExists={root}/external/config.json', service)
        self.assertIn(f'ConditionPathExists={root}/watch', service)
        self.assertIn(f'ConditionPathExists=!{root}/managed-host', service)
        self.assertIn('ExecStart=%h/.local/bin/jcode-mobile-external-beta --poll --execute', service)
        self.assertEqual(subprocess.check_output([self.wrapper, '--poll', '--execute'],
                                                 env=self.env, text=True), '--poll --execute\n')
        timer = self.units / 'jcode-mobile-external.timer'
        self.assertIn('OnCalendar=*:2/5', timer.read_text().splitlines())
        enabled = self.units / 'timers.target.wants' / timer.name
        self.assertFalse(enabled.is_symlink())

        enabled.parent.mkdir(exist_ok=True)
        enabled.symlink_to(timer)
        config = self.state / 'external/config.json'
        config.parent.mkdir(parents=True)
        config.write_text('existing')
        (self.state / 'watch').write_text('boundary')
        self.install('b')
        self.assertEqual(self.current.readlink(), Path('b' * 40))
        self.assertEqual(enabled.readlink(), timer)
        self.assertEqual(config.read_text(), 'existing')
        self.assertEqual((self.state / 'watch').read_text(), 'boundary')

    def test_bad_external_module_does_not_replace_working_snapshot(self):
        self.install('a')
        (self.archive / 'testflight_external.py').write_text('raise ImportError("broken")\n')
        result = subprocess.run(['bash', self.installer, 'b' * 40], env=self.env,
                                capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('ImportError: broken', result.stderr)
        self.assertEqual(self.current.readlink(), Path('a' * 40))
        self.assertFalse((self.home / 'calls').exists())

    def test_legacy_client_archive_and_existing_client_marker(self):
        ssh = self.home / '.jcode/cloud/ssh_config'
        ssh.parent.mkdir(parents=True)
        ssh.touch()
        self.install('a', '--managed-client')
        self.assertTrue((self.state / 'managed-host').is_file())
        self.install('b')  # The marker protects a client even without the flag.
        self.assertFalse((self.current / 'scripts/testflight_external.py').exists())
        self.assertFalse(self.wrapper.exists())
        self.assertFalse(list(self.units.glob('jcode-mobile-external.*')))
        (self.archive / 'testflight_external.py').unlink()
        for unit in (self.archive / 'systemd').glob('jcode-mobile-external.*'):
            unit.unlink()
        self.install('c', '--managed-client')


if __name__ == '__main__':
    unittest.main()
