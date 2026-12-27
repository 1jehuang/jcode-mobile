"""Transport only reviewed, public-safe PNG cards and MP4 clips to the TestFlight sender.

No Pillow, renderer, filesystem paths, or externally supplied URLs on that host.
"""
import base64
import hashlib
import json
import re
import struct
from urllib.parse import urlsplit
import zlib

from discord_gallery import release_embeds, validate_cards


MAX_FILE = 10 * 1024 * 1024
MAX_BUNDLE = 28 * 1024 * 1024  # JSON with up to 20 MiB of base64-encoded media


def annotated_notes(notes, reasons):
    """Only Discord gets these public explanations. Index changes, never metrics."""
    if (not isinstance(notes, str) or not 1 <= len(notes) <= 4000
            or not isinstance(reasons, dict) or not reasons
            or '<!--' in notes or '*No visual:' in notes):
        raise ValueError('Expected plain changes and per-item no_visual reasons')
    lines = notes.strip().splitlines()
    items = []
    for row, line in enumerate(lines):
        if line.strip() == '**Performance**':
            break
        if line.strip() and line.strip() != '**What changed**':
            items.append(row)
    if not reasons.keys() <= {str(i) for i in range(1, len(items) + 1)}:
        raise ValueError('A no_visual reason must refer to an existing change')
    for key, reason in reasons.items():
        if (not isinstance(reason, str) or reason.strip() != reason or not reason.isprintable()
                or not 8 <= len(reason.encode('utf-16-le')) // 2 <= 72
                or re.search(r'[@<>*_~`#|/\\\[\]]|\w\.\w|\b(?:sk-|Bearer )|[\w-]{40,}', reason, re.I)):
            raise ValueError(f'Item {key}: provide a short public no_visual reason (8 to 72, plain text)')
        row = items[int(key) - 1]
        lines[row] = lines[row].rstrip() + f' *No visual: {reason}*'
    rendered = '\n'.join(lines)
    # Leave room for bullets, build/version, audience and the Public Beta link.
    if len(rendered.encode('utf-16-le')) // 2 + 2 * len(items) > 1800:
        raise ValueError('Shorten the Discord summary and no_visual reasons to avoid truncation')
    return rendered


def public_media(number, *, root=None):
    return public_material(number, root=root)[0]


def public_material(number, *, root, notes=None):
    """Read approved media and any matching item copy from the same snapshot.

    Only the designated TestFlight sender supplies its staging directory. GitHub
    releases, legacy internal bundles and text-only builds still use the gallery.
    """
    reasons = None
    if root is not None and re.fullmatch(r'[0-9]+', number):
        path = root / f'build-{number}.notes'
        if path.is_file():
            with path.open('rb') as stream:
                bundle = read_bundle(stream)
            reviewed_ui = isinstance(bundle, dict) and bundle.get('public_discord_ui') is True
            has_copy = notes is not None and isinstance(bundle, dict) and 'no_visual' in bundle
            if reviewed_ui or has_copy:
                media = unpack(bundle, number, public_ui_only=reviewed_ui)
                # Apple's summary can be edited independently. Never transfer
                # per-item explanations to reordered or rewritten changes.
                if has_copy and bundle['notes'].split('**Performance**', 1)[0].strip() == notes.strip():
                    reasons = bundle['no_visual']
                if reviewed_ui and media:
                    return media, reasons
    embeds = release_embeds('mobile', f'build-{number}')
    return ({'embeds': embeds} if embeds else {}), reasons


def fingerprint(media):
    # Attachment names and gallery URLs already include content hashes. Keep
    # still-only fingerprints byte-identical to avoid editing existing notices.
    visible = media['embeds']
    if media.get('videos'):
        visible = {'embeds': visible, 'videos': media['videos']}
    return hashlib.sha256(json.dumps(visible, sort_keys=True).encode()).hexdigest()


def matches(message, embeds, videos=None):
    """Match signed image URLs and the actual native video attachments."""
    received = message.get('embeds')
    if not isinstance(received, list) or len(received) != len(embeds):
        return False
    for actual, expected in zip(received, embeds):
        if (not isinstance(actual, dict) or any(actual.get(k) != expected.get(k)
                                               for k in ('title', 'description', 'url'))):
            return False
        image = actual.get('image')
        url = image.get('url') if isinstance(image, dict) else None
        wanted = expected['image']['url']
        if url == wanted:
            continue
        if not isinstance(url, str) or not wanted.startswith('attachment://'):
            return False
        parts = urlsplit(url)
        if (parts.scheme != 'https' or parts.netloc not in ('cdn.discordapp.com', 'media.discordapp.net')
                or parts.path.rsplit('/', 1)[-1] != wanted.removeprefix('attachment://')):
            return False
    # An embedded PNG may not appear separately in attachments. A clip must,
    # even when there are zero embeds. Also detect a stale clip on a PNG refresh.
    attachments = message.get('attachments', [])
    if not isinstance(attachments, list):
        return False
    images = {e['image']['url'] for e in embeds}
    clips = []
    for item in attachments:
        if not isinstance(item, dict) or not isinstance(item.get('filename'), str):
            return False
        name = item['filename']
        if name.endswith('.mp4'):
            if item.get('content_type', 'video/mp4') != 'video/mp4':
                return False
            clips.append({'filename': name, 'description': item.get('description')})
        elif f'attachment://{name}' not in images:
            return False
    return clips == (videos or [])


