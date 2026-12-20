# Mobile release visuals

Use a **Linux GPUI phone preview** for every demonstrable change in Mobile
release notes. These are real frames of the shared Rust app, not iPhone screenshots,
Apple Simulator evidence or a test of a physical gesture. Preserve that provenance
in `comparison.json`, not a repeated caption on the pictures or video. Public
comparisons are a **post-release editorial step**, independent of
[distribution and announcements](RELEASE_NOTES.md). It requires no Apple or
Discord access and cannot upload or announce anything.

## Internal TestFlight announcements

Keep the **internal** ledger, captures and review files separate from the
public changelog. Use the last relevant internal build as the baseline. Never
send internal captures to the website importer, even if a build is promoted.
The same offline prerequisites as [public capture](#capture-and-check) apply.

1. Pin both builds in `changelog/discord-visuals/sources.json` with the four
   source fields described below and `ipa_sha256` for each exact signed IPA.
   In each `## Build <number>` section of `docs/TESTFLIGHT.md` record the
   full **Signed Mobile** revision, **Jcode** revision and **IPA SHA-256** in
   backticks. A confirmed baseline needs `**Internal only.**`, the actual
   `IN_BETA_TESTING` status and confirmation of no external groups. For an
   unuploaded candidate use a line `- **Signed for internal testing.**` instead.
   Confirm its actual status separately after upload. Never infer eligibility
   from an upload, local pin or a previous build's receipt.
2. Write `changelog/discord-visuals/build-<number>.json` as an ordered list of
   notes. The `text` fields **are** the Discord summary. For an existing post
   keep its exact words. Assign every demonstrable change one or more scenes.
   Include all distinct states (for example zoom, pan and fit). A scene shared
   across items appears once. Use [a video](#gesture-and-animation-recipes) when the
   transition matters. Reserve `text_only` for things neither a matched still nor
   a recording can establish. For example:

   ```json
   [
     {"text": "Tap an image to zoom in place.", "scenes": ["tap-to-zoom"]},
     {"text": "Earlier microphone capture.", "text_only": "The first retained audio sample is not visible in the waveform."}
   ]
   ```

   If **every** item is text-only, omit the source pins and recipes, run
   `python3 -S scripts/discord_visuals.py --validate --build NUMBER` and use
   `--discord-notes-file` with the same words. Do not create a placeholder
   picture. Keep internal plans and source pins out of public exports.

3. For each scene use `changelog/discord-visuals/build-<number>/<slug>.json`
   with a named internal fixture, empty draft, matched crop, caption and both
   alt texts. Omit `published_at`. `internal.py` supplies synthetic inputs,
   never UI pixels. For the photo-refresh fixture the disposable simulator
   serves the same tool first with the photo, then without its bytes after a
   real pull. Both app binaries are unmodified. No microphone, real chat, real
   file or user account is needed. `voice` holds the pull below the recording
   threshold. `voice-signal` feeds fixed PCM to the real Linux meter in the
   private namespace while the loopback connection stays pending. It never
   releases to send or tests transcription. Never invent UI for unavailable gestures.
4. Render both sides twice and replay them. Use a fresh private directory:

   ```sh
   n=${BUILD:?Set BUILD to the exact signed build number}
   work=$(mktemp -d)
   set -- changelog/discord-visuals/build-"$n"/*.json
   python3 -S scripts/discord_visuals.py --validate --build "$n"
   python3 scripts/release_visuals/render.py --internal --prepare --jcode ../jcode \
     --artifacts "$work/bins" "$@"
   python3 scripts/release_visuals/render.py --internal --artifacts "$work/bins" \
     --output "$work/captures" "$@"
   python3 scripts/release_visuals/render.py --internal --check --artifacts "$work/bins" \
     --output "$work/captures" "$@"
   set -- --build "$n" --captures "$work/captures" --website ../jcode-website --review "$work/cards"
   python3 scripts/discord_visuals.py "$@"
   ```

5. Check every source pair and every PNG at native size, watch every MP4, and
   check `notes.txt`, `embeds.json` and (for video) `videos.json`. The trusted website
   checkout provides the still compositor and fonts. Each video gets one native
   attachment. Group stills into the remaining slots, up to ten attachments in
   total, 10 MiB per file and 20 MiB combined. Reject clipped or private content.
   Then create a bundle. This rechecks all reviewed bytes and refuses edits:

   ```sh
   python3 scripts/discord_visuals.py "$@" --reviewed --output "$work/reviewed.json"
   jcode-mobile-testflight-watch --prepare-visuals "$n" < "$work/reviewed.json"
   ```

6. Follow [the uploader or late-edit instructions](RELEASE_NOTES.md#upload-an-ios-build).
   A preview is not an upload. Confirm delivery using the existing Discord ID,
   unchanged copy and actual PNG and MP4 counts. Do not commit the bundle,
   binaries, setup output or internal captures. This tooling is not a reason to ship an IPA.

## Choose a comparison

1. For each visible change, choose the last relevant public beta and the first
   public beta with the change. Check their own [TestFlight records](TESTFLIGHT.md)
   for the exact `CFBundleVersion`, **Mobile source** commit, Public Beta
   membership and external `IN_BETA_TESTING` confirmation. Do not infer a commit
   from an upload time, use an internal build, or substitute today's `main`.
   Leave a change text-only if the association or the difference is unclear.
2. Pin both in [`changelog/visuals/sources.json`](../changelog/visuals/sources.json).
   `revision` is the frozen Mobile commit. `gpui_revision` must match its
   workspace manifest. `jcode_revision` pins the sibling crates used by this
   Linux preview, not an assertion about the signed IPA. November uses the
   recorded voice revisions. December uses each app's pinned SDK revision.
   `lock_sha256` is the **resolved Linux** `Cargo.lock` digest, not necessarily
   the checked-in lock. For a new pin, first use the committed lock digest.
   If resolution changes, inspect the dependency diff in a separate disposable
   source archive before accepting the reported hash. Never update the app's
   lockfile or change the app to produce a comparison.
3. Copy a recipe under `changelog/visuals/build-<after>/<kebab-slug>.json`.
   Use the exact public note for `entry` and its verified publication time for
   `published_at` (`YYYY-MM-DDTHH:MM:SSZ`). Use `build-<digits>` for both IDs.
   Give the pair a short title and a caption explaining what to look for.
   Describe each actual frame independently in `alt_before` and `alt_after`.
   Use one synthetic `draft`, one `appearance` (`dark` or `light`) and the same
   fixture on both sides. Never put user data into a draft or the public text.
4. Run the release preflight in a **source checkout**, not the installed
   announcement service. It checks exactly one build without Apple reads,
   webhooks, network, simulator, Rust or Pillow. It cannot use `--execute`.

```sh
python3 scripts/testflight_release.py --visuals 1796452647
python3 -S scripts/release_visuals/render.py --validate
python3 -m unittest discover -s scripts/release_visuals -p 'test_*.py'
```

The last command needs Pillow and uses FFmpeg for the codec tests. Release-tooling CI runs these
checks offline without running the app, a hosted build or a publication job.

## Capture and check

Use a Linux machine with Python 3.12+, Git, hosted JustRust, Bubblewrap with
user namespaces, Xvfb, xdotool, Mesa lavapipe and system Pillow with XCB and
WebP. `/usr/bin/python3 -I` must be able to import Pillow. For video, system
PyGObject with GDK 3 lets the recorder read only the crop from the private
Xvfb. Without it, Pillow reads the phone screen and crops the same native
pixels. Both paths enforce the same frame deadlines and replay checks. Both repositories
must contain the pinned commits. Keep the artifact directory private and
outside the checkout. Only `--prepare` needs hosted builds. It extracts the
pinned Git archives, runs `justrust build --remote` and saves the resulting
Linux binaries and local hash receipts. No local Rust fallback or iOS toolchain
is used. Do not take binaries or receipts from an untrusted source.

```sh
# Run in the Mobile repository. Select the public build being illustrated.
app=$PWD
work=$(mktemp -d)
set -- changelog/visuals/build-1796452647/*.json
python3 scripts/release_visuals/render.py --prepare --jcode /path/to/jcode \
  --artifacts "$work/bins" "$@"
python3 scripts/release_visuals/render.py --artifacts "$work/bins" \
  --output "$work/review" "$@"
python3 scripts/release_visuals/render.py --check --artifacts "$work/bins" \
  --output "$work/review" "$@"
```

Omit the recipe arguments to process all comparisons. Use the same trusted
binaries for `--check`: a new debug build can have a different binary digest
even at the same commit. No asset is repaired by `--check`. Retain private
receipts and binaries for replay. A clean rebuild requires a fresh review.

Each launch gets its own network, process and mount namespaces, private Xvfb,
empty temporary home, fixed software rendering and native 2× X11 scale.
Nothing is captured from the current login or display. Fixtures in
[`phone.py`](../scripts/release_visuals/phone.py) reuse existing app behavior:

| Fixture | Matching interaction on both sides |
| --- | --- |
| `six-tabs` | Open six blank sessions with the app's tab hook on a 375×812-point phone at 0.84 text scale. An empty-key placeholder addresses unserved loopback only. Use an empty draft. |
| `connected-draft` | Use the same stock `mobile_latency_fixture` from build 1794827452 with zero messages, solely inside private loopback. Enable the send arrow without sending. |
| `git-clean` | Open the stock clean Git demo, then dismiss its panel so the composer is visible. |
| `edit-menu` | Long-press the stock offline todo demo's prefilled draft. No clipboard access is needed. |
| `synced-result` | Expand the same older, output-only test result. The new neutral `tool` heading does not invent a tool name or success status. |
| `jump-status` | Scroll to the top of a long checklist while the last synced message reports a running tool call. `cargo test` is display data, never executed. |
| `image-viewer` | Tap the same inline Mobile app icon on a 375×667-point phone. The viewer opens fitted, with a View detail button. |

The last three use an empty draft and the stock session deep link. Inside each
private namespace, [public_sync.py](../scripts/release_visuals/public_sync.py)
serves only the two read-only lookup and transcript GETs on loopback. Both
versions receive the same synthetic messages and empty-key profile. The image
is the unmodified `AppIcon.png` from both December pins, checked by SHA-256.
No real account, linked computer or host clipboard is involved.

Unless noted, fixtures run at 390×844 points. New interactions belong in a reviewed,
named fixture, not arbitrary shell commands or side-dependent scene options.
`crop` is `[x, y, width, height]` in native **pixels**. Optional `focus` uses the
same format relative to that crop and only limits the change outlines. Do not
redraw, recolor, mask or independently align the two screens. A temporary
full-frame crop, outside the website checkout, can help choose the final crop.
The tool makes two fresh captures per side, rejects unstable crops, mismatched
receipts, identical binaries and missing visual differences. A still scene emits
`before.webp`, `after.webp` and `comparison.json`. A video adds `comparison.mp4`.

## Gesture and animation recipes

Add one `video` key to the usual recipe. Use the same prepare, render and
`--check` commands. For example, run those commands with
[`image-detail.json`](../changelog/visuals/build-1796813801/image-detail.json)
to replay the two taps and drag in the public image viewer. Install `ffmpeg`
with libx264 and `ffprobe`. Allow several GiB for uncompressed temporary frames.

| `video` | Matching fixture and action |
| --- | --- |
| `observe` | Record an animation without injecting input. A static crop is rejected. |
| `tap-image`, `inspect-image` | `image-viewer`: open, or open then zoom and drag. |
| `hold-draft`, `swipe-tabs` | `edit-menu`: hold the draft. `six-tabs`: swipe across chat. |
| `swipe-to-close`, `drawer-edge` | Internal: open the sidebar and swipe a row, or compare the drawer edge. |
| `tap-pan-fit`, `hold-chat`, `tap-tab` | Internal: inspect a reply image, hold a message, or switch tabs. |
| `swipe-queued` | Internal `queued-inputs` or `queued-photo`: hold the first request on private loopback, then swipe left on the second message and lift. The photo variant attaches the same synthetic lake image to the second message using the desktop picker. Neither fixture acknowledges a send. |
| `tap-workspace` | Internal `tab-focus`: tap the third tab in workspace 2, then the first tab in that same group. Both layouts share these tap points. |
| `attach-video` | Internal `draft-video`: Add, then choose a generated MP4. `chat-video` shows the controls on a sent message and its reply. Neither simulates the native player. |

[`gestures.py`](../scripts/release_visuals/gestures.py) defines allowed fixtures,
contact coordinates in 2× screen pixels, timing and the shared poster frame.
The crop must include the entire gesture. Do not put event scripts, commands,
files or URLs in a recipe. Both revisions receive the same timed input with
motion enabled. Contacts and trails come from that timeline, not from guessed
UI movement. The silent 24 fps H.264 comparison labels each side with its
version, verified TestFlight ordinal (otherwise build number) and short commit.
The red **Before** and green **After** outlines appear around the poster instant.
The corresponding unmarked WebPs remain available without playback.

Use a quiet host. A stalled capture is discarded and retried once from a fresh
launch. Every side must replay independently with the same executable. Short
paint jitter is tolerated within two frames, not a missing or changed animation.
`--check` verifies the recording hash, stream, frame count and decoded frames
against new captures without modifying the review. Watch the whole clip and
check the action, both revisions, release labels, poster, crop and contrast.
The website imports only public comparisons. Internal bundles containing a
clip use schema 2, while all-still bundles stay on schema 1.

## Review and hand off

Inspect both images at actual size. Check the change, label, date, reading
order, accent/outline placement, margins and alt text. Reject clipped text,
private content, account identifiers, clocks and animation artifacts. Keep the
release tooling, pins and recipes in Mobile. Import only the reviewed output
into a separate website checkout, never the binary directory or full frames:

```sh
cd /path/to/jcode-website
python3 tools/changelog/import_native.py mobile "$work/review/build-1796452647/"* \
  --app "$app" --reviewed
```

The website owns `public/release-visuals/mobile/<after>/<slug>/` and the
permanent `https://jcode.sh/releases#visual-mobile-<after>-<slug>` link. Review
its local diff and checks separately. Do not run release or announcement
commands to update these illustrations.
