//! Offline execution of the fixed, checked DiagramRender computation.
//! No user-supplied Form code is loaded. Chat bytes are a List Nat argument.
//! The extractor and this evaluator are not themselves proved by Form.

use std::{collections::HashMap, sync::OnceLock};

mod scene;
pub use scene::{Edge, Label, Point, Scene, Shape, layout};

pub const MAX_INPUT: usize = 16_384;
const MAX_OUTPUT: usize = 65_536;
// Two 4 MiB arenas at collection time. Never scale native recursion with input.
const MAX_CELLS: usize = 512 * 1024;
const MAX_STACK: usize = 64 * 1024;
const STEPS: usize = 32_000_000;

// Two words per application. A reduced application becomes [LINK, result],
// so projections, conditionals and recursive folds can share lazy arguments.
// Words below RULE index this render's arena, never the native call stack.
type Word = u32;
type Cell = [Word; 2];
const RULE: Word = 1 << 30;
const NAT: Word = 1 << 31;
const LINK: Word = NAT - 1;
const MOVED: Word = NAT - 2;

#[derive(Clone, Copy)]
enum Operand {
    Global(Word),
    Slot(usize),
}

impl Operand {
    fn load(self, slots: &[Word]) -> Word {
        match self {
            Self::Global(value) => value,
            Self::Slot(i) => slots[i],
        }
    }
}

enum Body {
    Apply(Vec<[Operand; 2]>, Operand),
    Succ,
    Add,
    Sub,
    Mul,
    Eq,
    Le,
    NatRec,
    Read,
    Emit,
    End,
    Reject,
}

struct Rule {
    arity: usize,
    body: Body,
}

struct Program {
    rules: Vec<Rule>,
    constants: Vec<Cell>,
    yes: Word,
    no: Word,
    nil: Word,
    cons: Word,
    filter: Word,
    reject: Word,
    read: Word,
    end: Word,
    emit: Word,
}

fn app(heap: &mut Vec<Cell>, function: Word, argument: Word) -> Word {
    let i = heap.len() as Word;
    heap.push([function, argument]);
    i
}

// Collect between reductions, when all live references are on the spine or
// in the fixed constant prefix. Preserve that prefix's addresses because the
// rule table refers to them directly. Scan the copied cells as a work queue.
fn collect(heap: &mut Vec<Cell>, constants: usize, spine: &mut [Word]) -> Option<()> {
    let mut live = Vec::with_capacity(MAX_CELLS);
    live.extend_from_slice(&heap[..constants]);
    let mut copy = |id: Word, live: &mut Vec<Cell>| {
        if id >= RULE || (id as usize) < constants {
            return id;
        }
        let cell = &mut heap[id as usize];
        if cell[0] != MOVED {
            let index = live.len() as Word;
            live.push(*cell);
            *cell = [MOVED, index];
        }
        cell[1]
    };
    for id in spine {
        *id = copy(*id, &mut live);
    }
    let mut i = 0;
    while i < live.len() {
        live[i] = live[i].map(|id| copy(id, &mut live));
        i += 1;
    }
    // Don't repeatedly collect a nearly full heap.
    if live.len() > MAX_CELLS * 3 / 4 {
        return None;
    }
    *heap = live;
    Some(())
}

// Only the embedded, generated table is linked here. Resolve its references
// once, before any diagram input. Closed expressions become shared constants.
fn program() -> &'static Program {
    static PROGRAM: OnceLock<Program> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let mut globals = HashMap::from([("zero", NAT)]);
        let mut rules = vec![];
        for (name, arity, body) in [
            ("succ", 1, Body::Succ),
            ("add", 2, Body::Add),
            ("natSub", 2, Body::Sub),
            ("mul", 2, Body::Mul),
            ("beq", 2, Body::Eq),
            ("leb", 2, Body::Le),
            ("natRec", 3, Body::NatRec),
            ("$read", 1, Body::Read),
            ("$emit", 3, Body::Emit),
            ("$end", 0, Body::End),
            ("$reject", 0, Body::Reject),
        ] {
            globals.insert(name, RULE + rules.len() as Word);
            rules.push(Rule { arity, body });
        }
        let mut constants = Vec::new();
        for line in include_str!("diagram.terms")
            .lines()
            .filter(|s| !s.starts_with('#'))
        {
            let mut tokens = line.split_ascii_whitespace();
            let name = tokens.next().unwrap();
            let arity: usize = tokens.next().unwrap().parse().unwrap();
            let mut operands = tokens.map(|token| match token.strip_prefix('$') {
                Some(s) => Operand::Slot(s.parse().unwrap()),
                None => Operand::Global(globals[token]),
            });
            let result = operands.next_back().unwrap();
            let mut pairs = vec![];
            while let Some(f) = operands.next() {
                pairs.push([f, operands.next().unwrap()]);
            }
            let value = if arity == 0 {
                let mut slots = Vec::new();
                for [f, x] in pairs {
                    slots.push(app(&mut constants, f.load(&slots), x.load(&slots)));
                }
                result.load(&slots)
            } else {
                let id = RULE + rules.len() as Word;
                rules.push(Rule {
                    arity,
                    body: Body::Apply(pairs, result),
                });
                id
            };
            assert!(globals.insert(name, value).is_none());
        }
        Program {
            rules,
            constants,
            yes: globals["yes"],
            no: globals["no"],
            nil: globals["nilL"],
            cons: globals["consL"],
            filter: globals["filterMain"],
            reject: globals["$reject"],
            read: globals["$read"],
            end: globals["$end"],
            emit: globals["$emit"],
        }
    })
}

