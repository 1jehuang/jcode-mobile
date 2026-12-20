"""Offline measurements, chart geometry, H.264 replay and exact-build review."""
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

from PIL import Image, ImageStat

import discord_media
import discord_visuals as visuals
import testflight_release
from release_visuals import performance as art, performance_ink as ink, performance_spec as spec, previews, render, video


METRIC = dict(before=120, after=30, unit='ms', statistic='median', runs=5,
              method='Offline replay, cold cache', graphic='bars')
SCENE = dict(before='build-1', after='build-2', title='Time to start typing', performance=METRIC)
PUBLIC = dict(entry='Start typing sooner.', published_at='2026-12-01T01:02:03Z')


class MetricTests(unittest.TestCase):
    def test_direction_rounding_and_regressions(self):
        for before, after, unit, expected, winner in [
                (97.02, 12.05, 'ms', '8.05× faster', 'after'), (1837, 1443, 'ms', '1.27× faster', 'after'),
                (100, 100.1, 'ms', '≈1×', 'before'), (1, 2, 's', '2× slower', 'before'),
                (400, 100, 'MiB', '0.25× baseline', 'after'), (1, 2, 'requests', '2× baseline', 'before'),
                (1, 2.005, 'tokens/s', '2.01× throughput', 'after'), (1000, 1, 'fps', '0.001× throughput', 'before'),
                (1, 1, 'MB', '1×, unchanged', None)]:
            m = dict(METRIC, before=before, after=after, unit=unit)
            with self.subTest(metric=m):
                spec.validate_metric('Metric', m)
                self.assertEqual(spec.multiple(m), expected)
                self.assertEqual(spec.winner(m), winner)
        self.assertEqual(spec.caption(METRIC), '120 ms → 30 ms (4× faster). Offline replay, cold cache · median of 5 runs per side.')
        self.assertTrue(spec.method(dict(METRIC, statistic='single', runs=1)).endswith('1 run per side'))

    def test_reject_unsafe_unsupported_or_incomparable_data(self):
        bad = [dict(before=v) for v in [None, False, 0, -1, '5', float('nan'), float('inf'), 1e-7, 1e10]]
        bad += [dict(after=0), dict(after=0.0001), dict(runs=0), dict(runs=True), dict(runs=1),
                dict(statistic='single'), dict(statistic='best'), dict(unit='unknown'), dict(unit=[]),
                dict(before_unit='s'), dict(faster='5×'), dict(graphic='gif'), dict(graphic='race', unit='MB')]
        bad += [dict(method=s) for s in ['unspecified\nnotes', 'https://x.test', 'hidden /home/name',
                                        'Sample @everyone', 'Sample 100x faster', 'secret Bearer 123', 'short']]
        for change in bad:
            with self.subTest(change=change), self.assertRaises(ValueError):
                spec.validate_metric('Time', METRIC | change)
        for field in [dict(title='@everyone'), dict(crop=[0, 0, 1, 1]), dict(notes='private'),
                      dict(before='build-2'), dict(after='build-0'), dict(after='rev-ba0ba0ba0ba0')]:
            with self.subTest(field=field), self.assertRaises(ValueError):
                spec.validate(SCENE | field, 'perf-time', internal=True)

    def test_drafts_are_not_release_recipes(self):
        for name, result in [('editor', '8.05× faster'), ('history', '1.27× faster')]:
            draft = json.loads((previews.ROOT / 'docs/examples/performance' / f'{name}.json').read_bytes())
            spec.validate_metric(draft['title'], draft['performance'])
            self.assertIn(result, spec.summary(draft))
            self.assertIn(spec.summary(draft), (previews.ROOT / 'docs/RELEASE_VISUALS.md').read_text())
            for internal in (True, False):
                with self.assertRaises(ValueError):
                    spec.validate(draft if internal else draft | PUBLIC, 'perf-time', internal=internal)

    def test_marks_measure_raw_values_even_for_one_pixel_and_ties(self):
        labels = {s: SCENE[s] for s in spec.SIDES}
        for metric, fraction in [(METRIC, .25), (dict(METRIC, unit='ops/s'), .25),
                                 (dict(METRIC, before=1000, after=1), .001), (dict(METRIC, after=120), 1)]:
            with self.subTest(metric=metric), tempfile.TemporaryDirectory() as tmp:
                self.assertIsNone(art.draw(dict(SCENE, performance=metric), labels, Path(tmp)))
                with Image.open(Path(tmp) / art.POSTER) as chart:
                    self.assertEqual(chart.size, spec.SIZE)
                    density = {}
                    for side, y, length in zip(spec.SIDES, ink.LANES, (1, fraction)):
                        end = ink.LEFT + round((ink.RIGHT - ink.LEFT) * length)
                        for x in (ink.LEFT, end-1):
                            self.assertLess(chart.getpixel((x, y))[0], 200)
                        for x in (ink.LEFT-1, end):
                            self.assertGreater(chart.getpixel((x, y))[0], 235)
                        density[side] = ImageStat.Stat(chart.crop((ink.LEFT, y-10, end, y+10))).mean[0]
                    if fraction == 1:
                        self.assertAlmostEqual(*density.values(), delta=2)
                    else:
                        self.assertEqual(min(density, key=density.get), spec.winner(metric))

    def test_race_measures_speed(self):
        for m, quicker in ((METRIC, 'after'), (dict(METRIC, unit='ops/s'), 'before')):
            slower = 'before' if quicker == 'after' else 'after'
            self.assertEqual([ink.position(m, quicker, f) for f in (0, 6, 12, 18, 24)], [0, .5, 1, .5, 0])
            self.assertEqual(ink.position(m, slower, 12), .25)


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.path = self.root / 'build-2/perf-time.json'
        self.path.parent.mkdir()
        self.path.write_text(json.dumps(SCENE))
        self.plan = self.root / 'build-2.json'
        self.plan.write_text(json.dumps([dict(text=PUBLIC['entry'], scenes=['perf-time'])]))
        self.pins = {f'build-{i}': dict(staged=False, revision=str(i)*40, ipa_sha256=str(i)*64)
                     for i in (1, 2)}
        self.capture = self.root / 'out'
        self.stdout = self.enterContext(redirect_stdout(StringIO()))
        self.enterContext(redirect_stderr(StringIO()))
        self.enterContext(patch.object(previews, 'INTERNAL_SCENES', self.root))
        self.enterContext(patch.object(previews, 'SCENES', self.root))
        self.enterContext(patch.object(previews, 'sources', return_value=self.pins))
        self.enterContext(patch.object(previews, 'internal_sources', return_value=self.pins))
        self.enterContext(patch.object(previews, '_app_version', return_value='1.0'))
        (self.root / 'sources.json').write_text('{}')

    def test_ledger_scope_and_public_preflight(self):
        with self.assertRaises(ValueError):
            render.recipes([self.path], self.pins)
        with self.assertRaisesRegex(ValueError, 'Both internal'):
            render.recipes([self.path], {}, internal=True)
        with patch.dict(self.pins['build-1'], staged=True), self.assertRaisesRegex(ValueError, 'staged'):
            render.recipes([self.path], self.pins, internal=True)
        with patch.dict(self.pins['build-2'], revision='1'*40), self.assertRaisesRegex(ValueError, 'different'):
            render.recipes([self.path], self.pins, internal=True)
        self.path.write_text(json.dumps(SCENE | PUBLIC))
        with self.assertRaises(ValueError):
            render.recipes([self.path], self.pins, internal=True)
        with patch.object(previews, 'prepare', side_effect=AssertionError), patch.object(render.phone, 'capture', side_effect=AssertionError):
            render.release_plan('2')
            render.main(['--prepare', str(self.path)])
            render.main(['--output', str(self.capture), str(self.path)])
            render.main(['--check', '--output', str(self.capture), str(self.path)])
        self.assertIn('**Performance**\n- Time to start typing: 120 ms → 30 ms (4× faster)', self.stdout.getvalue())
        self.assertEqual({p.name for p in (self.capture / 'build-2/perf-time').iterdir()}, {'comparison.json', 'chart.png'})

    def test_ambiguous_values_and_too_many_charts_fail_before_rendering(self):
        self.path.write_text(json.dumps(SCENE).replace('"before": 120', '"before": 1000, "before": 120'))
        with self.assertRaisesRegex(ValueError, 'Duplicate'):
            visuals.plan('build-2', self.pins)
        slugs = ['perf-time'] + [f'perf-t{i}' for i in range(10)]
        for slug in slugs:
            self.path.with_name(slug + '.json').write_text(json.dumps(SCENE))
        self.plan.write_text(json.dumps([dict(text=PUBLIC['entry'], scenes=slugs)]))
        with self.assertRaisesRegex(ValueError, 'slot'):
            visuals.plan('build-2', self.pins)

    def test_chart_and_app_stills_share_the_budget_in_announcement_order(self):
        chart = art.render(self.path, SCENE, self.pins, self.capture)
        ui = chart.with_name('sidebar')
        ui.mkdir()
        (ui / 'comparison.json').write_text(json.dumps(dict(before='build-1', after='build-2')))
        with patch.object(visuals, '_compositor') as compositor:
            compositor.return_value.cards.return_value = [({'slug': 'sidebar'}, b'app')]
            cards = visuals.compose(self.root, [chart, ui], self.pins)
            self.assertEqual([meta['slug'] for meta, _ in cards], ['perf-time', 'sidebar'])
            self.assertEqual(cards[0][1], (chart / 'chart.png').read_bytes())
            args, kwargs = compositor.return_value.cards.call_args
            self.assertEqual(args, ([ui],))
            self.assertEqual(kwargs['limit'], 9)
            with self.assertRaisesRegex(ValueError, 'slot'):
                visuals.compose(self.root, [chart] * 10 + [ui], self.pins)

    def test_reviewed_chart_only_with_shared_bullet_and_no_website(self):
        self.plan.write_text(json.dumps([dict(text=t, scenes=['perf-time']) for t in ('Open a project.', 'Start typing sooner.')]))
        review, output = self.root / 'review', self.root / 'bundle.json'
        args = ['--build', '2', '--website', str(self.root / 'missing'), '--review', str(review)]
        visuals.main(args)
        self.assertFalse(output.exists())
        args.extend(['--reviewed', '--output', str(output)])
        visuals.main(args)
        record = json.loads(output.read_bytes())
        self.assertEqual((record['schema'], record['ipa_sha256']), (1, '2'*64))
        note = record['notes']
        self.assertEqual(note, '**What changed**\n- Open a project.\n- Start typing sooner.\n\n**Performance**\n' + spec.summary(SCENE))
        message = testflight_release.format_message(dict(version='1.0', build_number='2', audience='internal', notes=note))
        self.assertTrue(message.endswith(note))
        self.assertEqual(discord_media.unpack(record, '2')['embeds'][0]['description'], spec.caption(METRIC))
        self.path.write_text(json.dumps(dict(SCENE, performance=dict(METRIC, after=60))))
        with self.assertRaises(SystemExit):
            visuals.main(args[:-1] + [str(self.root / 'changed.json')])
        self.assertFalse((self.root / 'changed.json').exists())
        self.plan.write_text(json.dumps([dict(text='📈'*950, scenes=['perf-time'])]))
        with self.assertRaisesRegex(ValueError, 'truncate'):
            visuals.plan('build-2', self.pins)

    @unittest.skipUnless(shutil.which('ffmpeg') and shutil.which('ffprobe'), 'Needs local FFmpeg')
    def test_race_and_bars_share_one_section_and_replay_exact_bytes(self):
        path = self.path.with_name('perf-rate.json')
        race = dict(SCENE, title='Throughput', performance=dict(METRIC, graphic='race', unit='ops/s'))
        path.write_text(json.dumps(race))
        self.plan.write_text(json.dumps([dict(text='Compare both.', scenes=['perf-time', 'perf-rate'])]))
        notes, scenes = visuals.plan('build-2', self.pins)
        self.assertEqual(notes.count('**Performance**'), 1)
        self.assertLess(notes.index('4× faster'), notes.index('0.25× throughput'))
        for recipe, scene in scenes:
            art.render(recipe, scene, self.pins, self.capture)
        folders = [visuals.checked_pair(self.capture, recipe, scene, self.pins) for recipe, scene in scenes]
        cards = visuals.compose(self.root, folders, self.pins)
        self.assertEqual([m['slug'] for m, _ in cards], ['perf-time', 'perf-rate'])
        self.assertEqual(discord_media.check_mp4(cards[1][1]), (*spec.SIZE, spec.FRAMES))
        info = json.loads((folders[1] / 'comparison.json').read_bytes())['video']
        frames = video._decode(folders[1] / video.MOVIE, info)
        self.assertNotEqual(frames[0].tobytes(), frames[6].tobytes())
        with Image.open(folders[1] / 'chart.png') as poster:
            sample = video._sample(poster)
            self.assertLess(max(video._error(sample, f) for f in frames[-24:]), 4)
        self.assertIn('Throughput: 120 ops/s → 30 ops/s', cards[1][0]['description'])
        review = self.root / 'review'
        visuals.package('build-2', '2'*64, notes, cards, review, None)
        self.assertEqual(len(list(review.glob('*.mp4'))), 1)
        self.assertEqual(len(list(review.glob('*.png'))), 1)
        self.assertEqual(next(review.glob('*.mp4')).read_bytes(), (folders[1] / video.MOVIE).read_bytes())
        for name in ('chart.png', 'comparison.json'):
            file = folders[0] / name
            saved = file.read_bytes()
            file.write_bytes(saved + b'!')
            with self.assertRaisesRegex(ValueError, 'Out of date'):
                visuals.checked_pair(self.capture, self.path, SCENE, self.pins)
            self.assertEqual(file.read_bytes(), saved + b'!')
            file.write_bytes(saved)
