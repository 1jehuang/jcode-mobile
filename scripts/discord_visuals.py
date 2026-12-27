#!/usr/bin/env python3
"""Check coverage, preview and package reviewed Mobile comparisons. Never send."""
import argparse
import base64
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

import discord_media
from release_visuals import common, gestures, performance, performance_spec, previews, render, video


def explanations(items):
    return {str(i): item['no_visual'] for i, item in enumerate(items, 1) if 'no_visual' in item}


def coverage(items, slugs, *, verbose=True):
    """The plan is also the announcement copy, so a forgotten bullet fails review."""
    if not isinstance(items, list) or not items:
        raise ValueError('List every change in announcement order')
    notes, ordered = [], []
    for i, item in enumerate(items, 1):
        text = item.get('text') if isinstance(item, dict) else None
        if (not isinstance(text, str) or not text.strip() or common.PRIVATE.search(text)
                or len(text.splitlines()) != 1 or '**Performance**' in text or '**What changed**' in text
                or re.search(r'[@<>]|://', text)):
            raise ValueError(f'Item {i}: expected one public-safe change')
        notes.append(text.strip())
        if set(item) == {'text', 'text_only', 'no_visual'}:
            reason = item['text_only']
            if not isinstance(reason, str) or len(reason.strip()) < 12 or common.PRIVATE.search(reason):
                raise ValueError(f'Item {i}: explain why a comparison would be misleading')
            if verbose:
                print(f'  {i}. Text only')
            continue
        scenes = item.get('scenes')
        if (set(item) != {'text', 'scenes'} or not isinstance(scenes, list) or not scenes
                or any(not isinstance(s, str) or s not in slugs for s in scenes)):
            raise ValueError(f'Item {i}: list scenes or provide text_only and a brief public no_visual reason')
        ordered.extend(scenes)
        if verbose:
            print(f"  {i}. {', '.join(scenes)}")
    missing = set(slugs) - set(ordered)
    if missing:
        raise ValueError('Unassigned comparisons: ' + ', '.join(sorted(missing)))
    notes = '\n'.join(notes)
    if len(notes) > 4000:
        raise ValueError('Shorten the Discord summary')
    reasons = explanations(items)
    if reasons:
        discord_media.annotated_notes(notes, reasons)
    return notes, list(dict.fromkeys(ordered))


def reviewed_reasons(number, notes):
    """Bind each explanation to the exact ordered change list before uploading."""
    if not re.fullmatch('[0-9]+', number):
        return {}  # Dotted legacy versions have no numeric coverage plan.
    root = previews.INTERNAL_SCENES
    build = f'build-{number}'
    items = json.loads((root / f'{build}.json').read_bytes())
    slugs = {path.stem for path in (root / build).glob('*.json')}
    expected, _ = coverage(items, slugs, verbose=False)
    changes = notes.strip().split('**Performance**', 1)[0].strip()
    if changes.startswith('**What changed**\n'):
        changes = changes.partition('\n')[2]
    if _changes(changes) != _changes(expected):
        raise ValueError('Discord notes do not match the reviewed changes in order')
    return explanations(items)


def _changes(notes):
    return [re.sub(r'^[-*+•]\s+', '', line.strip()) for line in notes.splitlines() if line.strip()]


def plan(build, pins, *, items=None):
    root = previews.INTERNAL_SCENES
    if not re.fullmatch(r'build-[0-9]+', build):
        raise ValueError('Expected a numeric TestFlight build in the coverage file name')
    print(f'Checking {build} item by item:')
    paths = sorted((root / build).glob('*.json'))
    scenes = render.recipes(paths, pins, internal=True) if paths else []
    by_slug = {path.stem: (path, scene) for path, scene in scenes}
    if items is None:
        items = json.loads((root / f'{build}.json').read_bytes())
    notes, order = coverage(items, by_slug)
    selected = [by_slug[slug] for slug in order]
    metrics = [performance_spec.summary(s) for _, s in selected if 'performance' in s]
    if metrics:
        singles = len(metrics) + sum('video' in s for _, s in selected)
        if singles + (len(selected) > singles) > 10:
            raise ValueError('Reserve one Discord slot per chart or clip and one for any app stills')
        # Keep the human changes in order. Each shared benchmark appears once,
        # in first-reference order, even if the image or clip is unavailable.
        changes = _changes(notes)
        section = '**Performance**\n' + '\n'.join(metrics)
        notes = '**What changed**\n- ' + '\n- '.join(changes) + '\n\n' + section
        if len(notes.encode('utf-16-le')) > 2 * 1900:
            raise ValueError('Shorten the announcement so Discord will not truncate the measurements')
        print(notes)
    reasons = explanations(items)
    if reasons:
        print('Discord preview:')
        print(discord_media.annotated_notes(notes, reasons))
    return notes, selected


