#!/usr/bin/env python3
"""Check coverage, preview and package reviewed Mobile comparisons. Never send."""
import argparse
import base64
import importlib.util
import json
import os
from pathlib import Path
import re

import discord_media
from release_visuals import common, gestures, previews, render, video


def coverage(items, slugs):
    """The plan is also the announcement copy, so a forgotten bullet fails review."""
    if not isinstance(items, list) or not items:
        raise ValueError('List every change in announcement order')
    notes, ordered = [], []
    for i, item in enumerate(items, 1):
        text = item.get('text') if isinstance(item, dict) else None
        if (not isinstance(text, str) or not text.strip() or common.PRIVATE.search(text)
                or re.search(r'[@<>]|://', text)):
            raise ValueError(f'Item {i}: expected one public-safe change')
        notes.append(text.strip())
        if set(item) == {'text', 'text_only'}:
            reason = item['text_only']
            if not isinstance(reason, str) or len(reason.strip()) < 12 or common.PRIVATE.search(reason):
                raise ValueError(f'Item {i}: explain why a comparison would be misleading')
            print(f'  {i}. Text only: {reason}')
            continue
        scenes = item.get('scenes')
        if (set(item) != {'text', 'scenes'} or not isinstance(scenes, list) or not scenes
                or any(not isinstance(s, str) or s not in slugs for s in scenes)):
            raise ValueError(f'Item {i}: list matching scenes or provide a text_only reason')
        ordered.extend(scenes)
        print(f"  {i}. {', '.join(scenes)}")
    missing = set(slugs) - set(ordered)
    if missing:
        raise ValueError('Unassigned comparisons: ' + ', '.join(sorted(missing)))
    notes = '\n'.join(notes)
    if len(notes) > 4000:
        raise ValueError('Shorten the Discord summary')
    return notes, list(dict.fromkeys(ordered))


def plan(build, pins):
    root = previews.INTERNAL_SCENES
    if not re.fullmatch(r'build-[0-9]+', build):
        raise ValueError('Expected a numeric TestFlight build in the coverage file name')
    print(f'Checking {build} item by item:')
    paths = sorted((root / build).glob('*.json'))
    scenes = render.recipes(paths, pins, internal=True) if paths else []
    by_slug = {path.stem: (path, scene) for path, scene in scenes}
    notes, order = coverage(json.loads((root / f'{build}.json').read_bytes()), by_slug)
    return notes, [by_slug[slug] for slug in order]


def checked_pair(directory, recipe, scene, pins):
    """Match both preview sides to the reviewed recipe and frozen build evidence."""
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


def compose(website, folders, pins):
    # Source checkout only. The installed sender never imports the site, the
    # compositor, or Pillow, and never receives arbitrary scripts or raw frames.
    path = website / 'tools/changelog/discord_cards.py'
    spec = importlib.util.spec_from_file_location('discord_cards', path)
    compositor = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(compositor)
    # Video is already a labeled, synchronized pair. Reserve its own native
    # attachment, grouping only stills into the remaining slots.
    stills, clips = [], []
    releases = {}
    for folder in folders:
        data = json.loads((folder / 'comparison.json').read_bytes())
        if 'video' in data:
            (meta, _), = compositor.sheets([folder])
            clips.append((dict(meta, sha256=data['video']['sha256']), (folder / video.MOVIE).read_bytes()))
        else:
            stills.append(folder)
            for side in common.SIDES:
                build = data[side]
                releases[build] = previews.display_info(pins[build])
    if len(clips) + bool(stills) > 10:
        raise ValueError('Too many video comparisons. Allow one attachment per clip and one for any stills.')
    cards = compositor.cards(stills, releases=releases, limit=10-len(clips))
    order = {folder.name: i for i, folder in enumerate(folders)}
    return sorted(cards + clips, key=lambda item: order[item[0]['slug']])


def package(build, ipa_sha256, notes, cards, review, output):
    encoded = []
    for meta, data in cards:
        kind = 'mp4' if data[4:8] == b'ftyp' else 'png'
        encoded.append({**meta, kind: base64.b64encode(data).decode('ascii')})
    bundle = {'schema': 2 if any('mp4' in c for c in encoded) else 1, 'build_number': build[6:],
              'ipa_sha256': ipa_sha256, 'notes': notes, 'reviewed': True, 'cards': encoded}
    media = discord_media.unpack(bundle, build[6:])
    files = {name: data for name, data in media['files']}
    files['notes.txt'] = (notes + '\n').encode()
    files['embeds.json'] = (json.dumps(media['embeds'], indent=2, ensure_ascii=False) + '\n').encode()
    if 'videos' in media:
        files['videos.json'] = (json.dumps(media['videos'], indent=2, ensure_ascii=False) + '\n').encode()
    if output is None:
        review.mkdir(mode=0o700, parents=True)
        for name, data in files.items():
            (review / name).write_bytes(data)
        print(f"Review PNGs: {len(media['embeds'])}, videos: {len(media.get('videos', []))}. "
              f"Check all files in {review} before using --reviewed.")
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
    parser.add_argument('--captures', type=Path, help='Root of checked --internal render output')
    parser.add_argument('--website', type=Path, default=previews.ROOT.parent / 'jcode-website',
                        help='Trusted Jcode website checkout containing the card compositor')
    parser.add_argument('--review', type=Path, help='New folder for previews, or reviewed folder for --reviewed')
    parser.add_argument('--reviewed', action='store_true', help='Confirm public-safe, reviewed copy and frames')
    parser.add_argument('--output', type=Path, help='New JSON bundle file outside the review directory')
    args = parser.parse_args(argv)
    if args.build is not None and not re.fullmatch(r'[0-9]+', args.build):
        parser.error('Expected a numeric build number')
    if args.reviewed != bool(args.output):
        parser.error('Creating a bundle requires both --reviewed and --output')
    if args.validate and (args.review or args.captures or args.output):
        parser.error('--validate only checks coverage')
    if not args.validate and not (args.build and args.captures and args.review):
        parser.error('Specify --build, --captures and --review')
    try:
        root = previews.INTERNAL_SCENES
        # A build with only text_only explanations needs no binaries or pins.
        # Even one scene still requires both signed revisions in the ledger.
        pins = previews.internal_sources() if (root / 'sources.json').is_file() else {}
        builds = [f'build-{args.build}'] if args.build else sorted({p.stem for p in root.glob('build-*')})
        if not builds:
            raise ValueError('No internal announcement plans found')
        for build in builds:
            notes, scenes = plan(build, pins)
            if args.validate:
                continue
            if not scenes:
                raise ValueError('Text-only build. Use --discord-notes-file, not a visual bundle.')
            folders = [checked_pair(args.captures, path, scene, pins) for path, scene in scenes]
            cards = compose(args.website, folders, pins)
            package(build, pins[build]['ipa_sha256'], notes, cards, args.review, args.output)
    except (ImportError, OSError, ValueError, KeyError, TypeError) as error:
        parser.error(str(error))


if __name__ == '__main__':
    main()
