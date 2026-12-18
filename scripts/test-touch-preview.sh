#!/usr/bin/env bash
# Self-contained launcher regression tests. No compositor, GPUI, or Rust build needed.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
LAUNCHER="$ROOT/scripts/touch-preview.sh"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/touch-preview-test.XXXXXXXX")"
TMP="$(cd "$TMP" && pwd -P)"
SOCKET_PID=''
cleanup() {
  if [[ -n "$SOCKET_PID" ]]; then
    kill "$SOCKET_PID" 2>/dev/null || true
    wait "$SOCKET_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }
mkdir -p "$TMP/bin" "$TMP/runtime" "$TMP/target"
export XDG_RUNTIME_DIR="$TMP/runtime" WAYLAND_DISPLAY=wayland-test
export CARGO_TARGET_DIR="$TMP/target"
unset GPUI_LOCAL GPUI_DIR TEST_DEMO_HOOKS
export TEST_BUILD_LOG="$TMP/build.args" TEST_APP_LOG="$TMP/app.args" TEST_NOTIFY_LOG="$TMP/notify.log"
export TEST_EVENTS="$TMP/events" TEST_APP_TEMPLATE="$TMP/fake-app"
export PATH="$TMP/bin:$PATH"
unset ZED_HEADLESS
# A real Unix-domain socket is required by the launcher's -S prerequisite check.
python3 - "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" <<'PY' &
import signal
import socket
import sys
sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
sock.bind(sys.argv[1])
sock.listen(1)
signal.pause()
PY
SOCKET_PID=$!
for ((attempt = 0; attempt < 100; attempt++)); do
  [[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] && break
  kill -0 "$SOCKET_PID" 2>/dev/null || fail 'fake Wayland socket process exited'
  sleep 0.02
done
[[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] || fail 'fake Wayland socket did not become ready'
cat > "$TMP/bin/justrust" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\0' "$@" > "$TEST_BUILD_LOG"
printf 'build\n' >> "$TEST_EVENTS"
case "${TEST_BUILD_MODE:-success}" in
  failure) exit 23 ;;
  missing) exit 0 ;;
  success)
    mkdir -p "$CARGO_TARGET_DIR/release"
    cp "$TEST_APP_TEMPLATE" "$CARGO_TARGET_DIR/release/jcode-mobile"
    chmod +x "$CARGO_TARGET_DIR/release/jcode-mobile"
    # Keep the fresh fixture current even if the checkout is being edited.
    touch -d tomorrow "$CARGO_TARGET_DIR/release/jcode-mobile"
    ;;
  *) exit 99 ;;
