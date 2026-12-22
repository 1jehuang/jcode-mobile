"""Rust back end for the closed DiagramRender term graph emitted by lower.py."""
from functools import cache
from itertools import count

from lower import Type, children, expr, free, recurs


def args(xs):
    return '(' + ', '.join(map(str, xs)) + ')'


def arm(t, name, vals):
    if name == 'pair':
        return args(vals)
    if name in ('zero', 'none', 'nilL'):
        return 'None'
    if name in ('succ', 'some'):
        return 'Some' + args(vals)
    if name == 'consL':
        return 'Some(' + args(vals) + ')'
    if name in ('yes', 'no'):
        return 'true' if name == 'yes' else 'false'
    if name == 'unit':
        return '()'
    if t.name == 'DSvgDoc':
        t = 'Doc'
    return f'{t}::{name}' + (args(vals) if vals else '')


def prim(name, xs):
    # No unchecked host addition, underflow or division by zero.
    methods = {
        'beq': '{0} == {1}', 'leb': '{0} <= {1}',
        'succ': 'nat({0}.checked_add(1)?)?', 'add': 'nat({0}.checked_add({1})?)?',
        'mul': 'nat({0}.checked_mul({1})?)?', 'natSub': '{0}.saturating_sub({1})',
        'natDiv': '{0}.checked_div({1}).unwrap_or(0)',
        'natMod': '{0}.checked_rem({1}).unwrap_or({0})',
        'getO': 'self.get({0}, {1})?', 'length': 'self.len({0})',
        'append': 'self.append({0}, {1})?',
    }
    return methods[name].format(*xs)


def simple(t, op, name, xs):
    if op == 'call':
        return f'self.{name}{args(xs)}?'
    if op == 'prim':
        return prim(name, xs)
    assert op == 'ctor'
    if name == 'consL':
        return f'self.cons{args(xs)}?'
    if name == 'nilL':
        return 'List::NIL'
    if t.name == 'DSvgDoc':
        return f'self.cons({arm(t, name, xs)}, List::NIL)?'
    return arm(t, name, xs)


def fixed_literal(x):
    """Only a closed Form List Nat of ASCII bytes may be stored statically."""
    data = []
    while x.op == 'ctor' and x.args[0] == 'consL':
        _, h, x = x.args
        if h.op != 'num' or not 0 <= h.args[0] <= 127:
            raise ValueError('nonliteral or non-ASCII dsFixed byte')
        data.append(h.args[0])
    if x.op != 'ctor' or x.args[0] != 'nilL':
        raise ValueError('dynamic dsFixed, review document representation')
    text = ''.join(chr(d) if 32 <= d < 127 and d not in (34, 92) else f'\\x{d:02x}' for d in data)
    return f'b"{text}"'


def linear(x, uid):
    """Can this step finish or tail-call with at most a list prefix?"""
    if not recurs(x, uid) or x.op == 'again' and x.args[0] is uid:
        return True
    if x.op == 'case':
        return not recurs(x.args[0], uid) and all(linear(v, uid) for _, _, v in x.args[1])
    if x.op in ('prim', 'ctor') and x.args[0] in ('append', 'consL'):
        return not recurs(x.args[1], uid) and linear(x.args[2], uid)
    return False


def visits_all(x, uid):
    """Does every path of this linear step demand the tail?"""
    if x.op == 'again':
        return x.args[0] is uid
    if x.op == 'case':
        return all(visits_all(v, uid) for _, _, v in x.args[1])
    if x.op in ('prim', 'ctor') and x.args[0] in ('consL', 'append'):
        return visits_all(x.args[2], uid)
    return False


def prefixes(x, uid):
    """List prefixes emitted on the way down to a linear recursive call."""
    if not recurs(x, uid) or x.op == 'again':
        return
    if x.op == 'case':
        for _, _, body in x.args[1]:
            yield from prefixes(body, uid)
    else:
        op, item, rest = x.args
        yield op, item
        yield from prefixes(rest, uid)


