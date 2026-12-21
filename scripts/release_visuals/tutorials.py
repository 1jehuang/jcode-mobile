"""Replay the public Mobile app to make single-build feature films for /mobile.

Shares Discord's isolated phone, gesture recorder, encoding and replay checks.
Never ships an app, reads the user display or accepts video files as input.
"""
import argparse
from contextlib import ExitStack
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

if __package__:
    from . import common, gestures, internal, phone, tutorial_build, tutorial_project, tutorial_scenes, video
else:
    import common, gestures, internal, phone, tutorial_build, tutorial_project, tutorial_scenes, video


SCENES = tutorial_scenes.SCENES
SCALE = tutorial_scenes.SCALE
FPS = tutorial_scenes.FPS
BUILD = 'build-1796813801'
MOVIE = 'preview.mp4'
POSTER = 'poster.webp'
RECORD = 'capture.json'
FONT = Path(__file__).resolve().parents[2] / 'assets/fonts/JetBrainsMono-Bold.ttf'


def sandbox(name, binary):
    lesson = SCENES[name]
    args, env = phone.private_phone(binary, tutorial_scenes.DEVICE, appearance=lesson.appearance, scale=SCALE)
    for module in (gestures, tutorial_scenes, tutorial_project):
        path = Path(module.__file__).resolve()
        args.extend(['--ro-bind', str(path), '/fixtures/' + path.name])
    if name == 'voice':
        args.extend(['--ro-bind', str(Path(internal.__file__).resolve()), '/fixtures/internal.py'])
    args.extend(['--ro-bind', str(FONT), '/fixtures/mono.ttf'])
    return [*args, '/usr/bin/python3', '-I', '/fixtures/tutorial_scenes.py', name], env


def capture(name, binary, stream):
    lesson = SCENES[name]
    phone.run_capture(*sandbox(name, binary), stream, stdin=subprocess.DEVNULL)
    size = lesson.pixels[2:]
    if stream.tell() != 3 * len(lesson.samples) * size[0] * size[1]:
        raise ValueError(f'{name}: incomplete phone capture')
    x, y, w, h = lesson.change
    left = (x - lesson.crop[0]) * SCALE
    top = (y - lesson.crop[1]) * SCALE
    box = (left, top, left + w * SCALE, top + h * SCALE)
    initial, active = [video._frame(stream, size, i).crop(box) for i in (0, lesson.poster)]
    if video._error(initial, active) < 1:
        raise ValueError(f'{name}: no meaningful motion at the gesture target')


def validate(lesson):
    common._rect(list(lesson.crop), 'Tutorial crop', tutorial_scenes.DEVICE)
    x, y, w, h = lesson.crop
    a, b, width, height = lesson.change
    common._rect([a-x, b-y, width, height], 'Motion target', (w, h))
    left, top, width, height = lesson.pixels
    if (width % 2 or height % 2 or lesson.appearance not in ('light', 'dark')
            or not 3 * FPS <= len(lesson.samples) <= 12 * FPS
            or not 6 <= lesson.poster < len(lesson.samples)
            or any(lesson.samples[lesson.poster-5:lesson.poster+1])
            or not any(lesson.samples[:lesson.poster]) or lesson.samples[-1]):
        raise ValueError('Expected a short complete gesture and an unobscured poster')
    for point in lesson.samples:
        if point and not (left <= point[0] < left + width and top <= point[1] < top + height):
            raise ValueError('Keep the entire gesture in the crop')


def recipe(name):
    # Pin the rendered inputs, not private paths or a mutable checkout's HEAD.
    lesson = SCENES[name]
    inputs = dict(timeline=lesson.samples, session=lesson.session,
                  project=common.sha256(Path(tutorial_project.__file__)),
                  scenes=common.sha256(Path(tutorial_scenes.__file__)), font=common.sha256(FONT))
    if name == 'voice':
        inputs['pcm'] = hashlib.sha256(internal.voice_pcm()).hexdigest()
    return hashlib.sha256(json.dumps(inputs, sort_keys=True).encode()).hexdigest()


def receipt(name, folder, proof):
    lesson = SCENES[name]
    movie, poster = folder / MOVIE, folder / POSTER
    if not all(0 < p.stat().st_size <= video.MAX_BYTES for p in (movie, poster)):
        raise ValueError('Expected small, nonempty tutorial media')
    width, height = lesson.pixels[2:]
    return dict(scene=name, source=proof, recipe_sha256=recipe(name),
                device_points=list(tutorial_scenes.DEVICE), scale=SCALE, crop_px=list(lesson.pixels),
                appearance=lesson.appearance, poster_frame=lesson.poster, webp_sha256=common.sha256(poster),
                video=dict(width=width, height=height, fps=FPS, frames=len(lesson.samples),
                           sha256=common.sha256(movie)))


