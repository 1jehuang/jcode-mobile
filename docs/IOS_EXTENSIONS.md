# iOS system integrations

jcode-mobile is cross-built from Linux (`scripts/ios-bundle.sh`). This document
covers the parts that go beyond the Rust/GPUI binary.

## Layout

```
jcode.app/
  jcode                         Rust/GPUI binary
  Frameworks/JcodeBridge.framework   Swift dylib, dlopen'd by src/ios_ext.rs
  PlugIns/JcodeLive.appex       WidgetKit extension (Live Activity + Dynamic Island)
  PlugIns/JcodeShare.appex      Share extension
```

The Swift sources are a SwiftPM package in `ios-ext/`, built by
`scripts/ios-ext.sh` with the Darwin Swift SDK
(`swift build --build-system native --swift-sdk arm64-apple-ios`).
`NO_IOS_EXT=1` skips it. Bundle IDs and provisioning profiles for the
extensions come from `scripts/asc_extensions.py`.

## Composer attachments

The composer `+` shows three icons: camera, gallery and file. Only VoiceOver
announces their labels. The camera offers photo and movie capture when supported.
Attach or remove up to four items and send with or without text.
On iOS, tap the live preview above the buttons for a photo or hold it for
half a second to start a video. The larger viewfinder's shutter works the
same way. Wait for **REC**, then lift to attach the clip to the draft, not send it.
Switching tabs, closing the camera or backgrounding during a hold discards it.
The first microphone prompt interrupts the hold. Hold again after answering.
Without microphone access the badge says **REC · Muted**. Previewing and
taking stills never request microphone access.

Camera access is requested on opening the camera. The library uses
PHPicker, so it does not request access to the user's whole photo library.
The Swift bridge in `Sources/JcodeBridge/Media.swift` normalizes orientation,
scales the longest side to at most 1440 pixels and starts JPEG encoding at quality
0.78, reducing quality or dimensions as needed to stay under 240 KiB per photo.
Four photos fit within the computer-sync command payload budget.
Record a movie, choose an MP4 or MOV in Photos, or select a clip in Files,
including WebM. The phone keeps a clip that fits and tries to compress a
larger one locally. Photos can supply a temporary URL without an extension.
In that case the bridge uses the supported movie type it requested. The
picker's `;jcode-source=<hex>` tag identifies duplicate selections only.
It is never part of the MIME type sent to the player or the server.

Cloud allows **16 MiB per clip**. When the composer says **Cloud gets video
frames only, no audio**, Direct Cloud receives a JPEG contact sheet instead
of the movie. Tap play to watch the local clip. A history refresh can retain
it in the open chat when the prompt and uploaded sheet match. After a cold
start the sheet alone cannot restore the movie or its soundtrack.

Files opens a single-selection document picker for any data type. The bridge
reads the chosen URL under its temporary grant. Recognized photos and videos use
the same media paths as above. Other files share a **64 KiB** per-message limit.
The SDK and sync API accept only media in `images`, so the app sends small files
in the prompt as named JSON records with UTF-8 text or standard base64. Other
clients can see those records. Mobile restores file tiles on history refresh.
This does not upload files into a workspace or grant access to a local path.

Draft attachments stay with their tab. Computer-synced chats send the prepared
clip's MIME type and base64 bytes to the existing live computer session.
A current computer accepts **16 MiB per video**, uploaded to private relay
storage and referenced from the command. Photos and files stay inline and share
**1 MiB decoded total**. A computer that does not report `attachment_refs`
keeps that 1 MiB total for videos too. Video requires a compatible sync
service, computer daemon and model.
`JCODE_MOBILE_ATTACH=/path/to/clip.mp4` supplies a desktop preview picker result.

Device acceptance still required: allow/deny camera and microphone, tap and
hold both shutters, check clip orientation and sound, release at the size
limit, retake a photo and movie, multi-select from Photos, select a document in Files,
cancel or background while picking, and send to a compatible model.

## Deep links: `jcode://`

Everything enters through one URL scheme, parsed in `src/ios_ext.rs`
(`DeepLink`) and applied in `src/app/deep_link_glue.rs`:

| URL | Effect |
|-----|--------|
| `jcode://new` | new session tab |
| `jcode://new?text=...` | new tab, prompt prefilled and sent |
| `jcode://ask?text=...` | same as above |
| `jcode://session/<id>` | open/focus that session |

