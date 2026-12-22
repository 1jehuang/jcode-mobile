#!/usr/bin/env python3
"""Extract the offline Mobile renderer from the pinned Form filter.

An update/check tool, not a build dependency. No parser, layout rules or
fixture answers are compiled from Python. See README.md for trust boundaries.
"""
import argparse
from hashlib import sha256
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

from emit import generate
from lower import Lower


HERE = Path(__file__).resolve().parent
HOST = 'f95c70800ec3abf388df0e2ff28e9b42769b555dd424eed102720f0c43c518c0'
# Review definitions, constructor order, arithmetic and the checked
# replacement statements before changing any of these pins.
FRAME = '14d38c461bb2935da16bd7784f071bc121f3740f0650010563fc05afc23bde2d'
NAMES = '97f8e89660a0f6270bb6344995a4c1fe468e55d61ee76b0fd79f766c05009cd0'
CHAT_FRAME = 'dd0cf4397c3c8a3540198167f3b80049aea6fea818cee3934fba9a018baf69fb'
CHAT_NAMES = '48332400f74a62dd57788ee01d05aa6151119b96691069ea5d406074cb5fb981'
CHAT_FIXTURES = {
    'chat.mmd': '18a4e94a17cd2855c0c0a77866e8855adb60074d136e1a2de37dd5dd8a909d03',
    'chat.svg': 'aa10fbe0c54230d6f1048e6796b09c141fdd9ea28d78bcac84b4a1c1b1073466',
}


def checked_frame(root, module, frame_digest, names_digest, laws):
    with tempfile.TemporaryDirectory(dir=os.getenv('JCODE_SCRATCH_DIR') or None) as d:
        out = Path(d) / 'checked.bin'
        log = subprocess.check_output(
            [root / 'form', '--proof-frame', f'FormLang/{module}.form', out],
            cwd=root, env={'PATH': ''}, timeout=180,
        )
        data = out.read_bytes()
    # The final status line contains the temporary file name.
    verdicts = b''.join(log.splitlines(keepends=True)[:-1])
    if sha256(data).hexdigest() != frame_digest or sha256(verdicts).hexdigest() != names_digest:
        raise ValueError(f'unreviewed {module} frame or ordered name table')
    names = [line.split()[1] for line in verdicts.decode('ascii').splitlines()]
    if verdicts != ''.join(f'checked {name} by term\n' for name in names).encode():
        raise ValueError('all declarations must be checked by term without axioms')
    decls = decode(names, data)
    for name in laws.split():
        if decls[name][1] != '%proof':
            raise ValueError(f'missing theorem: {name}')
    return decls


def decode(names, data):
    """Form's one-based global and de Bruijn references, in postfix order."""
    (count,) = struct.unpack_from('<Q', data)
    assert len(data) == 8 + 16 * count and len(set(names)) == len(names)
    decls = {}
    stack = []
    for op, n in struct.iter_unpack('<QQ', data[8:]):
        if op == 0:
            stack.append(('Prop', 'Type')[n])
        elif op == 1:
            stack.append(n)
        elif op == 2:
            assert 0 < n <= len(decls)
            stack.append(names[n - 1])
        elif op == 3:  # opening a binder leaves its domain on the stack
            continue
        elif op in (4, 5, 6):
            rhs, lhs = stack.pop(), stack.pop()
            stack.append((('pi', 'lambda', 'app')[op - 4], lhs, rhs))
        elif op in (7, 8):
            typ, value = stack
            decls[names[len(decls)]] = (typ, value if op == 7 else '%proof')
            stack.clear()
        elif op in (10, 11, 12):
            stack.append(('%type', '%ctor', '%rec')[op - 10])
        else:
            raise ValueError(f'unsupported action {op}')
    assert len(decls) == len(names) and not stack
    return decls


def extract(root):
    if not __debug__:
        raise ValueError('run the extractor with Python assertions enabled')
    if sha256((root / 'form').read_bytes()).hexdigest() != HOST:
        raise ValueError('unreviewed Form host')
    program = checked_frame(root, 'DiagramExtraction', FRAME, NAMES,
                            'filter_sound d_render_iff d_reject_iff d_filter_preserved '
                            'dgr_one_row_mul d_price_work d_pair_optimal ds_dec_writer ds_dec_optimal '
                            'd_fast_range dex_append_nil dex_get_bound dex_member dex_intern')
    code = generate(Lower(program).run(), FRAME).encode('ascii')

    # The large fixed example exceeds the standalone normalization budget.
    # Its separate root composes smaller checked equations for this same
    # filter. Never put its graph, proposal witnesses or bytes in the app.
    chart = checked_frame(root, 'DiagramChatSample', CHAT_FRAME, CHAT_NAMES,
                          'filter_sound d_chat_parse d_chat_proposals d_chat_trace d_chat_solve '
                          'd_chat_cost d_chat_svg d_chat_filter d_chat_checked')
    assert 'filterMain' in program and 'filterMain' in chart and 'dChatSource' not in program
    for name in program.keys() & chart.keys():
        if chart[name] != program[name]:
            raise ValueError(f'chart and renderer disagree about {name}')
    return code


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('form_checkout', type=Path)
    parser.add_argument('--check', action='store_true', help='reject stale output instead of writing')
    args = parser.parse_args()
    root = args.form_checkout.resolve()
    code = extract(root)
    notice = (b'Modified: extracted DiagramRender computation for Jcode Mobile.\n\n'
              + (root / 'LICENSE').read_bytes())
    fixtures = HERE / 'tests/fixtures'
    files = [(HERE / 'src/program.rs', code),
             (HERE.parent.parent / 'assets/FormLang-LICENSE.txt', notice)]
    for name in ('retry', 'build', 'labels'):
        source = root / f'examples/mermaid/{name}.mmd'
        svg = subprocess.check_output(
            [root / 'form', '--filter', 'FormLang/DiagramRender.form', source],
            cwd=root, env={'PATH': ''}, timeout=120,
        )
        files.extend([(fixtures / source.name, source.read_bytes()), (fixtures / f'{name}.svg', svg)])
    for name, digest in CHAT_FIXTURES.items():
        data = (root / 'examples/mermaid' / name).read_bytes()
        if sha256(data).hexdigest() != digest:
            raise ValueError(f'unreviewed chat fixture: {name}')
        files.append((fixtures / name, data))
    for path, data in files:
        if args.check:
            if path.read_bytes() != data:
                raise SystemExit(f'stale: {path}')
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    print(f'DiagramRender: {len(code):,} bytes, sha256 {sha256(code).hexdigest()}')


if __name__ == '__main__':
    main()
