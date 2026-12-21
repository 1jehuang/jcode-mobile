#!/usr/bin/env python3
"""Extract Mobile's fixed filter from a checked Form DiagramRender frame.

This is an update tool, not a build dependency. It never parses a graph or
implements layout. It accepts only the reviewed term and name table below.
"""

import argparse
from collections import defaultdict
from hashlib import sha256
from pathlib import Path
import struct
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
HOST = 'f95c70800ec3abf388df0e2ff28e9b42769b555dd424eed102720f0c43c518c0'
FRAME = '38ba9dff1d074ca1adade3b59b9d04750b3439aa1fa9fe774e07f5cff321b5df'
NAMES = '16c58cc2fbf4ab8b0dab72b9aba651426a8c0eeb3a7a663db76c8efc27e51acd'
# Only the Nat representation is specialized. Recheck these definitions and
# their argument order when updating the frame, not just their spelling.
NATIVE = {'zero', 'succ', 'natRec', 'add', 'mul', 'natSub', 'leb', 'beq'}


def checked_frame(root):
    host = root / 'form'
    if sha256(host.read_bytes()).hexdigest() != HOST:
        raise ValueError('unreviewed Form host')
    with tempfile.TemporaryDirectory() as d:
        out = Path(d) / 'render.bin'
        log = subprocess.check_output(
            [host, '--proof-frame', 'FormLang/DiagramRender.form', out],
            cwd=root, env={'PATH': ''}, timeout=120,
        )
        data = out.read_bytes()
    verdicts = b''.join(log.splitlines(keepends=True)[:-1])
    if sha256(data).hexdigest() != FRAME or sha256(verdicts).hexdigest() != NAMES:
        raise ValueError('unreviewed DiagramRender term frame or declaration names')
    names = [line.split()[1] for line in verdicts.decode('ascii').splitlines()]
    for name in ('filter_sound', 'd_render_iff', 'd_reject_iff'):
        if f'checked {name} by term\n'.encode() not in verdicts:
            raise ValueError(f'missing verdict: {name}')
    return names, data


def decode(names, data):
    """Form's one-based global and de Bruijn references, in postfix order."""
    (count,) = struct.unpack_from('<Q', data)
    assert len(data) == 8 + 16 * count
    decls = {}
    stack = []
    for op, n in struct.iter_unpack('<QQ', data[8:]):
        if op == 0:
            stack.append(('Prop', 'Type')[n])
        elif op == 1:
            stack.append(n)
        elif op == 2:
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


def unroll(term, tag):
    args = []
    while isinstance(term, tuple) and term[0] == tag:
        args.append(term[1])
        term = term[2]
    return args, term


def spine(term):
    args = []
    while isinstance(term, tuple) and term[0] == 'app':
        args.append(term[2])
        term = term[1]
    return term, args[::-1]


def erased(domain):
    # Type parameters and recursor motives are the only erased arguments
    # in this fragment. Never pass an erased variable to runtime code.
    return unroll(domain, 'pi')[1] == 'Type'


def apply(head, args):
    tokens = [head]
    for arg in args:
        tokens.extend(arg)
        tokens.append('@')
    return tokens


def applications(arity, code):
    """Share repeated subterms (Form expands lets), e.g. ranking a graph once.

    Arguments occupy the first slots. Each pair creates the next slot.
    The last token is the result, possibly an alias or a projection.
    """
    stack, pairs = [], {}
    for token in code:
        if token == '@':
            arg, fn = stack.pop(), stack.pop()
            stack.append(pairs.setdefault((fn, arg), f'${arity + len(pairs)}'))
        else:
            stack.append(f'${token}' if isinstance(token, int) else token)
    assert len(stack) == 1
    return ' '.join([item for pair in pairs for item in pair] + stack)


