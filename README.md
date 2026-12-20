# Jcode Mobile

A native mobile client for Jcode, built in Rust with GPUI. Follow coding sessions, send messages, and work with your agents from your phone. Android support is being implemented using the same GPUI application, not a separate widget UI.

The GPUI app also runs in a phone-sized desktop window for development. Both mobile clients connect to a Jcode backend rather than running the coding agent locally on the phone.

**Try it:** join the public TestFlight beta at https://testflight.apple.com/join/ZHSYwcyf (needs a Jcode account).

[Compare Mobile updates](https://jcode.sh/releases#visual-mobile) in the native Linux phone preview built from public beta source revisions.

**Release notes:** [announce public TestFlight and GitHub releases on Discord](docs/RELEASE_NOTES.md). Internal uploads stay private.

> **Status:** Active development. Platform tooling, account setup, and iOS signing are not yet a one-command onboarding experience.

## What's here

- Chat transcripts with Markdown rendering and tool-call summaries.
- Open **☰** for a single list sorted by recent activity, with live conversations first. Search by title, computer, or `/repo`. A blank tab doesn't create a history entry. An open tab with an unsent draft stays reachable.
- Completed plans appear under the final reply. Tap the summary to see individual tasks. Filled dots mean completed tasks, hollow dots mean canceled ones.
- **Accounts & limits** appears below common repos in an empty chat. From a conversation, open **☰ → Accounts & limits**. Bars show usage, percentages show what remains, and the clock shows time until reset.
- Pinch a photo in chat or tap **2×** to zoom, then drag to pan. **Fit** restores the original view. Tap **Add** on a sent photo or **Add to draft** on a generated image to reuse it without sending a message.
- Photos and videos from **+ → Photos & Videos**. On iOS, **Video File** also opens Files. Choose MP4, MOV or WebM clips up to 16 MiB each and a model that accepts video. Computer-synced chats allow 1 MiB total across up to four attachments and require a compatible live computer and sync service.
- On startup, tabs include live sessions reported by your linked computers. When Cloud opens, it restores non-archived chats active in the past 24 hours, including chats started on mobile. Background tabs load their conversations when selected. Older chats remain available in the sidebar.
- Model and provider selection.
- Cloud account and SSH connection support, plus paired-server connections.
  Enrolled Cloud chats connect directly to the serverless runtime. No sandbox starts until the agent explicitly calls the **env** tool with **action=start** for workspace access. Existing Cloud VMs keep their separate relay.
  See [the runtime boundary and rollout requirements](docs/CLOUD_RUNTIME.md).
- Mobile session synchronization and continuation.
- iOS integrations for notifications, sharing, deep links, and extensions.
- A desktop preview for iterating on the mobile interface.
- [Experimental glasses client](docs/GLASSES.md) in Mobile core for the Frame Kernel Bluetooth simulator. Not a shipped iOS or Android pairing feature.

Some capabilities require a configured account, a compatible Jcode server, or platform-specific provisioning. See the focused guides below for setup details and limitations.

### Moving between sessions

Tap **+** to see **Common repos**. **Start** keeps your draft and opens a new session in that repo on the named computer or Cloud workspace. **Resume** opens an existing chat when a computer cannot start a new one. Scroll down for more folders. The directory picker below the editor only changes Cloud folders.

To start beside a session, tap **+** between cards in the map or hold a tab and choose a new session in its repo. On a supported computer, you can type while the new session starts. Your draft is not sent automatically.

Tabs show a single line of text. Pinch two fingers together in chat, away from a photo, to zoom out. Lift to keep that zoom. Pinch again to see more sessions, or spread to zoom back in. To see all sessions at once, hold a tab or chat message and choose **Show map**.

Each window shows its own chat, tools and draft. Windows follow the computer, display and workspace layout when available. Drag anywhere below the toolbar with one finger to move the map in any direction, even starting on a card. Lift to keep your place. Use the arrows to bring another session into view without switching to it. Tap a card or the toolbar title to open it. **Done** returns to the original chat.

The single line below the editor shows the `/repo`, the machine running tools, the reported inference runtime, the model and the provider account as space allows. Tap Git status (`±` and a file count, or `✓` for clean) to see the branch and changes.

**Synced** means the conversation is saved but that session isn't accepting messages on the computer. Other sessions on the same computer can still be live. **Sends to Cloud** tells you where the next message will go, even while the keyboard is open. Opening a conversation never transfers it.

**Settings → Opening tab** defaults to **Latest focus**. When you open or return to the app, it keeps your last available phone tab unless you focused a Jcode window more recently on a linked Niri desktop. Switching away and back to the same window counts. New messages, window moves and routine sync updates do not. Choose **Last on phone** to ignore laptop focus changes. A draft, recording, pending send or tab you select while the list loads takes priority.

When your computer confirms a session has closed, the phone removes its tab without deleting the conversation. Sleep, an expired heartbeat and connection loss do not count as closes. **Close tab** on the phone dismisses the tab here, not on the computer. Reopen it from **☰** or focus it again on the computer to bring it back.

Startup checks the signed-in account's fresh session lists, not cached sidebar entries. A remembered computer conversation can still open as synced history. Select **Cloud** to load cloud chats on demand. When no saved choice or live layout is available, startup resumes the newest eligible cloud chat or opens a fresh chat. Local computers must have mobile sync enabled and report live presence to supply window positions. To include live sessions older than the sync service's normal 500-row history window, the `subscription-api` Worker must support `include_live=1` (backend commit `daa63e1`). Older Workers still return the normal list.

Provider accounts are grouped by Cloud workspace or live computer, not by your Jcode sign-in. The phone shows masked identities, login problems and available resets when reported. A configured provider may not report limits. Missing data never means 0% left. Computer limits require a compatible live desktop (`f73ccaa87` or later) and sync service (`082e98a` or later). Opening the card refreshes the list without waking another workspace.

## Development

### Identifying a build

Open a blank chat to see the app's development version, for example `v0.1.0-dev.20261218-1154`. The suffix is the source commit's UTC date and time. The short commit hash distinguishes changes made in the same minute. On iOS, **build** is the separate number shown in TestFlight. Neither the dev suffix nor the hash changes Apple's `1.0` marketing version.

Git checkouts and `git archive` carry the same source identity. For builds copied without Git metadata, set `SOURCE_DATE_EPOCH` and `JCODE_BUILD_GIT_HASH` to the mobile commit's Unix timestamp and hash, or the label uses the build time without a hash.

### Requirements

- A Rust toolchain with Rust 2024 edition support.
- The native build dependencies required by the pinned GPUI fork for your platform.
- `justrust` for the development commands and helper scripts below.
- A graphical desktop session for the preview. The touch-preview helper specifically requires Linux and an existing Wayland session.

Dependencies on GPUI and the Jcode SDK are pinned in the Cargo manifests. A separate GPUI checkout is optional for the pinned-dependency workflows below.

### Desktop preview

```sh
git clone https://github.com/1jehuang/jcode-mobile.git
cd jcode-mobile
justrust run
```

On Linux and macOS, resize the preview window to zoom the entire iPhone in or out. The phone stays centered and keeps its proportions. To change the simulated screen size instead, set `JCODE_MOBILE_SIZE` (default `390x844`). Frameless screenshot mode does not zoom.

The desktop app can connect to a real backend. Launching it is not an offline test.
To try the four iOS alerts and their actions with **offline sample chats** on
Linux, run `scripts/mobile-simulator.sh --notifications`. See
[Simulating alerts](docs/PUSH.md#simulating-alerts) for the Apple Simulator files.

For the native Wayland touch-preview workflow using pinned dependencies:

```sh
GPUI_LOCAL=0 ./scripts/touch-preview.sh
```

The helper defaults to a local `~/gpui` checkout when `GPUI_LOCAL=0` is omitted. See [Touch preview](docs/TOUCH_PREVIEW.md) for configuration and input limitations.

### Checks and tests

```sh
justrust check
justrust test -p jcode-mobile-core
GPUI_LOCAL=0 ./scripts/mobile-fuzz.sh
```

The mobile fuzz launcher runs the app's widget tests headlessly and serially rather than launching the application. Its dependency resolution is offline, so the required dependencies must already be cached.

To exercise the theme, motion, and text-scale matrix:

```sh
GPUI_LOCAL=0 ./scripts/mobile-fuzz.sh --matrix
```

See [Mobile fuzzing](docs/MOBILE_FUZZING.md) for replay controls, environment requirements, and coverage limits.

### iPhone builds

`scripts/ios-bundle.sh` builds and packages an iPhone app into `target/ios/JcodeMobile.ipa`.

This is a specialized workflow, not a standalone bootstrap script. It expects Apple SDK and cross-compilation tooling on Linux, or Xcode tooling on macOS. Device installation also needs signing and provisioning configuration. The Linux path currently selects Rust `1.98.1` and expects an SDK under `~/.swiftpm/swift-sdks/darwin.artifactbundle`.

```sh
CARGO=justrust ./scripts/ios-bundle.sh
```

For simulator packaging, the script supports `SIM=1`. The device development helper, `scripts/ios-dev.sh`, additionally expects a local `~/gpui` checkout, `xtool`, and `pymobiledevice3`.

For the managed Linux VM, see [Cloud iOS builds](docs/CLOUD_IOS_BUILD.md). The isolated cloud runner builds and signs an IPA without uploading another TestFlight release.

### Android builds and emulators

Android is being rebuilt around the same GPUI application used by iOS, with a new Android platform backend in the shared GPUI fork. The separate Java widget interface and its JNI session adapter have been withdrawn. Earlier Java-shell test results are not validation of the replacement GPUI application.

The Android SDK, NDK, JDK, and API 30/35 emulator images remain installed for development. Release readiness and publication require fresh validation of the actual shared GPUI application.

## Repository layout

| Path | Purpose |
| --- | --- |
| `src/` | GPUI application, mobile interface, and platform integration |
| `crates/jcode-mobile-core/` | UI-independent connection, account, session, and synchronization logic |
| `assets/` | Bundled fonts and icons |
| `ios-res/` | iOS resources and privacy manifest |
| `ios-ext/` | iOS extension sources |
| `android/` | Android native application packaging and platform services |
| `scripts/` | Preview, testing, packaging, and device tooling |
| `docs/` | Focused development and integration guides |
| `appstore/` | App Store assets and metadata |

## Further reading

- [Cloud machine and GitHub access](docs/CLOUD_MACHINE.md)
- [Touch preview](docs/TOUCH_PREVIEW.md)
- [Mobile fuzzing](docs/MOBILE_FUZZING.md)
- [Synced continuation](docs/SYNCED_CONTINUATION.md)
- [Push notifications](docs/PUSH.md)
- [iOS extensions](docs/IOS_EXTENSIONS.md)
- [Connection latency](docs/CONNECTION_LATENCY.md)

## Contributing

Small, focused changes are welcome. Include reproduction steps for bugs, describe any backend or device prerequisites, and run the relevant checks before submitting a pull request. Never commit account tokens, SSH private keys, signing credentials, or provisioning secrets.
