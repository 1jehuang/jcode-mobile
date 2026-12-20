"""Offline counterpart of public/drafted.js. Keep identical in Mobile and the website."""
import hashlib
import math
import subprocess
import tempfile

if __package__:
    from . import performance_spec as spec
else:
    import performance_spec as spec


POSTER, MOVIE = 'chart.png', 'comparison.mp4'
FPS = 24
LEFT, RIGHT = 72, spec.SIZE[0] - 72
LANES = (342, 510)
INK, MUTED = '#111', '#666'
# Three poster pixels per CSS pixel. Draw static pen strokes at double resolution.
UNIT, AA = 3, 2
NORMAL = ((1.15, .72, .7, 0, 0, 0), (.72, .3, 1, .55, -.5, 41), (.55, .18, 1.2, -.55, .5, 97))
BOLD = ((1.45, .92, .72, 0, 0, 0), (.85, .42, 1.05, .65, -.55, 41), (.65, .26, 1.25, -.6, .55, 97))


def _noise(n):
    return (math.sin(n * 127.1 + 311.7) * 43758.5453123 % 1) * 2 - 1


def _stroke(pen, x, y, end_x, end_y, width, alpha, amp, seed, scale=AA):
    """Subtle deterministic displacement across the stroke, never along the data axis."""
    dx, dy = end_x - x, end_y - y
    length = math.hypot(dx, dy)
    if not length:
        return
    steps = max(3, min(40, round(length / (9 * UNIT))))
    points = []
    for i in range(steps + 1):
        t = i / steps
        wobble = _noise(seed + i * 13.7) * amp * UNIT * (.45 + .55 * math.sin(t * math.pi)) / length
        points.append((scale * (x + dx * t - dy * wobble), scale * (y + dy * t + dx * wobble)))
    pen.line(points, (17, 17, 17, round(255 * alpha)), round(width * UNIT * scale), joint='curve')


def _outline(pen, box, seed, best=False, radius=0):
    for width, alpha, amp, ox, oy, s in BOLD if best else NORMAL:
        if radius:  # The site's rounded card frames wobble half as much as the data.
            width, alpha, amp = width * .8, alpha * .85, amp * .5
        x, y, right, bottom = box
        x, right = x + ox * UNIT, right + ox * UNIT
        y, bottom = y + oy * UNIT, bottom + oy * UNIT
        r = radius
        edges = [(x+r, y, right-r, y), (right, y+r, right, bottom-r),
                 (right-r, bottom, x+r, bottom), (x, bottom-r, x, y+r)]
        for i, edge in enumerate(edges):
            _stroke(pen, *edge, width, alpha, amp, seed + s + 1 + i * 6)
        if r:
            for i, (cx, cy) in enumerate(((right-r, bottom-r), (x+r, bottom-r), (x+r, y+r), (right-r, y+r))):
                size = round(width * UNIT * AA)
                a = r * AA + size / 2
                pen.arc((cx*AA-a, cy*AA-a, cx*AA+a, cy*AA+a), i * 90, (i+1) * 90,
                        (17, 17, 17, round(255 * alpha)), size)


def _mark(w, h, seed, best, *, dot=False):
    """Clip both hatch and outline to the measured width, even for a one-pixel bar."""
    from PIL import Image, ImageDraw
    tile = Image.new('RGB', (w * AA, h * AA), 'white')
    pen = ImageDraw.Draw(tile, 'RGBA')
    pen.rectangle((0, 0, *tile.size), (17, 17, 17, 36 if best else 13))
    step = (4.8 if best else 6.2) * UNIT
    alpha = .56 if best else .28
    for i in range(-1, math.ceil((w + h) / step) + 1):
        x = -h + i * step
        _stroke(pen, x, h+UNIT, x+h+2*UNIT, -UNIT, .95 if best else .75, alpha, .55, seed + 300 + i*3)
        _stroke(pen, x+1.1*UNIT, h+UNIT, x+h+2.9*UNIT, -UNIT, .65, alpha*.48, .75, seed + 600 + i*5)
        if best:
            _stroke(pen, x, -UNIT, x+h+2*UNIT, h+UNIT, .85, .44, .55, seed + 900 + i*7)
    if dot:
        mask = Image.new('L', tile.size)
        ImageDraw.Draw(mask).ellipse((0, 0, tile.width-1, tile.height-1), fill=255)
        pen.ellipse((0, 0, tile.width-1, tile.height-1), outline=INK if best else MUTED, width=4*AA)
        tile.putalpha(mask)
    else:
        _outline(pen, (.5, 1.5, w-.5, h-1.5), seed + 1000, best)
    return tile