def preview(media):
    for embed in media.get('embeds', []):
        print(f"  Comparison: {embed['title']} ({embed['image']['url']})")
    for video in media.get('videos', []):
        print(f"  Video: {video['description']} ({video['filename']})")


def check_png(data):
    """Accept only the compositor's RGB PNG, with no comments, profiles or trailing bytes."""
    if (not 45 <= len(data) <= MAX_FILE
            or not data.startswith(b'\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR')):
        raise ValueError('Expected a PNG card under 10 MiB')
    width, height = struct.unpack_from('>II', data, 16)
    if not 0 < width <= 8192 or not 0 < height <= 8192 or data[24:29] != b'\x08\x02\0\0\0':
        raise ValueError('Expected an 8-bit RGB comparison')
    pos = 8
    while pos + 12 <= len(data):
        length, kind = struct.unpack_from('>I4s', data, pos)
        end = pos + 8 + length
        if end + 4 > len(data) or zlib.crc32(data[pos + 4:end]) != int.from_bytes(data[end:end + 4], 'big'):
            break
        if kind == b'IEND' and pos > 33 and not length and end + 4 == len(data):
            return
        if pos != 8 and kind != b'IDAT':
            break
        pos = end + 4
    raise ValueError('Invalid PNG or unexpected image metadata')


def _boxes(data, required, optional=b''):
    """Fixed-depth ISO BMFF allowlist. No duplicate, extended or open-ended boxes."""
    required, optional = required.split(), optional.split()
    boxes = {}
    while data:
        size, kind = struct.unpack_from('>I4s', data)
        if not 8 <= size <= len(data) or kind in boxes or kind not in required + optional:
            raise ValueError('Invalid MP4 box, extra track or unexpected metadata')
        boxes[kind], data = data[8:size], data[size:]
    if [k for k in boxes if k not in optional] != required:
        raise ValueError('Missing or out-of-order MP4 boxes')
    return boxes


def _check_avc(stsd, tkhd):
    # Exactly one AVC sample description, referring to the single local data source.
    avc = _boxes(stsd[8:], b'avc1')[b'avc1']
    width, height = struct.unpack_from('>HH', avc, 24)
    if (stsd[:8] != struct.pack('>II', 0, 1) or avc[:8] != struct.pack('>Q', 1)
            or any(not 0 < n <= 2304 or n % 2 for n in (width, height))
            or tkhd[-8:] != struct.pack('>HHHH', width, 0, height, 0)
            or avc[42:74] != b'\x0cLavc libx264'.ljust(32, b'\0')):
        raise ValueError('Expected an even-sized libx264 comparison up to 2304x2304')
    codec = _boxes(avc[78:], b'avcC', b'pasp btrt')
    config = codec[b'avcC']
    # Four-byte NAL lengths, one SPS and one PPS. High profile's extension
    # declares 8-bit 4:2:0 with no further parameter sets.
    pps = 8 + struct.unpack_from('>H', config, 6)[0]
    count, size = struct.unpack_from('>BH', config, pps)
    extra = b'\xfd\xf8\xf8\x00' if config[1] == 100 else b''
    if (config[0] != 1 or config[1] not in (66, 77, 100) or config[4:6] != b'\xff\xe1'
            or not 12 <= pps <= 136 or config[8] != 0x67 or config[9:12] != config[1:4]
            or count != 1 or not 4 <= size <= 32 or config[pps + 3] != 0x68
            or len(config) != pps + 3 + size + len(extra) or config[pps + 3 + size:] != extra
            or (b'pasp' in codec and codec[b'pasp'] != struct.pack('>II', 1, 1))
            or (b'btrt' in codec and len(codec[b'btrt']) != 12)):
        raise ValueError('Invalid MP4 AVC configuration')
    return width, height


