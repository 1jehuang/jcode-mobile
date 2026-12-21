"""Offline tutorial provenance checks. No real receipt, IPA, Git archive or build."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

if __package__:
    from . import common, previews, tutorial_build
else:
    import common, previews, tutorial_build


BUILD = 'build-1796813801'


class PublicProof(unittest.TestCase):
    def test_shipped_sibling_and_lock_are_not_the_gallery_defaults(self):
        with patch('subprocess.run', side_effect=AssertionError('not offline')):
            gallery = previews.sources()[BUILD]
            pin = tutorial_build.source(BUILD)
        self.assertEqual(set(pin), set(gallery) | {'build', 'sdk_revision', 'ipa_sha256', 'profile', 'renderer'})
        self.assertEqual((pin['build'], pin['profile'], pin['renderer']),
                         (BUILD, 'release', 'gpui-phone-preview-linux'))
        for field in ('revision', 'gpui_revision'):
            self.assertEqual(pin[field], gallery[field])
        self.assertEqual(pin['sdk_revision'], gallery['jcode_revision'])
        self.assertEqual(pin['jcode_revision'], '0f1c1cf5421539ef4fef52f4aab510d6cf594c06')
        self.assertEqual(pin['lock_sha256'], '322f0179ee0a7769f07fc5520697214c4898fac1d581d9a918f2c9a059c522cc')
        self.assertNotEqual(pin['lock_sha256'], gallery['lock_sha256'])
        pin.clear()
        self.assertEqual(tutorial_build.source(BUILD)['build'], BUILD)
        for invalid in ('build-1796452647', '1796813801', '../' + BUILD):
            with self.assertRaises(ValueError):
                tutorial_build.source(invalid)


class TutorialBuild(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.bins, self.release = root / 'bins', root / 'private'
        self.release.mkdir()
        self.archive = self.release / 'JcodeMobile.ipa'
        self.archive.write_bytes(b'signed')
        self.pin = tutorial_build.source(BUILD) | {
            'ipa_sha256': common.sha256(self.archive), 'lock_sha256': hashlib.sha256(b'locked').hexdigest()}
        self.frozen = self.pin.copy()
        self.enterContext(patch.object(tutorial_build, '_PIN', self.pin))
        self.enterContext(patch.object(previews, 'ROOT', root))
        self.host = self.enterContext(patch('subprocess.run', side_effect=self.hosted))
        self.enterContext(patch.object(previews, '_archive', self.extract))
        self.ledger = root / 'docs/TESTFLIGHT.md'
        self.ledger.parent.mkdir()
        build_id = '12345678-0000-0000-0000-123456789abc'
        self.ledger.write_text(
            f'## Build {BUILD[6:]}, test\n'
            f'- Apple confirmed external `IN_BETA_TESTING` at 11:00 UTC for build ID `{build_id}`. '
            'Exact build membership in Public Beta, enabled public link and release notes were verified.\n'
            f"- Mobile source `{self.pin['revision']}`. Signed IPA SHA-256 `{self.pin['ipa_sha256']}`.\n")
        self.ipa = {'bundles': {'sh.jcode.mobile.rust': BUILD[6:]}, 'sha256': self.pin['ipa_sha256'],
                    'source': [self.pin['revision'], self.pin['jcode_revision']],
                    'crc': 'pass', 'rcodesign_verify': 'pass', 'profiles': ['private']}
        self.data = {'build_number': BUILD[6:], 'build_id': build_id, 'processing': 'VALID', 'expired': False,
                     'external': 'IN_BETA_TESTING', 'public_group_membership': True, 'ipa': self.ipa,
                     'notes': 'private'}
        self.receipt = self.release / 'availability.json'
        self.receipt.write_text(json.dumps(self.data))
        self.args = BUILD, self.bins, root / 'jcode', self.release

    def extract(self, repo, revision, dest, *paths):
        dest.mkdir()
        if dest.name == 'jcode':
            self.assertEqual((repo, revision), (self.args[2], self.pin['jcode_revision']))
            self.assertIn('crates', paths)
            return
        self.assertEqual((repo, revision, paths), (previews.ROOT, self.pin['revision'], ()))
        gpui = self.frozen['gpui_revision']
        (dest / 'Cargo.toml').write_text(f'[workspace.dependencies]\ngpui.rev="{gpui}"\ngpui_platform.rev="{gpui}"\n'
                                         '[dependencies]\njcode-voice.path="../jcode/crates/jcode-voice"')
        core = dest / 'crates/jcode-mobile-core'
        core.mkdir(parents=True)
        (core / 'Cargo.toml').write_text(f'[dependencies]\njcode-sdk.rev="{self.frozen["sdk_revision"]}"')
        (dest / 'Cargo.lock').write_bytes(b'locked')

    def hosted(self, command, *, cwd, check):
        self.assertTrue(check)
        self.assertEqual(command, ['justrust', 'build', '--remote', '--locked', '--release', '--bin', 'jcode-mobile'])
        self.assertTrue((cwd.parent / 'jcode').is_dir())
        binary = cwd / 'target/release/jcode-mobile'
        binary.parent.mkdir(parents=True)
        binary.write_bytes(b'\x7fELFpreview')
        binary.chmod(0o700)

    def test_one_public_section_must_match_both_source_and_signed_digest(self):
        text = self.ledger.read_text()
        for invalid in (text + text, text.replace(', test', '-draft'), text.replace('- Mobile', 'not - Mobile'),
                        text.replace('external', 'internal'), text.replace('Public Beta', 'other'),
                        text.replace('Mobile source', '\n## Build 12\n- Mobile source'),
                        text.replace(self.pin['revision'], '0' * 40), text.replace(self.pin['ipa_sha256'], '0' * 64)):
            self.ledger.write_text(invalid)
            with self.assertRaisesRegex(ValueError, 'Public Beta'):
                tutorial_build.source(BUILD)

    def test_private_mismatch_fails_before_build_without_leaking_data(self):
        for change in ({'build_id': 'wrong'}, {'build_number': '3'}, {'processing': 'FAILED'}, {'expired': True},
                       {'external': 'other'}, {'public_group_membership': 1}, {'ipa': None},
                       {'ipa': self.ipa | {'source': [self.pin['revision'], self.pin['sdk_revision']]}},
                       {'ipa': self.ipa | {'sha256': '0' * 64}}, {'ipa': self.ipa | {'crc': 'fail'}},
                       {'ipa': self.ipa | {'rcodesign_verify': 'fail'}}, {'ipa': self.ipa | {'bundles': {}}}):
            self.receipt.write_text(json.dumps(self.data | change))
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, 'signed IPA') as err:
                tutorial_build.prepare(*self.args)
            self.assertNotIn('private', str(err.exception))
        self.receipt.unlink()
        with self.assertRaisesRegex(ValueError, 'signed IPA') as err:
            tutorial_build.prepare(*self.args)
        self.assertNotIn('private', str(err.exception))
        self.host.assert_not_called()
        self.assertFalse(self.bins.exists())

    def test_only_release_proof_survives_and_ipa_is_rechecked_on_cache_hit(self):
        with self.assertRaisesRegex(ValueError, 'separate private'):
            tutorial_build.prepare(BUILD, self.release / 'bins', self.args[2], self.release)
        tutorial_build.prepare(*self.args)
        tutorial_build.prepare(*self.args)
        self.archive.write_bytes(b'other')
        with self.assertRaisesRegex(ValueError, 'signed IPA'):
            tutorial_build.prepare(*self.args)
        self.receipt.unlink()
        binary, proof = tutorial_build.verified(BUILD, self.bins)
        self.assertEqual(proof, self.pin | {'sha256': common.sha256(binary)})
        self.assertEqual(json.loads((binary.parent / 'receipt.json').read_bytes()), proof)
        self.host.assert_called_once()

    def test_dependency_changes_before_or_during_build_never_publish(self):
        for field in ('gpui_revision', 'sdk_revision', 'lock_sha256'):
            with self.subTest(field=field), patch.dict(self.pin, {field: '0' * len(self.pin[field])}):
                with self.assertRaisesRegex(ValueError, 'dependencies'):
                    tutorial_build.prepare(*self.args)
        self.host.assert_not_called()
        self.host.side_effect = lambda *a, cwd, **kw: (cwd / 'Cargo.lock').write_text('modified')
        with self.assertRaisesRegex(ValueError, 'Cargo.lock'):
            tutorial_build.prepare(*self.args)
        self.assertFalse((self.bins / BUILD).exists())

    def test_rejects_gallery_debug_stale_changed_and_symlinked_artifacts(self):
        tutorial_build.prepare(*self.args)
        binary, proof = tutorial_build.verified(BUILD, self.bins)
        receipt = binary.parent / 'receipt.json'
        for data in ({'source': self.pin, 'files': {binary.name: proof['sha256']}}, proof | {'profile': 'debug'},
                     proof | {'jcode_revision': proof['sdk_revision']}, proof | {'extra': 'private'}):
            receipt.write_text(json.dumps(data))
            with self.assertRaisesRegex(ValueError, 'release receipt'):
                tutorial_build.prepare(*self.args)
        receipt.write_text(json.dumps(proof))
        original = binary.rename(self.bins / 'other')
        binary.symlink_to(original)
        with self.assertRaisesRegex(ValueError, 'regular executable'):
            tutorial_build.verified(BUILD, self.bins)
        binary.unlink()
        original.rename(binary)
        binary.write_bytes(b'\x7fELFchanged')
        with self.assertRaisesRegex(ValueError, 'release receipt'):
            tutorial_build.verified(BUILD, self.bins)
        self.host.assert_called_once()


if __name__ == '__main__':
    unittest.main()
