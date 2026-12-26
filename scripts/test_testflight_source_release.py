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
        self.info = self.signed(revision, digest)
        self.record(1, revision)

    def signed(self, revision, digest):
        return {'JcodeSourceRevision': revision, 'JcodeSourceSHA256': digest, 'JcodeTestFlightOrdinal': '2'}

    def record(self, ordinal, revision):
        (self.root / 'docs').mkdir(exist_ok=True)
        (self.root / 'docs/TESTFLIGHT.md').write_text(
            f'# Record\n\n## Build 9\n\n- **Signed Mobile** `{revision}`. JcodeTestFlightOrdinal `{ordinal}`.\n')

    def commit(self, repo):
        tf.git(repo, 'add', '.')
        tf.git(repo, 'commit', '-qm', 'change')

    def test_archive_and_checkout_agree_but_wrong_executable_is_rejected(self):
        exported = self.root.parent / 'exported'
        exported.mkdir()
        archive = subprocess.check_output(['git', '-C', self.root, 'archive', 'HEAD'])
        subprocess.run(['tar', '-xC', exported], input=archive, check=True)
        self.assertEqual(tf.source(exported), tf.source(self.root))
        app = exported / 'app'
        cmd = [sys.executable, exported / 'scripts/testflight_source.py', app]
        app.write_text(self.stamp)
        subprocess.run(cmd, check=True, capture_output=True)
        app.write_text('stale')
        run = subprocess.run(cmd, capture_output=True, text=True)
        self.assertNotEqual(run.returncode, 0)
        self.assertIn('Stale iOS executable', run.stderr)

    def test_docs_recipes_build_output_and_unrelated_sibling_edits_do_not_revoke(self):
        (self.root / 'changelog').mkdir()
        (self.root / 'changelog/recipe.json').touch()
        self.commit(self.root)
        (self.root / 'ios-ext/.build').mkdir()
        (self.root / 'ios-ext/.build/library').touch()
        (self.sibling / 'unrelated').touch()
        tf.verify_upload(self.info)

    def test_later_or_uncommitted_work_never_revokes_a_signed_commit(self):
        for file in (self.root / 'src/lib.rs', self.root / 'assets/icon.svg', self.root / 'Cargo.lock',
                     self.root / 'scripts/testflight_source.py', self.voice):
            with self.subTest(file=file):
                with file.open('a') as f:
                    f.write('\n# next build\n')
                tf.verify_upload(self.info)
                self.commit(self.sibling if file == self.voice else self.root)
                tf.verify_upload(self.info)
        tf.git(self.root, 'checkout', '-qb', 'elsewhere')
        tf.verify_upload(self.info)

    def test_signed_inputs_must_match_the_commit_they_claim(self):
        for file in (self.root / 'src/lib.rs', self.voice):
            with self.subTest(file=file):
                original = file.read_text()
                file.write_text('never committed')
                with patch.object(tf, 'clean'):
                    revision, digest, _ = tf.source(self.root)
                with self.assertRaisesRegex(ValueError, 'does not match committed inputs'):
                    tf.verify_upload(self.signed(revision, digest))
                file.write_text(original)
        with self.assertRaisesRegex(ValueError, 'does not match committed inputs'):
            tf.verify_upload({**self.info, 'JcodeSourceSHA256': None})

    def test_signing_rejects_pending_edits_and_outdated_branches(self):
        (self.root / 'src/lib.rs').write_text('pending')
        with self.assertRaisesRegex(ValueError, 'Uncommitted'):
            tf.source(self.root)
        self.commit(self.root)
        tf.git(self.root, 'checkout', '-qb', 'release', 'HEAD~1')
        with self.assertRaisesRegex(ValueError, 'Stale TestFlight checkout'):
            tf.source(self.root)

    def test_revision_must_be_on_main_locally_or_on_origin(self):
        tf.git(self.root, 'checkout', '-qb', 'side')
        (self.root / 'src/side.rs').touch()
        self.commit(self.root)
        info = self.signed(*tf.source(self.root)[:2])
        with self.assertRaisesRegex(ValueError, 'not on main'):
            tf.verify_upload(info)
        tf.git(self.root, 'update-ref', 'refs/remotes/origin/main', 'side')
        tf.verify_upload(info)
        with self.assertRaisesRegex(ValueError, 'not on main'):
            tf.verify_upload({**info, 'JcodeSourceRevision': '0' * 40})

    def test_never_ships_a_build_without_the_previous_release(self):
        (self.root / 'src/shipped.rs').touch()
        self.commit(self.root)
        self.record(1, tf.git(self.root, 'rev-parse', 'HEAD'))
        with self.assertRaisesRegex(ValueError, 'missing the previous release'):
            tf.verify_upload(self.info)
        self.record(7, self.info['JcodeSourceRevision'])
        with self.assertRaisesRegex(ValueError, 'Record the signed Mobile commit of #1'):
            tf.verify_upload(self.info)


if __name__ == '__main__':
    unittest.main()
