# Jcode Mobile

A native mobile client for Jcode, built in Rust with GPUI. Follow coding sessions, send messages, and work with your agents from your phone. Android support is being implemented using the same GPUI application, not a separate widget UI.

The GPUI app also runs in a phone-sized desktop window for development. Both mobile clients connect to a Jcode backend rather than running the coding agent locally on the phone.

**Try it:** join the public TestFlight beta at https://testflight.apple.com/join/ZHSYwcyf (needs a Jcode account).

[Compare Mobile updates](https://jcode.sh/releases#visual-mobile) with side-by-side stills and playable gesture demos from public beta versions.

**Release notes:** [TestFlight and GitHub announcements on Discord](docs/RELEASE_NOTES.md). The watcher automatically announces internal TestFlight builds without a join link. It updates the same message when it verifies public availability.

> **Status:** Active development. Platform tooling, account setup, and iOS signing are not yet a one-command onboarding experience.

## What's here

- Chat transcripts with Markdown and tool-call summaries. Confirmed edits and patches show green additions and red deletions before the output token count. Swarm activity stays compact and doesn't expand.
- Queued prompts use the same card as delivered prompts, with colored text and a separate rounded badge showing queue position (**Q1**, **Q2**, …), as on Desktop.
- [Pull to talk](docs/VOICE_GESTURES.md) from the input line, even while reading earlier messages. Speak while holding, then lift to send.
- Swipe right from the **leftmost 10%** of the chat to open the sessions drawer. Search by title, computer, or `/repo`. Live conversations appear first, then recent history. Blank tabs stay out of history, but tabs with unsent drafts remain reachable.
- Completed plans appear under the final reply. Tap the summary to see individual tasks. Filled dots mean completed tasks, hollow dots mean canceled ones.
- Your Jcode account appears under the version on a new tab. **Accounts & limits** shows provider usage below the shortcuts and in the sessions drawer. Bars show usage, percentages show what remains, and the clock shows time until reset.
- Images in replies fit the chat column. Tap a photo to zoom in place, drag to pan, or pinch to adjust the zoom. Tap again to fit the whole image.
- Fenced `mermaid` flowcharts fit the transcript column, your text size and the space above the keyboard. Long labels wrap. In very short or narrow views the flow can turn sideways to keep the text readable. Tap a node to trace its connections, or tap a line or its label to highlight just that path. **Copy** takes the label text (or the endpoints of an unlabeled line). On a phone, **Select** opens the system text selector. Tap the same item or empty space to clear the selection.
- **Zoom** centers on a selection when possible. Pinch to adjust, drag to pan, or tap **Fit** to see the whole diagram. With nothing selected, tapping empty space also toggles zoom. [Form](crates/form-mermaid/README.md) lays out a subset of ASCII `graph` and `flowchart` diagrams offline. Unfinished, unsupported or over-budget blocks stay readable as code.
- Tap **+** to show three icons beside the repo: **camera** for photos or video, **gallery** for saved photos or videos, and **file** to browse any file type. On iPhone with camera access, tap the live preview for a photo or hold it to record video and lift to attach. Tap **×** to close the preview. On Android, choose **Record video** and confirm the take in the camera app. Attaching a clip doesn't send it.
- Attach up to four items. Non-media files share a 64 KiB limit per message and travel inline as text or base64, not as workspace uploads.
- Recording targets about **20 seconds** in a computer-synced chat and **90 seconds** in Cloud. Computer sync shares **1 MiB** across all attachments, so other items can shorten recording time. Cloud allows **16 MiB per clip**. The phone tries to compress oversized clips without trimming them. If a clip won't fit, shorten it or remove other items from a synced draft.
- Attach MP4, MOV or WebM. Sending the original requires a compatible model and connection. Computer sync also needs a live computer and compatible sync service. When the composer says **Cloud gets video frames only, no audio**, the phone sends a sheet of still frames instead of the movie. You can still play the local clip in the open chat, but Cloud can only restore the frames after a restart.
- Tap the **play** button on a draft, sent video or attached reply to watch it without leaving Jcode. Playback uses the phone's codecs, not the model. H.264 MP4 is the most portable option. A `[Video]` label without a play button means the chat didn't deliver the clip itself. Finish voice capture before playing a video.
- On startup, tabs include live sessions reported by your linked computers. When Cloud opens, it restores non-archived chats active in the past 24 hours, including chats started on mobile. Background tabs load their conversations when selected. Older chats remain available in the sidebar.
- Interact with an HTML preview directly in chat. Live previews can load online resources automatically. Short pages fit their content. Long pages scroll inside the card, leaving room for the conversation and keyboard. Drag from the header or past a page edge to scroll the chat. Tap **Open ↗** for a separate full-screen view. Links open in your browser. See [connected previews](docs/INLINE_HTML.md) for sharing, file selection and drafts.
- Model and provider selection.
- Cloud account and SSH connection support, plus paired-server connections.
  Enrolled Cloud chats connect directly to the serverless runtime. No sandbox starts until the agent explicitly calls the **env** tool with **action=start** for workspace access. Existing Cloud VMs keep their separate relay.
  See [the runtime boundary and rollout requirements](docs/CLOUD_RUNTIME.md).
- Mobile session synchronization and continuation.
- iOS integrations for notifications, sharing, deep links, and extensions.
- [Private Firefox on iPhone](docs/PRIVATE_FIREFOX.md) controls a separate browser on a paired Linux computer. It requires a dedicated Linux helper. Screen contents and input stay out of chat.
- A desktop preview for iterating on the mobile interface.
- [Experimental glasses client](docs/GLASSES.md) in Mobile core for the Frame Kernel Bluetooth simulator. Not a shipped iOS or Android pairing feature.

Some capabilities require a configured account, a compatible Jcode server, or platform-specific provisioning. See the focused guides below for setup details and limitations.

### Moving between sessions

Tap **+** to see up to seven **Common folders & repos**. Frequent, recent chats count more, especially when you send prompts from your phone. Tap **Show more** for the next set.

**Start** opens a fresh chat in that folder with your draft. If no live session in a computer folder can accept a new chat, the folder still appears with **View chats**. Tap it to browse just that folder on that computer without sending your draft. **All chats** clears the filter.

Under **Home directories**, tap a computer or Cloud workspace to start in its home (`~`) instead of your default folder. Each connected computer that accepts new chats appears once, even if it hasn't reported a folder. To continue an existing chat, use the sessions drawer. The directory picker below the editor only changes Cloud folders.

Each group of bars is a workspace. Its number appears to the left of the group you’re in, matching the session map. Switch workspaces and the new group spreads out while the others pack together. The underline follows the current session. Switching tabs in the same group doesn’t move the number.

Taller bars mean longer transcripts, and wider bars belong to the current workspace. Color tracks todo completion: red for no todos or none done, amber at halfway, green when all are done. Canceled todos don't count. On a working tab, a thicker band of ink travels down the bar. With Reduce Motion, it stays in the middle.

The pinned todo bar matches the tab's overall progress color. Each segment fills as its own phase finishes.

Tap a mark to switch tabs, or swipe across the chat away from the left edge to move within a row. To dismiss the drawer, tap the dimmed chat or swipe left outside an open tab.

- **Doom Scroll Mode:** Double-tap the transcript to enter or exit. A glass pill appears briefly without moving the conversation. Swipe **up** for the next chat or **down** to go back. Lift to switch, or slide back to cancel.

  Each pass starts in **Inbox**. Swipe **left** to set a conversation aside in **Backlog**. In Backlog, swipe **right** to return it to Inbox. Hold a message to switch lists, move the chat, or enter or exit the mode. An empty Inbox offers **Show Backlog** when there’s something ready there. Sending a new prompt brings a deferred conversation back to Inbox. Typing a draft or receiving an update does not. Backlog is saved for this account on this phone.

  Stay on your current Inbox chat if it’s ready. Otherwise, start with the newest finished reply. Both lists skip running chats and blank tabs across workspaces. If the chat you’re reading starts working, review moves on. When nothing is ready, wait here for a reply or exit. Tap a running tab to open it outside review.

  New replies move ahead of the remaining chats without interrupting what you’re reading. A swipe already in progress won’t change destinations. Finished replies come first, newest dated first, then chats waiting for input, errors and other idle chats. An unopened computer chat with a completed plan counts as finished. Ties follow tab order. Each chat keeps its draft and reading position.

- **Close a tab:** In the sidebar, swipe left on an open session until **Close tab** fills in, then lift. Slide back to cancel. The sidebar stays open, saved history is not deleted, and the last tab stays open.

- **New phone tab:** Tap **+** at the top right of chat or the map. The new tab opens immediately to the right of the active tab in the same workspace, without opening a window on your computer. You can also pull left past the last tab in a phone row and release when the **+** fills in. A linked computer's row stops at its last tab.
- **New session on the same laptop:** Long-press a tab or chat message from a supported live laptop session. Choose a new session in that repo or in the laptop's home directory, or fork the session. If the menu offers a Cloud alternative instead, it asks for confirmation before using Cloud.
- **Clear a Cloud conversation:** Hold its active tab and choose **Clear conversation**, then confirm. This is available when the chat is connected, idle and not empty. Closing a tab does not clear it.
- **Settings:** Tap the account row at the bottom of the sessions drawer. Expand **Account & privacy**, **Devices**, **Cloud machine** or **Gesture guide**. Opening a section alone never changes a preference.

### When chat stops updating

In a chat with saved messages, tap the connection status beside the editor for a recovery tip. Tap again to dismiss it, or wait six seconds. With the keyboard open, the tip replaces the label briefly so you can keep editing. Tapping the status never retries a request or sends a message.

- **Phone offline · 17s** means the phone has reported no network path for 17 seconds. Check Wi-Fi or mobile data. A timeout alone doesn't trigger this label.
- **Sync relay unreachable** means Jcode couldn't refresh synced messages. It retries the read. **Computer chat inactive** means the relay answered, but the chat is no longer live. Reopen it in Jcode on your computer. If the editor says **Sends to Cloud**, a new send continues there instead.
- **Reconnecting to Cloud** means the Cloud session itself lost its connection. Wait for it to reconnect. If it stays **Cloud disconnected**, pull down to reconnect. A slow update alone doesn't mean the connection failed.
- **Delivery pending** means Jcode is waiting for confirmation. A timed **Receipt** warning means the check failed, not that the message was rejected. Check the conversation before sending again.

The time is how long Jcode has observed that problem, not the age of the last message. When the phone reconnects, a separate service problem can still be visible with its own elapsed time. Recovery doesn't resend messages. Review any unsent draft and attachments, then tap **Send** when ready.

### Taking back a follow-up

Swipe left on a **Q** message until **Take back** appears, then lift. Slide back before lifting to cancel. Only that message and its attachments return to the editor. Finish an existing draft first. If you started typing while waiting for confirmation, finish your draft and tap **Restore message**.

**↑** means the message has been submitted, **…** means speech is still being transcribed, and **!** means to check delivery or review the message. These rows cannot be taken back. On routes without server cancellation, a message is eligible only while it is still waiting on the phone.

### Sending photos with voice

Attach photos before starting a voice message. Pull to send, and the photos go with the spoken message once. Text already in the editor and photos added later stay in your draft.

### Exploring the session map

Pinch in chat, away from a photo, to zoom out. Move both fingers together to pan as you pinch. The map follows their midpoint from the first pinch. Lift one finger and keep dragging with the other, or lift both to keep your position and zoom. The blue ring marks the session under the pointer, the center of a pan or the midpoint of a pinch. Spread to full size and lift to open the highlighted session. To see all sessions at once, long-press a tab or chat message and choose **Show map**.

The usual tabs and **+** stay at the top. Tap a tab or card to open that session. The underline stays on the current chat while you preview other cards. Each card shows its own chat, tools and draft, arranged by computer, display and workspace when available.

The **minimap** sits just below the tabs on the right. Its outline shows which part of the layout is visible as you pan and pinch. Drag anywhere on the map, even across the minimap, to pan. Tap the underlined tab to return to your original chat.

Tap a small **+** between cards to insert a tab there. The card on the left (or above in a stack) supplies the repo. Cloud uses your home directory if the repo is unknown. On a supported live laptop, the editor opens immediately while the laptop starts the session. You can type and attach photos while you wait. Nothing is sent automatically or redirected to Cloud. Inserting a tab in the phone map doesn't move or create desktop windows.

### Reading session details

The sidebar shows the Git branch next to the repo on the second line when a live computer reports it or the Cloud tab has inspected its checkout. Search by branch name to find matching sessions.

The single line below the editor shows the runtime and tool locations on the left. A purple ink cloud means **Serverless**. **Idle** means no tool is currently running on that device, not that the chat failed. Tap a compact status for details or an arrow to see more locations. Tap the runtime for full context and limit readings when reported.

With the keyboard closed, the right side shows the model and authentication method (such as OAuth or API key) as space allows, not an email address. Tap Git status next to the `/repo` (`±` and a file count, or `✓` for clean) to see the branch and changes.

**Synced** means the conversation is saved but that session isn't accepting messages on the computer. Other sessions on the same computer can still be live. **Sends to Cloud** tells you where the next message will go, even while the keyboard is open. Opening a conversation never transfers it.

When you return to the app, it keeps your last available phone tab unless you focused a Jcode window more recently on a linked Niri desktop. Switching away and back to the same window counts. New messages, window moves and routine sync updates do not. A draft, recording, pending send or tab you select while the list loads takes priority.

New Cloud chats use the server's home folder unless you pick a destination. A folder or **Last on phone** choice saved in an earlier version still applies. To clear both saved choices, tap **Settings → Account & privacy → Use defaults**. [How saved choices work](docs/DEFAULT_DIRECTORY.md).

By default, **Close tab** only dismisses the tab on your phone. Turn on **Settings → Devices → Sync tabs** to also close matching idle Jcode terminals and Desktop tabs on the linked computer. A saved **Last on phone** preference keeps closes local even with sync on. Run `jcode mobile status` on the computer to check that both sync and messages from the phone are on.

Each supported view checks for unsent input and active work before closing. A tab with a draft can stay open while other views of the same session close. Closing a tab never stops a turn or deletes the conversation. Reopen it from the sessions drawer.

When your computer confirms a window has closed, the phone can remove its tab too. Sleep, an expired heartbeat and connection loss do not count as closes.

Startup checks the signed-in account's fresh session lists, not cached sidebar entries. A remembered computer conversation can still open as synced history. Select **Cloud** to load cloud chats on demand. When no saved choice or live layout is available, startup resumes the newest eligible cloud chat or opens a fresh chat. Local computers must have mobile sync enabled and report live presence to supply window positions. To include live sessions older than the sync service's normal 500-row history window, the `subscription-api` Worker must support `include_live=1` (backend commit `daa63e1`). Older Workers still return the normal list.

**Accounts & limits** groups provider accounts by Cloud workspace or live computer, not by your Jcode sign-in. This card shows masked identities, login problems and available resets when reported. A configured provider may not report limits. Missing data never means 0% left. Computer limits require a compatible live desktop (`f73ccaa87` or later) and sync service (`082e98a` or later). Opening the card refreshes the list without waking another workspace.

## Development

### Identifying a build

Open a blank chat to see the app's development version. In a TestFlight installation, `dev (#88)` means the 88th valid iOS build, counting earlier marketing versions and expired builds. The signed app contains this number, so it works offline and never changes for that installation. Unsigned previews show `dev` without a number.

`python3 scripts/testflight_ordinal.py` reads Apple's build history and prints the next number. Signing embeds it as `JcodeTestFlightOrdinal`. The uploader checks it again before staging or uploading. If a different build landed first, rebuild with the new number. For release tracking and crash reports, use the full **build** ID in TestFlight (`CFBundleVersion`), not the shorter dev number.

Diagnostics keep a separate source timestamp and short commit hash. Git checkouts and `git archive` carry the same source identity. For builds copied without Git metadata, set `SOURCE_DATE_EPOCH` and `JCODE_BUILD_GIT_HASH` to the mobile commit's Unix timestamp and hash, or diagnostics use build time without a hash.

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

The helper uses pinned dependencies by default. Set `GPUI_LOCAL=1` to use a local `~/gpui` checkout. See [Touch preview](docs/TOUCH_PREVIEW.md) for configuration and input limitations.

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
