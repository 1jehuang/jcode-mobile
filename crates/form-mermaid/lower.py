"""Specialize the computational part of the pinned Form frame to direct code.

Type functions and higher-order arguments are applied here, never on the
phone. Each residual function takes and returns first-order, copyable data.
No source parsing, proof evaluation or graph heuristics belong here.
"""
from collections import defaultdict
from dataclasses import dataclass
from functools import cache


@dataclass(frozen=True)
class Type:
    name: str
    args: tuple = ()

    def arrow(self):
        inputs, result = [], self
        while result.name == '->':
            param, result = result.args
            inputs.append(param)
        return tuple(inputs), result

    def __str__(self):
        if self.name == 'Prod':
            return '(' + ', '.join(map(str, self.args)) + ')'
        name = {'Nat': 'u32', 'Bit': 'bool', 'Unit': '()'}.get(self.name, self.name)
        if self.args:
            return name + '<' + ', '.join(map(str, self.args)) + '>'
        return name


@dataclass(frozen=True, eq=False)
class Expr:
    type: Type
    op: str
    args: tuple


@cache
def expr(t, op, *args):
    if op == 'prim':
        # Reduce the defining equations on exposed constructors only. For
        # XML entities this builds directly on the selected suffix, without
        # allocating another list and traversing it just to append it.
        if args[0] == 'append':
            _, xs, ys = args
            if xs.op == 'case':
                scrut, arms = xs.args
                branches = tuple((tag, vs, expr(t, op, 'append', branch, ys))
                                 for tag, vs, branch in arms)
                return expr(t, 'case', scrut, branches)
            if xs.op == 'ctor':
                if xs.args[0] == 'nilL':
                    return ys
                cons, first, rest = xs.args
                assert cons == 'consL'
                return expr(t, 'ctor', cons, first, expr(t, op, 'append', rest, ys))
        if args[0] == 'zero':
            return expr(t, 'num', 0)
        if args[0] == 'succ' and args[1].op == 'num':
            return expr(t, 'num', args[1].args[0] + 1)
    return Expr(t, op, args)


def var(t):
    # A fresh identity, even for two parameters of the same type.
    return Expr(t, 'var', ())


def curry(arity, fn):
    def take(args):
        if len(args) == arity:
            return fn(*args)
        return lambda x: take((*args, x))
    return take(())


def apply(f, *args):
    for x in args:
        f = f(x)
    return f


def split(t, tag):
    args = []
    while isinstance(t, tuple) and t[0] == tag:
        args.append(t[1])
        t = t[2]
    return args, t


def head(t):
    while isinstance(t, tuple) and t[0] == 'app':
        t = t[1]
    return t


# Expose short-circuiting branches and the constructors of document literals.
INLINE = {'pick', 'andB', 'orB', 'notB', 'implB', 'optGet', 'drIf', 'dstAnd',
          'dstWhen', 'dgrOffset', 'dlxTag', 'drkReady', 'dgrVia',
          'dsOct', 'dsEntity', 'dPut', 'dEmpty', 'dCat'}
# Only the reviewed arithmetic and list representation are intrinsic. Even
# predicates, reverse, head and tail come from the checked eliminators.
PRIMITIVES = {'zero', 'succ', 'add', 'mul', 'natSub', 'leb', 'beq', 'natDiv',
              'natMod', 'length', 'getO', 'append'}


def replacements(decls):
    """Use only unconditional, pointwise equalities in this very frame.

    The two sides must take every bound argument exactly once, in order.
    This validates the proof statement as well as the admission verdict.
    The replacements are ordinary checked definitions, not intrinsics.
    """
    def apply_all(name, arity):
        for index in range(arity, 0, -1):
            name = ('app', name, index)
        return name

    rules = {}
    for old, new, law, inputs, result in (
        ('dRange', 'dFastRange', 'd_fast_range', ('Nat',), 'DText'),
        ('dsWriteNumber', 'dsFastNumber', 'ds_dec_writer', ('Nat', 'DText'), 'DText'),
        ('drkMember', 'dexMember', 'dex_member', ('DText', 'Nat'), 'Bit'),
        ('drIntern', 'dexIntern', 'dex_intern', ('DNode', 'Bit', ('app', 'List', 'DNode')), 'DRIndex'),
    ):
        left = apply_all(new, len(inputs))
        right = apply_all(old, len(inputs))
        statement = ('app', ('app', ('app', 'Eq', result), left), right)
        for domain in reversed(inputs):
            statement = ('pi', domain, statement)
        if decls[law] != (statement, '%proof'):
            raise ValueError('missing exact replacement equality: ' + law)
        rules[old] = new
    return rules


