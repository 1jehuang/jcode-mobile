"""Draw measured comparisons, not app captures. No network or benchmark execution."""
import argparse
from functools import lru_cache
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile

if __package__:
    from . import common, performance_spec as spec, previews, video
else:
    import common
    import performance_spec as spec
    import previews
    import video


LEFT, RIGHT = 60, spec.SIZE[0] - 60
LANES = (327, 510)
INK, MUTED = '#111', '#555'
POSTER = 'chart.png'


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


@lru_cache(maxsize=48)
def _font(size, bold):
    from PIL import ImageFont
    weight = 'Bold' if bold else 'Regular'
    return ImageFont.truetype(str(previews.ROOT / f'assets/fonts/JetBrainsMono-{weight}.ttf'), size)


def _text(pen, x, y, text, size, width, *, bold=False, color=INK, right=False):
    font = _font(size, bold)
    while font.getlength(text) > width:
        size -= 1
        if size < 27:
            raise ValueError('Shorten the performance title, method or labels to keep the chart legible')
        font = _font(size, bold)
    pen.text((x, y), text, fill=color, font=font, anchor='rm' if right else 'lm')
    return font.getlength(text)


def _hatch(w, h, winner):
    from PIL import Image, ImageDraw
    tile = Image.new('RGB', (w, h), '#ddd' if winner else '#f4f4f4')
    pen = ImageDraw.Draw(tile)
    for x in range(-h, w, 17 if winner else 23):
        pen.line((x, h, x+h, 0), '#555' if winner else '#aaa', 3)
        if winner:
            pen.line((x, 0, x+h, h), '#666', 3)
    return tile


def winner(m):
    if m['before'] == m['after']:
        return None
    return (max if m['unit'] in spec.RATES else min)(spec.SIDES, key=m.get)


def _layout(title, m, labels):
    from PIL import Image, ImageDraw
    image = Image.new('RGB', spec.SIZE, 'white')
    pen = ImageDraw.Draw(image)
    width = RIGHT - LEFT
    # Native controls can hide the bottom of a paused clip. Keep the main
    # result beside the title on every frame, like the website's RAM charts.
    ratio = _text(pen, RIGHT, 79, spec.multiple(m), 48, 472, bold=True, right=True)
    _text(pen, LEFT, 79, title, 54, width-ratio-44, bold=True)
    # Spell out runs per side in the accompanying notes. Keep the small
    # artwork legible instead of squeezing an entire sentence on one line.
    sample = '1 run' if m['runs'] == 1 else f"{m['statistic']}, n={m['runs']}"
    _text(pen, LEFT, 152, f"{m['method']} · {sample}", 38, width, color=MUTED)
    for side, y in zip(spec.SIDES, LANES):
        best = side == winner(m)
        color = INK if best else MUTED
        _text(pen, LEFT, y-79, side.title(), 46, 175, bold=best, color=color)
        value = _text(pen, RIGHT, y-79, spec.value(m, side), 48, 460, bold=best, color=color, right=True)
        _text(pen, LEFT+205, y-79, labels[side], 34, width-value-225, color=MUTED)
    pen.line((LEFT, 592, RIGHT, 592), '#ccc', 2)
    _text(pen, LEFT, 649, 'jcode Mobile', 35, 500, color=MUTED)
    return image


def bars(base, m):
    from PIL import ImageDraw
    chart = base.copy()
    pen = ImageDraw.Draw(chart)
    direction = 'Higher' if m['unit'] in spec.RATES else 'Lower'
    _text(pen, RIGHT, 649, f'{direction} is better', 35, 600, color=MUTED, right=True)
    # Both tracks start at zero. Never stretch a small value to a minimum
    # percentage or chart reciprocal speed in place of the measured quantity.
    maximum = max(m[s] for s in spec.SIDES)
    for side, y in zip(spec.SIDES, LANES):
        w = round((RIGHT-LEFT) * m[side] / maximum)
        best = side == winner(m)
        pen.rectangle((LEFT, y-29, RIGHT-1, y+28), '#fafafa', '#ccc', 2)
        chart.paste(_hatch(w, 58, best), (LEFT, y-29))
        pen.rectangle((LEFT, y-29, LEFT+w-1, y+28), outline=INK if best else '#888', width=min(w, 4 if best else 2))
    return chart


def position(m, side, frame):
    """Like the Levenshtein lanes, bounce with a common scale, not wall time."""
    speeds = {s: 1 / m[s] if m['unit'] in spec.TIMES else m[s] for s in spec.SIDES}
    # Four seconds of motion. The faster marker travels eight track lengths.
    lengths = frame / 12 * speeds[side] / max(speeds.values())
    return 1 - abs(1 - lengths % 2)


def race(base, m, poster):
    from PIL import Image, ImageDraw
    lanes = base.copy()
    pen = ImageDraw.Draw(lanes)
    _text(pen, RIGHT, 649, 'Relative speed · scaled', 35, 600, color=MUTED, right=True)
    dots = {}
    mask = Image.new('L', (64, 64))
    ImageDraw.Draw(mask).ellipse((0, 0, 63, 63), fill=255)
    for side, y in zip(spec.SIDES, LANES):
        pen.line((LEFT, y, RIGHT, y), '#bbb', 2)
        for x in range(LEFT, RIGHT + 1, (RIGHT-LEFT)//8):
            pen.line((x, y-12, x, y+12), '#aaa', 2)
        best = side == winner(m)
        dot = _hatch(64, 64, best)
        ImageDraw.Draw(dot).ellipse((0, 0, 63, 63), outline=INK if best else MUTED, width=5)
        dots[side] = dot
    for frame in range(spec.FRAMES):
        if frame >= 96:
            yield poster
            continue
        image = lanes.copy()
        pen = ImageDraw.Draw(image)
        for side, y in zip(spec.SIDES, LANES):
            x = LEFT + round((RIGHT-LEFT) * position(m, side, frame))
            # Short ink trails make direction visible on pause. Track actual
            # travel so the strokes stop at the wall on a turn.
            for dy, age in ((-14, 1.2), (0, 1.8), (14, 1)):
                trail = LEFT + round((RIGHT-LEFT) * position(m, side, max(0, frame-age)))
                pen.line((trail, y+dy, x, y+dy), '#777' if side == winner(m) else '#aaa', 3)
            image.paste(dots[side], (x-32, y-32), mask)
        yield image


def draw(scene, labels, folder):
    m = scene['performance']
    base = _layout(scene['title'], m, labels)
    poster = bars(base, m)
    poster.save(folder / POSTER)
    if m['graphic'] == 'race':
        path = folder / video.MOVIE
        video._encode(race(base, m, poster), path)
        info = dict(width=poster.width, height=poster.height, fps=24, frames=spec.FRAMES, sha256=common.sha256(path))
        video._decode(path, info)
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
