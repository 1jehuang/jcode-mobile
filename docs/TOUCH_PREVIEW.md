# Touchscreen preview on Linux

## Desktop launcher

Install the app-menu entry, Desktop shortcut, and shell command:

```bash
scripts/mobile-simulator.sh --install
```

Open **Jcode Mobile Simulator** from your app launcher or Desktop, or run
`jcode-mobile-simulator` in a terminal. It starts the same native phone preview
as `touch-preview.sh`. Every launch checks whether `src/`, `crates/`, `assets/`
or the Cargo manifests are newer than the release executable. If they are, it
rebuilds first so the preview does not drift from the real app. If that rebuild
fails (battery build restrictions, hosted outage), it opens the older build and
shows an "out of date" notification. `--rebuild` always rebuilds, and
`--no-rebuild` opens the existing build without checking. If no release executable exists,
the first launch builds it and can take longer. Build and runtime
output is saved to `${XDG_STATE_HOME:-$HOME/.local/state}/jcode-mobile/simulator.log`.
Startup failures show a desktop notification when `notify-send` is available.
Run `scripts/mobile-simulator.sh --dry-run` to inspect the launch command.
This is a Linux preview, not Apple's iOS Simulator.

## Terminal launch

Run from a terminal inside an existing **Wayland** desktop session:

```bash
scripts/touch-preview.sh
# Release builds are the default. Inspect without building/launching:
scripts/touch-preview.sh --release
scripts/touch-preview.sh --dry-run
```

The launcher is non-interactive and executes `justrust build --release --package
jcode-mobile --bin jcode-mobile`, then runs the downloaded release executable
locally. This allows hosted compilation while local builds are disabled on
battery, unlike `justrust run`, which always builds locally. A failed build
never launches an older executable. Build options are forwarded, with
`--target-dir` supported. Custom profiles and cross targets are rejected because
this preview runs on the host. Pass app arguments after `--`.
It does not start a compositor, switch sessions, install
packages, or change login settings. You need Linux, `justrust` on PATH, normal
GPUI Linux build dependencies, and a working Wayland compositor. For physical
touch testing the compositor must expose the touchscreen to the application.
`WAYLAND_DISPLAY` must name an existing socket, relative to `XDG_RUNTIME_DIR`
or absolute. The launcher rejects `ZED_HEADLESS` and removes `DISPLAY` only in
its own process, preventing an accidental X11/XWayland fallback. A socket check
is not proof of compositor connectivity or touchscreen support.

## Local GPUI and native touch status

By default the preview uses the pinned GPUI revision, which includes native
Wayland touch support. Opt into local development with `GPUI_LOCAL=1`, which
uses `$HOME/gpui`. Select another checkout with
`GPUI_LOCAL=1 GPUI_DIR=/absolute/path/to/gpui`. The command-line Cargo overrides follow the
pattern in `scripts/ios-bundle.sh`, without editing Cargo.toml or persistent
Cargo configuration. They patch the GPUI git source for `gpui`, `gpui_platform`,
`gpui_linux`, `gpui_wgpu`, `gpui_macros`, shared string/util crates, and the other
GPUI platform crates present in that checkout. The crates.io `gpui` override is
also redirected locally so `gpui-thinking-orbs` uses the same GPUI type identity.
Both source overrides for the repository's vendored `cgl` are kept local too.
Normal dependency resolution when you actually run may update Cargo.lock.

```bash
GPUI_LOCAL=1 GPUI_DIR=/home/jeremy/gpui scripts/touch-preview.sh
scripts/touch-preview.sh # pinned revision, not local touch work
```

**Native finger input depends on GPUI's Wayland `wl_touch` implementation.**
The pinned GPUI revision subscribes to `wl_touch` and forwards contact down,
motion, up, and cancellation into the same recognizer used on iOS. Contacts
retain their starting window and get unique IDs even when Wayland reuses a slot.
Capability loss cancels active touches instead of treating them as taps.
This launcher alone does not provide that implementation. Use the checkout
containing the backend changes (`fe70561`, native Wayland touchscreen input),
and verify actual taps, drags, scrolling, cancellation, and long presses on
hardware. The pinned revision
includes that implementation, but does not include uncommitted local changes. XWayland pointer events are
not evidence that native Wayland touch works. Multitouch and gesture fidelity
must not be assumed from a successful build or mouse-only test.

The app already enables **mouse-to-touch emulation** on desktop: mouse presses
and drags pass through GPUI's touch recognizer. This remains useful without a
physical touchscreen, but is not hardware-touch validation. It also already has
a clickable simulated phone keyboard. This is not UIKit's keyboard, a compositor
keyboard integration, or an iOS simulator. Safe areas, keyboard insets, platform
services, haptics, and system interaction still need real iPhone testing. The
preview connects to real services and uses real stored accounts, not mock data.

