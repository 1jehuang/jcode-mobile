"""Transport only reviewed, public-safe PNG cards to the single TestFlight sender.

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


MAX_BUNDLE = 28 * 1024 * 1024  # JSON with up to 20 MiB of base64-encoded images


def public_media(number):
    embeds = release_embeds('mobile', f'build-{number}')
    return {'embeds': embeds} if embeds else {}


def fingerprint(media):
    # Internal attachment names and gallery URLs include the PNG content hash.
    return hashlib.sha256(json.dumps(media['embeds'], sort_keys=True).encode()).hexdigest()


def matches(message, embeds):
    """Discord replaces attachment:// references with signed CDN image URLs."""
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
    return True


def preview(media):
    for embed in media.get('embeds', []):
        print(f"  Comparison: {embed['title']} ({embed['image']['url']})")


def check_png(data):
    """Accept only the compositor's RGB PNG, with no comments, profiles or trailing bytes."""
    if (not 45 <= len(data) <= 10 * 1024 * 1024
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


def unpack(bundle, number):
    """Revalidate on the client, at the SSH boundary, and when using staged notes."""
    if (not isinstance(bundle, dict) or set(bundle) != {'schema', 'build_number', 'ipa_sha256', 'notes', 'cards', 'reviewed'}
            or bundle['schema'] != 1 or bundle['reviewed'] is not True or bundle['build_number'] != number
            or not isinstance(bundle['ipa_sha256'], str) or not re.fullmatch('[0-9a-f]{64}', bundle['ipa_sha256'])
            or not re.fullmatch('[0-9]+', number) or not isinstance(bundle['notes'], str)
            or not 1 <= len(bundle['notes']) <= 4000 or not bundle['notes'].strip()):
        raise ValueError('Expected a reviewed visual bundle for this exact TestFlight build')
    cards = bundle['cards']
    if not isinstance(cards, list) or not all(isinstance(c, dict) and isinstance(c.get('png'), str) for c in cards):
        raise ValueError('Missing comparison files')
    validate_cards([{k: v for k, v in card.items() if k != 'png'} for card in cards])
    embeds, files = [], []
    total = 0
    for card in cards:
        data = base64.b64decode(card['png'], validate=True)
        total += len(data)
        if total > 20 * 1024 * 1024 or hashlib.sha256(data).hexdigest() != card['sha256']:
            raise ValueError('Oversized or altered comparison files')
        check_png(data)
        name = f"mobile-{number}-{card['slug']}-{card['sha256'][:16]}.png"
        files.append((name, data))
        embeds.append({'title': card['title'], 'description': card['description'],
                       'image': {'url': f'attachment://{name}'}})
    return {'files': files, 'embeds': embeds}


def read_bundle(stream):
    raw = stream.read(MAX_BUNDLE + 1)
    if len(raw) > MAX_BUNDLE:
        raise ValueError('Visual bundle is too large')
    return json.loads(raw)