def checked_pair(directory, recipe, scene, pins):
    """Match both preview sides to the reviewed recipe and frozen build evidence."""
    if 'performance' in scene:
        performance_spec.validate(scene, recipe.stem, internal=True)
        return performance.render(recipe, scene, pins, directory, check=True)
    folder = directory / scene['after'] / recipe.stem
    files = video.FILES if 'video' in scene else {'before.webp', 'after.webp', 'comparison.json'}
    if (folder.is_symlink() or folder.parent.is_symlink()
            or {p.name for p in folder.iterdir()} != files
            or any(p.is_symlink() or not p.is_file() for p in folder.iterdir())):
        raise ValueError(f'Expected only the rendered files for {recipe.stem}')
    data = json.loads((folder / 'comparison.json').read_bytes())
    source = data['source']
    if (data['product'] != 'mobile' or 'published_at' in data or ('video' in data) != ('video' in scene)
            or any(data[k] != scene[k] for k in (*common.SIDES, *common.COPY))
            or source['renderer'] != common.RENDERERS['mobile'] or source['scene_sha256'] != common.sha256(recipe)
            or [data['width'], data['height']] != scene['crop'][2:] or source['crop'] != scene['crop']
            or source.get('focus') != scene.get('focus') or not data['regions']
            or source['before']['sha256'] == source['after']['sha256']):
        raise ValueError(f'Mismatched Mobile preview: {recipe.stem}')
    for side in common.SIDES:
        evidence = source[side]
        pin = pins[scene[side]]
        if (any(evidence[k] != pin[k] for k in ('revision', 'gpui_revision', 'jcode_revision'))
                or evidence['webp_sha256'] != common.sha256(folder / f'{side}.webp')):
            raise ValueError(f'Changed {side} preview: {recipe.stem}')
    if 'video' in scene:
        plan = gestures.timeline(scene['video'], scene['fixture'], scene['crop'])
        path = folder / video.MOVIE
        movie = video.metadata(scene, plan, path)
        if (data['video'] != movie or discord_media.check_mp4(path.read_bytes()) !=
                (movie['width'], movie['height'], movie['frames'])):
            raise ValueError(f'Changed video preview: {recipe.stem}')
    return folder


def _compositor(website):
    # Source checkout only. The installed sender never imports the site, the
    # compositor, or Pillow, and never receives arbitrary scripts or raw frames.
    path = website / 'tools/changelog/discord_cards.py'
    spec = importlib.util.spec_from_file_location('discord_cards', path)
    compositor = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(compositor)
    return compositor


def compose(website, folders, pins):
    # Chart PNGs and MP4s already contain both sides. Group only application
    # stills into the remaining slots. Chart-only releases need no website.
    pairs = [(folder, json.loads((folder / 'comparison.json').read_bytes())) for folder in folders]
    if any('performance' not in data for _, data in pairs):
        compositor = _compositor(website)
    stills, singles = [], []
    releases = {}
    for folder, data in pairs:
        if 'performance' in data:
            meta = dict(slug=folder.name, title=data['title'], description=data['caption'])
            if 'video' in data:
                meta.update(sha256=data['video']['sha256'], description=f"{data['title']}: {data['caption']}")
                singles.append((meta, (folder / video.MOVIE).read_bytes()))
            else:
                meta.update(sha256=data['source']['png_sha256'])
                singles.append((meta, (folder / performance.POSTER).read_bytes()))
        elif 'video' in data:
            (meta, _), = compositor.sheets([folder])
            singles.append((dict(meta, sha256=data['video']['sha256']), (folder / video.MOVIE).read_bytes()))
        else:
            stills.append(folder)
            for side in common.SIDES:
                build = data[side]
                releases[build] = previews.display_info(pins[build])
    if len(singles) + bool(stills) > 10:
        raise ValueError('Too many video or performance comparisons. Reserve one slot for any app stills.')
    cards = compositor.cards(stills, releases=releases, limit=10-len(singles)) if stills else []
    order = {folder.name: i for i, folder in enumerate(folders)}
    return sorted(cards + singles, key=lambda item: order[item[0]['slug']])