esac
SH
cat > "$TEST_APP_TEMPLATE" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\0' "$@" > "$TEST_APP_LOG"
printf 'app\n' >> "$TEST_EVENTS"
[[ -z "${DISPLAY+x}" ]] || exit 91
if [[ -n "${TEST_DEMO_HOOKS:-}" ]]; then
  [[ $# == 0 && "${JCODE_MOBILE_DEMO:-}" == notifications ]] || exit 92
  [[ "${JCODE_MOBILE_SIZE:-}" == 375x667 && "${JCODE_MOBILE_APPEARANCE:-}" == light ]] || exit 93
  for hook in $TEST_DEMO_HOOKS; do
    [[ ! -v "$hook" ]] || { printf 'Inherited preview hook: %s\n' "$hook" >&2; exit 94; }
  done
fi
SH
cat > "$TMP/bin/notify-send" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$TEST_NOTIFY_LOG"
SH
chmod +x "$TMP/bin/justrust" "$TEST_APP_TEMPLATE" "$TMP/bin/notify-send"
reset_case() {
  rm -f "$TEST_BUILD_LOG" "$TEST_APP_LOG" "$TEST_NOTIFY_LOG" "$TEST_EVENTS" "$CARGO_TARGET_DIR/release/jcode-mobile"
  export TEST_BUILD_MODE=success DISPLAY=:fake-x11
}
assert_build_args() {
  printf '%s\0' build --release --package jcode-mobile --bin jcode-mobile > "$TMP/expected-build"
  cmp -s "$TMP/expected-build" "$TEST_BUILD_LOG" || fail 'unexpected justrust build arguments'
}

reset_case
bash "$LAUNCHER" --dry-run -- --runtime-flag 'two words' > "$TMP/output" 2>&1 || {
  cat "$TMP/output" >&2
  fail 'dry-run failed'
}
[[ ! -e "$TEST_BUILD_LOG" && ! -e "$TEST_APP_LOG" ]] || fail 'dry-run executed build or app'
grep -q 'justrust build' "$TMP/output" || fail 'dry-run did not show build command'
printf 'PASS: dry-run does not build or launch\n'

reset_case
bash "$LAUNCHER" -- --runtime-flag 'two words' '' '--literal=value' > "$TMP/output" 2>&1 || {
  cat "$TMP/output" >&2
  fail 'successful build and launch failed'
}
assert_build_args
printf '%s\0' --runtime-flag 'two words' '' '--literal=value' > "$TMP/expected-app"
cmp -s "$TMP/expected-app" "$TEST_APP_LOG" || fail 'runtime arguments were not preserved after --'
printf 'build\napp\n' > "$TMP/expected-events"
cmp -s "$TMP/expected-events" "$TEST_EVENTS" || fail 'app did not launch after build'
printf 'PASS: builds release binary then launches with exact runtime arguments\n'

reset_case
export TEST_BUILD_MODE=failure
mkdir -p "$CARGO_TARGET_DIR/release"
cp "$TEST_APP_TEMPLATE" "$CARGO_TARGET_DIR/release/jcode-mobile"
chmod +x "$CARGO_TARGET_DIR/release/jcode-mobile"
if bash "$LAUNCHER" > "$TMP/output" 2>&1; then
  fail 'build failure unexpectedly succeeded'
fi
assert_build_args
[[ ! -e "$TEST_APP_LOG" ]] || fail 'app launched after build failure'
printf 'PASS: build failure prevents app launch\n'

reset_case
export TEST_BUILD_MODE=missing
if bash "$LAUNCHER" > "$TMP/output" 2>&1; then
  fail 'missing artifact unexpectedly succeeded'
fi
assert_build_args
[[ ! -e "$TEST_APP_LOG" ]] || fail 'app launched despite missing artifact'
grep -Fq "$CARGO_TARGET_DIR/release/jcode-mobile" "$TMP/output" || fail 'missing artifact diagnostic does not identify expected executable'
grep -Eiq 'not found|missing|not executable|did not|no executable' "$TMP/output" || fail 'missing artifact diagnostic is unclear'
printf 'PASS: missing artifact fails with a clear executable diagnostic\n'

reset_case
mkdir -p "$CARGO_TARGET_DIR/release"
cp "$TEST_APP_TEMPLATE" "$CARGO_TARGET_DIR/release/jcode-mobile"
chmod +x "$CARGO_TARGET_DIR/release/jcode-mobile"
export TEST_BUILD_MODE=failure
bash "$LAUNCHER" --no-build -- 'existing preview' > "$TMP/output" 2>&1 || fail 'no-build launch failed'
[[ ! -e "$TEST_BUILD_LOG" && -e "$TEST_APP_LOG" ]] || fail 'no-build did not skip compilation'
printf 'PASS: no-build opens existing executable without compilation\n'

reset_case
export XDG_STATE_HOME="$TMP/state"
export HOME="$TMP/home"
mkdir -p "$HOME"
bash "$ROOT/scripts/mobile-simulator.sh" --rebuild > "$TMP/output" 2>&1 || fail 'desktop rebuild failed'
assert_build_args
rm -f "$TEST_BUILD_LOG" "$TEST_APP_LOG"
export TEST_BUILD_MODE=failure
bash "$ROOT/scripts/mobile-simulator.sh" > "$TMP/output" 2>&1 || fail 'desktop existing-preview launch failed'
[[ ! -e "$TEST_BUILD_LOG" && -e "$TEST_APP_LOG" ]] || fail 'desktop launch attempted a rebuild'
printf 'PASS: desktop launches existing preview, while --rebuild compiles\n'

# Mirror --install's symlink without running any desktop integration utilities.
simulator="$HOME/.local/bin/jcode-mobile-simulator"
mkdir -p "$HOME/.local/bin"
ln -s "$ROOT/scripts/mobile-simulator.sh" "$simulator"
"$simulator" --help | grep -q -- '--notifications' || fail 'missing notification preview help'
reset_case
export TEST_DEMO_HOOKS='JCODE_VOICE_DEMO JCODE_MOBILE_OPEN_URL JCODE_MOBILE_SEND JCODE_MOBILE_USE_CLI_ACCOUNT
  JCODE_MOBILE_DRAFT JCODE_MOBILE_DRAWER JCODE_MOBILE_MAP JCODE_MOBILE_SEARCH JCODE_MOBILE_TABS
  JCODE_MOBILE_KEYBOARD JCODE_MOBILE_ERROR JCODE_MOBILE_ATTACH JCODE_MOBILE_INLINE_CAMERA
  JCODE_MOBILE_APPLE_TOKEN JCODE_MOBILE_APPLE_NONCE JCODE_MOBILE_PERF JCODE_MOBILE_PERF_LOG'
for hook in $TEST_DEMO_HOOKS; do export "$hook=1"; done
export JCODE_MOBILE_DEMO=git JCODE_MOBILE_SIZE=375x667 JCODE_MOBILE_APPEARANCE=light
"$simulator" --notifications --dry-run > "$TMP/output" 2>&1 || fail 'notification dry-run failed'
[[ ! -e "$TEST_EVENTS" && ! -e "$TEST_NOTIFY_LOG" ]] || fail 'notification dry-run built, launched or notified'
grep -Fq 'JCODE_MOBILE_DEMO=notifications' "$TMP/output" || fail 'dry-run omitted the notification demo'
grep -Fq 'justrust build' "$TMP/output" || fail 'notification dry-run omitted the build command'
if grep -q -- '--notifications' "$TMP/output"; then fail 'notification option leaked into commands'; fi
printf 'PASS: installed notification dry-run shows offline mode without running commands\n'

bash "$ROOT/scripts/mobile-simulator.sh" --notifications > "$TMP/output" 2>&1 || {
  cat "$XDG_STATE_HOME/jcode-mobile/simulator.log" >&2
  fail 'desktop notification demo used incorrect arguments or environment'
}
assert_build_args
[[ -e "$TEST_APP_LOG" ]] || fail 'did not launch notification demo after build'
rm -f "$TEST_BUILD_LOG" "$TEST_APP_LOG"
export TEST_BUILD_MODE=failure
"$simulator" --notifications > "$TMP/output" 2>&1 || fail 'installed notification preview failed'
[[ ! -e "$TEST_BUILD_LOG" && -e "$TEST_APP_LOG" ]] || fail 'notification preview did not reuse fresh binary'
rm -f "$TEST_APP_LOG"
TEST_BUILD_MODE=success "$simulator" --notifications --rebuild > "$TMP/output" 2>&1 || fail 'demo rebuild failed'
assert_build_args
[[ -e "$TEST_APP_LOG" ]] || fail 'rebuilt notification demo did not launch'
printf 'PASS: notification mode clears intrusive hooks, preserves styling and reuses a current build\n'

touch -d @1 "$CARGO_TARGET_DIR/release/jcode-mobile"
rm -f "$TEST_BUILD_LOG" "$TEST_APP_LOG" "$TEST_NOTIFY_LOG"
for override in --no-build --no-rebuild; do
  if "$simulator" --notifications "$override" > "$TMP/output" 2>&1; then fail "accepted $override in demo"; fi
done
if "$simulator" --no-rebuild --notifications > "$TMP/output" 2>&1; then fail 'accepted misplaced demo flag'; fi
if "$simulator" --no-build -- --notifications > "$TMP/output" 2>&1; then fail 'forwarded demo flag to app'; fi
[[ ! -e "$TEST_NOTIFY_LOG" && ! -e "$TEST_APP_LOG" && ! -e "$TEST_BUILD_LOG" ]] || fail 'ran unsafe demo override'
if "$simulator" --notifications > "$TMP/output" 2>&1; then
  fail 'notification build failure unexpectedly succeeded'
else
  [[ $? == 23 ]] || fail 'notification build failure lost its status'
fi
assert_build_args
[[ ! -e "$TEST_APP_LOG" ]] || fail 'notification build failure opened an older simulator'
grep -Fq 'could not start' "$TEST_NOTIFY_LOG" || fail 'desktop did not report notification build failure'
unset TEST_DEMO_HOOKS
"$simulator" > "$TMP/output" 2>&1 || fail 'ordinary desktop fallback failed'
[[ -e "$TEST_APP_LOG" ]] || fail 'ordinary stale fallback missing'
grep -Fq 'out of date' "$TEST_NOTIFY_LOG" || fail 'ordinary stale fallback warning missing'
printf 'PASS: failed rebuild never opens an older notification demo, ordinary desktop fallback still works\n'
printf 'All touch-preview launcher regression tests passed.\n'