## Trying the gestures

- Swipe right from the leftmost 10% of the **phone screen**, not the desktop
  window, to open the sessions drawer. Swipe it left or tap the dimmed chat to
  close it. At the default 390-point width, the opening zone is 39 points wide.
- Swipe horizontally farther inside the chat to switch tabs. On a phone row,
  pull left past the last tab and release when the **+** at the right edge
  fills in to create a tab.
- On a touchscreen, pinch away from a photo and move both fingers. The map
  should follow their midpoint on the first pinch. Lift one finger and keep
  dragging with the other. With a mouse, long-press a tab or chat message and
  choose **Show map** instead. Tap a small **+** to
  [insert a session](../README.md#exploring-the-session-map) in that gap.
  Dragging across it should only pan the map.

## Voice input

Pull-to-talk records real audio on Linux.
It requires `parec` and a PulseAudio-compatible server (PipeWire PulseAudio works).
Pull up from the input line at any scroll position. Hold to speak, then release
to transcribe and send. Release while still deeply pulled to lock hands-free, then tap
**the microphone** to stop and send, or **Cancel dictation** in the input line to discard.

Move back down without lifting to finish a segment, then pull up again to start
another. The 24 waveform bars can reach 64 points when fully revealed. Scrolling
the transcript itself never starts the microphone.

Recognition uses the shared `jcode-voice` Nari protocol through the authenticated Jcode cloud realtime relay, streaming microphone PCM while capture is active. It does not upload batch previews or use a Groq fallback. See [Voice gestures](VOICE_GESTURES.md) for details.

Sign in to Jcode. The preview and iPhone use the account's cloud bearer, not a local Nari API key. The relay must be deployed with its own server-side Nari credential. No provider key is copied to the phone. Never copy keys into documentation, screenshots, shell history, or bug reports.

## Existing preview environment options

All app environment settings are inherited unchanged. Defaults remain app-owned:

| Variable | Behavior |
| --- | --- |
| `JCODE_MOBILE_SIZE=375x667` | Phone content size in logical pixels, default `390x844`. Safe areas are selected from height. |
| `JCODE_MOBILE_FRAMELESS=1` | Hide the simulated device frame and its extra padding. |
| `JCODE_MOBILE_MOUSE=1` | Disable mouse-to-touch emulation and restore ordinary mouse input. Leave unset for emulation. |
| `JCODE_MOBILE_KEYBOARD=0` | Disable the simulated keyboard. Unset shows it when an input is focused. `1` forces it visible, even without focus. Any other set value except `0` also forces it. |
| `JCODE_MOBILE_TEXT_SCALE=1.3` | Override text scale. |
| `JCODE_MOBILE_REDUCE_MOTION=1` | Reduce motion (`0` leaves it off). |
| `JCODE_MOBILE_APPEARANCE=light` | Light appearance, otherwise dark. |
| `JCODE_MOBILE_USE_CLI_ACCOUNT=1` | Reuse the jcode CLI login when available. This opts into a real account. |
| `JCODE_MOBILE_DRAFT=text` | Prefill the composer. |
| `JCODE_MOBILE_DRAWER=1` | Start with the session drawer open. |
| `JCODE_MOBILE_SEARCH=text` | Prefill drawer search. |
| `JCODE_MOBILE_TABS=3` | Request initial session tabs. |
| `JCODE_MOBILE_ERROR=text` | Show a sign-in error banner. |
| `JCODE_MOBILE_OPEN_URL='jcode://new?text=hi'` | Exercise deep-link handling at launch. |
| `JCODE_MOBILE_SEND=text` | Automatically send a message once connected. Use deliberately, it can create real server work. |
| `JCODE_MOBILE_HAPTICS_LOG=1` | Log desktop haptic requests, which do not generate physical phone haptics. |

`FRAMELESS`, `MOUSE`, `DRAWER`, `USE_CLI_ACCOUNT`, and `HAPTICS_LOG` are
presence-based flags: setting them to `0` still enables their behavior. Unset
them to disable it. Do not share account credentials or Apple sign-in token
variables in screenshots, shell history, or bug reports.

```bash
JCODE_MOBILE_SIZE=390x844 JCODE_MOBILE_KEYBOARD=1 \
  scripts/touch-preview.sh
```

For launcher-only validation, `bash -n scripts/touch-preview.sh` checks syntax.
`--help` needs no compositor. `--dry-run` checks prerequisites and prints the
shell-escaped command, but does not compile, launch a GUI, or test touch input.
