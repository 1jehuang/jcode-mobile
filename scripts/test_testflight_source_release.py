"""Real Git archives and worktrees. No app build, credentials or network."""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import testflight_source as tf


class SourceTests(unittest.TestCase):
    def setUp(self):
        base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.root = base / 'mobile'
        self.root.mkdir()
        self.sibling = base / 'jcode'
        self.sibling.mkdir()
        self.enterContext(patch.object(tf, 'ROOT', self.root))
        for repo in (self.root, self.sibling):
            tf.git(repo, 'init', '-q', '-b', 'main')
            tf.git(repo, 'config', 'user.name', 'Fixture')
            tf.git(repo, 'config', 'user.email', 'fixture@example.invalid')
            tf.git(repo, 'config', 'commit.gpgsign', 'false')
        for name in ('Cargo.toml', 'build.rs', 'src/lib.rs', 'assets/icon.svg', 'ios-res/Assets.car',
                     'ios-ext/Package.swift', 'ios-ext/Sources/Bridge.swift', 'scripts/ios-bundle.sh',
                     'scripts/ios-ext.sh', tf.STAMP, 'crates/jcode-mobile-core/src/lib.rs'):
            file = self.root / name
            file.parent.mkdir(exist_ok=True, parents=True)
            file.write_text(name)
        shutil.copy(tf.__file__, self.root / 'scripts')
        (self.root / tf.STAMP).write_text('let archive = "$Format:%ct+%H$";')
        (self.root / '.gitattributes').write_text(tf.STAMP + ' export-subst\n')
        (self.root / 'Cargo.lock').write_text('[[package]]\nname="jcode-mobile"\n'
                                              '[[package]]\nname="jcode-mobile-core"\n'
                                              '[[package]]\nname="jcode-voice"\n'
                                              '[[package]]\nname="other"\nsource="registry"\n')
        (self.sibling / 'Cargo.toml').touch()
        self.voice = self.sibling / 'crates/jcode-voice/src/lib.rs'
        self.voice.parent.mkdir(parents=True)
        self.voice.touch()
        self.commit(self.sibling)
        self.commit(self.root)
        revision, digest, self.stamp = tf.source(self.root)
        self.info = {'JcodeSourceRevision': revision, 'JcodeSourceSHA256': digest}

    def commit(self, repo):
        tf.git(repo, 'add', '.')
        tf.git(repo, 'commit', '-qm', 'change')

    def test_archive_and_checkout_agree_but_wrong_executable_or_frozen_upload_is_rejected(self):
        exported = self.root.parent / 'exported'
        exported.mkdir()
        archive = subprocess.check_output(['git', '-C', self.root, 'archive', 'HEAD'])
        subprocess.run(['tar', '-xC', exported], input=archive, check=True)
        self.assertEqual(tf.source(exported), tf.source(self.root))
        with self.assertRaisesRegex(ValueError, 'current Git checkout'):
            tf.source(exported, upload=True)
        app = exported / 'app'
        cmd = [sys.executable, exported / 'scripts/testflight_source.py', app]
        app.write_text(self.stamp)
        subprocess.run(cmd, check=True, capture_output=True)
        app.write_text('stale')
        run = subprocess.run(cmd, capture_output=True, text=True)
        self.assertNotEqual(run.returncode, 0)
        self.assertIn('Stale iOS executable', run.stderr)

    def test_docs_recipes_build_output_and_unrelated_sibling_edits_do_not_revoke(self):
        (self.root / 'docs').mkdir()
        (self.root / 'docs/TESTFLIGHT.md').write_text('signed for review')
        (self.root / 'changelog').mkdir()
        (self.root / 'changelog/recipe.json').touch()
        self.commit(self.root)
        (self.root / 'ios-ext/.build').mkdir()
        (self.root / 'ios-ext/.build/library').touch()
        (self.sibling / 'unrelated').touch()
        tf.verify_upload(self.info)

    def test_pending_and_committed_changes_reject_old_ipa(self):
        for file in (self.root / 'src/lib.rs', self.root / 'assets/icon.svg',
                     self.root / 'ios-ext/Sources/Bridge.swift', self.root / 'Cargo.lock', self.voice):
            with self.subTest(file=file):
                revision, digest, _ = tf.source(self.root)
                info = {'JcodeSourceRevision': revision, 'JcodeSourceSHA256': digest}
                with file.open('a') as f:
                    f.write('\n# new input\n')
                with self.assertRaisesRegex(ValueError, 'Uncommitted'):
                    tf.verify_upload(info)
                self.commit(self.sibling if file == self.voice else self.root)
                with self.assertRaisesRegex(ValueError, 'Stale TestFlight inputs'):
                    tf.verify_upload(info)

    def test_old_release_branch_cannot_validate_against_itself(self):
        (self.root / 'src/new.rs').touch()
        self.commit(self.root)
        tf.git(self.root, 'checkout', '-qb', 'release', 'HEAD~1')
        with self.assertRaisesRegex(ValueError, 'Stale TestFlight checkout'):
            tf.verify_upload(self.info)
        tf.git(self.root, 'update-ref', 'refs/remotes/origin/main', 'main')
        tf.git(self.root, 'branch', '-f', 'main', 'HEAD')
        with self.assertRaisesRegex(ValueError, 'origin/main'):
            tf.source(self.root)

    def test_upload_must_see_uncommitted_work_on_the_main_worktree(self):
        other = self.root.parent / 'release'
        tf.git(self.root, 'worktree', 'add', '-q', '-b', 'release', str(other))
        (self.root / 'src/unshipped.rs').touch()
        self.assertEqual(tf.source(other)[1], self.info['JcodeSourceSHA256'])
        with patch.object(tf, 'ROOT', other), self.assertRaisesRegex(ValueError, 'main worktree'):
            tf.verify_upload(self.info)

    def test_upload_not_fooled_by_an_outdated_remote_tracking_ref(self):
        for repo, name in [(self.root, 'src/lib.rs'), (self.sibling, 'crates/jcode-voice/src/lib.rs')]:
            with self.subTest(repo=repo.name):
                origin = repo.with_name(repo.name + '-origin')
                tf.git(repo, 'clone', '-q', str(repo), str(origin))
                tf.git(origin, 'config', 'user.name', 'Fixture')
                tf.git(origin, 'config', 'user.email', 'fixture@example.invalid')
                tf.git(origin, 'config', 'commit.gpgsign', 'false')
                tf.git(repo, 'remote', 'add', 'origin', str(origin))
                tf.git(repo, 'fetch', '-q', 'origin')
                tf.verify_upload(self.info)
                (origin / name).write_text('new upstream code')
                self.commit(origin)
                # Signing is offline. Only upload needs live upstream evidence.
                self.assertEqual(tf.source(self.root)[1], self.info['JcodeSourceSHA256'])
                with self.assertRaisesRegex(ValueError, 'fetch'):
                    tf.verify_upload(self.info)
                tf.git(repo, 'fetch', '-q', 'origin')
                with self.assertRaisesRegex(ValueError, 'Stale TestFlight checkout'):
                    tf.verify_upload(self.info)
                tf.git(repo, 'remote', 'remove', 'origin')

    def test_unreachable_origin_blocks_upload_not_signing(self):
        tf.git(self.root, 'remote', 'add', 'origin', str(self.root.parent / 'missing'))
        tf.source(self.root)
        with self.assertRaisesRegex(ValueError, 'origin'):
            tf.verify_upload(self.info)


if __name__ == '__main__':
    unittest.main()
