#!/usr/bin/env bash
# Launch smoke test on iOS Simulators (macOS only).
# Usage: scripts/ios-launch-smoke.sh <path/to/App.app> [seconds]
# Installs and launches the app on one iPhone per installed iOS runtime and
# fails if it is not still running after N seconds (default 20). This catches
# launch crashes such as UIScene delegate assertions and Rust panics before
# UIApplicationMain, which never produce a TestFlight crash report.
set -uo pipefail
APP="$1"; WAIT="${2:-20}"
BUNDLE=sh.jcode.mobile.rust
OUT="${OUT:-launch-out}"; mkdir -p "$OUT"
REPORTS="$HOME/Library/Logs/DiagnosticReports"

xcrun simctl list runtimes
DEVS=$(xcrun simctl list devices available -j | python3 -c '
import json,sys
d=json.load(sys.stdin)["devices"]
for rt,l in sorted(d.items()):
    if "iOS" not in rt: continue
    phones=[x for x in l if x["name"].startswith("iPhone")]
    if phones: print(rt.rsplit(".",1)[-1]+" "+phones[-1]["udid"])')
[ -n "$DEVS" ] || { echo "no iPhone simulators available"; exit 1; }

touch "$OUT/.start"
fail=0
while read -r RT DEV; do
  echo "=== $RT ($DEV)"
  xcrun simctl boot "$DEV" 2>/dev/null || true
  xcrun simctl bootstatus "$DEV" -b >/dev/null
  xcrun simctl install "$DEV" "$APP" || { echo "FAIL $RT: install"; fail=1; continue; }
  xcrun simctl spawn "$DEV" log stream --level debug \
    --predicate 'process == "jcode-mobile"' > "$OUT/$RT.log" 2>&1 &
  LOGPID=$!
  # --console-pty captures stdout/stderr, including Rust panic messages.
  xcrun simctl launch --console-pty --terminate-running-process "$DEV" "$BUNDLE" \
    > "$OUT/$RT.console" 2>&1 &
  CON=$!
  sleep "$WAIT"
  # simctl stays attached while the app runs. launchctl list in the sim is flaky.
  if kill -0 "$CON" 2>/dev/null; then
    echo "PASS $RT: running after ${WAIT}s"
  else
    echo "FAIL $RT: app exited within ${WAIT}s"; fail=1
    echo "--- console"; tail -40 "$OUT/$RT.console"
    echo "--- log"; grep -i -E "assert|exception|panic|terminat|fatal" "$OUT/$RT.log" | tail -30
  fi
  kill "$CON" "$LOGPID" 2>/dev/null
  xcrun simctl terminate "$DEV" "$BUNDLE" 2>/dev/null
  xcrun simctl shutdown "$DEV" 2>/dev/null
done <<< "$DEVS"

find "$REPORTS" -newer "$OUT/.start" -name 'jcode-mobile*' -exec cp {} "$OUT/" \; 2>/dev/null
for f in "$OUT"/jcode-mobile*; do [ -e "$f" ] && { echo "--- crash report $f"; head -80 "$f"; }; done
exit $fail
