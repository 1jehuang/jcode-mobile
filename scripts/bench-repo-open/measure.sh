#!/usr/bin/env bash
# Replay trusted commits from archives. No checkout or local compilation.
set -euo pipefail
check=false
if [[ ${1:-} == --check ]]; then check=true; shift; fi
[[ $# == 3 ]] || { echo "usage: $0 [--check] BEFORE AFTER JCODE" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd -P)
cd "$here/../.."
export GIT_NO_LAZY_FETCH=1 GIT_NO_REPLACE_OBJECTS=1
pin() {
    [[ $2 =~ ^[0-9a-f]{7,40}$ ]] || { echo "Expected a commit ID: $2" >&2; return 2; }
    git -C "$1" rev-parse --verify --end-of-options "$2^{commit}"
}
before=$(pin . "$1")
after=$(pin . "$2")
sibling=$(pin ../jcode "$3")
work=$(mktemp -d "${JCODE_SCRATCH_DIR:?}/repo-open.XXXXXXXX")
echo "Benchmark workspace: $work"
printf 'before %s\nafter  %s\njcode  %s\n' "$before" "$after" "$sibling" | tee "$work/inputs.txt"
mkdir "$work"/{before,after,jcode,tmp}
git -C ../jcode archive "$sibling" Cargo.toml Cargo.lock \
    crates/jcode-{core,env,gpui-components,logging,provider-env,provider-metadata,storage,sys,voice} | tar -xC "$work/jcode"
for side in before after; do
    git archive "${!side}" Cargo.toml Cargo.lock build.rs src crates assets | tar -xC "$work/$side"
done
# Pin session_shortcut_benchmark.rs by content, independent of both checkouts.
git cat-file blob 9f26f7b9047e1fd699e80f8d4be97b608b9a71d1 > "$work/repo.rs"
# Include the original blank separator before the rest of cloud_ssh::tests.
{ cat "$here/probe.rs"; echo; } > "$work/probe.rs"
cd "$work"
work=$PWD
cmp before/Cargo.lock after/Cargo.lock
python3 - <<'PY' | tee -a inputs.txt
from hashlib import sha256
from pathlib import Path

for name in ('repo.rs', 'probe.rs', 'before/Cargo.lock'):
    print(sha256(Path(name).read_bytes()).hexdigest(), name)
for root in (Path('before'), Path('after')):
    app = root / 'src/app'
    hook = b'#[path = "session_shortcut_benchmark.rs"]\nmod benchmark;'
    if (app / 'session_shortcut_tests.rs').read_bytes().count(hook) != 1:
        raise SystemExit(f'{root}: expected one repo benchmark module')
    (app / 'session_shortcut_benchmark.rs').write_bytes(Path('repo.rs').read_bytes())
    cloud = root / 'crates/jcode-mobile-core/src/cloud_ssh.rs'
    source = cloud.read_bytes()
    hook = b'#[cfg(test)]\nmod tests {\n'
    if source.count(hook) != 1 or b'fn measure_spare_handoff_loopback(' in source:
        raise SystemExit(f'{root}: expected one unpatched cloud_ssh::tests module')
    cloud.write_bytes(source.replace(hook, hook + Path('probe.rs').read_bytes()))
PY
if $check; then echo 'Preflight passed. No tests run.'; exit 0; fi

export TMPDIR="$work/tmp" JUSTRUST_LOCAL=off
measure() {
    justrust test --remote --locked -p "$2" --lib "$3" \
        -- --exact --ignored --nocapture --test-threads=1 2>&1 | tee "../$side-$1.hosted.log"
    grep -Fq 'justrust remote: ok on hosted' "../$side-$1.hosted.log" || {
        echo 'Missing hosted JustRust verdict' >&2; exit 1;
    }
    # The compact verdict can hide passing test output. Save it before the next run.
    justrust log > "../$side-$1.log"
}
for side in before after; do
    cd "$work/$side"
    measure repo jcode-mobile app::ios_feel::overlay_coverage::session_shortcut_tests::benchmark::benchmark_repo_destination
    measure cloud jcode-mobile-core cloud_ssh::tests::measure_spare_handoff_loopback
    echo "$side:"
    python3 "$here/summary.py" "../$side-repo.log" "../$side-cloud.log" | tee "../$side-summary.txt"
done
