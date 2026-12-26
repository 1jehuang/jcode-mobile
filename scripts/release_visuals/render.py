#!/usr/bin/env python3
"""Review, prepare or render native Mobile release comparisons. Never publish."""
from __future__ import annotations

import argparse
from pathlib import Path
import re
import subprocess

if __package__:
    from . import common, gestures, performance, performance_spec, phone, previews, video
else:
    import common
    import gestures
    import performance
    import performance_spec
    import phone
    import previews
    import video


def _check_sources(scene, pins, internal):
    if any(scene[side] not in pins for side in common.SIDES):
        if internal:
            raise ValueError('Both internal builds must be in changelog/discord-visuals/sources.json')
        raise ValueError('Both public builds must be in changelog/visuals/sources.json')
    if internal and pins[scene['before']].get('staged') is not False:
        raise ValueError('Only the after build may be staged. Use a confirmed internal baseline')
    if pins[scene['before']]['revision'] == pins[scene['after']]['revision']:
        raise ValueError('A visual change needs two different mobile source revisions')


def validate(scene, pins, *, internal=False):
    fields = {*common.SIDES, *common.COPY, 'crop', 'focus', 'entry', 'published_at',
              'fixture', 'appearance', 'draft', 'video'}
    if scene.keys() - fields:
        raise ValueError('Only named phone fixtures and shared inputs are allowed')
    if internal and 'published_at' in scene:
        raise ValueError('Internal-only previews cannot claim a publication date')
    if not internal and not scene.get('published_at'):
        raise ValueError('Include the verified public release time in published_at')
    _check_sources(scene, pins, internal)
    fixture = scene.get('fixture')
    devices = phone.INTERNAL_DEVICES if internal else phone.DEVICES
    if not isinstance(fixture, str) or fixture not in devices:
        raise ValueError('Unknown phone fixture')
    if fixture == 'version-label':
        for side in common.SIDES:
            previews.installed_plist(scene, side, pins)
    if fixture == 'connected-draft' and previews.FIXTURE_SOURCE not in pins:
        raise ValueError('Missing simulator source pin')
    if scene.get('appearance') not in ('light', 'dark'):
        raise ValueError('Specify one light or dark appearance for both builds')
    draft = scene.get('draft')
    if not isinstance(draft, str) or len(draft) > 80 or common.PRIVATE.search(draft):
        raise ValueError('Use a short, synthetic draft')
    if internal and draft:
        raise ValueError('Internal fixtures require an empty draft')
    action = phone.PUBLIC_CONTINUITY.get(fixture, fixture)
    if action in phone.CONTINUITY and (draft or scene.get('video') != phone.CONTINUITY[action]):
        raise ValueError('Expected the matched same-chat timeline')
    if fixture in phone.PUBLIC_REVIEW and (draft or scene.get('video') != phone.PUBLIC_REVIEW[fixture]):
        raise ValueError('Expected an empty draft and the matched market review timeline')
    if fixture in phone.PUBLIC_ACTIVITY and (draft or 'video' in scene):
        raise ValueError('Studio activity requires a still comparison with an empty draft')
    if fixture in phone.PUBLIC_NEW_TAB and (draft or 'video' in scene):
        raise ValueError('New tabs require a still comparison with an empty draft')
    if fixture in phone.MIC and (draft or 'video' in scene):
        raise ValueError('Microphone previews require stills with an empty draft')
    if fixture in phone.AUTH and 'video' in scene:
        raise ValueError('Authentication previews require stills with an empty draft')
    if fixture in (*phone.PRIVACY, 'ring-glasses', *phone.SETTINGS_SECTIONS, *phone.CLEAR_MENU) and 'video' in scene:
        raise ValueError('Settings and privacy previews require stills with an empty draft')
    if fixture in phone.RELAY:
        if draft or ('video' in scene and (scene['video'] != 'observe' or fixture.endswith('-advice'))):
            raise ValueError('Use an empty draft and reserve observe for relay recovery')
    if fixture in phone.REPO_OPEN:
        if draft or ('video' in scene and (scene['video'] != 'tap-repo' or not fixture.endswith('-open'))):
            raise ValueError('Use an empty draft and reserve tap-repo for opening a repo')
    empty = (fixture == 'six-tabs' or fixture in phone.PUBLIC_MIC or fixture in phone.PUBLIC_NEW_TAB
             or fixture in phone.PUBLIC_SYNC or fixture in phone.PUBLIC_REVIEW
             or fixture in phone.PUBLIC_CONTINUITY or fixture in phone.PUBLIC_RELAY or fixture in phone.PUBLIC_REPO_OPEN)
    if not internal and empty != (not draft.strip()):
        raise ValueError('Use an empty draft for tabs and synced sessions, a nonempty draft for composer fixtures')
    x, y, w, h = scene['crop']
    width, height = phone.size(scene)
    if phone.whole_phone(scene) and [x, y, w, h] != [0, 0, width * 2, height * 2]:
        raise ValueError(f'Show the whole phone: use crop [0, 0, {width * 2}, {height * 2}] '
                         'and point at the change with focus')
    if x + w > width * 2 or y + h > height * 2:
        raise ValueError('Crop extends beyond native phone pixels')
    if 'video' in scene:
        if fixture in phone.MEDIA and scene['video'] != 'send-photo':
            raise ValueError('Media clips must use the matched Send gesture')
        gestures.timeline(scene['video'], fixture, scene['crop'])