/// Return the Form SVG or `None` on rejection or resource exhaustion. Call on
/// a worker. There is no partial rendering and no system font, file or network IO.
pub fn render(source: &str) -> Option<Vec<u8>> {
    if source.is_empty() || source.len() > MAX_INPUT || !source.is_ascii() {
        return None;
    }
    let p = program();
    let mut heap = Vec::with_capacity(32_768);
    heap.extend_from_slice(&p.constants);
    let mut input = p.nil;
    for byte in source.bytes().rev() {
        let cons = app(&mut heap, p.cons, NAT + Word::from(byte));
        input = app(&mut heap, cons, input);
    }
    // Eliminate Option with reject/read cases, then List with end/emit cases.
    let value = app(&mut heap, p.filter, input);
    let option = app(&mut heap, value, p.reject);
    let mut head = app(&mut heap, option, p.read);
    let mut spine = Vec::new();
    let mut slots = Vec::new();
    let mut output = vec![];
    let mut fuel = STEPS;
    'step: while fuel > 0 {
        fuel -= 1;
        if head < RULE {
            let [f, x] = heap[head as usize];
            if f == LINK {
                head = x;
            } else {
                if spine.len() >= MAX_STACK {
                    return None;
                }
                spine.push(head);
                head = f;
            }
            continue;
        }
        if head >= NAT {
            // A strict primitive requested this Nat. Retry that application.
            head = spine.pop()?;
            continue;
        }
        let rule = &p.rules[(head - RULE) as usize];
        // At a rule the head itself is never a heap address.
        let cost = match &rule.body {
            Body::End => return Some(output),
            Body::Reject => return None,
            Body::Apply(pairs, _) => pairs.len(),
            _ => 3,
        };
        fuel = fuel.checked_sub(cost)?;
        if heap.len() + cost > MAX_CELLS {
            collect(&mut heap, p.constants.len(), &mut spine)?;
        }
        let base = spine.len().checked_sub(rule.arity)?;
        let target = spine[base] as usize;
        slots.clear();
        for i in spine[base..].iter().rev() {
            slots.push(heap[*i as usize][1]);
        }
        // Ordinary applications are lazy. Only arithmetic, the natRec major
        // premise and the next output byte demand a concrete natural number.
        let strict = match rule.body {
            Body::Apply(..) | Body::Read => 0..0,
            Body::NatRec => 2..3,
            Body::Emit | Body::Succ => 0..1,
            _ => 0..2,
        };
        for i in strict {
            let mut x = slots[i];
            while x < RULE && heap[x as usize][0] == LINK {
                fuel = fuel.checked_sub(1)?;
                x = heap[x as usize][1];
            }
            if x < NAT {
                head = x;
                spine.truncate(base + 1);
                continue 'step;
            }
            slots[i] = x - NAT;
        }
        spine.truncate(base);
        let result = match &rule.body {
            Body::Apply(pairs, result) => {
                for [f, x] in pairs {
                    slots.push(app(&mut heap, f.load(&slots), x.load(&slots)));
                }
                result.load(&slots)
            }
            Body::Succ => NAT.checked_add(slots[0] + 1)?,
            Body::Add => NAT.checked_add(slots[0] + slots[1])?,
            Body::Sub => NAT + slots[0].saturating_sub(slots[1]),
            Body::Mul => NAT.checked_add(slots[0].checked_mul(slots[1])?)?,
            Body::Eq => {
                if slots[0] == slots[1] {
                    p.yes
                } else {
                    p.no
                }
            }
            Body::Le => {
                if slots[0] <= slots[1] {
                    p.yes
                } else {
                    p.no
                }
            }
            Body::NatRec if slots[2] == 0 => slots[0],
            Body::NatRec => {
                let prev = NAT + (slots[2] - 1);
                let fold = heap[target][0];
                let rec = app(&mut heap, fold, prev);
                let step = app(&mut heap, slots[1], prev);
                app(&mut heap, step, rec)
            }
            Body::Read => {
                let list = app(&mut heap, slots[0], p.end);
                app(&mut heap, list, p.emit)
            }
            Body::Emit => {
                if output.len() >= MAX_OUTPUT {
                    return None;
                }
                output.push(u8::try_from(slots[0]).ok()?);
                slots[2]
            }
            Body::End | Body::Reject => unreachable!(),
        };
        heap[target] = [LINK, result];
        head = result;
    }
    None
}