def package(build, ipa_sha256, notes, cards, review, output, *, internal_only=False, no_visual=None):
    encoded = []
    for meta, data in cards:
        kind = 'mp4' if data[4:8] == b'ftyp' else 'png'
        encoded.append({**meta, kind: base64.b64encode(data).decode('ascii')})
    bundle = {'schema': 2 if any('mp4' in c for c in encoded) else 1, 'build_number': build[6:],
              'ipa_sha256': ipa_sha256, 'notes': notes, 'reviewed': True, 'cards': encoded}
    if no_visual:
        bundle['no_visual'] = no_visual
    if not internal_only and any(not c['slug'].startswith('perf-') for c in encoded):
        bundle['public_discord_ui'] = True
    media = discord_media.unpack(bundle, build[6:])
    files = {name: data for name, data in media['files']}
    files['notes.txt'] = (notes + '\n').encode()
    if no_visual:
        files['discord-notes.txt'] = (discord_media.annotated_notes(notes, no_visual) + '\n').encode()
    # Changing scope between preview and --reviewed requires a fresh review.
    if bundle.get('public_discord_ui'):
        files['public-discord-ui.txt'] = (
            f'{build}\nIPA SHA-256: {ipa_sha256}\n'
            'Keep reviewed UI on Discord after Public Beta promotion. Excludes perf-* measurements.\n'
        ).encode()
    files['embeds.json'] = (json.dumps(media['embeds'], indent=2, ensure_ascii=False) + '\n').encode()
    if 'videos' in media:
        files['videos.json'] = (json.dumps(media['videos'], indent=2, ensure_ascii=False) + '\n').encode()
    if output is None:
        review.mkdir(mode=0o700, parents=True)
        for name, data in files.items():
            (review / name).write_bytes(data)
        print(f"Review PNGs: {len(media['embeds'])}, videos: {len(media.get('videos', []))}. "
              f"Check all files in {review} before using --reviewed.")
        if bundle.get('public_discord_ui'):
            print('Review UI for both internal and public TestFlight announcements on Discord.')
        return
    if (review.is_symlink() or {p.name for p in review.iterdir()} != set(files)
            or any((review / name).is_symlink() or (review / name).read_bytes() != data
                   for name, data in files.items())):
        raise ValueError('Review files changed. Render to a fresh directory and review them first.')
    with output.open('x', encoding='utf-8') as fh:
        os.fchmod(fh.fileno(), 0o600)
        json.dump(bundle, fh)
    print(f'Reviewed {len(cards)} cards for {build}. Bundle: {output}')


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--validate', action='store_true', help='Check plans without captures, website or Pillow')
    parser.add_argument('--build', help='Exact internal CFBundleVersion')
    parser.add_argument('--captures', type=Path, help='Root of checked --internal render output (optional for charts only)')
    parser.add_argument('--website', type=Path, default=previews.ROOT.parent / 'jcode-website',
                        help='Trusted Jcode website checkout containing the card compositor')
    parser.add_argument('--review', type=Path, help='New folder for previews, or reviewed folder for --reviewed')
    parser.add_argument('--reviewed', action='store_true', help='Approve copy and UI for Discord, including Public Beta')
    parser.add_argument('--internal-visuals-only', action='store_true',
                        help='Do not carry these UI comparisons into the Public Beta announcement')
    parser.add_argument('--output', type=Path, help='New JSON bundle file outside the review directory')
    args = parser.parse_args(argv)
    if args.build is not None and not re.fullmatch(r'[0-9]+', args.build):
        parser.error('Expected a numeric build number')
    if args.reviewed != bool(args.output):
        parser.error('Creating a bundle requires both --reviewed and --output')
    if args.validate and (args.review or args.captures or args.output):
        parser.error('--validate only checks coverage')
    if not args.validate and not (args.build and args.review):
        parser.error('Specify --build and --review')
    try:
        root = previews.INTERNAL_SCENES
        # A build with only text_only explanations needs no binaries or pins.
        # Even one scene still requires both signed revisions in the ledger.
        pins = previews.internal_sources() if (root / 'sources.json').is_file() else {}
        builds = [f'build-{args.build}'] if args.build else sorted({p.stem for p in root.glob('build-*')})
        if not builds:
            raise ValueError('No internal announcement plans found')
        for build in builds:
            items = json.loads((root / f'{build}.json').read_bytes())
            notes, scenes = plan(build, pins, items=items)
            if args.validate:
                continue
            if not scenes:
                raise ValueError('Text-only build. Use --discord-notes-file, not a visual bundle.')
            if args.captures:
                folders = [checked_pair(args.captures, path, scene, pins) for path, scene in scenes]
                cards = compose(args.website, folders, pins)
            else:
                if not all('performance' in scene for _, scene in scenes):
                    raise ValueError('Specify --captures for app comparisons')
                with tempfile.TemporaryDirectory() as tmp:
                    folders = [performance.render(path, scene, pins, Path(tmp)) for path, scene in scenes]
                    cards = compose(args.website, folders, pins)
            package(build, pins[build]['ipa_sha256'], notes, cards, args.review, args.output,
                    internal_only=args.internal_visuals_only, no_visual=explanations(items))
    except (ImportError, OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        parser.error(str(error))


if __name__ == '__main__':
    main()