def recipes(paths, pins, *, internal=False):
    if not paths:
        raise ValueError('No Mobile visual recipes found')
    dates = {}
    seen = set()
    result = []
    for path in paths:
        if path.stem.startswith('perf-'):
            scene, _ = performance.load(path)
            performance_spec.validate(scene, path.stem, internal=internal)
            if path.parent.name != scene['after']:
                raise ValueError('The performance directory must match the after build')
            _check_sources(scene, pins, internal)
        else:
            scene = common.load(path, 'mobile')
            validate(scene, pins, internal=internal)
        key = (scene['after'], path.stem)
        if key in seen:
            raise ValueError(f'Duplicate comparison: {path.name}')
        seen.add(key)
        if not internal and dates.setdefault(scene['after'], scene['published_at']) != scene['published_at']:
            raise ValueError('Scenes for one release must agree on its publication time')
        result.append((path, scene))
    return result


def release_plan(number):
    """Purely local plan for testflight_release.py. No Pillow, simulator, ASC or Discord."""
    if not re.fullmatch('[0-9]+', number):
        raise ValueError('Expected a numeric public build number')
    paths = sorted((previews.SCENES / f'build-{number}').glob('*.json'))
    if not paths:
        raise ValueError(f'No reviewed recipes for build {number}. See docs/RELEASE_VISUALS.md')
    scenes = recipes(paths, previews.sources())
    print(f'Offline Mobile review for build {number}:')
    for path, scene in scenes:
        kind = 'video: ' + scene['video'] if 'video' in scene else 'still'
        if 'performance' in scene:
            kind = 'performance: ' + scene['performance']['graphic']
        print(f"  {scene['before']} → {scene['after']}/{path.stem}: {scene['title']} ({kind})")
        if 'entry' in scene:
            print('    ' + scene['entry'])
    metrics = [performance_spec.summary(s) for _, s in scenes if 'performance' in s]
    if metrics:
        print('**Performance**', *metrics, sep='\n')
    print(f'Render and verify changelog/visuals/build-{number}/*.json as in docs/RELEASE_VISUALS.md')