def _check_chunks(table, offset, sizes):
    # FFmpeg can split a single contiguous mdat into several chunks near
    # 1 MiB. Derive their sample counts from the *actual* frame boundaries.
    flags, count = struct.unpack_from('>II', table[b'stco'])
    if flags or not 1 <= count <= len(sizes):
        raise ValueError('Invalid MP4 chunk count')
    starts = struct.unpack(f'>{count}I', table[b'stco'][8:])
    boundaries = {}
    for index, size in enumerate(sizes):
        boundaries[offset] = index
        offset += size
    indices = [boundaries.get(pos, -1) for pos in starts] + [len(sizes)]
    if indices[0] != 0:
        raise ValueError('Invalid first MP4 chunk')
    runs = []
    for chunk, (first, end) in enumerate(zip(indices, indices[1:]), 1):
        if end <= first:
            raise ValueError('Unaligned or unordered MP4 chunk')
        if not runs or end - first != runs[-1][1]:
            runs.append((chunk, end - first, 1))
    expected = struct.pack('>II', 0, len(runs)) + b''.join(struct.pack('>3I', *run) for run in runs)
    if table[b'stsc'] != expected:
        raise ValueError('Invalid MP4 sample-to-chunk mapping')


def _check_samples(table, mdat, offset, frames):
    # Account for every byte and require one video slice per sample (no SEI/user data).
    sizes = table[b'stsz']
    flags, fixed, count = struct.unpack_from('>III', sizes)
    if flags or count != frames or (fixed and len(sizes) != 12):
        raise ValueError('Invalid MP4 sample table')
    sizes = [fixed] * frames if fixed else struct.unpack(f'>{frames}I', sizes[12:])
    _check_chunks(table, offset, sizes)
    keyframes = []
    for i, size in enumerate(sizes, 1):
        length, header = struct.unpack_from('>IB', mdat)
        if not 6 <= size <= len(mdat) or length != size - 4 or header not in (0x65, 0x41, 0x01):
            raise ValueError('Invalid H.264 frame or unexpected metadata')
        if header == 0x65:
            keyframes.append(i)
        mdat = mdat[size:]
    if mdat or not keyframes or keyframes[0] != 1:
        raise ValueError('Missing MP4 keyframe or trailing bytes')
    if len(keyframes) != frames or b'stss' in table:
        if table.get(b'stss') != struct.pack(f'>{len(keyframes) + 2}I', 0, len(keyframes), *keyframes):
            raise ValueError('Invalid MP4 keyframe index')


def check_mp4(data):
    """Return width, height and frame count. Check container and framing, not decoded pixels."""
    if not isinstance(data, bytes) or not 0 < len(data) <= MAX_FILE:
        raise ValueError('Expected an MP4 clip up to 10 MiB')
    try:
        root = _boxes(memoryview(data), b'ftyp moov free mdat')
        if root[b'ftyp'] != b'isom\0\0\x02\0isomiso2avc1mp41' or root[b'free']:
            raise ValueError('Expected a faststart MP4 without padding')
        movie = _boxes(root[b'moov'], b'mvhd trak', b'udta')
        # -fflags +bitexact can still leave an empty iTunes metadata wrapper.
        if b'udta' in movie:
            meta = _boxes(movie[b'udta'], b'meta')[b'meta']
            tags = _boxes(meta[4:], b'hdlr ilst')
            if meta[:4] != bytes(4) or tags[b'hdlr'] != bytes(8) + b'mdirappl' + bytes(9) or tags[b'ilst']:
                raise ValueError('Unexpected MP4 metadata')
        track = _boxes(movie[b'trak'], b'tkhd edts mdia')
        media = _boxes(track[b'mdia'], b'mdhd hdlr minf')
        info = _boxes(media[b'minf'], b'vmhd dinf stbl')
        dref = _boxes(info[b'dinf'], b'dref')[b'dref']
        if (media[b'hdlr'] != bytes(8) + b'vide' + bytes(12) + b'VideoHandler\0'
                or info[b'vmhd'] != struct.pack('>3I', 1, 0, 0)
                or dref != struct.pack('>III4sI', 0, 1, 12, b'url ', 1)):
            raise ValueError('Expected a single self-contained video track')
        table = _boxes(info[b'stbl'], b'stsd stts stsc stsz stco', b'stss ctts')
        flags, entries, frames, tick = struct.unpack('>4I', table[b'stts'])
        ms = (frames * 1000 + 23) // 24
        mvhd, tkhd = movie[b'mvhd'], track[b'tkhd']
        edit = _boxes(track[b'edts'], b'elst')[b'elst']
        version, edits, duration, delay, rate = struct.unpack('>5I', edit)
        if (flags or entries != 1 or not 24 <= frames <= 6 * 24 or not tick
                or media[b'mdhd'] != struct.pack('>5IHH', 0, 0, 0, 24 * tick, frames * tick, 0x55c4, 0)
                or len(mvhd) != 100 or mvhd[:20] != struct.pack('>5I', 0, 0, 0, 1000, ms)
                or len(tkhd) != 84 or tkhd[:24] != struct.pack('>6I', 3, 0, 0, 1, 0, ms)
                or version or edits != 1 or duration != ms or delay not in (0, tick, 2 * tick) or rate != 65536):
            raise ValueError('Expected a 24 fps MP4 of one to six seconds')
        # B-frames can be stored out of presentation order, but the edit must
        # still expose exactly the same 24 fps timeline, without gaps or repeats.
        if delay or b'ctts' in table:
            offsets = table[b'ctts']
            flags, entries = struct.unpack_from('>II', offsets)
            if flags or entries > frames or len(offsets) != 8 + entries * 8:
                raise ValueError('Invalid MP4 frame offsets')
            times = []
            for count, offset in struct.iter_unpack('>II', offsets[8:]):
                if not 1 <= count <= frames - len(times):
                    raise ValueError('Invalid MP4 frame count')
                for _ in range(count):
                    times.append(len(times) * tick + offset - delay)
            if sorted(times) != [i * tick for i in range(frames)]:
                raise ValueError('Invalid MP4 frame timing')
        width, height = _check_avc(table[b'stsd'], tkhd)
        _check_samples(table, root[b'mdat'], len(data) - len(root[b'mdat']), frames)
        return width, height, frames
    except (IndexError, KeyError, struct.error):
        raise ValueError('Malformed MP4 comparison') from None


