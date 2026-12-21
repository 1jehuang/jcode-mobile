"""Verified, synchronized Mobile comparisons. Stills keep common.py's v1 contract."""
from __future__ import annotations

from contextlib import ExitStack
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

if __package__:
    from . import common, gestures, internal, phone, previews
else:
    import common
    import gestures
    import internal
    import phone
    import previews


MOVIE = 'comparison.mp4'
FILES = {'before.webp', 'after.webp', 'comparison.json', MOVIE}
COLORS = {'before': '#d43c4b', 'after': '#09885a'}
SAMPLE = (128, 96)
MAX_BYTES = 10 * 1024 * 1024


def _layout(size):
    # Both crops remain at native size. Only the white margin is padded to
    # even dimensions for 4:2:0, including when the reviewed crop is odd.
    w, h = size
    pad, top = round(w * .036), round(w * .21)
    width, height = w * 2 + 3 * pad, h + top + pad
    return (width + width % 2, height + height % 2), [(pad, top), (w + 2 * pad, top)]


def metadata(scene, plan, path):
    width, height = _layout(scene['crop'][2:])[0]
    if not 0 < path.stat().st_size <= MAX_BYTES:
        raise ValueError('Expected an MP4 under 10 MiB')
    return dict(gesture=scene['video'], fps=gestures.FPS, frames=len(plan.samples), poster=plan.poster,
                width=width, height=height, sha256=common.sha256(path))


def _label(build, pin):
    info = previews.display_info(pin)
    number = '#' + info['testflight_ordinal'] if 'testflight_ordinal' in info else 'Build ' + build[6:]
    version = f"v{info['version']} " if 'version' in info else ''
    return f"{version}{number} · {pin['revision'][:8]}"


def _card(scene, pins):
    from PIL import Image, ImageDraw, ImageFont

    w, h = scene['crop'][2:]
    size, positions = _layout((w, h))
    card = Image.new('RGB', size, 'white')
    draw = ImageDraw.Draw(card)

    def font(weight, scale, text, limit):
        path = previews.ROOT / 'assets/fonts' / f'JetBrainsMono-{weight}.ttf'
        face = ImageFont.truetype(str(path), round(scale * w))
        if face.getlength(text) > limit:
            size = int(face.size * limit / face.getlength(text))
            if size < w * .027:
                raise ValueError('Shorten the video title for a legible comparison')
            face = face.font_variant(size=size)
        return face

    title = scene['title']
    draw.text((positions[0][0], round(w * .036)), title, '#111', font('Bold', .064, title, w * 2), anchor='lt')
    for side, (x, y) in zip(common.SIDES, positions):
        label = _label(scene[side], pins[scene[side]])
        baseline = y - round(.036 * w)
        draw.text((x, baseline), side.title(), COLORS[side], font('Bold', .047, side, w * .22), anchor='lb')
        draw.text((x+w, baseline), label, '#444', font('Regular', .039, label, w * .76), anchor='rb')
        draw.rectangle((x-1, y-1, x+w, y+h), outline='#ccc')
    return card, positions


def _touch(frame, samples, i, origin):
    """The same timeline that drives X11 draws the contact, short trail and lift."""
    from PIL import ImageDraw

    pen = ImageDraw.Draw(frame, 'RGBA')
    r = max(12, round(frame.width * .032))
    for j in range(max(0, i-5), i+1):
        if not samples[j]:
            continue
        x, y = (a-b for a, b in zip(samples[j], origin))
        age = i - j
        if age:
            size = r * (6-age) // 7
            pen.ellipse((x-size, y-size, x+size, y+size), fill=(80, 145, 255, 25*(6-age)))
        else:
            pen.ellipse((x-r, y-r, x+r, y+r), fill=(28, 109, 245, 110), outline='#111', width=2)
            pen.ellipse((x-r+2, y-r+2, x+r-2, y+r-2), outline='white', width=3)


def _frame(stream, size, i):
    from PIL import Image
    length = size[0] * size[1] * 3
    stream.seek(i * length)
    return Image.frombytes('RGB', size, stream.read(length))


def _sample(image):
    from PIL import Image
    return image.resize(SAMPLE, Image.Resampling.BOX)


def _error(a, b):
    from PIL import ImageChops, ImageStat
    return sum(ImageStat.Stat(ImageChops.difference(a, b)).mean) / 3


