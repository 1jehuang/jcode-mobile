#!/usr/bin/env bash
# App-menu entry point for the native Linux phone preview.
set -euo pipefail
ROOT="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/.." && pwd -P)"
# The installer updates ~/.local/bin. An older cargo-installed justrust can
# otherwise reject hosted builds and silently leave us on the fallback UI.
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"

case "${1:-}" in
  --help|-h)
    printf '%s\n' 'Usage: scripts/mobile-simulator.sh [--install | --dry-run | --rebuild | preview options...]' \
      'Launches the desktop phone preview using touch-preview.sh.' \
      '--install adds an app-menu entry, Desktop shortcut and command.' \
      'With no arguments, opens an existing release preview when available.' \
      '--rebuild builds current source before launching.' \
      'Other options, such as --release, are forwarded to touch-preview.sh.'
    exit 0
    ;;
  --install)
    applications="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
    desktop="$(xdg-user-dir DESKTOP 2>/dev/null || printf '%s/Desktop' "$HOME")"
    mkdir -p "$applications" "$HOME/.local/bin" "$desktop"
    launcher="$ROOT/scripts/mobile-simulator.sh"
    # Desktop Exec quoting must protect shell-independent reserved characters.
    escaped="${launcher//\\/\\\\}"
    escaped="${escaped//\"/\\\"}"
    escaped="${escaped//\$/\\\$}"
    escaped="${escaped//\`/\\\`}"
    escaped="${escaped//%/%%}"
    entry="$applications/jcode-mobile-simulator.desktop"
    cat > "$entry" <<ENTRY
[Desktop Entry]
Version=1.0
Type=Application
Name=Jcode Mobile Simulator
GenericName=Mobile App Preview
Comment=Open the Jcode phone preview with touch emulation
Exec="$escaped"
Icon=jcode
Terminal=false
Categories=Development;
Keywords=jcode;mobile;simulator;preview;iphone;touch;
StartupNotify=false
ENTRY
    chmod +x "$launcher" "$entry"
    ln -sfn "$launcher" "$HOME/.local/bin/jcode-mobile-simulator"
    cp "$entry" "$desktop/Jcode Mobile Simulator.desktop"
    chmod +x "$desktop/Jcode Mobile Simulator.desktop"
    if command -v gio >/dev/null 2>&1; then
      gio set "$desktop/Jcode Mobile Simulator.desktop" metadata::trusted true 2>/dev/null || true
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
      update-desktop-database "$applications"
    fi
    printf 'Installed app-menu entry, Desktop shortcut, and command: jcode-mobile-simulator\n'
    exit 0
    ;;
  --dry-run)
    exec "$ROOT/scripts/touch-preview.sh" "$@"
    ;;
  --rebuild)
    shift
    ;;
  --no-rebuild)
    shift
    set -- --no-build "$@"
    ;;
  '')
    # Open the existing binary only when it is current with the source tree.
    # A stale binary silently drifts from the real app, so rebuild it first and
    # fall back to the old binary only if that build fails (battery, outage).
    binary="${CARGO_TARGET_DIR:-$ROOT/target}/release/jcode-mobile"
    if [[ -x "$binary" ]]; then
      if [[ -z "$(find "$ROOT/src" "$ROOT/crates" "$ROOT/assets" "$ROOT/Cargo.toml" "$ROOT/Cargo.lock" \
            -newer "$binary" -type f -not -path '*/target/*' -print -quit 2>/dev/null)" ]]; then
        set -- --no-build
      else
        FALLBACK_BINARY=1
        stale_stamp="$(stat -c %Y "$binary")"
      fi
    fi
    ;;
esac

state="${XDG_STATE_HOME:-$HOME/.local/state}/jcode-mobile"
mkdir -p "$state"
log="$state/simulator.log"
notify() {
  if command -v notify-send >/dev/null 2>&1; then
    notify-send --app-name='Jcode Mobile Simulator' "$@" >/dev/null 2>&1 || true
  fi
}
if [[ "${1:-}" == --no-build ]]; then
  notify 'Starting Jcode Mobile Simulator' 'Opening the existing release preview. Use --rebuild to update it.'
else
  notify 'Starting Jcode Mobile Simulator' 'Building the desktop preview if needed…'
fi
# GUI launchers have no terminal. Keep build/runtime failures discoverable.
if "$ROOT/scripts/touch-preview.sh" "$@" > "$log" 2>&1; then
  exit 0
elif [[ "${FALLBACK_BINARY:-}" == 1 && "$(stat -c %Y "$binary" 2>/dev/null)" == "$stale_stamp" ]]; then
  # Build failed before replacing the binary. Better an old preview than none.
  notify --urgency=critical 'Jcode Mobile Simulator is out of date' \
    "Rebuild failed (see $log). Opening the older build, which may differ from the app."
  exec "$ROOT/scripts/touch-preview.sh" --no-build >> "$log" 2>&1
else
  status=$?
  notify --urgency=critical 'Jcode Mobile Simulator could not start' "See $log"
  printf 'Simulator exited with status %s. Log: %s\n' "$status" "$log" >&2
  exit "$status"
fi
