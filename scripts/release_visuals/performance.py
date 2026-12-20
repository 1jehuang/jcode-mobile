"""Draw measured comparisons, not app captures. No network or benchmark execution."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile

if __package__:
    from . import common, performance_ink as ink, performance_spec as spec, previews, video
else:
    import common
    import performance_ink as ink
    import performance_spec as spec
    import previews
    import video


POSTER = ink.POSTER


def load(path):
    # Reject ambiguous measurements rather than silently taking the last
    # before/after value. The public importer applies the same rule.
    def unique(pairs):
        obj = dict(pairs)
        if len(obj) != len(pairs):
            raise ValueError('Duplicate performance recipe field')
        return obj

    if path.is_symlink() or path.parent.is_symlink() or not path.is_file():
        raise ValueError('Expected a regular performance recipe')
    raw = path.read_bytes()
    return json.loads(raw, object_pairs_hook=unique), hashlib.sha256(raw).hexdigest()


def draw(scene, labels, folder):
    fonts = tuple(previews.ROOT / f'assets/fonts/JetBrainsMono-{w}.ttf' for w in ('Regular', 'Bold'))
    info = ink.draw(scene, labels, folder, product='jcode Mobile', fonts=fonts, encode=video._encode)
    if info:
        video._decode(folder / video.MOVIE, info)
    return info


def render(path, scene, pins, output, *, check=False):
    current, digest = load(path)
    if current != scene:
        raise ValueError('Performance recipe changed during review')
    labels = {s: video._label(scene[s], pins[scene[s]]) for s in spec.SIDES}
    source = {s: {'revision': pins[scene[s]]['revision']} for s in spec.SIDES}
    source.update(renderer='mobile-performance-v1', scene_sha256=digest)
    dest = output / scene['after'] / path.stem
    if dest.is_symlink() or dest.parent.is_symlink() or (dest.exists() and not check):
        raise ValueError('Use a fresh performance comparison directory')
    if not check:
        dest.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=None if check else dest.parent) as tmp:
        stage = Path(tmp) / path.stem
        stage.mkdir()
        movie = draw(scene, labels, stage)
        source['png_sha256'] = common.sha256(stage / POSTER)
        data = dict(scene, product='mobile', source=source, caption=spec.caption(scene['performance']),
                    width=spec.SIZE[0], height=spec.SIZE[1])
        if movie:
            data['video'] = movie
        (stage / 'comparison.json').write_text(json.dumps(data, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
        if check:
            # Unlike a live app recording, every frame is reproducible. Replay
            # with the same fonts and encoder, without repairing reviewed files.
            if ({p.name for p in dest.iterdir()} != {p.name for p in stage.iterdir()}
                    or any(p.is_symlink() or not p.is_file() or common.sha256(p) != common.sha256(stage / p.name)
                           for p in dest.iterdir())):
                raise ValueError(f'Out of date performance comparison: {dest}')
        else:
            stage.rename(dest)
    return dest


def main():
    parser = argparse.ArgumentParser(description='Preview a development benchmark without any release or publication metadata.')
    parser.add_argument('recipe', type=Path)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    try:
        scene, _ = load(args.recipe)
        if (not isinstance(scene, dict) or set(scene) != {*spec.SIDES, 'title', 'performance'}
                or any(not isinstance(scene[s], str) or not re.fullmatch('[a-f0-9]{7,12}', scene[s]) for s in spec.SIDES)
                or scene['before'] == scene['after']):
            raise ValueError('Use two different short development revisions for a draft')
        spec.validate_metric(scene['title'], scene['performance'])
        args.output.mkdir(mode=0o700, parents=True)
        draw(scene, {s: 'dev ' + scene[s] for s in spec.SIDES}, args.output)
        print('**Performance**\n' + spec.summary(scene))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.error(str(error))


if __name__ == '__main__':
    main()