def _preview(scene, side):
    # The first same-chat comparison predates the Linux test transport on
    # one side. Later comparisons use the same debug runner on both.
    version = scene[side]
    action = phone.PUBLIC_CONTINUITY.get(scene['fixture'], scene['fixture'])
    if action in phone.CONTINUITY and (
            side == 'after' or action in phone.MATCHED_CHATS or action in phone.FOLLOWUPS):
        return previews.CONTINUITY_PREFIX + version, previews.CONTINUITY_FIXTURE
    return version, previews.APP


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--validate', action='store_true', help='Offline preflight only, no binaries required')
    mode.add_argument('--prepare', action='store_true', help='Build pinned archives with hosted JustRust')
    mode.add_argument('--check', action='store_true', help='Replay and compare with --output without writing')
    parser.add_argument('--internal', action='store_true',
                        help='Only signed internal builds and recipes from changelog/discord-visuals')
    parser.add_argument('--jcode', type=Path, help='Local Jcode source repository for --prepare')
    parser.add_argument('--artifacts', type=Path, help='Private directory for trusted hosted build receipts and binaries')
    parser.add_argument('--output', type=Path, help='Reviewed comparison folder root')
    parser.add_argument('scenes', type=Path, nargs='*', help='Default: all recipes in the selected ledger')
    args = parser.parse_args(argv)
    if not (args.prepare or args.validate or args.output):
        parser.error('Rendering and --check require --output')
    try:
        pins = previews.internal_sources() if args.internal else previews.sources(labels=True)
        root = previews.INTERNAL_SCENES if args.internal else previews.SCENES
        scenes = recipes(args.scenes or sorted(root.glob('*/*.json')), pins, internal=args.internal)
        if args.validate:
            scope = 'internal-only ' if args.internal else ''
            print(f'Validated {len(scenes)} {scope}Mobile comparison recipes offline')
            return
        phones = [scene for _, scene in scenes if 'fixture' in scene]
        if phones and args.artifacts is None:
            parser.error('Specify --artifacts for preparation or capture')
        if args.prepare:
            if not phones:
                print('Performance graphics require no app builds.')
                return
            if not args.jcode:
                parser.error('--prepare requires --jcode')
            versions = {_preview(scene, side)[0] for scene in phones for side in common.SIDES}
            if any(scene['fixture'] == 'connected-draft' for scene in phones):
                versions.add(previews.FIXTURE_SOURCE)
            versions.update(previews.PHOTO_PREFIX + scene['after'] for scene in phones
                            if scene['fixture'] == 'refresh-photo')
            versions.update(previews.MEDIA_PREFIX + scene['before'] for scene in phones
                            if scene['fixture'] in phone.MEDIA)
            versions.update(previews.AUTH_PREFIX + scene['before'] for scene in phones
                            if scene['fixture'] in phone.AUTH)
            previews.prepare(args.artifacts, args.jcode, versions, pins)
            return

        def capture(scene, side, *, frames=None):
            validate(scene, pins, internal=args.internal)
            version, name = _preview(scene, side)
            binary, proof = previews.verified(args.artifacts, version, pins[scene[side]], name)
            fixture = None
            if scene['fixture'] in phone.FOLLOWUP_ACTIONS:
                fixture = 'baseline' if proof['revision'] == pins[scene['before']]['revision'] else 'candidate'
            elif scene['fixture'] == 'version-label':
                fixture = previews.installed_plist(scene, side, pins)
            elif scene['fixture'] == 'connected-draft':
                ref = previews.FIXTURE_SOURCE
                fixture, _ = previews.verified(args.artifacts, ref, pins[ref], previews.FIXTURE)
            elif scene['fixture'] == 'refresh-photo':
                ref = scene['after']
                fixture, _ = previews.verified(args.artifacts, previews.PHOTO_PREFIX + ref,
                                               pins[ref], previews.PHOTO_FIXTURE)
            elif scene['fixture'] in phone.MEDIA:
                ref = scene['before']
                fixture, _ = previews.verified(args.artifacts, previews.MEDIA_PREFIX + ref,
                                               pins[ref], previews.MEDIA_FIXTURE)
            elif scene['fixture'] in phone.AUTH:
                ref = scene['before']
                fixture, _ = previews.verified(args.artifacts, previews.AUTH_PREFIX + ref,
                                               pins[ref], previews.AUTH_FIXTURE)
            return phone.capture(scene, binary, fixture, frames=frames), proof

        for path, scene in scenes:
            if 'performance' in scene:
                dest = performance.render(path, scene, pins, args.output, check=args.check)
            elif 'video' in scene:
                dest = video.render(path, args.output, capture, pins, check=args.check)
            else:
                dest = common.render(path, args.output, 'mobile', capture, check=args.check)
            print(dest, flush=True)
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
        parser.error(str(error))


if __name__ == '__main__':
    main()