def _card(scene, labels, product, fonts, *, race=False):
    from PIL import Image, ImageDraw, ImageFont
    m = scene['performance']
    page = Image.new('RGB', tuple(d * AA for d in spec.SIZE), 'white')
    pen = ImageDraw.Draw(page, 'RGBA')
    span = RIGHT - LEFT

    def face(text, size, bold=False, width=span):
        font = ImageFont.truetype(str(fonts[bold]), size * AA)
        if font.getlength(text) > width * AA:
            size = int(size * width * AA / font.getlength(text))
            if size < 27:
                raise ValueError('Shorten the performance title, method or labels to keep the chart legible')
            font = font.font_variant(size=size * AA)
        return font

    def pair(y, left, right, size, bold=False):
        font = face(left + '  ' + right, size, bold)
        color = INK if bold else MUTED
        pen.text((LEFT * AA, y * AA), left, color, font, anchor='lm')
        pen.text((RIGHT * AA, y * AA), right, color, font, anchor='rm')

    _outline(pen, (24, 24, page.width / AA - 24, page.height / AA - 24), 401, radius=18)
    for y in (144, 584):
        pen.line((24*AA, y*AA, page.width-24*AA, y*AA), '#ccc', 2*AA)
    # Keep the result away from native movie controls. The site's Latin font lacks ≈.
    pair(85, scene['title'], spec.multiple(m).replace('≈', '~'), 46, bold=True)
    sample = '1 run' if m['runs'] == 1 else f"{m['statistic']}, n={m['runs']}"
    pair(196, m['method'], sample, 36)
    direction = 'Higher' if m['unit'] in spec.RATES else 'Lower'
    pair(640, product, 'Relative speed · scaled' if race else f'{direction} is better', 36)

    for i, (side, y) in enumerate(zip(spec.SIDES, LANES)):
        seed = 17 + i * 131
        best = side == spec.winner(m)
        color = INK if best else MUTED
        value = spec.value(m, side)
        baseline = (y - 72) * AA
        font = face(value, 46, best, width=span - 225 - len(labels[side]) * 27 * .6)
        label = face(labels[side], 36, width=span - 225 - font.getlength(value) / AA)
        pen.text((LEFT * AA, baseline), side.title(), color, face(side, 46, best), anchor='lm')
        pen.text(((LEFT + 196) * AA, baseline), labels[side], MUTED, label, anchor='lm')
        pen.text((RIGHT * AA, baseline), value, color, font, anchor='rm')
        if race:
            _stroke(pen, LEFT, y, RIGHT, y, .75, .29, .45, seed)
            for x in range(LEFT, RIGHT+1, span // 8):
                _stroke(pen, x, y-12, x, y+12, .75, .38, .45, seed+x)
        else:
            h = 14 * UNIT
            for edge in (y-h//2, y+h//2):
                _stroke(pen, LEFT, edge, RIGHT, edge, .7, .1, .45, seed+edge)
            _stroke(pen, RIGHT-1, y-h//2, RIGHT-1, y+h//2, .7, .12, .4, seed+233)
            w = round(span * spec.fraction(m, side))
            page.paste(_mark(w, h, seed, best), (LEFT * AA, (y-h//2) * AA))
    return page.resize(spec.SIZE, Image.Resampling.LANCZOS)


def position(m, side, frame):
    """Two track lengths per second for the faster marker, scaled by relative speed."""
    speed = min(m[s] for s in spec.SIDES) / m[side] if m['unit'] in spec.TIMES else spec.fraction(m, side)
    return 1 - abs(1 - (2 * frame / FPS * speed) % 2)


def _race(lanes, m, poster):
    from PIL import Image, ImageDraw
    dots = {side: _mark(64, 64, 17 + i * 131, side == spec.winner(m), dot=True).resize((64, 64), Image.Resampling.LANCZOS)
            for i, side in enumerate(spec.SIDES)}
    for frame in range(spec.FRAMES - FPS):
        image = lanes.copy()
        pen = ImageDraw.Draw(image, 'RGBA')
        for side, y in zip(spec.SIDES, LANES):
            x = LEFT + round((RIGHT - LEFT) * position(m, side, frame))
            # Sample actual travel so trails stop at the wall on a turn.
            for dy, age in ((-14, 1.2), (0, 1.8), (14, 1)):
                tail = LEFT + round((RIGHT - LEFT) * position(m, side, max(0, frame-age)))
                _stroke(pen, tail, y+dy, x, y+dy, 1, .6 if side == spec.winner(m) else .36, .6, y+dy, scale=1)
            image.paste(dots[side], (x-32, y-32), dots[side])
        yield image
    for _ in range(FPS):
        yield poster


def _encode(frames, path):
    # Website tools run standalone. Match Mobile video._encode, including no
    # B-frames to keep the duration exactly 120/24 with both FFmpeg 8 and 9.
    with tempfile.TemporaryFile(dir=path.parent) as rgb:
        for frame in frames:
            rgb.write(frame.tobytes())
        rgb.seek(0)
        subprocess.run(['ffmpeg', '-v', 'error', '-nostdin', '-f', 'rawvideo', '-pixel_format', 'rgb24',
                        '-video_size', f'{frame.width}x{frame.height}', '-framerate', str(FPS),
                        '-i', 'pipe:0', '-map_metadata', '-1', '-an', '-c:v', 'libx264', '-threads', '4',
                        '-pix_fmt', 'yuv420p', '-crf', '17', '-preset', 'fast', '-bf', '0',
                        '-bsf:v', 'filter_units=remove_types=6', '-fflags', '+bitexact', '-movflags', '+faststart', path],
                       stdin=rgb, check=True, timeout=90)


def draw(scene, labels, folder, *, product, fonts, encode=_encode):
    """Draw a validated comparison in a fresh folder, returning optional movie metadata."""
    poster = _card(scene, labels, product, fonts)
    poster.save(folder / POSTER)
    m = scene['performance']
    if m['graphic'] == 'race':
        path = folder / MOVIE
        lanes = _card(scene, labels, product, fonts, race=True)
        encode(_race(lanes, m, poster), path)
        return dict(width=poster.width, height=poster.height, fps=FPS, frames=spec.FRAMES,
                    sha256=hashlib.sha256(path.read_bytes()).hexdigest())