class Lower:
    def __init__(self, decls):
        self.decls = decls
        self.replace = replacements(decls)
        self.cases = defaultdict(list)
        self.types = {}
        self.methods = {}
        self.names = defaultdict(dict)
        self.builtins = set()
        for name, (typ, body) in decls.items():
            if body == '%ctor':
                family = head(split(typ, 'pi')[1])
                self.cases[family].append(name)

    @cache
    def eval(self, t, env=()):
        if isinstance(t, int):
            return env[-t]
        if isinstance(t, str):
            return self.global_(t)
        tag, a, b = t
        if tag == 'lambda':
            return lambda value: self.eval(b, env + (value,))
        if tag == 'pi':
            return Type('->', (self.eval(a, env), self.eval(b, env + (None,))))
        assert tag == 'app'
        return self.eval(a, env)(self.eval(b, env))

    @cache
    def global_(self, name):
        if name in self.replace:
            return self.global_(self.replace[name])
        typ, body = self.decls[name]
        domains, result = split(typ, 'pi')
        if body == '%type':
            return curry(len(domains), lambda *ts: Type(name, ts))
        if body == '%rec':
            family = head(domains[-1])
            k = len(self.cases[family])
            assert k
            return curry(len(domains), lambda *args: self.eliminate(
                family, args[-k-2], args[-k-1:-1], args[-1]))
        if body == '%proof' or result == 'Prop':
            raise ValueError('proof in executable: ' + name)
        if result == 'Type' or name in INLINE:
            return self.eval(body)
        n = 0
        while n < len(domains) and domains[n] == 'Type':
            n += 1
            typ = typ[2]
        return curry(n, lambda *ts: self.specialize(name, ts, typ, body))

    @cache
    def specialize(self, name, ts, typ, body):
        inputs, result = self.eval(typ, ts).arrow()
        if name in PRIMITIVES:
            self.builtins.add(name)
            return curry(len(inputs), lambda *args: expr(result, 'prim', name, *args))
        if body == '%ctor':
            self.register(result)
            return curry(len(inputs), lambda *args: expr(result, 'ctor', name, *args))
        fn = apply(self.eval(body), *ts)
        if any(x.name == '->' for x in inputs):
            return fn
        # A named function is a sharing boundary. In particular a repeated
        # let expanded by Form is still one operation in the generated code.
        params = tuple(map(var, inputs))
        code = apply(fn, *params)
        if not isinstance(code, Expr) or result != code.type:
            raise ValueError(f'{name}: expected {result}, got {code}')
        # Projections are typed tuple field accesses, not calls. This also
        # exposes identical fields for sharing in the caller.
        if code.op == 'field':
            return fn
        if not inputs and code.op in ('ctor', 'prim', 'num'):
            return code
        variants = self.names[name]
        suffix = '' if not variants else '_' + str(len(variants))
        symbol = variants[ts] = name + suffix
        assert symbol not in self.methods
        self.methods[symbol] = params, code
        return curry(len(inputs), lambda *args: expr(result, 'call', symbol, *args))

    def register(self, t):
        if t in self.types:
            return
        cases = self.types[t] = []
        for c in self.cases[t.name]:
            ds, _ = split(self.decls[c][0], 'pi')
            fields = tuple(self.eval(d, t.args + (None,) * i) for i, d in enumerate(ds[len(t.args):]))
            cases.append((c, fields))
        for _, ts in cases:
            for child in ts:
                self.register(child)

    def eliminate(self, family, motive, cases, x):
        if family != x.type.name:
            raise ValueError(f'expected {family}, got {x.type}')
        self.register(x.type)
        domains, result = motive(x).arrow()
        assert not any(t.name == '->' for t in domains)
        if family in ('List', 'Nat', 'DSvgDoc'):
            return curry(len(domains), lambda *args: self.fold(result, x, cases, args))
        if len(cases) == 1:
            # Product/record eliminators never branch. Project only fields
            # actually used by their continuation.
            _, fields = self.types[x.type][0]
            values = x.args[1:] if x.op == 'ctor' else [expr(t, 'field', x, i) for i, t in enumerate(fields)]
            return apply(cases[0], *values)

        def branch(*args):
            arms = []
            for (c, fields), fn in zip(self.types[x.type], cases, strict=True):
                vs = tuple(map(var, fields))
                body = apply(fn, *vs, *args)
                assert body.type == result
                arms.append((c, vs, body))
            if x.op == 'ctor' and x.type.name == 'Bit':
                return arms[int(x.args[0] == 'no')][-1]
            return expr(result, 'case', x, tuple(arms))
        return curry(len(domains), branch)

    def fold(self, result, x, cases, args):
        q = tuple(var(a.type) for a in args)
        uid = object()
        arms = []
        for (c, fields), fn in zip(self.types[x.type], cases, strict=True):
            vs = tuple(map(var, fields))
            rec = [curry(len(q), lambda *xs, v=v: expr(result, 'again', uid, v, xs))
                   for v in vs if v.type == x.type]
            body = apply(fn, *vs, *rec, *q)
            assert body.type == result, (c, body.type, result)
            arms.append((c, vs, body))
        if not any(recurs(body, uid) for _, _, body in arms):
            # Non-recursive use of the list/Nat eliminator is just a
            # one-step match, even if it returns a function.
            def replace(node):
                if isinstance(node, Expr):
                    if node in q:
                        return args[q.index(node)]
                    if node.op != 'var':
                        return expr(node.type, node.op, *replace(node.args))
                if isinstance(node, tuple):
                    return tuple(map(replace, node))
                return node
            return expr(result, 'case', x, replace(tuple(arms)))
        return expr(result, 'fold', x, args, uid, q, tuple(arms))

    def run(self):
        # These eliminators have specialized match/iteration strategies.
        assert self.cases['Bit'] == ['yes', 'no']
        assert self.cases['Nat'] == ['zero', 'succ']
        assert self.cases['List'] == ['nilL', 'consL']
        assert self.cases['DSvgDoc'] == ['dsFixed', 'dsNumber', 'dsChars', 'dsPoints', 'dsJoin']
        self.global_('filterMain')
        if self.builtins != PRIMITIVES or not set(self.replace.values()) <= self.methods.keys():
            raise ValueError('unexpected executable dependencies')
        # Recurrences must be local folds. The residual call graph is a
        # DAG in definition order, with a fixed input-independent depth.
        depth = {}
        for name, (params, body) in self.methods.items():
            assert free(body) <= set(params)
            calls = callees(body)
            if not calls <= depth.keys():
                raise ValueError(f'recursive or unknown call in {name}')
            depth[name] = 1 + max((depth[f] for f in calls), default=0)
        if max(depth.values()) > 32:
            raise ValueError('review native call depth')
        return self


def children(args):
    for item in args:
        if isinstance(item, Expr):
            yield item
        elif isinstance(item, tuple):
            yield from children(item)


@cache
def callees(x):
    direct = (x.args[0],) if x.op == 'call' else ()
    return frozenset(direct).union(*(callees(c) for c in children(x.args)))


@cache
def recurs(x, uid):
    if x.op == 'again' and x.args[0] is uid:
        return frozenset((x,))
    return frozenset().union(*(recurs(c, uid) for c in children(x.args)))


@cache
def free(x):
    """Free variables and recursion tokens, to float invariant arguments."""
    if x.op == 'var':
        return frozenset((x,))
    if x.op == 'case':
        arg, arms = x.args
        return free(arg).union(*(free(v).difference(ps) for _, ps, v in arms))
    if x.op == 'fold':
        arg, inputs, uid, params, arms = x.args
        vs = free(arg).union(*(free(v) for v in inputs))
        return vs.union(*(free(v).difference(ps, params, (uid,)) for _, ps, v in arms))
    ids = (x.args[0],) if x.op == 'again' else ()
    return frozenset(ids).union(*(free(c) for c in children(x.args)))