class Extract:
    def __init__(self, decls):
        self.decls = decls
        self.constructors = defaultdict(list)
        for name, (typ, body) in decls.items():
            if body == '%ctor':
                family, _ = spine(unroll(typ, 'pi')[1])
                self.constructors[family].append(name)
        self.rules = {}
        self.seen = set(NATIVE)

    def constructor(self, name, domains, result):
        # A value takes one case per constructor. Call the selected case on
        # the fields, then on the folds of its directly recursive fields.
        family, _ = spine(result)
        cases = self.constructors[family]
        fields = [d for d in domains if not erased(d)]
        n = len(fields)
        branches = [[i + n] for i in range(len(cases))]
        args = [[i] for i in range(n)]
        args.extend(apply(i, branches) for i, d in enumerate(fields) if spine(d)[0] == family)
        self.rules[name] = (n + len(cases), apply(n + cases.index(name), args))

    def global_rule(self, name):
        if name in self.seen:
            return
        self.seen.add(name)
        typ, body = self.decls[name]
        domains, result = unroll(typ, 'pi')
        if body == '%ctor':
            self.constructor(name, domains, result)
        elif body == '%rec':
            family, _ = spine(domains[-1])
            n = len(self.constructors[family])
            assert n and sum(not erased(d) for d in domains) == n + 1
            self.rules[name] = (n + 1, apply(n, [[i] for i in range(n)]))
        elif body in ('%proof', '%type') or result in ('Type', 'Prop'):
            raise ValueError(f'noncomputational dependency: {name}')
        else:
            self.function(name, body, [])

    def function(self, name, term, scope):
        # Lambda lift: capture just the outer variables the body uses.
        domains, body = unroll(term, 'lambda')
        env = scope.copy()
        for d in domains:
            env.append(None if erased(d) else len(env))
        code = self.expression(name, body, env)
        captures = [i for i in scope if i is not None and i in code]
        args = captures + [i for i in env[len(scope):] if i is not None]
        self.rules[name] = (len(args), [args.index(x) if isinstance(x, int) else x for x in code])
        return apply(name, [[i] for i in captures])

    def expression(self, owner, term, env):
        head, args = spine(term)
        if isinstance(head, str):
            self.global_rule(head)
            domains, _ = unroll(self.decls[head][0], 'pi')
            args = [a for i, a in enumerate(args) if i >= len(domains) or not erased(domains[i])]
            code = [head]
        elif isinstance(head, int):
            var = env[-head]
            assert var is not None
            code = [var]
        else:
            assert head[0] == 'lambda'
            name = f'{owner}.{len(self.rules)}'
            code = self.function(name, head, env)
        for arg in args:
            code.extend(self.expression(owner, arg, env))
            code.append('@')
        return code

    def generate(self):
        for name in ('yes', 'no', 'nilL', 'consL', 'filterMain'):
            self.global_rule(name)
        rows = [
            '# Modified FormLang extraction. See assets/FormLang-LICENSE.txt.',
            f'# DiagramRender frame SHA-256 {FRAME}',
            '# Generated by export.py: name arity [function argument]* result. $i indexes args then applications.',
        ]
        for name, (arity, body) in self.rules.items():
            rows.append(f'{name} {arity} {applications(arity, body)}')
        return ('\n'.join(rows) + '\n').encode('ascii')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('form_checkout', type=Path)
    parser.add_argument('--check', action='store_true', help='reject stale output instead of writing')
    args = parser.parse_args()
    root = args.form_checkout.resolve()
    terms = Extract(decode(*checked_frame(root))).generate()
    notice = (b'Modified: extracted DiagramRender computation for Jcode Mobile.\n\n'
              + (root / 'LICENSE').read_bytes())
    files = [(HERE / 'src/diagram.terms', terms),
             (HERE.parent.parent / 'assets/FormLang-LICENSE.txt', notice)]
    for name in ('retry', 'build', 'labels'):
        source = root / f'examples/mermaid/{name}.mmd'
        svg = subprocess.check_output(
            [root / 'form', '--filter', 'FormLang/DiagramRender.form', source],
            cwd=root, env={'PATH': ''}, timeout=120,
        )
        files.append((HERE / 'tests/fixtures' / source.name, source.read_bytes()))
        files.append((HERE / 'tests/fixtures' / f'{name}.svg', svg))
    for path, data in files:
        if args.check:
            if path.read_bytes() != data:
                raise SystemExit(f'stale: {path}')
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    print(f'DiagramRender: {len(terms):,} bytes, sha256 {sha256(terms).hexdigest()}')


if __name__ == '__main__':
    main()
