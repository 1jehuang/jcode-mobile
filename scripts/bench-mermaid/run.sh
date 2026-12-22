#!/usr/bin/env bash
# Compare two trusted Mobile commits, not the working tree or a raised-limit VM.
set -euo pipefail
cd "$(dirname "$0")/../.."
[[ $# == 2 ]] || { echo "usage: $0 BEFORE_COMMIT AFTER_COMMIT" >&2; exit 2; }
work=$(mktemp -d "${JCODE_SCRATCH_DIR:?}/mermaid-bench.XXXXXXXX")
echo "Benchmark workspace: $work"
for side in before after; do
    rev=$(git rev-parse --verify --end-of-options "$1^{commit}")
    shift
    echo "$side: $rev"
    mkdir "$work/$side"
    git archive "$rev" crates/form-mermaid assets/FormLang-LICENSE.txt Cargo.lock | tar -x -C "$work/$side"
    # Cargo needs distinct package identities. Do not patch the Rust sources.
    sed -i "s/^name = \"form-mermaid\"$/name = \"$side\"/" "$work/$side/crates/form-mermaid/Cargo.toml"
done
mkdir "$work/src"
cp scripts/bench-mermaid/compare.rs "$work/src/lib.rs"
cd "$work"
cmp before/Cargo.lock after/Cargo.lock
for file in build.mmd build.svg; do
    cmp "before/crates/form-mermaid/tests/fixtures/$file" "after/crates/form-mermaid/tests/fixtures/$file"
done
sha256sum before/Cargo.lock after/crates/form-mermaid/tests/fixtures/{build,chat}.{mmd,svg}
cat > Cargo.toml <<'TOML'
[package]
name = "compare-mermaid"
version = "0.1.0"
edition = "2024"
publish = false

[dependencies]
before = { path = "before/crates/form-mermaid" }
after = { path = "after/crates/form-mermaid" }
TOML
# Trim the identical application lock down to the actual transitive dependencies.
cp before/Cargo.lock Cargo.lock
cargo metadata --offline --format-version 1 > metadata.json
python3 - <<'PY'
import tomllib
from pathlib import Path

def packages(path):
    return tomllib.loads(Path(path).read_text())['package']

original = packages('before/Cargo.lock')
for dep in packages('Cargo.lock'):
    if 'source' in dep and dep not in original:
        raise SystemExit(f"Unmatched dependency: {dep['name']}")
PY
# Use a test harness: justrust run would execute on the workstation.
justrust test --remote --release --locked --lib -- --nocapture
justrust log >samples.log
test "$(grep -Ec '(build (before|after)|chat after) (median )?ns:' samples.log)" = 6
echo "Raw samples: $work/samples.log"
