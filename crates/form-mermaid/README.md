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

The parser, layout search, routing and writer are **not** a second Mermaid
implementation. `export.py` follows `filterMain` in the checked term frame of
`FormLang/DiagramRender.form`. It removes non-computational arguments, lifts
lambdas, expresses each inductive value as a fold over its cases and shares
repeated applications. The generated table is [diagram.terms](src/diagram.terms).
Only natural-number representation and arithmetic are specialized by the
evaluator. Subtraction saturates and overflow rejects the render.

The Form source proof checks the mathematical filter. Mobile does **not** run
the Linux proof kernel on each message. Extraction, the Rust evaluator, scene
decoder, font metrics and displayed pixels are not verified by that proof.
This is not a Form release certificate. See the
[modified snapshot notice](../../assets/FormLang-LICENSE.txt).

The supported input is the Form ASCII `flowchart` / `graph` subset, not all
Mermaid. The host limits are 16,384 input bytes and 65,536 output bytes. The
phone also bounds reduction work, live graph storage (two 4 MiB arenas) and
the application stack. A correct but expensive graph can hit those limits.
Callers should keep the original source on any failure.

## Refresh and check

Normal builds require only the committed table. To check it from the Mobile
root on Linux x86-64, use a trusted Form checkout (original revision
`c7d6c188055bebd0e344f37b3501b8cb19be5bd7`):

```sh
python3 -B crates/form-mermaid/export.py --check ../form-lang
justrust test --locked -p form-mermaid --release
```

The exporter pins the host, frame **and** ordered name table. A new frame
requires reviewing the computational fragment and arithmetic definitions
before changing the pins. Omit `--check` to regenerate the table, notice and
three input/output fixtures. The fixtures come from fresh `form --filter`
runs, not Mobile. The Rust tests compare the complete SVG bytes, including a
layout that forces multiple heap collections.
