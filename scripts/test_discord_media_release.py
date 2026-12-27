"""Offline end-to-end tests: recipe coverage, packaging, staging and Discord wire format."""
import base64
import contextlib
from email.parser import BytesParser
from email.policy import default
from functools import lru_cache
import hashlib
import io
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from urllib.parse import unquote

from PIL import Image

import discord_media as media
import discord_visuals as visuals
import post_discord_release as discord
import testflight_release as tf
import testflight_watch as watch
from test_discord_gallery_release import CARD
from test_testflight_release import BUILD, BUILD_ID, FakeASC, MEMBERS, NOTES, PUBLIC_LINK, WEBHOOK
from test_testflight_watch_release import feed


REASON = 'The preview can’t show native iPhone scrolling.'
CHANGES = ['More room for tabs.', 'Scrolling feels smoother.']
FFMPEG = shutil.which('ffmpeg')


@lru_cache(maxsize=16)
def mp4(*, frames=24, rate=24, size='96x64', audio=False, bframes=0, options=()):
    if not FFMPEG:
        raise unittest.SkipTest('Local ffmpeg needed for synthetic MP4 fixtures')
    with tempfile.TemporaryDirectory() as directory:
        output = Path(directory) / 'clip.mp4'
        sound = ['-f', 'lavfi', '-i', 'sine=duration=1', '-c:a', 'aac'] if audio else ['-an']
        subprocess.run([FFMPEG, '-nostdin', '-loglevel', 'error', '-f', 'lavfi', '-i',
                        f'testsrc2=size={size}:rate={rate}', *sound, '-frames:v', str(frames),
                        '-map_metadata', '-1', '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-bf', str(bframes),
                        '-bsf:v', 'filter_units=remove_types=6', '-fflags', '+bitexact',
                        '-movflags', '+faststart', *options, output], check=True, timeout=30)
        return output.read_bytes()


def png(color='red'):
    data = io.BytesIO()
    Image.new('RGB', (6, 4), color).save(data, 'PNG')
    return data.getvalue()


def card(slug='header', color='red'):
    data = png(color)
    return dict(CARD, slug=slug, sha256=hashlib.sha256(data).hexdigest(), png=base64.b64encode(data).decode())


def clip(data=None):
    data = mp4() if data is None else data
    return dict(CARD, slug='motion', title='Tab animation', description='The tab slides into view.',
                sha256=hashlib.sha256(data).hexdigest(), mp4=base64.b64encode(data).decode())


def bundle():
    return {'schema': 1, 'build_number': BUILD, 'ipa_sha256': 'b' * 64, 'notes': 'More room for tabs.\nNew menu.',
            'reviewed': True, 'cards': [card(), card('menu', 'blue')]}


class ReviewTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))

    def test_all_items_accounted_for_in_notes_order(self):
        items = [{'text': 'Zoom a reply.', 'scenes': ['zoom', 'pan']},
                 {'text': 'Tap to fit.', 'scenes': ['zoom']},
                 {'text': 'Faster sync.', 'text_only': 'Timing has no visual difference.',
                  'no_visual': 'A still cannot show elapsed time.'}]
        self.assertEqual(visuals.coverage(items, {'pan', 'zoom'}),
                         ('Zoom a reply.\nTap to fit.\nFaster sync.', ['zoom', 'pan']))
        for missing in [{'text': 'An uncovered change.'}, {'text': 'Header.', 'scenes': []},
                        {'text': 'Header.', 'scenes': ['missing']}, {'text': 'Skipped.', 'text_only': ''},
                        {'text': '@everyone', 'scenes': ['pan']}, {'text': 'Private /home/name', 'scenes': ['pan']}]:
            with self.subTest(item=missing), self.assertRaises(ValueError):
                visuals.coverage([*items, missing], {'zoom', 'pan'})
        with self.assertRaisesRegex(ValueError, 'Unassigned'):
            visuals.coverage(items, {'pan', 'zoom', 'extra'})

    def test_public_reason_is_required_plain_and_bounded_in_utf16(self):
        change = dict(text=CHANGES[1], text_only='Requires a physical device.')
        for reason in ('12345678', 'abcde ' * 11 + 'abcd📱'):
            self.assertEqual(visuals.coverage([dict(change, no_visual=reason)], set()), (CHANGES[1], []))
        for fields in [{}, *[dict(no_visual=value) for value in (
                None, 12345678, '', 'Too few', 'abcde ' * 11 + 'abcde📱', 'Hidden\nsecond line',
                '**Bold text**', '@everyone', 'Private /home/name', 'https://example.org')]]:
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                visuals.coverage([dict(change, **fields)], set())
        with self.assertRaises(ValueError):
            visuals.coverage([dict(text=CHANGES[0], scenes=['header'], no_visual=REASON)], {'header'})

    def test_reviewed_mixed_bundle_keeps_reasons_separate_from_notes(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(visuals.previews, 'INTERNAL_SCENES', root))
        (root / 'sources.json').write_text('{}')
        pins = {BUILD_ID: {'ipa_sha256': 'b' * 64}}
        self.enterContext(patch.object(visuals.previews, 'internal_sources', return_value=pins))
        recipe = root / BUILD_ID / 'header.json'
        recipe.parent.mkdir()
        recipe.write_text('{}')
        self.enterContext(patch.object(visuals.render, 'recipes', return_value=[(recipe, {})]))
        self.enterContext(patch.object(visuals, 'checked_pair', return_value=root))
        meta = card()
        image = base64.b64decode(meta.pop('png'))
        self.enterContext(patch.object(visuals, 'compose', return_value=[(meta, image)]))
        items = [dict(text=CHANGES[0], scenes=['header']),
                 dict(text=CHANGES[1], text_only='Requires a physical device.', no_visual=REASON)]
        (root / f'{BUILD_ID}.json').write_text(json.dumps(items))
        args = ['--build', BUILD, '--captures', str(root), '--review', str(root / 'review')]
        output = root / 'bundle.json'
        visuals.main(args)
        visuals.main([*args, '--reviewed', '--output', str(output)])
        preview = (root / 'review' / 'discord-notes.txt').read_text()
        self.assertIn(f'{CHANGES[1]} *No visual: {REASON}*', preview.splitlines()[-1])
        reviewed = json.loads(output.read_text())
        self.assertEqual(reviewed['notes'], '\n'.join(CHANGES))
        self.assertEqual(reviewed['no_visual'], {'2': REASON})
        self.assertNotIn(items[1]['text_only'], output.read_text())

    def test_wholly_text_only_build_must_explain_every_item_and_cannot_package(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(visuals.previews, 'INTERNAL_SCENES', root))
        self.enterContext(contextlib.redirect_stderr(io.StringIO()))
        plan = root / f'{BUILD_ID}.json'
        plan.write_text(json.dumps([dict(text='Faster sync.', text_only='Timing has no visual difference.',
                                              no_visual='A still cannot show elapsed time.')]))
        visuals.main(['--validate'])
        with self.assertRaises(SystemExit):
            visuals.main(['--build', BUILD, '--review', str(root / 'cards'), '--captures', str(root)])
        self.assertFalse((root / 'cards').exists())
        for invalid in (dict(text='No reason.'), dict(text='Missing comparison.', scenes=['menu'])):
            plan.write_text(json.dumps([invalid]))
            with self.assertRaises(SystemExit):
                visuals.main(['--validate'])

    def test_checked_pair_requires_exact_unpublished_build_and_unchanged_recipe_and_images(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        recipe = root / BUILD_ID / 'menu.json'
        recipe.parent.mkdir()
        scene = dict(before='build-100', after=BUILD_ID, title='Menu', caption='Use the new menu.',
                     alt_before='Old menu', alt_after='New menu', crop=[0, 0, 120, 80])
        recipe.write_text(json.dumps(scene))
        pins = {scene[s]: {key: digit * 40 for key in ('revision', 'gpui_revision', 'jcode_revision')}
                for s, digit in [('before', 'a'), ('after', 'b')]}

        def capture(data, side):
            color = 'blue' if side == 'before' else 'red'
            return Image.new('RGB', (120, 80), color), dict(pins[data[side]], sha256=hashlib.sha256(color.encode()).hexdigest())

        folder = visuals.common.render(recipe, root, 'mobile', capture)
        self.assertEqual(visuals.checked_pair(root, recipe, scene, pins), folder)
        for path in (recipe, folder / 'before.webp', folder / 'after.webp'):
            original = path.read_bytes()
            path.write_bytes(original + b' ')
            with self.assertRaises(ValueError):
                visuals.checked_pair(root, recipe, scene, pins)
            path.write_bytes(original)
        proof = folder / 'comparison.json'
        data = json.loads(proof.read_bytes())
        proof.write_text(json.dumps(dict(data, published_at='2026-12-19T01:00:00Z')))
        with self.assertRaises(ValueError):
            visuals.checked_pair(root, recipe, scene, pins)

    def test_review_required_and_changed_card_or_copy_stops_packaging(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        record = bundle()
        pairs = []
        for c in record['cards']:
            meta = c.copy()
            pairs.append((meta, base64.b64decode(meta.pop('png'))))
        args = (BUILD_ID, record['ipa_sha256'], record['notes'], pairs, root / 'review')
        output = root / 'bundle.json'
        visuals.package(*args, None)
        self.assertFalse(output.exists())
        visuals.package(*args, output)
        self.assertEqual(json.loads(output.read_text()), dict(record, public_discord_ui=True))
        # A different audience or a different signed artifact needs a fresh preview.
        with self.assertRaisesRegex(ValueError, 'Review files changed'):
            visuals.package(*args, root / 'bad', internal_only=True)
        with self.assertRaisesRegex(ValueError, 'Review files changed'):
            visuals.package(BUILD_ID, 'a' * 64, *args[2:], root / 'bad')
        restricted = (*args[:-1], root / 'restricted')
        visuals.package(*restricted, None, internal_only=True)
        visuals.package(*restricted, root / 'private', internal_only=True)
        self.assertEqual(json.loads((root / 'private').read_text()), record)
        self.assertEqual(output.stat().st_mode & 0o077, 0)
        for file in (args[-1] / 'notes.txt', args[-1] / 'embeds.json', next(args[-1].glob('*.png'))):
            before = file.read_bytes()
            file.write_bytes(b'altered')
            with self.assertRaises(ValueError):
                visuals.package(*args, root / 'bad')
            file.write_bytes(before)
            self.assertFalse((root / 'bad').exists())

    def test_invalid_bundle_or_png_rejected_before_staging(self):
        for field, value in [('build_number', '103'), ('ipa_sha256', 'x'), ('notes', ''), ('reviewed', False),
                             ('public_discord_ui', 1), ('public_discord_ui', 'true'),
                             ('cards', []), ('cards', [card()] * 11), ('cards', [dict(card(), sha256='1' * 64)]),
                             ('cards', [dict(card(), url='https://other.example')]), ('cards', [card('bad\nname')])]:
            with self.subTest(field=field), self.assertRaises(ValueError):
                media.unpack({**bundle(), field: value}, BUILD)
        for data in (b'not an image', png() + b'extra', png()[:-1], png()[:34] + b'X' + png()[35:]):
            with self.assertRaises(ValueError):
                media.check_png(data)

    def test_mixed_review_binds_original_mp4_and_video_copy(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        record = dict(bundle(), schema=2, cards=[clip(), card()])
        pairs = []
        for c in record['cards']:
            meta = c.copy()
            pairs.append((meta, base64.b64decode(meta.pop('mp4' if 'mp4' in c else 'png'))))
        review = root / 'review'
        args = (BUILD_ID, record['ipa_sha256'], record['notes'], pairs, review)
        visuals.package(*args, None)
        movie, = review.glob('*.mp4')
        self.assertEqual(movie.read_bytes(), mp4())
        self.assertEqual(json.loads((review / 'videos.json').read_text()), media.unpack(record, BUILD)['videos'])
        for path in (movie, review / 'videos.json'):
            saved = path.read_bytes()
            path.write_bytes(saved + b' ')
            with self.assertRaisesRegex(ValueError, 'Review files changed'):
                visuals.package(*args, root / 'bad')
            path.write_bytes(saved)
        output = root / 'bundle.json'
        visuals.package(*args, output)
        self.assertEqual(dict(record, public_discord_ui=True), json.loads(output.read_bytes()))

    def test_native_clip_reserves_a_slot_and_never_enters_png_composition(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        pins = {'build-100': {'revision': 'a'*40}, BUILD_ID: {'revision': 'b'*40}}
        still = root / 'still'
        still.mkdir()
        (still / 'comparison.json').write_text(json.dumps(dict(before='build-100', after=BUILD_ID)))
        movies = []
        for i in range(11):
            movie = root / f'video-{i}'
            movie.mkdir()
            (movie / 'comparison.json').write_text(json.dumps(dict(video={'sha256': '1'*64})))
            (movie / 'comparison.mp4').write_bytes(b'original')
            movies.append(movie)
        with patch.object(visuals.importlib.util, 'module_from_spec') as module, \
                patch.object(visuals.importlib.util, 'spec_from_file_location'), \
                patch.object(visuals.previews, '_app_version', return_value='1.0'):
            compositor = module.return_value
            compositor.sheets.side_effect = lambda folders: [({'slug': folders[0].name}, [])]
            compositor.cards.return_value = [({'slug': 'still'}, b'png')]
            pairs = visuals.compose(root, [movies[0], still, movies[1]], pins)
            self.assertEqual([data for meta, data in pairs], [b'original', b'png', b'original'])
            compositor.cards.assert_called_once_with([still], releases={k: {'version': '1.0'} for k in pins}, limit=8)
            for folders in [movies, movies[:10] + [still]]:
                with self.assertRaisesRegex(ValueError, 'Too many video'):
                    visuals.compose(root, folders, pins)

    def test_only_faststart_silent_24fps_h264_without_metadata(self):
        self.assertEqual(media.check_mp4(mp4()), (96, 64, 24))
        # Retain compatibility with reviewed clips from the original renderer.
        legacy = mp4(bframes=3)
        self.assertIn(b'ctts', legacy)
        self.assertEqual(media.check_mp4(legacy), (96, 64, 24))
        self.assertEqual(media.check_mp4(mp4(frames=144, size='2304x32')), (2304, 32, 144))
        for args in (dict(frames=23), dict(frames=145), dict(rate=30), dict(size='2306x32'), dict(audio=True),
                     dict(options=('-metadata', 'title=Private')), dict(options=('-bsf:v', 'null')),
                     dict(options=('-movflags', '-faststart')), dict(options=('-pix_fmt', 'yuv444p'))):
            with self.subTest(args=args), self.assertRaises(ValueError):
                media.check_mp4(mp4(**args))

    def test_large_recording_checks_every_chunk_offset(self):
        movie = mp4(frames=72, size='1024x768', options=('-threads', '4', '-crf', '12', '-preset', 'fast'))
        self.assertGreater(len(movie), 1024 * 1024)
        self.assertEqual(media.check_mp4(movie), (1024, 768, 72))
        # Muxers vary in when they split the payload. Corrupt the last offset.
        table = movie.index(b'stco')
        count = struct.unpack_from('>I', movie, table + 8)[0]
        last = table + 12 + 4 * count - 1
        broken = movie[:last] + bytes([movie[last] ^ 1]) + movie[last + 1:]
        with self.assertRaises(ValueError):
            media.check_mp4(broken)

    def test_exact_chunk_boundaries_and_runs(self):
        # Three chunks of 2, 2, 1 samples. The first two use one stsc run.
        sizes = [100, 150, 125, 200, 90]
        mapping = struct.pack('>8I', 0, 2, 1, 2, 1, 3, 1, 1)

        def check(starts, runs=mapping):
            offsets = struct.pack(f'>{2 + len(starts)}I', 0, len(starts), *starts)
            media._check_chunks({b'stco': offsets, b'stsc': runs}, 50, sizes)

        check([50, 300, 625])
        for starts in ([49, 300, 625], [50, 301, 625], [50, 300, 300], [50, 625, 300],
                       [50, 300, 715], [50, 150, 625], [], [50]*6):
            with self.subTest(starts=starts), self.assertRaises(ValueError):
                check(starts)
        with self.assertRaises(ValueError):
            check([50, 300, 625], mapping[:-1] + b'\x02')

    def test_mp4_rejects_malformed_tables_external_references_and_extra_bytes(self):
        data = mp4()
        duration = data.index(b'mdhd') + 20
        tick = struct.unpack_from('>I', data, data.index(b'stts') + 16)[0]
        too_long = data[:duration] + struct.pack('>I', 25 * tick) + data[duration+4:]
        for bad in (png(), data[:-1], data + b'extra', data + bytes(media.MAX_FILE), too_long,
                    data.replace(b'vide', b'soun'), data.replace(b'avcC', b'hvcC'),
                    data.replace(b'url \0\0\0\x01', b'url \0\0\0\0'),
                    data.replace(b'VideoHandler', b'Private Name'),
                    data.replace(b'stco' + bytes(4), b'stco' + bytes(3) + b'\x01'),
                    data.replace(b'stts' + bytes(4), b'stts' + b'\xff' * 4)):
            with self.subTest(length=len(bad)), self.assertRaises(ValueError):
                media.check_mp4(bad)

    def test_video_schema_requires_exactly_one_checked_file_per_unique_card(self):
        video = clip()
        staged = dict(bundle(), schema=2, cards=[video, card()])
        actual = media.unpack(staged, BUILD)
        name = f"mobile-{BUILD}-motion-{video['sha256'][:16]}.mp4"
        self.assertEqual(actual['videos'], [{'filename': name, 'description': video['description']}])
        self.assertEqual(actual['files'][0], (name, mp4()))
        self.assertEqual(len(actual['embeds']), 1)
        self.assertNotIn('videos', media.unpack(bundle(), BUILD))
        for bad in (dict(schema=1), dict(schema=3), dict(cards=[card()]), dict(cards=[clip(png())]),
                    dict(cards=[dict(video, png=card()['png'])]), dict(cards=[dict(video, mp4='!')]),
                    dict(cards=[dict(video, sha256='0' * 64)]), dict(cards=[dict(video, title='@everyone')]),
                    dict(cards=[video, card('motion')]), dict(cards=[dict(video, url='https://example.org')])):
            with self.subTest(fields=bad.keys()), self.assertRaises(ValueError):
                media.unpack({**staged, **bad}, BUILD)

    def test_no_uploads_or_reads_of_arbitrary_files_from_staging_payload(self):
        stdin = io.StringIO(json.dumps(dict(bundle(), path='/home/other/photo.png')))
        with patch('sys.stdin', stdin), patch.object(tf, 'delegate') as send, contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(watch.main(['--prepare-visuals', BUILD, '--execute']), 1)
        send.assert_not_called()

    def test_github_announcement_only_uses_an_exact_build_tag(self):
        for tag in (BUILD_ID, 'v0.9.0', 'build-102-rc', 'build-101'):
            item = {'tag_name': tag, 'id': 8, 'published_at': '2026-12-01', 'body': 'Better tabs.',
                    'html_url': 'https://github.com/owner/project/releases/tag/' + tag}
            pending = dict(item, body=discord.pending_marker(tag))
            with (self.subTest(tag=tag), patch('discord_gallery.catalog', return_value={'mobile': {BUILD_ID: [CARD]}}),
                  patch.object(discord, 'github_request', side_effect=[item, {}, pending, {}]),
                  patch.object(discord, 'post_to_discord', return_value='123') as post):
                discord.announce('owner/project', tag, 'token', WEBHOOK, True)
                self.assertEqual(post.call_args.kwargs, media.public_media(BUILD) if tag == BUILD_ID else {})


def parse_request(request):
    if request.get_header('Content-type') == 'application/json':
        return json.loads(request.data), []
    header = f"Content-Type: {request.get_header('Content-type')}\r\n\r\n".encode()
    parts = list(BytesParser(policy=default).parsebytes(header + request.data).iter_parts())
    params = json.loads(parts[0].get_payload(decode=True))
    files = []
    for i, part in enumerate(parts[1:]):
        mime = 'video/mp4' if part.get_filename().endswith('.mp4') else 'image/png'
        if (part.get_param('name', header='content-disposition') != f'files[{i}]'
                or part.get_content_type() != mime):
            raise ValueError('Incorrect Discord file part')
        files.append((part.get_filename(), part.get_payload(decode=True)))
    return params, files


class DeliveryTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.enterContext(contextlib.redirect_stderr(io.StringIO()))
        self.enterContext(patch.dict('os.environ', {}, clear=True))
        self.asc = FakeASC()
        self.page = feed(BUILD)
        self.asc.responses[unquote(watch.FEED)] = (200, self.page)
        self.catalog = self.enterContext(patch('discord_gallery.catalog', return_value={}))
        self.calls = []
        self.message = {'id': '1234', 'webhook_id': WEBHOOK.split('/')[5]}
        self.transport = self.enterContext(patch.object(discord.urllib.request, 'urlopen', side_effect=self.request))
        watch.enable(self.root, self.asc, WEBHOOK, True, include_current=BUILD)
        self.receipt = self.root / f'{BUILD_ID}.json'

    def request(self, request, timeout):
        method = request.get_method()
        if method in ('PATCH', 'GET'):
            self.assertEqual(request.full_url, WEBHOOK + '/messages/1234')
        else:
            self.assertEqual(request.full_url, WEBHOOK + '?wait=true')
        if method != 'GET':
            payload, files = parse_request(request)
            self.assertEqual(payload['allowed_mentions'], {'parse': []})
            self.calls.append((method, payload, files))
            self.message.update(payload)
        return io.BytesIO(json.dumps(self.message).encode())

    def poll(self, status=0):
        self.assertEqual(watch.poll(self.root, self.asc, WEBHOOK, True), status)

    def public(self):
        self.page['included'][0]['attributes']['externalBuildState'] = 'IN_BETA_TESTING'

    def publish_cards(self):
        self.catalog.return_value = {'mobile': {BUILD_ID: [CARD, dict(CARD, slug='menu')]}}

    def test_internal_first_post_contains_every_pair_and_no_link(self):
        self.publish_cards()  # Must never use a public fixture for an internal-only announcement.
        staged = bundle()
        with patch('sys.stdin', io.StringIO(json.dumps(staged))):
            self.assertEqual(watch.main(['--prepare-visuals', BUILD, '--state-dir', str(self.root), '--execute']), 0)
        self.assertEqual((self.root / f'{BUILD_ID}.notes').stat().st_mode & 0o077, 0)
        self.poll()
        self.poll()
        self.assertEqual(len(self.calls), 1)
        method, payload, files = self.calls[0]
        self.assertEqual(method, 'POST')
        self.assertNotIn('https:', json.dumps(payload))
        self.assertIn('Internal testers only', payload['content'])
        self.assertNotIn('No visual:', payload['content'])
        self.assertEqual(len(files), 2)
        self.assertEqual(payload['embeds'], media.unpack(staged, BUILD)['embeds'])
        for i, (name, data) in enumerate(files):
            self.assertEqual(payload['embeds'][i]['image']['url'], 'attachment://' + name)
            self.assertEqual(payload['attachments'][i]['id'], i)
            self.assertEqual(payload['attachments'][i]['filename'], name)
            self.assertEqual(data, base64.b64decode(staged['cards'][i]['png']))
        self.assertNotIn('png', self.receipt.read_text())
        self.assertEqual(json.loads(self.receipt.read_text())['visual_count'], 2)
        legacy = hashlib.sha256(json.dumps(payload['embeds'], sort_keys=True).encode()).hexdigest()
        self.assertEqual(json.loads(self.receipt.read_text())['visuals_sha256'], legacy)
        self.catalog.assert_not_called()

    def test_legacy_mixed_post_uses_native_video_then_clears_it_on_promotion(self):
        staged = dict(bundle(), schema=2, cards=[card(), clip(), card('menu', 'blue')])
        expected = media.unpack(staged, BUILD)
        with contextlib.redirect_stdout(io.StringIO()) as preview:
            watch.prepare(self.root, BUILD, bundle=staged)
        self.assertIn(expected['videos'][0]['filename'], preview.getvalue())
        self.assertIn(clip()['description'], preview.getvalue())
        self.transport.assert_not_called()
        with patch('sys.stdin', io.StringIO(json.dumps(staged))):
            self.assertEqual(watch.main(['--prepare-visuals', BUILD, '--state-dir', str(self.root), '--execute']), 0)
        self.poll()
        self.poll()
        method, payload, files = self.calls[0]
        self.assertEqual(method, 'POST')
        self.assertEqual(files, expected['files'])
        self.assertEqual(files[1][1], mp4())
        self.assertEqual(payload['embeds'], expected['embeds'])
        self.assertNotIn('.mp4', json.dumps(payload['embeds']))
        self.assertEqual(payload['attachments'], [
            {'id': i, 'filename': name, 'description': staged['cards'][i]['description']}
            for i, (name, _) in enumerate(files)])
        self.assertEqual(json.loads(self.receipt.read_text())['visual_count'], 3)
        self.assertNotIn('mp4', self.receipt.read_text())
        self.public()
        self.publish_cards()
        self.poll()
        self.assertEqual([c[0] for c in self.calls], ['POST', 'PATCH'])
        self.assertEqual(self.message['attachments'], [])
        self.assertEqual(self.calls[-1][2], [])
        self.assertNotIn('.mp4', json.dumps(self.message))
        self.assertIn(PUBLIC_LINK, self.message['content'])
        self.assertEqual(json.loads(self.receipt.read_text())['visual_count'], 2)

    def stage_ui(self, *cards):
        staged = dict(bundle(), schema=2 if any('mp4' in c for c in cards) else 1,
                      public_discord_ui=True, cards=list(cards))
        watch.prepare(self.root, BUILD, bundle=staged, execute=True)
        return media.unpack(staged, BUILD, public_ui_only=True)

    def check_reason_promotion(self, apple_changes, *, matches):
        plain = '**What changed**\n- ' + '\n- '.join(CHANGES)
        staged = dict(bundle(), cards=[card()], public_discord_ui=True,
                      notes=plain + '\n\n**Performance**\n- Sync takes less time.',
                      no_visual={'2': REASON})
        apple = self.asc.responses[NOTES][1]['data'][1]['attributes']
        raw = '**What changed**\n- ' + '\n- '.join(apple_changes)
        apple['whatsNew'] = '\n' + raw + '  '
        watch.prepare(self.root, BUILD, bundle=staged, execute=True)
        self.poll()
        self.poll()
        self.assertEqual([c[0] for c in self.calls], ['POST'])
        _, post, files = self.calls[0]
        self.assertEqual(len(files), 1)
        annotated = plain + f' *No visual: {REASON}*'
        self.assertIn(annotated + '\n', post['content'])
        self.assertEqual(post['content'].count('No visual:'), 1)
        self.public()
        self.assertEqual(tf.load_release(BUILD, self.asc)['notes'], raw)
        self.poll()
        self.poll()
        self.assertEqual([c[0] for c in self.calls], ['POST', 'PATCH'])
        public = self.calls[1][1]['content']
        self.assertIn(PUBLIC_LINK, public)
        self.assertIn((annotated if matches else raw) + '\n', public)
        self.assertEqual(public.count('No visual:'), int(matches))
        self.assertNotIn('**Performance**', public)
        self.assertEqual(self.message['attachments'], post['attachments'])
        self.assertEqual(self.message['embeds'], post['embeds'])
        self.assertEqual(apple['whatsNew'], '\n' + raw + '  ')

    def test_public_reason_survives_matching_apple_copy_without_performance(self):
        self.check_reason_promotion(CHANGES, matches=True)

    def test_public_reason_never_follows_reordered_apple_copy(self):
        self.check_reason_promotion(CHANGES[::-1], matches=False)

    def test_keep_mixed_files_on_public_promotion_even_with_gallery_and_lost_receipt(self):
        original = self.stage_ui(card(), clip(), card('menu', 'blue'))
        self.poll()
        self.public()
        self.publish_cards()
        # Discord returns signed CDN URLs, not attachment://, and omits embedded PNGs.
        for embed in self.message['embeds']:
            name = embed['image']['url'].removeprefix('attachment://')
            embed['image']['url'] = f'https://cdn.discordapp.com/attachments/1/2/{name}?ex=123'
        self.message['attachments'] = [dict(original['videos'][0], id='987', content_type='video/mp4')]
        with patch.object(tf, 'save_state', wraps=tf.save_state) as save:
            def interrupted(path, data, **kwargs):
                if kwargs.get('replace'):
                    raise OSError('response received, receipt lost')
                raise FileExistsError
            save.side_effect = interrupted
            self.poll(1)
        self.assertEqual(json.loads(self.receipt.read_text())['audience'], 'internal')
        self.poll()
        self.poll()
        self.assertEqual([c[0] for c in self.calls], ['POST', 'PATCH'])
        self.assertEqual(set(self.calls[1][1]), {'content', 'allowed_mentions'})
        self.assertEqual(self.calls[1][2], [])
        self.assertIn('Faster chat', self.message['content'])
        self.assertNotIn('More room', self.message['content'])
        self.assertIn(PUBLIC_LINK, self.message['content'])
        self.assertTrue(media.matches(self.message, original['embeds'], original['videos']))
        saved = json.loads(self.receipt.read_text())
        self.assertEqual((saved['message_id'], saved['native_ui'], saved['visual_count']), ('1234', True, 3))
        self.assertEqual(saved['visuals_sha256'], media.fingerprint(original))
        self.catalog.assert_not_called()

    def test_public_first_and_late_gallery_do_not_downgrade_native_video(self):
        self.public()
        approved = self.stage_ui(clip())
        self.poll()
        self.assertEqual(self.calls[0][2], approved['files'])
        self.assertIn(PUBLIC_LINK, self.message['content'])
        self.publish_cards()
        self.poll()
        (self.root / f'{BUILD_ID}.notes').unlink()
        self.poll()
        self.assertEqual(len(self.calls), 1)
        self.assertTrue(media.matches(self.message, [], approved['videos']))

    def test_restore_public_text_post_in_place_even_with_different_apple_copy(self):
        self.public()
        self.poll()
        before = self.message['content']
        approved = self.stage_ui(clip(), card())
        self.asc.responses[MEMBERS][1]['data'] = []
        self.poll()
        self.assertEqual(len(self.calls), 1)
        self.asc.responses[MEMBERS][1]['data'] = [{'id': BUILD_ID}]
        self.poll()
        self.poll()
        self.assertEqual([c[0] for c in self.calls], ['POST', 'PATCH'])
        self.assertEqual(self.message['content'], before)
        self.assertNotIn('content', self.calls[-1][1])
        self.assertEqual(self.calls[-1][2], approved['files'])
        self.assertTrue(json.loads(self.receipt.read_text())['native_ui'])
        watch.prepare(self.root, BUILD, execute=True)
        self.stage_ui(card())
        self.poll()
        self.assertEqual(len(self.calls), 2)

    def test_explicit_queue_promotes_ui_not_internal_measurements(self):
        approved = self.stage_ui(card('perf-bars'), card('menu'), dict(clip(), slug='perf-race'), clip())
        self.poll()
        self.assertEqual(len(self.calls[0][2]), 4)
        self.public()
        tf.queue_release(BUILD_ID, BUILD, WEBHOOK, self.root)
        self.assertEqual(tf.drain_pending(self.asc, WEBHOOK, True, self.root), 0)
        self.poll()
        self.assertEqual([c[0] for c in self.calls], ['POST', 'PATCH'])
        self.assertEqual(self.calls[-1][2], approved['files'])
        self.assertEqual(len(approved['files']), 2)
        self.assertNotIn('perf-', json.dumps(self.message))
        self.assertIn(PUBLIC_LINK, self.message['content'])

    def test_do_not_promote_wrong_build_unapproved_media_or_changed_message(self):
        approved = self.stage_ui(card())
        self.poll()
        self.public()
        current = self.root / f'{BUILD_ID}.notes'
        original = current.read_bytes()
        with self.assertRaisesRegex(ValueError, 'different signed IPA'):
            watch.prepare(self.root, BUILD, bundle=dict(bundle(), ipa_sha256='0' * 64), execute=True)
        self.assertEqual(current.read_bytes(), original)
        for change in ({'build_number': '103'}, {'reviewed': False}, {'cards': [dict(card(), sha256='a'*64)]}):
            current.write_text(json.dumps(dict(json.loads(original), **change)))
            self.poll(1)
        current.write_bytes(original)
        for changes in ({'content': 'Edited elsewhere'}, {'attachments': [{'filename': 'unrelated.png'}]}):
            with patch.dict(self.message, changes):
                self.poll(1)
        with self.assertRaisesRegex(ValueError, 'reviewed build'):
            tf.deliver(tf.load_release(BUILD, self.asc), 'unchecked', WEBHOOK, self.root, media=approved)
        self.assertEqual(len(self.calls), 1)

    def test_missing_video_after_content_edit_retries_by_replacing_only_on_original_id(self):
        approved = self.stage_ui(clip())
        self.poll()
        self.public()
        old_receipt = self.receipt.read_bytes()
        def lose_clip(request, timeout):
            if request.get_method() == 'PATCH':
                self.message['attachments'] = []
            return self.request(request, timeout)
        self.transport.side_effect = lose_clip
        self.poll(1)
        self.assertEqual(self.receipt.read_bytes(), old_receipt)
        self.transport.side_effect = self.request
        self.poll()
        self.poll()
        self.assertEqual([c[0] for c in self.calls], ['POST', 'PATCH', 'PATCH'])
        self.assertEqual(self.calls[-1][2], approved['files'])
        self.assertEqual(json.loads(self.receipt.read_text())['visual_count'], 1)

    def test_video_only_must_be_acknowledged_and_ambiguous_post_is_not_retried(self):
        staged = dict(bundle(), schema=2, cards=[clip()])
        videos = media.unpack(staged, BUILD)['videos']
        for attachments in ([], videos * 2, [dict(videos[0], filename='other.mp4')],
                            [dict(videos[0], description='Wrong')], [dict(videos[0], content_type='audio/mpeg')]):
            self.assertFalse(media.matches({'embeds': [], 'attachments': attachments}, [], videos))
        watch.prepare(self.root, BUILD, bundle=staged, execute=True)
        self.transport.return_value = io.BytesIO(b'{"id":"1234", "embeds":[], "attachments":[]}')
        self.transport.side_effect = None
        self.poll(1)
        self.poll(1)
        self.transport.assert_called_once()
        self.assertEqual(json.loads(self.receipt.read_text())['state'], 'posting_uncertain')

    def test_public_promotion_must_confirm_clip_removal_before_saving_receipt(self):
        watch.prepare(self.root, BUILD, bundle=dict(bundle(), schema=2, cards=[clip()]), execute=True)
        self.poll()
        original = self.receipt.read_bytes()
        self.public()
        for extra in ({}, {'attachments': self.message['attachments']}):
            response = json.dumps({'id': '1234', 'embeds': [], **extra}).encode()
            with patch.object(discord.urllib.request, 'urlopen', return_value=io.BytesIO(response)) as edit:
                self.poll(1)
                self.assertEqual(edit.call_args.args[0].get_method(), 'PATCH')
                self.assertEqual(self.receipt.read_bytes(), original)
        self.poll()
        self.assertEqual([c[0] for c in self.calls], ['POST', 'PATCH'])
        self.assertEqual(self.message['attachments'], [])
        self.assertNotIn('visual_count', json.loads(self.receipt.read_text()))

    def test_staged_clip_is_rechecked_even_with_updated_hash(self):
        staged = dict(bundle(), schema=2, cards=[clip()])
        watch.prepare(self.root, BUILD, bundle=staged, execute=True)
        staged['cards'] = [clip(mp4() + b'extra')]
        (self.root / f'{BUILD_ID}.notes').write_text(json.dumps(staged))
        self.poll(1)
        self.transport.assert_not_called()
        self.assertFalse(self.receipt.exists())

    def test_late_clip_reconciles_lost_receipt_and_replaces_changed_file_or_description(self):
        watch.prepare(self.root, BUILD, bundle()['notes'], execute=True)
        self.poll()
        self.message['embeds'] = []  # A text-only message also has zero embeds.
        staged = dict(bundle(), schema=2, cards=[clip()])
        watch.prepare(self.root, BUILD, bundle=staged, execute=True)
        with patch.object(tf, 'save_state', side_effect=OSError('interrupted after PATCH')):
            self.poll(1)
        self.message['attachments'][0].update(content_type='video/mp4', id='2345')
        self.poll()
        self.assertEqual([c[0] for c in self.calls], ['POST', 'PATCH'])
        self.assertEqual(json.loads(self.receipt.read_text())['visual_count'], 1)
        for video in (clip(mp4(frames=25)), dict(clip(mp4(frames=25)), description='Revised caption.')):
            watch.prepare(self.root, BUILD, bundle=dict(staged, cards=[video]), execute=True)
            self.poll()
            self.poll()
            self.assertNotIn('content', self.calls[-1][1])
            self.assertEqual(self.message['embeds'], [])
            self.assertEqual(self.message['attachments'][0]['description'], video['description'])
            self.assertEqual(self.calls[-1][2][0][1], mp4(frames=25))
        self.assertEqual([c[0] for c in self.calls], ['POST', 'PATCH', 'PATCH', 'PATCH'])

    def test_still_only_refresh_removes_clip_even_when_png_embeds_unchanged(self):
        staged = dict(bundle(), schema=2, cards=[*bundle()['cards'], clip()])
        watch.prepare(self.root, BUILD, bundle=staged, execute=True)
        self.poll()
        watch.prepare(self.root, BUILD, bundle=bundle(), execute=True)
        self.poll()
        self.assertEqual([c[0] for c in self.calls], ['POST', 'PATCH'])
        self.assertEqual(self.calls[0][1]['embeds'], self.calls[1][1]['embeds'])
        self.assertEqual(self.calls[1][2], media.unpack(bundle(), BUILD)['files'])

    def test_staging_after_post_changes_images_once_without_rewriting_copy(self):
        watch.prepare(self.root, BUILD, 'More room for tabs. New menu.', execute=True)
        self.poll()
        old = self.message['content']
        watch.prepare(self.root, BUILD, bundle=bundle(), execute=True)
        self.assertEqual(watch.poll(self.root, self.asc, WEBHOOK), 0)
        self.assertEqual(self.transport.call_count, 1)
        self.poll()
        self.poll()
        self.assertEqual([method for method, _, _ in self.calls], ['POST', 'PATCH'])
        self.assertEqual(self.message['content'], old)
        self.assertNotIn('content', self.calls[1][1])
        self.assertEqual(len(self.calls[1][2]), 2)
        self.assertEqual(self.transport.call_count, 3)  # POST, verified GET, PATCH

    def test_promote_on_original_id_and_do_not_leak_internal_media(self):
        watch.prepare(self.root, BUILD, bundle=bundle(), execute=True)
        self.poll()
        self.public()
        self.poll()
        self.assertEqual(self.calls[-1][1]['embeds'], [])
        self.assertEqual(self.calls[-1][1]['attachments'], [])
        self.assertIn(PUBLIC_LINK, self.message['content'])
        self.publish_cards()
        self.asc.responses[MEMBERS][1]['data'] = []
        self.poll()
        self.assertEqual(len(self.calls), 2)
        self.asc.responses[MEMBERS][1]['data'] = [{'id': BUILD_ID}]
        self.poll()
        self.poll()
        self.assertEqual([c[0] for c in self.calls], ['POST', 'PATCH', 'PATCH'])
        self.assertNotIn('content', self.calls[-1][1])
        self.assertEqual(len(self.message['embeds']), 2)
        self.assertIn('/mobile/build-102/header.png', self.message['embeds'][0]['image']['url'])
        self.catalog.return_value = {}  # outage must never strip existing visuals
        self.poll()
        self.assertEqual(len(self.calls), 3)
        self.assertEqual(json.loads(self.receipt.read_text())['message_id'], '1234')

    def test_lost_receipt_after_upload_reconciles_signed_cdn_urls_without_another_patch(self):
        watch.prepare(self.root, BUILD, bundle()['notes'], execute=True)
        self.poll()
        watch.prepare(self.root, BUILD, bundle=bundle(), execute=True)
        with patch.object(tf, 'save_state', side_effect=OSError('interrupted after PATCH')):
            self.poll(1)
        self.assertNotIn('visual_count', json.loads(self.receipt.read_text()))
        for embed in self.message['embeds']:
            name = embed['image']['url'].removeprefix('attachment://')
            embed['image']['url'] = f'https://cdn.discordapp.com/attachments/1/2/{name}?ex=123'
        self.poll()
        self.poll()
        self.assertEqual([c[0] for c in self.calls], ['POST', 'PATCH'])
        self.assertEqual(json.loads(self.receipt.read_text())['visual_count'], 2)

    def test_promotion_after_unacknowledged_internal_edit_always_removes_files(self):
        watch.prepare(self.root, BUILD, bundle()['notes'], execute=True)
        self.poll()
        watch.prepare(self.root, BUILD, bundle=bundle(), execute=True)
        with patch.object(tf, 'save_state', side_effect=OSError('interrupted after PATCH')):
            self.poll(1)
        self.assertTrue(self.message['attachments'])
        self.public()
        self.poll()
        self.assertEqual(self.message['attachments'], [])
        self.assertEqual(self.message['embeds'], [])

    def test_wrong_webhook_or_other_attachment_blocks_overwriting_original(self):
        watch.prepare(self.root, BUILD, bundle()['notes'], execute=True)
        self.poll()
        watch.prepare(self.root, BUILD, bundle=bundle(), execute=True)
        for changed in ({'webhook_id': 'wrong'}, {'attachments': [{'filename': 'other.png'}]}):
            with patch.dict(self.message, changed):
                self.poll(1)
        self.assertEqual(len(self.calls), 1)

    def test_mismatched_gallery_reply_never_confirms_delivery(self):
        watch.prepare(self.root, BUILD, bundle=bundle(), execute=True)
        with patch.object(media, 'matches', return_value=False):
            self.poll(1)
        self.poll(1)
        self.assertEqual([c[0] for c in self.calls], ['POST'])
        self.assertEqual(json.loads(self.receipt.read_text())['state'], 'posting_uncertain')

    def test_public_queue_sends_exact_gallery_and_never_reposts(self):
        self.public()
        self.publish_cards()
        tf.queue_release(BUILD_ID, BUILD, WEBHOOK, self.root)
        self.assertEqual(tf.drain_pending(self.asc, WEBHOOK, True, self.root), 0)
        self.poll()
        self.assertEqual(len(self.calls), 1)
        self.assertEqual(len(self.calls[0][1]['embeds']), 2)
        self.assertEqual(self.calls[0][2], [])
        self.assertIn(PUBLIC_LINK, self.message['content'])

    def test_lost_edit_retries_only_same_patch_and_respects_opt_out(self):
        self.public()
        self.poll()
        original = self.receipt.read_bytes()
        self.publish_cards()
        with patch.object(tf, 'edit_discord_message', side_effect=TimeoutError('details')):
            self.poll(1)
        self.assertEqual(self.receipt.read_bytes(), original)
        self.poll()
        self.catalog.return_value['mobile'][BUILD_ID].append(dict(CARD, slug='third'))
        self.poll()
        self.assertEqual(len(self.message['embeds']), 3)
        watch.prepare(self.root, BUILD, execute=True)
        self.publish_cards()
        self.poll()
        self.assertEqual([c[0] for c in self.calls], ['POST', 'PATCH', 'PATCH'])

    def test_no_replacement_on_changed_message_or_wrong_notes(self):
        watch.prepare(self.root, BUILD, bundle()['notes'], execute=True)
        self.poll()
        watch.prepare(self.root, BUILD, bundle=dict(bundle(), notes='Another release'), execute=True)
        self.poll(1)
        self.assertEqual(self.transport.call_count, 1)
        watch.prepare(self.root, BUILD, bundle=bundle(), execute=True)
        self.message['content'] = 'Different message'
        self.poll(1)
        self.assertEqual(len(self.calls), 1)
        self.assertNotIn('visuals_sha256', json.loads(self.receipt.read_text()))

    def test_managed_client_passes_only_a_checked_bundle_over_stdin(self):
        client = self.root / 'client'
        client.mkdir()
        (client / 'managed-host').touch()
        with patch.object(tf.subprocess, 'run') as ssh:
            watch.prepare(client, BUILD, bundle=bundle(), execute=True)
            self.assertEqual(ssh.call_args.args[0][-3:], ['--prepare-visuals', BUILD, '--execute'])
            self.assertNotIn('More room', ' '.join(ssh.call_args.args[0]))
            self.assertEqual(json.loads(ssh.call_args.kwargs['input']), bundle())
            with self.assertRaises(ValueError):
                watch.prepare(client, '103', bundle=bundle(), execute=True)
            ssh.assert_called_once()
        self.assertEqual(list(client.iterdir()), [client / 'managed-host'])
        self.transport.assert_not_called()
