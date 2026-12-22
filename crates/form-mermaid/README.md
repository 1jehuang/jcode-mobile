# Form Mermaid on Mobile

`render(source)` takes the body of a Mermaid fence and returns SVG bytes or
`None`. There is no host executable, network request, JIT or user-supplied
program. The same Rust library runs on iOS, Android and the desktop preview.

For native drawing, call `layout(source)` on a worker instead. It runs the
same `render` once and returns `Option<Scene>`. All sizes, label centers and
route points use the SVG **viewBox** grid, not the 4x pixel dimensions. The
origin is top left. `nodes` and `edges` are indexed by Form's zero-based IDs.
Each edge keeps its node indices, full ordered polyline, arrowheads, line
style and optional caption, including for loops and parallel edges. Node and
caption text is plain text with XML escapes decoded once.

The private decoder reads only the fixed writer's local output. It does not
accept external SVG, run another layout or follow references. It checks the
bounded XML grammar, in-bounds shapes, IDs, endpoints, orthogonal segments
and caption associations. Unexpected output returns `None`, never a partial
scene. Keep the source visible on failure.

## Execution and evidence

There is one parser, search, router and SVG writer. All come from Form's
`filterMain`. The app does not run a general term interpreter or load user
code. [export.py](export.py) admits the pinned host and two specific checked
frames. The executable frame, `DiagramExtraction.form`, imports the production
renderer and the proofs for four pointwise substitutions:

| Original | Extracted body | Equality checked in Form |
| --- | --- | --- |
| `dRange` | Descending loop, one cell per index | `d_fast_range` |
| `drkMember` | Search existing IDs without building bit-list prefixes | `dex_member` |
| `drIntern` | Locate the first ID, reuse bare references and update explicit labels | `dex_intern` |
| `dsWriteNumber` | Emit decimal digits directly onto the suffix | `ds_dec_writer` |

[lower.py](lower.py) checks the exact equality types. It specializes types
and higher-order arguments, projects records and retains short-circuiting
branches. [emit.py](emit.py) turns structural recursion into iterative folds
and an acyclic set of methods in [program.rs](src/program.rs). Intrinsics
are limited to natural numbers and list representation operations. The
runtime uses immutable typed list indices, not recursive ownership. Arithmetic
above the original 31-bit natural range rejects, subtraction saturates.

Two representation choices avoid extra traversals. A list of records with
adjacent links can be indexed by subtracting the offset from its cell ID.
A non-adjacent link marks the entire prefix for ordinary tail traversal.
Both paths pay for every logical step. Fixed SVG tokens are closed ASCII
lists in the checked writer. The extractor verifies that the writer appends
those bytes to the current suffix and emits a static table, not a temporary
list per token. Escaped label bytes follow the same Form branches as before.
Their visible list constructors reduce directly onto the suffix.

The Form proofs concern the source functions. They prove the same winner
and output, and exact work in specific models (for example, one event per
pair of legs on different wires). They do **not** verify the extractor,
Rust code, resource meter, viewer or elapsed time. Mobile does not run the
proof kernel. This is not a Form release certificate. See the
[modified snapshot notice](../../assets/FormLang-LICENSE.txt).

The supported input is the Form ASCII `flowchart` / `graph` subset, not all
Mermaid. Each call admits at most 16,384 input bytes, 65,536 output bytes,
524,288 allocated cells, 65,536 stack entries, and 8 MiB of vector backing
storage for the pools and fold stack, including space for growth. Native
work is limited to 32 million charges for blocks, traversals and allocations.
These are **not** the old interpreter's reductions. A valid graph may still
hit a limit. Keep the original source visible on any failure.

## Refresh and check

Normal builds need only the committed Rust. From the Mobile root on Linux
x86-64, use a trusted Form checkout at `55121a99028a53baba623e85230cb7dcd2c26714`:

```sh
(cd ../form-lang && python3 -B scripts/check-diagram.py)
python3 -B crates/form-mermaid/export.py --check ../form-lang
justrust test --locked -p form-mermaid --release
```

Review the computational definitions, constructor order, arithmetic and
proof statements before changing the frame or ordered-name pins. Omit
`--check` to regenerate the program, notice and fixtures. The three smaller
SVGs come from fresh `form --filter` runs. For the 14-node cycle, direct
normalization can exceed the standalone checker budget. The separate
`DiagramChatSample.form` frame proves the exact 505-byte source produces
the exact 7,890-byte SVG by composing smaller checked equations. Form's
diagram gate independently binds the files to those literals. The exporter
checks both file digests and that shared declarations match the executable
frame. Neither frame's proofs nor the sample graph enter the app binary.