@cache
def demanded(x):
    """Ordered subexpressions evaluated unconditionally, not suspended arms."""
    if x.op in ('var', 'num', 'again'):
        return ()
    if x.op == 'case':
        deps = (x.args[0],)
    elif x.op == 'fold':
        deps = x.args[:2]
    else:
        deps = x.args
    items = dict.fromkeys(y for c in children(deps) for y in demanded(c))
    if x.op in ('call', 'fold', 'case', 'prim'):
        items[x] = None
    return tuple(items)


class Block:
    def __init__(self, parent, bindings=(), records=None, literals=None):
        self.literals = parent.literals if parent else literals
        self.records = parent.records if parent else records
        self.ids = parent.ids if parent else count()
        self.names = parent.names.copy() if parent else {}
        self.lines = []
        self.cost = 0
        for x in bindings:
            self.names[x] = self.new()

    def new(self):
        return f'_v{next(self.ids)}'

    def finish(self, result):
        lines = [f'self.pay({max(self.cost, 1)})?;', *self.lines, result]
        return '{\n' + '\n'.join('    ' + line.replace('\n', '\n    ') for line in lines) + '\n}'

    def value(self, x):
        if x not in self.names:
            if x.op == 'num':
                assert 0 <= x.args[0] < 2**31
                return f'{x.args[0]}u32'
            if x.op == 'field':
                return self.value(x.args[0]) + '.' + str(x.args[1])
            if x.op == 'var':
                raise ValueError(f'variable not in scope: {x.type}')
            if x.op == 'case':
                rhs = self.case(x, lambda b, v: b.value(v))
            elif x.op == 'fold':
                rhs = self.fold(x)
            elif x.op == 'again':
                raise ValueError('unbound recursive call')
            else:
                n, *params = x.args
                if x.op == 'ctor' and x.type.name in self.records:
                    rhs = str(x.type) + args(self.value(a) for a in params)
                elif x.op == 'ctor' and n == 'dsFixed':
                    data, = params
                    literal = fixed_literal(data)
                    # The pool cell stays small even on 64-bit targets. No
                    # fixed byte list or fat slice pointer per occurrence.
                    index = self.literals.setdefault(literal, len(self.literals))
                    rhs = simple(x.type, x.op, n, [str(index)])
                else:
                    rhs = simple(x.type, x.op, n, [self.value(a) for a in params])
            self.cost += 1
            v = self.names[x] = self.new()
            self.lines.append(f'let {v}: {x.type} = {rhs};')
        return self.names[x]

    def case(self, x, callback):
        scrut, arms = x.args
        v = self.value(scrut)
        if scrut.type.name == 'List':
            v = f'self.parts({v})'
        elif scrut.type.name == 'Nat':
            v += '.checked_sub(1)'
        # Share work such as row maxima across a pitch choice and the
        # returned record. Never lift something used by just one arm.
        first, *others = [demanded(body) for _, _, body in arms]
        shared = set(first).intersection(*others)
        for item in first:
            if item in shared and free(item) <= self.names.keys():
                self.value(item)
        out = [f'match {v} {{']
        for name, vs, body in arms:
            b = Block(self, vs)
            pat = arm(scrut.type, name, [b.names[t] for t in vs])
            part = b.finish(callback(b, body))
            out.append(f'    {pat} => ' + part.replace('\n', '\n    ') + ',')
        return '\n'.join(out + ['}'])

    def invariant(self, node):
        if node in self.names or node.op in ('var', 'num'):
            return
        if free(node) <= self.names.keys():
            self.value(node)
        elif node.op == 'case':
            # Do not force a suspended branch just to share its values.
            self.invariant(node.args[0])
        elif node.op == 'fold':
            self.invariant(node.args[0])
            for x in node.args[1]:
                self.invariant(x)
        else:
            for x in children(node.args):
                self.invariant(x)

    def fold(self, fold):
        scrut, initial, uid, params, arms = fold.args
        x = self.value(scrut)
        initial = tuple(self.value(a) for a in initial)
        if scrut.type.name == 'DSvgDoc':
            return self.document(x, initial, uid, params, arms)
        (_, _, z), (_, fields, step) = arms
        self.invariant(step)
        # A full map/filter can save input indices and build the result
        # exactly once. Keep short-circuiting and stateful folds forward.
        if linear(step, uid) and (params or not visits_all(step, uid)):
            return self.forward(fold, x, initial)
        calls = recurs(step, uid)
        if all(r.args[2] == params for r in calls):
            return self.back(fold, x, initial, calls)
        # A curried right fold that threads indices left to right, such
        # as writing SVG rows. Collect f(a, recur(...)) actions on descent
        # and apply them in reverse order to the completed suffix.
        if (step.op != 'call' or len(step.args) != 3 or calls != {step.args[2]}
                or recurs(step.args[1], uid)):
            raise ValueError('unsupported non-tail recurrence: ' + str(fold.type))
        return self.forward(fold, x, initial, True)

    def back(self, fold, x, initial, calls):
        scrut, _, uid, params, ((_, _, z), (_, fields, step)) = fold.args
        tmp = Block(self)
        tmp.names.update(zip(params, initial, strict=True))
        val = tmp.value(z)
        self.lines += tmp.lines
        self.cost += tmp.cost
        acc = self.new()
        self.lines.append(f'let mut {acc}: {fold.type} = {val};')
        b = Block(self, fields)
        b.names.update(zip(params, initial, strict=True))
        for r in calls:
            b.names[r] = acc
        slots = [b.names[v] for v in fields]
        if scrut.type.name == 'List':
            mark = self.new()
            self.lines.append(f'let {mark} = self.save({x})?;')
            loop = f'while let Some{args([args(slots)])} = self.rewind::<{fields[0].type}>({mark})'
        else:
            assert scrut.type.name == 'Nat'
            loop = f'for {slots[0]} in 0..{x}'
        assign = b.finish(f'{acc} = {b.value(step)};')
        self.lines.append(f'{loop} {assign}')
        return acc

    def forward(self, fold, x, initial, actions=False):
        scrut, _, uid, params, ((_, _, z), (_, fields, step)) = fold.args
        cursor = self.new()
        vals = [self.new() for t in params]
        for v, a in zip([cursor] + vals, [x, *initial], strict=True):
            self.lines.append(f'let mut {v} = {a};')
        parts = () if actions else tuple(prefixes(step, uid))
        prefix = self.new() if actions or parts else None
        # Unchanged prefix (e.g. a list update): save only the input
        # indices and rebuild it once onto the returned suffix.
        keep = bool(parts) and scrut.type.name == 'List' and all(
            op == 'consL' and item is fields[0] for op, item in parts)
        if keep:
            self.lines.append(f'let {prefix} = self.stack.len();')
        elif prefix:
            typ = f'List<{step.args[1].type}>' if actions else fold.type
            self.lines.append(f'let mut {prefix}: {typ} = List::NIL;')
        b = Block(self, fields)
        b.names.update(zip(params, vals, strict=True))
        if scrut.type.name == 'List':
            split = f'self.parts({cursor})'
            pat = args(b.names[v] for v in fields)
        else:
            assert scrut.type.name == 'Nat'
            split = cursor + '.checked_sub(1)'
            pat = b.names[fields[0]]
        done = Block(b)
        end = done.finish(f'break {done.value(z)};')
        b.lines.append(f'let Some({pat}) = {split} else {end};')

        def tail(block, node):
            if not recurs(node, uid):
                return f'break {block.value(node)};'
            if node.op == 'again':
                assert node.args[:2] == (uid, fields[-1])
                lhs = [cursor] + vals
                rhs = [block.names[fields[-1]]] + [block.value(v) for v in node.args[2]]
                return f'{args(lhs)} = {args(rhs)};' if vals else f'{cursor} = {rhs[0]};'
            if node.op == 'case':
                return block.case(node, tail)
            op, arg, rest = node.args
            if keep:
                block.cost += 1
                block.lines.append(f'self.push({cursor}.0)?;')
            else:
                value = block.value(arg)
                push = 'cons' if op == 'consL' or actions else 'reverse_into'
                block.lines.append(f'{prefix} = self.{push}({value}, {prefix})?;')
            return tail(block, rest)

        loop = 'loop ' + b.finish(tail(b, step))
        if not prefix:
            return loop
        result = self.new()
        binding = 'let mut' if actions else 'let'
        self.lines.append(f'{binding} {result}: {fold.type} = {loop};')
        if actions:
            run = step.args[0]
            self.lines.append(f'while let Some((a, rest)) = self.parts({prefix}) {{\n'
                              f'    {result} = self.{run}(a, {result})?;\n    {prefix} = rest;\n}}')
            return result
        finish = 'restore' if keep else 'reverse_into'
        return f'self.{finish}({prefix}, {result})?'

    def document(self, x, initial, uid, params, arms):
        # Check the join equation is exactly left(right(suffix)). Visit the
        # right child first and save only the left index, never a native call.
        join, (l, r), both = arms[-1]
        assert join == 'dsJoin' and len(params) == 1
        assert both is expr(both.type, 'again', uid, l, (expr(both.type, 'again', uid, r, params),))
        self.lines += [f'let mut doc = {x};', f'let mut out = {initial[0]};', 'let base = self.stack.len();']
        loop = ['loop {', '    self.pay(1)?;', '    out = match self.cell(doc)?.head {']
        for name, vs, body in arms[:-1]:
            b = Block(self, vs)
            b.names[params[0]] = 'out'
            pat = arm(Type('DSvgDoc'), name, [b.names[t] for t in vs])
            if name == 'dsFixed':
                data, = vs
                # Resolve a static index only where Form appends these exact
                # bytes, in order, to the current suffix.
                assert body is expr(body.type, 'prim', 'append', data, params[0])
                s = b.finish(f'self.prepend(FIXED.get({b.names[data]} as usize)?, out)?')
            else:
                s = b.finish(b.value(body))
            loop.append('        ' + pat + ' => ' + s.replace('\n', '\n        ') + ',')
        loop += ['        Doc::dsJoin(a, b) => { self.push(a.0)?; doc = b; continue; }',
                 '    };', '    if self.stack.len() == base { break out; }',
                 '    doc = List(self.stack.pop()?, PhantomData);', '}']
        return '\n'.join(loop)