GPUI (`gpui_ios/src/platform.rs`) forwards `application:openURL:`,
home-screen quick actions, and `continueUserActivity` (Siri/Shortcuts) as URLs
to `App::on_open_urls`. For dev: `JCODE_MOBILE_OPEN_URL=jcode://... ` on launch.

## Live Activity / Dynamic Island

On iOS 16.2+ with `NSSupportsLiveActivities`, `sync_live_activity()` passes
the account-wide `AgentsState` as JSON to `jcode_live_sync`. JcodeBridge owns
one ActivityKit activity, adopts remote starts and reports token changes.
For local snapshots over 3,800 bytes it shortens text, then drops trailing
rows as needed. An empty snapshot ends the activity with **All agents idle**
on the Lock Screen for a minute. Sign-out requests immediate removal via
`jcode_live_end`.

- **Lock Screen / expanded:** show up to three sessions, two at larger text
  sizes and one at accessibility sizes. Rows use the session title (then plan,
  then `Jcode`), status, elapsed time and task progress when available. A live
  computer position adds a locator such as `W2 D1 · C3 R1`. Each row opens
  `jcode://session/<id>`. Tapping the activity itself opens the first session.
- **Compact:** the leading tile marks the first session. `W2 D1 +2` means
  workspace 2 on display 1, plus two other agents. Without a position, show
  the status symbol and a short title or initials instead.
- **Minimal:** show just the tile or, without a position, initials. A ring
  surrounds the fallback symbol or initials when aggregate progress is known.

The fixed 4 × 2 grid starts at the top left. Dim cells are guides, not other
windows. Out-of-grid positions never wrap. Rows keep numeric coordinates,
and small island marks show `C`/`R` numbers if both fit two digits. Otherwise
they use the fallback symbol or initials. The widget hides Cloud and invalid
positions, and all positions when ActivityKit marks the snapshot stale. Links
still work. See [the spatial contract](PUSH.md#position-and-alert-subtitles)
and [preview modes](PUSH.md#simulating-alerts).

## Share extension

Collects shared text and URLs, then opens `jcode://new?text=<shared>` via the
responder chain, so the main app does all the work.

**Why no App Group:** a shared container would need an App Group capability
on both bundle IDs, plus provisioning changes, and the app would still have to
poll the container. Handing the payload over in the URL is stateless and needs
no entitlements. The limit is URL length, which is fine for text and links.
Files and images are not supported.

## Shortcuts / Siri (App Intents limitation)

**App Intents cannot be built from Linux today.** An `AppIntent` only shows up
in Shortcuts if the bundle contains `Metadata.appintents`. Xcode generates this
with `appintentsmetadataprocessor` by reading the Swift compiler's const-value
output. That tool ships only as a macOS binary inside Xcode (the Darwin Swift
SDK bundle contains the macOS build too), and the format is undocumented. Without
the metadata, compiled intents are invisible.

What we ship instead, all buildable on Linux:

- **NSUserActivity shortcuts:** JcodeBridge's `jcode_donate_shortcuts` donates
  "New jcode session" and "Ask jcode" (declared in `NSUserActivityTypes`).
  They appear in Shortcuts, Siri Suggestions and Spotlight, and can be given a
  Siri phrase. They arrive through `continueUserActivity` with a `url` in
  `userInfo`.
- **Home-screen quick action:** "New session" (`UIApplicationShortcutItems`).
- **Shortcuts "Open URL"** with any `jcode://` link above, including
  `jcode://ask?text=` combined with "Ask for Input" for a parameterized prompt.

To add real App Intents later, build `ios-ext` once on a Mac with Xcode and
copy the resulting `Metadata.appintents` into the bundle (it only changes when
the intent definitions change).

## VoiceOver

GPUI builds an AccessKit tree. `gpui_ios/src/accessibility.rs` flattens it into
`UIAccessibilityElement`s on the root view. It is active when VoiceOver or
Switch Control is running (or `GPUI_IOS_A11Y=1`). Buttons merge their child text
into one label, and activation sends AccessKit `Click`.

GPUI only exposes elements with an explicit role, so app code tags controls
with `src/app/a11y.rs`: `.a11y_button("label")` for icon-only controls (≡, +,
↓, ×, ↻) and `.a11y_text_button()` for text buttons and composer pills.
