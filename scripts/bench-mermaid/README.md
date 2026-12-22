# Uncached Mermaid scene benchmark

From the Mobile root, run this on two trusted Mobile commits with the same
application lock. The command needs Git, Python 3.11+, the cached Cargo
dependencies for offline metadata, a private scratch directory and hosted
JustRust. The working tree and the app's lock are not inputs.

```sh
scripts/bench-mermaid/run.sh e3550e5 23ff18f
```

The harness builds both libraries from Git archives. Only their Cargo package
names change so they can link into one process. The same Rust release test
measures both calls to `form_mermaid::layout` using the 7-node, 9-edge
`build.mmd`. It first compares input and fixture bytes, both actual SVGs and
the complete decoded scenes. Six warm-up pairs precede 101 timed pairs with
alternating order. Each call starts with source text and no cached scene.
Timing ends at the returned scene, before it is dropped. This includes parsing,
layout, routing, SVG writing and scene decoding. It excludes the app's recent
scene cache, task scheduling, drawing and interaction.

Use the two **build** medians from the same run. The reported 14-node cycle
`chat.mmd` has a different purpose: the old build returns no scene, so the
harness records only the new time after checking all 7,890 SVG bytes and the
14-node, 17-edge scene. Do not compare a rejection to a successful layout or
substitute a laboratory run with higher limits. Keep the printed pins, raw
nanosecond samples and hosted profile for each review. Repeat with the exact
release pair for each audience. These are Linux measurements, not iPhone
measurements, a formal cost bound or an end-to-end UI speedup.
