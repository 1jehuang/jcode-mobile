#!/usr/bin/env bash
# Proof gate for src/spin_math.rs (ink spinner timing and tinting).
# Verus: verus/spin_math.rs includes the production file by path, then each
# mutant below must FAIL so a vacuous spec cannot pass. Kani: spin_* harnesses.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
VERUS="${VERUS:-$HOME/.local/verus/verus-x86-linux/verus}"
v() { "$VERUS" --triggers-mode silent verus/spin_math.rs; }
v
bak="$(mktemp)"; cp src/spin_math.rs "$bak"; trap 'cp "$bak" src/spin_math.rs; rm -f "$bak"' EXIT
for m in 's/+ FRAMES - 1) \/ FRAMES;/) \/ FRAMES;/' \
         's/((prod + 127) \/ 255) as u8/((prod + 128) \/ 255) as u8/' \
         's/    next - p$/    next - p + 1/' \
         's/    p \* FRAMES \/ PERIOD_MS$/    p * FRAMES \/ PERIOD_MS + 1/'; do
  cp "$bak" src/spin_math.rs; sed -i "$m" src/spin_math.rs
  cmp -s "$bak" src/spin_math.rs && { echo "mutant not applied: $m"; exit 1; }
  if v >/dev/null 2>&1; then echo "mutant survived: $m"; exit 1; fi
  echo "mutant killed: $m"
done
cp "$bak" src/spin_math.rs
[[ "${SKIP_KANI:-}" ]] || kani src/spin_math.rs