def _tab_motion(stream, crop, count, side):
    """Tiny ink changes disappear in a whole-screen mean, especially above the map."""
    from PIL import ImageChops

    x, y, w, h = crop
    boxes = [(cx-16-x, 103-y, cx+16-x, 170-y) for cx in (*internal.WORKING_TABS, internal.IDLE_TAB)]
    if any(left < 0 or top < 0 or right > w or bottom > h for left, top, right, bottom in boxes):
        raise ValueError('Include all three working tabs and the idle fourth tab in the crop')
    # Only the three working strokes may change, and only on the new build.
    marks = boxes[:-1] if side == 'after' else ()
    first = _frame(stream, (w, h), 0)
    # Check both halves independently. Allow any starting phase, but not a
    # static bar, a single transition or motion from an unrelated spinner.
    for start, stop in ((0, count // 2), (count // 2, count)):
        reference = _frame(stream, (w, h), start)
        poses = [(box, reference.crop(box), set()) for box in marks]
        for i in range(start, stop):
            frame = _frame(stream, (w, h), i)
            change = ImageChops.difference(first, frame)
            for box, initial, seen in poses:
                change.paste(0, box)
                mark = frame.crop(box)
                if _error(initial, mark) > .5:
                    seen.add(mark.tobytes())
            if change.getbbox():
                raise ValueError(f'Unexpected motion in the {side} tab strip')
        if any(len(seen) < 4 for _, _, seen in poses):
            raise ValueError('Expected repeated motion on all three working tabs')
    return bool(marks)


def _replay(first, second, label, *, encoded=False):
    # Real GPUI paints need not land on exactly the same side of a sampling
    # boundary. Compare every frame bidirectionally within two frames of jitter.
    # Bound sustained divergence as well as mean RGB error (0..255). Isolated
    # decode/paint transitions can differ sharply for a frame or two. H.264's
    # chroma subsampling and conversion to RGB add a small steady error.
    if not first or len(first) != len(second):
        raise ValueError(f'Wrong frame count for {label}')
    for a, b in ((first, second), (second, first)):
        errors = [min(_error(frame, other) for other in b[max(0, i-2):i+3]) for i, frame in enumerate(a)]
        mean = sum(errors) / len(a)
        if max(errors) > 100 or sum(e > 18 for e in errors) > 2 or mean > (4 if encoded else 2):
            raise ValueError(f'Unstable {label} video replay (mean {mean:.2f}, peak {max(errors):.2f} '
                             f'at frame {errors.index(max(errors))}). Check timing and dynamic content.')


def _compose(scene, pins, plan, streams, regions):
    base, positions = _card(scene, pins)
    size = scene['crop'][2:]
    for i in range(len(plan.samples)):
        card = base.copy()
        for side, position in zip(common.SIDES, positions):
            frame = _frame(streams[side], size, i)
            # Only call out the comparison around the reviewed instant. Leave
            # the rest of the movement, and both original WebPs, unobstructed.
            if abs(i - plan.poster) <= 6:
                from PIL import ImageDraw
                pen = ImageDraw.Draw(frame)
                for x, y, w, h in regions:
                    pen.rectangle((x, y, x+w-1, y+h-1), outline=COLORS[side], width=max(2, round(size[0]/180)))
            _touch(frame, plan.samples, i, scene['crop'][:2])
            card.paste(frame, position)
        yield card


def _encode(frames, path, *, fps=gestures.FPS, crf=17):
    # A private temporary file keeps peak memory bounded and gives ffmpeg a
    # bounded subprocess timeout, without backpressure on the live recorder.
    with tempfile.TemporaryFile(dir=path.parent) as rgb:
        for frame in frames:
            rgb.write(frame.tobytes())
        rgb.seek(0)
        # FFmpeg 8 can add a frame to mdhd when the last B-frames are
        # reordered. Keep presentation and decode order identical instead of
        # accepting a duration that disagrees with the recorded frame count.
        subprocess.run(['ffmpeg', '-v', 'error', '-nostdin', '-f', 'rawvideo', '-pixel_format', 'rgb24',
                        '-video_size', f'{frame.width}x{frame.height}', '-framerate', str(fps),
                        '-i', 'pipe:0', '-map_metadata', '-1', '-an', '-c:v', 'libx264', '-threads', '4',
                        '-pix_fmt', 'yuv420p', '-crf', str(crf), '-preset', 'fast', '-bf', '0',
                        '-bsf:v', 'filter_units=remove_types=6',
                        '-fflags', '+bitexact', '-movflags', '+faststart', path], stdin=rgb, check=True, timeout=90)


def _decode(path, video, *, fps=gestures.FPS):
    """Verify the stream and decode the reviewed movie, not just its poster."""
    from PIL import Image

    info = subprocess.check_output(['ffprobe', '-v', 'error', '-protocol_whitelist', 'file', '-f', 'mov',
                                    '-show_entries', 'stream=codec_name,pix_fmt,width,height,r_frame_rate,nb_frames',
                                    '-of', 'json', path], timeout=12)
    streams = json.loads(info)['streams']
    expected = dict(codec_name='h264', pix_fmt='yuv420p', width=video['width'], height=video['height'],
                    r_frame_rate=f"{fps}/1", nb_frames=str(video['frames']))
    if len(streams) != 1 or any(streams[0].get(k) != v for k, v in expected.items()):
        raise ValueError('Expected one silent H.264 stream at the reviewed size and frame rate')
    w, h = SAMPLE
    raw = subprocess.check_output(['ffmpeg', '-v', 'error', '-xerror', '-nostdin', '-protocol_whitelist', 'file',
                                   '-f', 'mov', '-i', path, '-vf', f'scale={w}:{h}:flags=area',
                                   '-frames:v', str(video['frames']+1), '-f', 'rawvideo', '-pix_fmt', 'rgb24',
                                   'pipe:1'], timeout=45)
    stride = 3 * w * h
    if len(raw) != video['frames'] * stride:
        raise ValueError('Incomplete comparison video')
    return [Image.frombytes('RGB', SAMPLE, raw[i:i+stride]) for i in range(0, len(raw), stride)]


def render(path, output, capture, pins, *, check=False):
    """Capture each side twice. Never repair or re-encode a reviewed --check target."""
    from PIL import Image

    raw = path.read_bytes()
    scene = common._parse(path, raw, 'mobile')
    plan = gestures.timeline(scene['video'], scene['fixture'], scene['crop'])
    count = len(plan.samples)
    size = tuple(scene['crop'][2:])
    dest = output / scene['after'] / path.stem
    native = tuple(v * 2 for v in phone.SIZES[scene['fixture']])
    source = dict(renderer=common.RENDERERS['mobile'], scene_sha256=hashlib.sha256(raw).hexdigest(),
                  crop=scene['crop'], size=list(native))
    if 'focus' in scene:
        source['focus'] = scene['focus']
    if dest.is_symlink() or dest.parent.is_symlink() or (dest.exists() and (
            {p.name for p in dest.iterdir()} != FILES or any(p.is_symlink() or not p.is_file() for p in dest.iterdir()))):
        raise ValueError('Use a fresh video comparison directory')
    if not check:
        dest.parent.mkdir(parents=True, exist_ok=True)
    with ExitStack() as stack:
        stage = dest if check else Path(stack.enter_context(tempfile.TemporaryDirectory(dir=dest.parent)))
        movie = stage / MOVIE
        saved = json.loads((dest / 'comparison.json').read_bytes()) if check else None
        if check and saved.get('video') != metadata(scene, plan, movie):
            raise ValueError(f'Out of date: {movie}')
        streams, posters = {}, []
        moving = False
        for side in common.SIDES:
            for attempt in range(2):
                stream = stack.enter_context(tempfile.TemporaryFile())
                _, proof = capture(json.loads(raw), side, frames=stream)
                if stream.tell() != count * size[0] * size[1] * 3:
                    raise ValueError(f'Incomplete {side} capture')
                evidence = common._evidence(proof, scene[side], native)
                samples = [_sample(_frame(stream, size, i)) for i in range(count)]
                if scene['fixture'] in internal.TAB_ACTIVITY:
                    moving |= _tab_motion(stream, scene['crop'], count, side)
                if not attempt:
                    source[side] = evidence
                    streams[side] = stream
                    reference = samples
                else:
                    stream.close()
                    if evidence != source[side]:
                        raise ValueError(f'Changed {side} executable during capture')
                    _replay(reference, samples, side)
                    moving |= any(_error(samples[0], frame) > .5 for frame in samples[1:])
            webp = stage / f'{side}.webp'
            if check:
                with Image.open(webp, formats=['WEBP']) as image:
                    if (image.size != size or image.is_animated or image.mode != 'RGB'
                            or _error(_sample(image), reference[plan.poster]) > 2):
                        raise ValueError(f'Out of date: {webp}')
                    posters.append(image.copy())
            else:
                poster = _frame(streams[side], size, plan.poster)
                poster.save(webp, lossless=True, method=6)
                posters.append(poster)
            source[side]['webp_sha256'] = common.sha256(webp)
        if source['before']['sha256'] == source['after']['sha256']:
            raise ValueError('Refusing to compare the same binary with itself')
        if not moving:
            raise ValueError('No visible app motion. A finger marker alone is not a video comparison.')
        regions = common._regions(*posters, scene.get('focus', [0, 0, *size]))
        frames = _compose(scene, pins, plan, streams, regions)
        if not check:
            _encode(frames, movie)
        video = metadata(scene, plan, movie)
        data = {k: scene[k] for k in (*common.SIDES, *common.COPY, 'entry', 'published_at') if k in scene}
        data.update(product='mobile', width=size[0], height=size[1], regions=regions, source=source, video=video)
        if check and data != saved:
            raise ValueError(f'Out of date: {dest}/comparison.json')
        decoded = _decode(movie, video)
        if check:
            _replay([_sample(frame) for frame in frames], decoded, 'reviewed', encoded=True)
        else:
            (stage / 'comparison.json').write_text(json.dumps(data, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
            dest.mkdir(exist_ok=True)
            for name in (MOVIE, 'before.webp', 'after.webp', 'comparison.json'):
                (stage / name).replace(dest / name)
    return dest
