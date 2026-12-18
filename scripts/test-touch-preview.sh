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
mkdir -p "$TMP/bin" "$TMP/runtime" "$TMP/target" "$TMP/home"
export HOME="$TMP/home" XDG_STATE_HOME="$TMP/state"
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
  case "$TEST_DEMO_MODE" in
    --notifications) [[ ! -v JCODE_MOBILE_ACTIVITY_PREVIEW ]] || exit 95 ;;
    --activities) [[ "${JCODE_MOBILE_ACTIVITY_PREVIEW:-}" == 1 ]] || exit 96 ;;
    *) exit 97 ;;
  esac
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
bash "$ROOT/scripts/mobile-simulator.sh" --rebuild > "$TMP/output" 2>&1 || fail 'desktop rebuild failed'
assert_build_args
rm -f "$TEST_BUILD_LOG" "$TEST_APP_LOG"
export TEST_BUILD_MODE=failure
bash "$ROOT/scripts/mobile-simulator.sh" > "$TMP/output" 2>&1 || fail 'desktop existing-preview launch failed'
[[ ! -e "$TEST_BUILD_LOG" && -e "$TEST_APP_LOG" ]] || fail 'desktop launch attempted a rebuild'
printf 'PASS: desktop launches existing preview, while --rebuild compiles\n'

# Mirror --install's symlink without running any desktop integration utilities.
simulator="$HOME/.local/bin/jcode-mobile-simulator"
simulator_log="$XDG_STATE_HOME/jcode-mobile/simulator.log"
mkdir -p "$HOME/.local/bin"
ln -s "$ROOT/scripts/mobile-simulator.sh" "$simulator"
reject_demo_args() {
  if "$simulator" "$@" > "$TMP/output" 2>&1; then
    fail "accepted unsafe demo arguments: $*"
  else
    [[ $? == 2 ]] || fail "expected usage error for: $*"
  fi
}
export TEST_DEMO_HOOKS='JCODE_VOICE_DEMO JCODE_MOBILE_OPEN_URL JCODE_MOBILE_SEND JCODE_MOBILE_USE_CLI_ACCOUNT
  JCODE_MOBILE_DRAFT JCODE_MOBILE_DRAWER JCODE_MOBILE_MAP JCODE_MOBILE_SEARCH JCODE_MOBILE_TABS
  JCODE_MOBILE_KEYBOARD JCODE_MOBILE_ERROR JCODE_MOBILE_ATTACH JCODE_MOBILE_INLINE_CAMERA
  JCODE_MOBILE_APPLE_TOKEN JCODE_MOBILE_APPLE_NONCE JCODE_MOBILE_PERF JCODE_MOBILE_PERF_LOG'