def frames(raw, lesson):
    for i in range(len(lesson.samples)):
        frame = video._frame(raw, lesson.pixels[2:], i)
        video._touch(frame, lesson.samples, i, lesson.pixels[:2])
        yield frame


def verify(folder, name, proof):
    expected = receipt(name, folder, proof)
    if json.loads((folder / RECORD).read_bytes()) != expected:
        raise ValueError(f'{name}: stale or altered tutorial receipt')
    return expected


def _directory(dest, check):
    if dest.is_symlink() or dest.parent.is_symlink():
        raise ValueError('Expected a regular tutorial directory')
    if dest.exists() or check:
        if (not dest.is_dir() or {p.name for p in dest.iterdir()} != {MOVIE, POSTER, RECORD}
                or any(p.is_symlink() or not p.is_file() for p in dest.iterdir())):
            raise ValueError('Expected only the three reviewed tutorial files')


def render(name, artifacts, output, *, check=False):
    """Two independent app launches, then compare every decoded frame to the real take."""
    from PIL import Image

    lesson = SCENES[name]
    validate(lesson)
    dest = output / name
    _directory(dest, check)
    binary, proof = tutorial_build.verified(BUILD, artifacts)
    if check:
        verify(dest, name, proof)
    else:
        output.mkdir(parents=True, exist_ok=True)
    size = lesson.pixels[2:]
    with ExitStack() as stack:
        stage = dest if check else Path(stack.enter_context(tempfile.TemporaryDirectory(dir=output)))
        for take in range(2):
            raw = stack.enter_context(tempfile.TemporaryFile())
            capture(name, binary, raw)
            if tutorial_build.verified(BUILD, artifacts) != (binary, proof):
                raise ValueError('The release executable changed during recording')
            samples = [video._sample(video._frame(raw, size, i)) for i in range(len(lesson.samples))]
            if not take:
                first, reference = raw, samples
            else:
                raw.close()
                video._replay(reference, samples, name)

        poster = video._frame(first, size, lesson.poster)
        if not check:
            poster.save(stage / POSTER, lossless=True, method=6)
            video._encode(frames(first, lesson), stage / MOVIE, fps=FPS, crf=14)
        with Image.open(stage / POSTER, formats=['WEBP']) as saved:
            if (saved.is_animated or saved.size != size or saved.mode != 'RGB'
                    or (not check and saved.tobytes() != poster.tobytes())
                    or video._error(video._sample(saved), reference[lesson.poster]) > 2):
                raise ValueError(f'{name}: mismatched poster')
        data = receipt(name, stage, proof)
        decoded = video._decode(stage / MOVIE, data['video'], fps=FPS)
        marked = [video._sample(frame) for frame in frames(first, lesson)]
        video._replay(marked, decoded, name, encoded=True)
        if not check:
            (stage / RECORD).write_text(json.dumps(data, indent=2) + '\n', encoding='utf-8')
            dest.mkdir(exist_ok=True)
            for filename in (MOVIE, POSTER, RECORD):
                (stage / filename).replace(dest / filename)
        verify(dest, name, proof)
    return dest


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument('--validate', action='store_true', help='Check scenes and the public pin offline')
    modes.add_argument('--prepare', action='store_true', help='Verify the signed release and build the preview')
    modes.add_argument('--check', action='store_true', help='Replay without writing to the reviewed folder')
    parser.add_argument('--scene', action='append', choices=SCENES, help='Repeat to select lessons (default: all)')
    parser.add_argument('--artifacts', type=Path, help='Private directory for release previews')
    parser.add_argument('--release-dir', type=Path, help='Signed archive directory (prepare only)')
    parser.add_argument('--jcode', type=Path, help='Sibling Git checkout (prepare only)')
    parser.add_argument('--output', type=Path, help='Directory of tutorial folders, e.g. public/mobile-media')
    args = parser.parse_args(argv)
    if not args.prepare and (args.release_dir or args.jcode):
        parser.error('Only --prepare reads private build inputs')
    if args.prepare:
        if not (args.artifacts and args.jcode and args.release_dir) or args.output or args.scene:
            parser.error('--prepare needs --artifacts, --jcode and --release-dir only')
        tutorial_build.prepare(BUILD, args.artifacts, args.jcode, args.release_dir)
        return
    if not args.validate and not (args.artifacts and args.output):
        parser.error('Recording and --check require --artifacts and --output')
    if args.artifacts and args.output and (args.artifacts.resolve().is_relative_to(args.output.resolve())
                                          or args.output.resolve().is_relative_to(args.artifacts.resolve())):
        parser.error('Keep private binaries separate from tutorial media')
    tutorial_build.source(BUILD)
    for name in args.scene or SCENES:
        lesson = SCENES[name]
        validate(lesson)
        print(f'{name}: {len(lesson.samples)} frames at {FPS} fps, {lesson.appearance}', flush=True)
        if not args.validate:
            print(render(name, args.artifacts, args.output, check=args.check), flush=True)


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from None