def generate(p, frame):
    records = {t.name for t, cases in p.types.items() if len(cases) == 1 and t.name not in ('Unit', 'Prod')}
    lines = ['// Modified FormLang extraction. See assets/FormLang-LICENSE.txt.',
             '// Generated by export.py from filterMain. Do not edit.',
             f'// DiagramExtraction frame SHA-256 {frame}',
             '#![allow(non_snake_case, non_camel_case_types)]',
             '#![allow(clippy::enum_variant_names, clippy::type_complexity, clippy::too_many_arguments)]',
             'use super::*;', 'type DSvgDoc = List<Doc>;', '']
    pools = {'Doc', 'DSvgDoc'}
    for t, cases in p.types.items():
        if t.name == 'List':
            pools.add(str(t.args[0]))
        elif t.name not in ('Option', 'Bit', 'Nat', 'Prod', 'Unit'):
            lines.append('#[derive(Clone, Copy)]')
            if len(cases) == 1:
                lines.append(f'struct {t}' + args(cases[0][1]) + ';')
            else:
                name = 'Doc' if t.name == 'DSvgDoc' else t.name
                lines.append('enum ' + name + ' {')
                for c, fs in cases:
                    if c == 'dsFixed':
                        assert t.name == 'DSvgDoc' and tuple(map(str, fs)) == ('List<u32>',)
                        fs = ('u32',)
                    lines.append(f'    {c}' + (args(fs) if fs else '') + ',')
                lines.append('}')
    lines.append('pools! {')
    lines.extend(f'    p{i}: {t},' for i, t in enumerate(sorted(pools)))
    lines += ['}', 'impl Machine {']
    literals = {}
    for name, (params, body) in p.methods.items():
        b = Block(None, params, records, literals)
        val = b.value(body)
        signature = args(['&mut self'] + [f'{b.names[v]}: {v.type}' for v in params])
        public = 'pub(super) ' if name == 'filterMain' else ''
        code = b.finish(f'Some({val})')
        lines.append(f'    {public}fn {name}{signature} -> Option<{body.type}> ' + code.replace('\n', '\n    '))
    lines += ['}', 'const FIXED: &[&[u8]] = &[']
    lines.extend(f'    {s},' for s in literals)
    lines.append('];')
    return '\n'.join(lines) + '\n'
