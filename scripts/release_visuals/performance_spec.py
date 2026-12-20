"""Measured release comparisons. Keep identical in Mobile and the website.

Offline validation and copy only. No image libraries, binaries or source checkout.
"""
from datetime import datetime
from decimal import Decimal, ROUND_HALF_UP
import re


SIZE = (1280, 720)
FRAMES = 120
TIMES = ('ns', 'µs', 'ms', 's')
RATES = ('fps', 'ops/s', 'requests/s', 'tokens/s', 'MB/s', 'MiB/s', 'builds/s')
COSTS = ('B', 'KB', 'KiB', 'MB', 'MiB', 'GB', 'GiB', 'requests', 'allocations', 'instructions', 'cycles', 'syscalls')
SIDES = ('before', 'after')


def _plain(text, limit):
    # These strings go to the artwork, Discord and HTML. No markup, URLs,
    # paths, mentions, control characters, credentials or supplied multipliers.
    return (isinstance(text, str) and 1 <= len(text) <= limit and text == text.strip()
            and re.fullmatch(r"[a-zA-Z0-9 ',.:+()&%?!·’\-]+", text)
            and not re.search(r'\b(?:sk-|Bearer |www\.)|\w+\.[a-z]{2,}\b|\w{40,}|\d\s*x\b', text, re.I))


def validate_fields(scene, slug, *, internal):
    """Validate the copy and values. The caller must pin both release IDs."""
    fields = {*SIDES, 'title', 'performance'}
    if not internal:
        fields.update(('published_at', 'entry'))
    if (not isinstance(scene, dict) or set(scene) != fields
            or not re.fullmatch('perf-[a-z0-9]+(?:-[a-z0-9]+)*', slug) or len(slug) > 64):
        raise ValueError('Expected a perf- recipe with a short plain title and the correct audience')
    if not internal:
        if not _plain(scene['entry'], 280) or not isinstance(scene['published_at'], str):
            raise ValueError('Include the exact public change and publication date')
        datetime.strptime(scene['published_at'], '%Y-%m-%dT%H:%M:%SZ')
    validate_metric(scene['title'], scene['performance'])


def validate(scene, slug, *, internal):
    """Mobile recipes are never interchangeable with other projects' notes."""
    validate_fields(scene, slug, internal=internal)
    if (not all(isinstance(scene[s], str) and re.fullmatch('build-[0-9]{1,12}', scene[s]) for s in SIDES)
            or int(scene['before'][6:]) >= int(scene['after'][6:])):
        raise ValueError('Compare two builds in increasing order')


def validate_metric(title, m):
    if not _plain(title, 36):
        raise ValueError('Expected a short, plain performance title')
    if (not isinstance(m, dict) or set(m) != {*SIDES, 'unit', 'statistic', 'runs', 'method', 'graphic'}
            or not _plain(m['method'], 46) or len(m['method']) < 10):
        raise ValueError('Include one short measurement method, not logs or custom claims')
    if (type(m['runs']) is not int or not 1 <= m['runs'] <= 999999
            or m['statistic'] not in ('single', 'median', 'mean', 'p95', 'p99', 'peak')
            or (m['runs'] == 1) != (m['statistic'] == 'single')):
        raise ValueError('Specify the shared statistic and number of runs per side')
    if m['unit'] not in TIMES + RATES + COSTS or m['graphic'] not in ('bars', 'race'):
        raise ValueError('Expected one supported unit and bars or race')
    if m['graphic'] == 'race' and m['unit'] in COSTS:
        raise ValueError('Only time or throughput can race. Use bars for resource use.')
    for side in SIDES:
        value = m[side]
        if (type(value) not in (int, float) or not 0 < value <= 999999999
                or Decimal(str(value)).as_tuple().exponent < -6):
            raise ValueError('Use positive, finite measurements in one unit, with at most six decimals')
    if max(m[s] for s in SIDES) > 1000 * min(m[s] for s in SIDES):
        raise ValueError('Too large a ratio for a linear comparison. Use text instead.')


def _number(value):
    return format(Decimal(str(value)).normalize(), 'f')


def value(m, side):
    return f"{_number(m[side])} {m['unit']}"


def winner(m):
    if m['before'] == m['after']:
        return None
    return (max if m['unit'] in RATES else min)(SIDES, key=m.get)


def fraction(m, side):
    """Both bars measure the reported quantity from zero, never its inverse."""
    return m[side] / max(m[s] for s in SIDES)


def method(m):
    sample = '1 run' if m['runs'] == 1 else f"{m['statistic']} of {m['runs']} runs"
    return f"{m['method']} · {sample} per side"


def multiple(m):
    before, after = (Decimal(str(m[side])) for side in SIDES)
    if before == after:
        return '1×, unchanged'
    # Use relative consumption for memory and counts, never “times less” or
    # a speedup. A time regression is slower, not a fractional speedup.
    if m['unit'] in TIMES:
        ratio = max(before, after) / min(before, after)
        label = 'faster' if before > after else 'slower'
    else:
        ratio = after / before
        label = 'throughput' if m['unit'] in RATES else 'baseline'
    step = Decimal('0.01') if ratio >= 1 else Decimal(1).scaleb(ratio.adjusted() - 2)
    rounded = ratio.quantize(step, rounding=ROUND_HALF_UP)
    if rounded == 1:
        return '≈1×'
    return f'{_number(rounded)}× {label}'


def caption(m):
    return f"{value(m, 'before')} → {value(m, 'after')} ({multiple(m)}). {method(m)}."


def summary(scene):
    return f"- {scene['title']}: {caption(scene['performance'])}"