def unpack(bundle, number, *, public_ui_only=False):
    """Revalidate on the client, at the SSH boundary, and when using staged notes."""
    if isinstance(bundle, dict) and 'no_visual' in bundle:
        annotated_notes(bundle.get('notes'), bundle['no_visual'])
        # A reviewed text-only plan has neither files nor an IPA digest. Its
        # public explanations still travel atomically with the exact build's copy.
        if set(bundle) == {'build_number', 'notes', 'no_visual'}:
            if public_ui_only or bundle['build_number'] != number or not re.fullmatch('[0-9]+', number):
                raise ValueError('Expected reviewed notes for this exact TestFlight build')
            return {}
    keys = {'schema', 'build_number', 'ipa_sha256', 'notes', 'cards', 'reviewed'}
    if (not isinstance(bundle, dict) or set(bundle) - {'public_discord_ui', 'no_visual'} != keys
            or type(bundle.get('public_discord_ui', False)) is not bool
            or type(bundle['schema']) is not int or bundle['reviewed'] is not True or bundle['build_number'] != number
            or not isinstance(bundle['ipa_sha256'], str) or not re.fullmatch('[0-9a-f]{64}', bundle['ipa_sha256'])
            or not re.fullmatch('[0-9]+', number) or not isinstance(bundle['notes'], str)
            or not 1 <= len(bundle['notes']) <= 4000 or not bundle['notes'].strip()):
        raise ValueError('Expected a reviewed visual bundle for this exact TestFlight build')
    if public_ui_only and not bundle.get('public_discord_ui'):
        raise ValueError('No public Discord review for these comparisons')
    cards = bundle['cards']
    if not isinstance(cards, list) or not 1 <= len(cards) <= 10 or not all(isinstance(c, dict) for c in cards):
        raise ValueError('Missing comparison files')
    formats = ['mp4' if 'mp4' in c else 'png' for c in cards]
    if bundle['schema'] != (2 if 'mp4' in formats else 1):
        raise ValueError('Comparison files do not match the reviewed bundle schema')
    validate_cards([{k: v for k, v in c.items() if k != fmt} for c, fmt in zip(cards, formats)])
    embeds, files, videos = [], [], []
    total = 0
    for card, fmt in zip(cards, formats):
        if not isinstance(card.get(fmt), str) or len(card[fmt]) > 4 * ((MAX_FILE + 2) // 3):
            raise ValueError('Missing or oversized comparison file')
        data = base64.b64decode(card[fmt], validate=True)
        total += len(data)
        if total > 20 * 1024 * 1024 or hashlib.sha256(data).hexdigest() != card['sha256']:
            raise ValueError('Oversized or altered comparison files')
        if fmt == 'mp4':
            check_mp4(data)
        else:
            check_png(data)
        # The compositor never groups performance graphics with UI stills.
        # Measurements need an independent review against *public* baselines.
        if public_ui_only and card['slug'].startswith('perf-'):
            continue
        name = f"mobile-{number}-{card['slug']}-{card['sha256'][:16]}.{fmt}"
        files.append((name, data))
        if fmt == 'mp4':
            videos.append({'filename': name, 'description': card['description']})
        else:
            embeds.append({'title': card['title'], 'description': card['description'],
                           'image': {'url': f'attachment://{name}'}})
    if not files:
        return {}
    media = {'files': files, 'embeds': embeds}
    if videos:
        media['videos'] = videos
    return media


def read_bundle(stream):
    raw = stream.read(MAX_BUNDLE + 1)
    if len(raw) > MAX_BUNDLE:
        raise ValueError('Visual bundle is too large')
    return json.loads(raw)