for hook in $TEST_DEMO_HOOKS; do export "$hook=1"; done
export JCODE_MOBILE_PERF_LOG="$TMP/perf.log"
export JCODE_MOBILE_DEMO=git JCODE_MOBILE_SIZE=375x667 JCODE_MOBILE_APPEARANCE=light
for mode in --notifications --activities; do
  reset_case
  export TEST_DEMO_MODE="$mode"
  unset JCODE_MOBILE_ACTIVITY_PREVIEW
  "$simulator" --help | grep -Fq -- "$mode [--dry-run | --rebuild]" || fail "missing $mode preview help"
  rm -f "$simulator_log"
  "$simulator" "$mode" --dry-run > "$TMP/output" 2>&1 || fail "$mode dry-run failed"
  grep -Fxq 'export JCODE_MOBILE_DEMO=notifications' "$TMP/output" || fail "$mode dry-run omitted the notification demo"
  grep -Fq 'justrust build' "$TMP/output" || fail "$mode dry-run omitted the build command"
  if grep -Fq -- "$mode" "$TMP/output"; then fail "$mode leaked into commands"; fi
  # Launch with the opposite setting inherited to exercise both override and unset.
  if [[ "$mode" == --activities ]]; then
    grep -Fxq 'export JCODE_MOBILE_ACTIVITY_PREVIEW=1' "$TMP/output" || fail 'missing activity preview export'
    export JCODE_MOBILE_ACTIVITY_PREVIEW=0
  else
    if grep -Fq 'JCODE_MOBILE_ACTIVITY_PREVIEW' "$TMP/output"; then fail 'notification dry-run changed'; fi
    export JCODE_MOBILE_ACTIVITY_PREVIEW=1
    "$simulator" "$mode" --dry-run > "$TMP/output" 2>&1 || fail 'notification dry-run with inherited flag failed'
    grep -Eq '^unset .*JCODE_MOBILE_ACTIVITY_PREVIEW( |$)' "$TMP/output" || fail 'dry-run did not clear activity preview'
  fi
  [[ ! -e "$TEST_EVENTS" && ! -e "$TEST_NOTIFY_LOG" && ! -e "$simulator_log" ]] || fail "$mode dry-run had side effects"
  printf 'PASS: installed %s dry-run shows offline mode without running commands\n' "$mode"

  bash "$ROOT/scripts/mobile-simulator.sh" "$mode" > "$TMP/output" 2>&1 || {
    cat "$simulator_log" >&2
    fail "$mode used incorrect arguments or environment"
  }
  assert_build_args
  [[ -e "$TEST_APP_LOG" ]] || fail "$mode did not launch after build"
  rm -f "$TEST_BUILD_LOG" "$TEST_APP_LOG"
  unset JCODE_MOBILE_ACTIVITY_PREVIEW
  export TEST_BUILD_MODE=failure
  "$simulator" "$mode" > "$TMP/output" 2>&1 || fail "installed $mode preview failed"
  [[ ! -e "$TEST_BUILD_LOG" && -e "$TEST_APP_LOG" ]] || fail "$mode did not reuse fresh binary"
  rm -f "$TEST_APP_LOG"
  TEST_BUILD_MODE=success "$simulator" "$mode" --rebuild > "$TMP/output" 2>&1 || fail "$mode rebuild failed"
  assert_build_args
  [[ -e "$TEST_APP_LOG" ]] || fail "rebuilt $mode demo did not launch"
  printf 'PASS: %s isolates preview flags, preserves styling and reuses a current build\n' "$mode"

  touch -d @1 "$CARGO_TARGET_DIR/release/jcode-mobile"
  rm -f "$TEST_BUILD_LOG" "$TEST_APP_LOG" "$TEST_NOTIFY_LOG"
  for override in --no-build --no-rebuild --notifications --activities --; do
    reject_demo_args "$mode" "$override"
  done
  reject_demo_args "$mode" --dry-run --rebuild
  reject_demo_args --no-rebuild "$mode"
  reject_demo_args --no-build -- "$mode"
  [[ ! -e "$TEST_NOTIFY_LOG" && ! -e "$TEST_APP_LOG" && ! -e "$TEST_BUILD_LOG" ]] || fail "ran unsafe $mode override"
  if "$simulator" "$mode" > "$TMP/output" 2>&1; then
    fail "$mode build failure unexpectedly succeeded"
  else
    [[ $? == 23 ]] || fail "$mode build failure lost its status"
  fi
  assert_build_args
  [[ ! -e "$TEST_APP_LOG" ]] || fail "$mode build failure opened an older simulator"
  grep -Fq 'could not start' "$TEST_NOTIFY_LOG" || fail "desktop did not report $mode build failure"
  printf 'PASS: %s rejects unsafe overrides and never falls back to a stale demo\n' "$mode"
done
unset TEST_DEMO_HOOKS TEST_DEMO_MODE JCODE_MOBILE_ACTIVITY_PREVIEW
"$simulator" > "$TMP/output" 2>&1 || fail 'ordinary desktop fallback failed'
[[ -e "$TEST_APP_LOG" ]] || fail 'ordinary stale fallback missing'
grep -Fq 'out of date' "$TEST_NOTIFY_LOG" || fail 'ordinary stale fallback warning missing'
printf 'PASS: ordinary desktop fallback still works\n'
printf 'All touch-preview launcher regression tests passed.\n'
