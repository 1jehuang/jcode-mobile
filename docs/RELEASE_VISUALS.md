# Mobile release visuals

Use [measured graphics](#performance) for performance changes and a **Linux
GPUI phone preview** for visible UI changes in Mobile release notes.
Phone previews are real frames of the shared Rust app, not iPhone screenshots,
Apple Simulator evidence or a test of a physical gesture. Preserve that provenance
in `comparison.json`, not a repeated caption on the pictures or video. Public
comparisons are a **post-release editorial step**, independent of
[distribution and announcements](RELEASE_NOTES.md). The tools need no Apple
or Discord access and cannot upload or announce anything.

For single-build website tutorials, use the [public release-profile recorder](TUTORIAL_BUILDS.md).
It reuses the isolated phone and Discord video checks but does not use comparison
binaries, internal pins or the release announcement workflow.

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
   notes. The `text` fields supply the change list. For an existing post
   keep its exact words. Assign every demonstrable change one or more scenes.
   Include all distinct states (for example zoom, pan and fit). A scene shared
   across items appears once. Use [a video](#gesture-and-animation-recipes) when the
   transition matters. Use `perf-` scenes for measured changes even if the
   frames look identical. Reserve `text_only` for changes that cannot be
   demonstrated or measured reliably. Pair that detailed rationale with a
   brief, public `no_visual` sentence (8 to 72 UTF-16 units). Discord shows
   it next to the change. Do not include it in `text` or on illustrated items.

   ```json
   [
     {"text": "Tap an image to zoom in place.", "scenes": ["tap-to-zoom"]},
     {"text": "Earlier microphone capture.", "no_visual": "A screenshot can’t time the microphone.", "text_only": "The waveform cannot show the first retained sample and we have no matched audio timings."}
   ]
   ```

   If **every** item is text-only, omit the source pins and recipes, run
   `python3 -S scripts/discord_visuals.py --validate --build NUMBER` and use
   `--discord-notes-file` with only the original change text, one item per
   line. The uploader adds the reasons for Discord. Do not create a placeholder
   picture. Keep internal plans and source pins out of public exports.

3. For each **UI** scene use `changelog/discord-visuals/build-<number>/<slug>.json`
   with a named internal fixture, empty draft, the whole phone as the `crop`, caption and both
   alt texts. Omit `published_at`. `internal.py` supplies synthetic inputs,
   never UI pixels. For the photo-refresh fixture the disposable simulator
   serves the same tool first with the photo, then without its bytes after a
   real pull. Both app binaries are unmodified. No microphone, real chat, real
   file or user account is needed. `voice` holds the pull below the recording
   threshold. `voice-signal` feeds fixed PCM to the real Linux meter in the
   private namespace while the loopback connection stays pending. It never
   releases to send or tests transcription. `voice-starting` and
   `voice-starting-large` hold the same pull with an open pipe and **no bytes**.
   Silent samples would already count as input. `voice-auto` and `voice-off`
   open signed-out Settings. Before using Off, check that the same tap lands
   in empty space on the baseline and leaves its Auto frame unchanged. The
   corresponding public fixtures use the `dictation-` prefix. None can show
   actual headset selection or the iOS-only Last dictation timing. Never
   invent UI for unavailable gestures.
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
   checkout provides the UI still compositor and fonts. Each video or chart
   gets one attachment. Group UI stills into the remaining slots, up to ten in
   total, 10 MiB per file and 20 MiB combined. Reject clipped or private content.
   Review `public-discord-ui.txt` for the build number, IPA digest and
   audience. `--reviewed` approves these UI comparisons for the same Discord
   message when Public Beta goes live. Internal `perf-` charts and races are
   excluded even in mixed bundles. If UI must be removed on promotion, pass
   `--internal-visuals-only` in **both** preview and packaging. This controls
   Discord files only, not distribution. Both notices appear in the same
   channel, so never include anything private. A change of audience or an old
   review without the scope file needs a fresh review. Then create a bundle.
   This rechecks all reviewed bytes and refuses edits:

   ```sh
   python3 scripts/discord_visuals.py "$@" --reviewed --output "$work/reviewed.json"
   jcode-mobile-testflight-watch --prepare-visuals "$n" < "$work/reviewed.json"
   ```

6. Follow [the uploader or late-edit instructions](RELEASE_NOTES.md#upload-an-ios-build).
   A preview is not an upload. Confirm delivery using the existing Discord ID,
   unchanged copy and actual PNG and MP4 counts. Do not commit the bundle,
   binaries, setup output or internal captures. Confirm the same counts for
   approved UI [after promotion](RELEASE_NOTES.md#public-discord-visuals).
   This tooling is not a reason to ship an IPA.

### Photo feedback and provider login

Use the normal internal commands above. `--prepare` builds one disposable
variant of the **before** build's `mobile_latency_fixture` for both apps.
It has its own receipt. Neither app nor its SDK is modified. Each launch
generates a night-sky PNG on private tmpfs and picks it with Add → Photos.

| Fixture | Matched input and review target |
| --- | --- |
| `media-draft` | Let the photo decode. Check its black edges against the dark composer. |
| `media-loading` | Pick the larger PNG and check the draft tile once Remove appears, before thumbnail decoding finishes. |
| `media-submitted` | Type the same caption, pick the large PNG and tap Send. Check the prompt tile above the text. Keep the elapsed time out of `focus` and use `send-photo` if it changes between captures. |
| `media-login` | Send the small PNG and caption. Compare the banner after the same sanitized SDK login error. |
| `media-models` | Tap that banner once. Review the model sheet or its absence, without selecting a model or resending. |

The loopback simulator checks the attached session, caption and exact PNG
bytes. It holds the submission open except for the login scenes, which
return `MessageAccepted`, `Error(InvalidRequest)` and `TurnDone` with an
alternative model available. This exercises shared UI on the **Cloud VM**
transport. It does not contact a provider, measure upload speed, or exercise
the direct Cloud gateway. Do not attribute the direct-only upload phase,
rejected-prompt Edit control or iOS video sampling to these captures.
The desktop loopback simulator is not an execution workspace.

### Authentication in a new chat

`auth-oauth` and `auth-api-key` share one disposable variant of the **before**
build's Cloud VM simulator. Both apps create an empty chat. `RuntimeInfo`
reports the method and `ModelInfo` names OpenAI, GPT-5.1 and that method.
Capture waits for the composer's passive `Info` read, which reports the same
session, provider and model without repeating the method. No message is sent.
These stills show the shared footer, **not** direct gateway behavior or a real
login. Use `new-tab-places` for the pending Cloud connection and `route-unknown`
for a computer that reports a model and provider but no method.

### Execution environment previews

For the FrameKernel comparison, `start-tab` and `sandbox-working` support
the private `tap-environment` timeline. Keep both the footer and the transient
explanation in the crop. `pull-refresh` with `observe` records the held
reconnect indicator without releasing the pull. `environment-sidebar` shows
three chats from the same publisher, `sandbox-sidebar` uses a legacy report
and `sandbox-availability` compares idle with offline. These inputs are for
private Linux GPUI comparisons only. They neither run tools nor start a guest.

[Seven unpinned internal scene templates](examples/execution-environments.json)
cover a busy sandbox with an idle sandbox and offline computer, a busy
computer, all idle, explicitly empty, a held swipe between chats, the small
keyboard and larger text. The private loopback server provides the same
synthetic transcript to both apps. Only the live serverless context supplies
`execution_environments`. The source computer alone is not evidence of use.
An empty list restores the machine mark on the same footer line. An omitted
list neither clears a fresh report for the same live chat, host and runtime
nor extends its lifetime.

For a **local development preview** use a Linux checkout with cached Rust
dependencies and the [capture prerequisites](#capture-and-check). Run from
the Mobile root. Use distinct Cargo targets if also building an archived
baseline, since Cargo may otherwise reuse a different revision’s mobile-core.
This example needs neither signed builds nor a hosted build:

```sh
export RUSTC="$(rustup which rustc)" RUSTDOC="$(rustup which rustdoc)"
CARGO_TARGET_DIR="$PWD/target" CARGO_PROFILE_DEV_DEBUG=0 "$(rustup which cargo)" build --offline --locked --bin jcode-mobile
python3 -B -m unittest discover -s scripts/release_visuals -p 'test_*.py'
python3 -B - <<'PY'
from pathlib import Path
import json, tempfile
from scripts.release_visuals import phone
out = Path(tempfile.mkdtemp(prefix='execution-', dir='target'))
for template in json.loads(Path('docs/examples/execution-environments.json').read_bytes()):
    for theme in ('dark', 'light'):
        scene = template | {'appearance': theme}
        frame = phone.capture(scene, Path('target/debug/jcode-mobile').resolve())
        frame.save(out / f"{scene['fixture']}-{theme}.png")
print(out)
PY
```

Inspect the full frames at 2×. Check that the two visible halves of
`execution-parked` show different locations, that the compact symbols are
distinct above the keyboard and that the page count, input and model fit at
larger text sizes. GPUI tests hit-test paging and the compact state explanation.
These are Linux previews, not verification of VoiceOver, the native keyboard,
real tools or a device. Do not use these captures as release evidence.

For **signed internal review** first verify the actual last relevant baseline
and candidate in the private ledger as above. Set `BEFORE` and `AFTER` to
their numeric **build numbers**, not the display ordinals, and `BINS` to
trusted prepared artifacts for those pins. Generate fresh private recipes and
replay both apps. This does not stage or publish anything:

```sh
work=$(mktemp -d)
python3 -B - "$work" "${BEFORE:?}" "${AFTER:?}" <<'PY'
from pathlib import Path
import json, sys
out, before, after = sys.argv[1:]
if not (before.isdecimal() and after.isdecimal() and int(before) < int(after)):
    raise SystemExit('Expected two increasing build numbers')
folder = Path(out) / f'build-{after}'
folder.mkdir()
for scene in json.loads(Path('docs/examples/execution-environments.json').read_bytes()):
    scene.update(before=f'build-{before}', after=folder.name)
    (folder / f"{scene['fixture']}.json").write_text(json.dumps(scene, indent=2) + '\n')
PY
set -- "$work/build-$AFTER"/*.json
python3 -S scripts/release_visuals/render.py --internal --validate "$@"
python3 scripts/release_visuals/render.py --internal --artifacts "${BINS:?}" --output "$work/pairs" "$@"
python3 scripts/release_visuals/render.py --internal --check --artifacts "$BINS" --output "$work/pairs" "$@"
```

Check each pair, caption and alt text against the new pins, especially after
changes to swipe motion or the editor. Adjust the shared interaction or crop
if needed, never the individual sides. Keep reviewed recipes internal.

## Performance

Measure one user-visible operation at a time. Compare the **same** input,
device or harness, cache state, statistic and number of runs on both pinned
versions. Name the endpoint in the title and the conditions in `method`.
Keep the measurements and reproduction instructions for review. A local replay
isn't a device result. A single post-change observation, two different workloads
or a shortened video cannot establish a speedup. If evidence is missing, use a
specific `text_only` reason rather than estimating a multiple.

For example, the [Common repos measurements](MOBILE_LATENCY_REPORT.md#paced-gpui-replay-not-iphone-timings)
give **two** results, not an 8× improvement to the whole connection:

**Performance**

- Time to start typing: 97.02 ms → 12.05 ms (8.05× faster). Cold Common repos tap, paced GPUI replay · median of 3 runs per side.
- Time until history is ready: 1837 ms → 1443 ms (1.27× faster). Cold Common repos tap, paced GPUI replay · median of 3 runs per side.

Render the [editor race](examples/performance/editor.json) and
[history chart](examples/performance/history.json) locally. These **development**
comparisons use `b2bbcd6` and `4b16ef1`, not signed builds, and cannot be
packaged or imported. Charts need Pillow and the bundled fonts. Races also
need FFmpeg with libx264 and ffprobe.

```sh
work=$(mktemp -d)
for metric in editor history; do
  python3 scripts/release_visuals/performance.py "docs/examples/performance/$metric.json" --output "$work/$metric"
done
```

### Add to a release

Use the same audience-specific source pins as UI changes. Add one
`build-<after>/perf-<slug>.json` per measurement. This is a **synthetic**
internal example, not a claim about a shipped release:

```json
{
  "before": "build-1", "after": "build-2",
  "title": "Time to open a session",
  "performance": {
    "before": 120, "after": 30, "unit": "ms",
    "method": "Cold cache, local replay", "statistic": "median", "runs": 5,
    "graphic": "race"
  }
}
```

- Use `bars` for raw values on a common zero-based axis. The better value
  gets a darker cross-hatch. Use `race` for time or throughput only. This is
  a scaled illustration, not screen footage: balls move at proportional rates
  for four seconds, followed by the bar chart for one second.
- Supply positive numbers in one unit, **never a handwritten multiplier**.
  Durations (`ns`, `µs`, `ms`, `s`) use before / after for speedups and
  explicitly label slowdowns. Rates (`fps`, `ops/s`, `requests/s`, `tokens/s`,
  `MB/s`, `MiB/s`) use after / before. Memory, sizes and counts (`B`, `KB`,
  `KiB`, `MB`, `MiB`, `GB`, `GiB`, `requests`, `allocations`) show consumption
  relative to baseline: 100 → 25 MiB is **0.25× baseline**, not “4× faster”.
- Use `single` for one run per side, otherwise `median`, `mean`, `p95`, `p99`
  or `peak`. Keep labels short and public-safe. Never include logs or paths.
  [The shared contract](../scripts/release_visuals/performance_spec.py) checks
  the inputs and computes the caption. Reviewers verify the experiment itself.

**Internal:** put `perf-open.json` in `changelog/discord-visuals/build-<after>/`
and reference `"scenes": ["perf-open"]` alongside the normal `text` in the plan.
UI and performance scenes can share a bullet. The summary adds **Performance**
once, in first-reference order. With only charts, skip app builds and captures:

```sh
n=${BUILD:?Set BUILD to the exact signed build number}
work=$(mktemp -d)
python3 -S scripts/discord_visuals.py --validate --build "$n"
python3 scripts/discord_visuals.py --build "$n" --review "$work/cards"
# Inspect every value, both version labels, method, media and copy first.
python3 scripts/discord_visuals.py --build "$n" --review "$work/cards" --reviewed --output "$work/reviewed.json"
```

For mixed releases use the [normal commands](#internal-testflight-announcements).
Review and package with the same fonts and encoder. A changed chart or clip
requires a fresh review. Existing announcement copy cannot be changed by a
visuals-only refresh.

**Public:** measure the verified public pair separately. Use `changelog/visuals/`
and add the exact public bullet as `entry` and verified UTC `published_at` to
the recipe. Use the normal `--visuals`, `render.py`, `--check` and website
import steps. For charts alone omit `--prepare` and `--artifacts`. Each folder
contains `comparison.json` and `chart.png`, plus `comparison.mp4` for a race.
The website groups measured bullets under **Performance** and links the same
PNG from Discord to the figure. Never relabel a development or internal result.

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
   recorded voice revisions. Use the app's pinned SDK revision when it also
   supplies the sibling crates. For apps that require `jcode-gpui-components`
   and predate its inclusion on the SDK branch, independently pin a public
   Jcode commit that provides all the path dependencies. Check each path
   crate in the resolved lock against the release sources. Do not change
   the app's separate Git SDK dependencies or patch either source archive.
   `lock_sha256` is the **resolved Linux** `Cargo.lock` digest, not necessarily
   the checked-in lock. For a new pin, first use the committed lock digest.
   If resolution changes, inspect the dependency diff in a separate disposable
   source archive before accepting the reported hash. Never update the app's
   lockfile or change the app to produce a comparison.
3. Copy a recipe under `changelog/visuals/build-<after>/<kebab-slug>.json`.
   Use the exact public note for `entry` and its verified publication time for
   `published_at` (`YYYY-MM-DDTHH:MM:SSZ`). Use `build-<digits>` for both IDs.
   For a [performance graphic](#performance), use the measured fields above
   instead of a UI fixture. For a UI pair, give it a short title and a caption
   explaining what to look for.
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
python3 -m unittest discover -s scripts -p 'test_performance_release.py'
```

The tests need Pillow and use FFmpeg for the codec checks. Release-tooling CI runs these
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
| `trail-chart` | Show the hiking flowchart. Use `trace-trail` to select Open?, copy the label and trace both branches, or `zoom-trail` to zoom, pan and fit. |
| `trail-keyboard` | Open the identical reply above the simulated keyboard. This layout has different hit targets, so do not reuse the touch tracks. |
| `trail-syntax` | Compare a short route with a sequence diagram that stays readable as code. |

The last six use an empty draft and the stock session deep link. Inside each
private namespace, [public_sync.py](../scripts/release_visuals/public_sync.py)
serves read-only lookup and transcript GETs on loopback. The trail fixtures
also answer the newer session list, metadata and tail requests. Both
versions receive the same synthetic messages and empty-key profile. The image
is the unmodified `AppIcon.png` from both December pins, checked by SHA-256.
No real account, linked computer or host clipboard is involved.

For Doom Scroll comparisons, [public_review.py](../scripts/release_visuals/public_review.py)
serves four synthetic market conversations on loopback with an empty key.
Use an empty draft. The setup opens each transcript, returns to Market, then
double-taps into review. The same inputs run on both public builds, with no
version checks, sends or forced destination selections.

| Fixture | Required video | What to check |
| --- | --- | --- |
| `market-swipe` | `swipe-ready` | Swipe up past a busy Bakery chat to the bus answer, then down to Market. |
| `market-fresh` | `swipe-live` | A parked poll completes Bakery while Market stays open. Swipe up for the new answer. |
| `market-followup` | `review-update` | A follow-up arrives in Market. Watch the reader advance without a touch. |
| `market-wait` | `review-update` | Start with all four tabs working. Watch the empty Inbox open the first reply on its own. |

### Cached chat during a sync outage

Use `relay-outage` and `relay-advice` for the internal Notes chat. For a
separate public comparison use `garden-outage` and `garden-advice`. Both
use the stock app, a 375×667-point phone and an empty recipe `draft`.
[relay.py](../scripts/release_visuals/relay.py) serves a live computer chat
on private loopback with a dummy key. It types a fixed draft without sending,
then resets a conditional transcript read for the exact window already loaded.

- With `"video": "observe"` on the outage fixture, watch the transcript,
  elapsed status and draft until the next poll confirms the unchanged chat.
- For a still, the retry fails too. The advice fixture uses Reduce Transparency
  and taps the status position on both apps. Keep the tip and the draft in frame.

The app measures elapsed time itself. Check the fresh captures for a stable
timer and reject any clipped or unrelated feedback. This demonstrates a
failed sync read, not phone reachability, a Cloud failure or message delivery.

### Public same-chat comparisons

Use a fresh public artifact directory, an empty draft and the synthetic Book
club conversation. Both sides see the same offline computer transcript and
loopback service. The older app uses its regular deep link. The newer app
runs through a separately receipted Linux debug example that points only the
test transport at loopback before calling the unchanged app entry point.
The fixture does not add a reply to the computer sync, render application
pixels, run a tool or send anything to a real service. Never import the
private Pine Cove comparisons, binaries or source ledger into a public run.

| Fixture | Video | What to check |
| --- | --- | --- |
| `library-reply` | `observe` | Let the discussion prompt finish without a tap while the computer stays offline. |
| `library-send` | `send-text` | Tap Send once. Look for the follow-up and reply in the original conversation. |
| `library-uncertain` | `send-text` | Withhold confirmation. Keep the draft visible. A second request fails the capture. |
| `library-copy` | Still | Open the drawer to show the last-sync warning. Do not tap the copy control. |

### Public composer stills

The [four unpinned examples](examples/public-composer.json) use an empty
recipe draft. Add the verified public build pair, exact `entry` and UTC
`published_at` only after release. Review the suggested crops and descriptions
against both captures. Each `-large` variant uses the same inputs on a 320×568
phone with 1.8× text instead of the standard 390×844 phone.

* `studio-activity` and `studio-activity-large` use the stock app and read-only
  public sync fixture. The poster studio reports Press busy, Sandbox 3 idle
  and Proof offline. A fixed dummy key lets the current client reach private
  loopback. No tool runs. Compare the status lines, not account usage.
* `library-paused` and `library-paused-large` use the separately receipted
  continuity runner on **both** sides. The computer is live but idle. Type
  “Who reads next?” without tapping Send. The earlier app makes no hosted
  read. The newer app checks the last result and sees an unknown outcome.
  Check the full and compact warnings and the unchanged draft.

### Active same-chat follow-ups

For comparisons against #117, **both** apps already have the native reader.
Prepare the separately receipted loopback runner for each source. Keep the
internal Pine Cove and public Book club recipes, artifacts and captures separate.
The verified source selects a traffic check only. Both apps get the same
synthetic inputs and taps within a comparison. No side options go in a recipe.

Use the [seven unpinned internal templates](examples/phone-followups.json) and
[example coverage plan](examples/phone-followup-coverage.json) for a private
Linux GPUI review. Use the fixture names as slugs. Follow the [signed internal
review example](#execution-environment-previews) with `phone-followups.json`
instead of `execution-environments.json` and the actual signed build numbers.
The suggested crops, outlines and alt text are starting points, not evidence.
Check them against both renders. Never use the internal templates for a public run.

| Internal | Public | Video | Review target |
| --- | --- | --- | --- |
| `same-chat-live` | `library-live` | `send-text` | The computer is live and busy. Look for an empty editor and one **Submitted** card while the computer command stays queued. |
| `same-chat-idle` | Internal only | `send-text` | The computer is live but idle. Compare the baseline’s computer submission with the active hosted answer and **Sent** card. |
| `same-chat-interleave` | `library-interleave` | `send-text` | The computer is offline. Watch the queued draft clear only after the matching injection. |
| `same-chat-owner` | Internal only | `send-text` | The saved reply is active but its progress check returns 404. Look for “Can’t reach this reply” and the original draft. No message is submitted. |
| `same-chat-missed` | `library-missed` | `send-text` | The turn ends at submission (409). Check the completed answer, the refusal notice and the editable draft. |
| `same-chat-unconfirmed` | Internal only | `send-text` | The turn ends **after** queuing without injection proof. The question stays in the editor. Look for “I checked the chat. Allow another message” without tapping it. |
| `same-chat-echo` | `library-echo` | Still | Send the opening question to the idle computer during setup. Only the hosted reply echoes it. Check that a redundant **Sent** card is gone. |

Each four-second internal clip types “When is the last ferry?” before recording
and taps Send once at `(710, 1524)` in native pixels. On #117 only the idle
clip submits a message. The still requires a completed computer message and
active history on **both** sides. The loopback never adds the prompt to the
computer transcript. Verify visible text, prompt count and status separately.

The hosted path requires a mobile `/progress` check for this turn, a fresh
authenticated check that the computer is still idle or offline, then **one**
mobile `/interleave` POST. A 202 is not proof of delivery. Two real progress
polls return no events. The next read either finds the completed history with
no proof or gets a mobile `interleaved` user event with the exact client ID,
not the message text. A `/result` read, retry, transfer or fallback fails the
capture. None of these timings are performance measurements.

For the separate public Book club comparison, an example input fragment
without build IDs, copy or audience-specific metadata:

```json
{"fixture":"library-echo","appearance":"light","draft":"","crop":[0,0,780,1688],"focus":[0,976,780,656]}
```

### Larger Mermaid flowcharts

Use the receipted same-chat runner on **both** sides, an empty draft and no
`video`. Both transports serve the same two messages within each comparison.
Prepare the public Book club examples separately from the private ones.

| Internal | Public | Review target |
| --- | --- | --- |
| `md-mermaid-loop` | `library-loop` | A delivery round or a book return. Compare the source block with the 14-node diagram, including the line back to the first step. |
| `md-mermaid-wire` | `library-wire` | One tap at `(491, 459)` in native pixels on Edit → Save. Keep the highlighted line and the selection caption in view. Check for File → Send or Book → Lend on the older app. |

Never time a source fallback against a successful diagram. For the separate
[uncached layout benchmark](../scripts/bench-mermaid/README.md), use only the
two **build** medians from a fresh run on each audience’s verified source pair.

### Starting in a repository

Use `repo-` (internal, lake map) or `atlas-` (public, city atlas) with an
empty `draft`. Both versions start from the same synthetic computer on a
440×956-point phone. Tap the first **Common repos** row in the stock app.
The private loopback server expects one computer start (or a pending Cloud
probe for `cloud`), never a message.

| Suffix | What to compare |
| --- | --- |
| `open` | Tap the repo with the response held. Look for the chosen folder, connection status and focused editor. |
| `typing` | Type the same keys during the hold, without tapping the editor. |
| `ready` | Acknowledge the start and serve an empty history. Check the unsent text and Send arrow. A receipt or metadata alone does not qualify. |
| `failed` | Reject the same start. Look for feedback, an editable draft and a disabled Send arrow. |
| `cloud` | Put a cached Cloud folder above the computer row. Hold the connection probe after the tap and type without touching the editor. No Cloud machine is provisioned. |

Use `[0,1620,880,244]` as a starting `focus` for stills, expanding upward for
the failure message. Only `open` accepts `tap-repo`. The clip uses a fixed
keyboard layout from the start, **not** a measurement of keyboard animation.
`[0,444,880,796]` keeps both the tap and the editor above those keys. Measure
tap to visible destination separately with the [paced replay](MOBILE_LATENCY_REPORT.md#paced-gpui-replay-not-iphone-timings).

### Phone dimensions and crops

**Show the whole app on a regular phone, in the state being announced.** For
every build after `1798139701`, `crop` must be the full screen:
`[0, 0, 780, 1688]`, or `[0, 0, 880, 1912]` for the 440×956-point repo
fixtures. `render.py` and `discord_visuals.py --validate` reject strips and
smaller screens. This covers public and internal stills and clips. Set `focus`
around the change so only it is outlined. Fixtures listed elsewhere at 320×568
or 375×667 points now open at 390×844. Older published recipes keep their
original crops and screens, so `--check` still reproduces them.

Unless noted, fixtures run at 390×844 points. New interactions belong in a reviewed,
named fixture, not arbitrary shell commands or side-dependent scene options.
`crop` is `[x, y, width, height]` in native **pixels**. Optional `focus` uses the
same format relative to that crop and only limits the change outlines. Do not
redraw, recolor, mask or independently align the two screens. Pick
`focus` from an unmodified full-frame capture.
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
| `tap-repo` | `repo-open` or `atlas-open`: tap one Common repos row, hold the response for two seconds and finish on the confirmed empty chat. |
| `tap-image`, `inspect-image` | `image-viewer`: open, or open then zoom and drag. |
| `trace-trail`, `zoom-trail` | `trail-chart`: tap the decision, then copy and follow its branches, or zoom in, drag and tap Fit. |
| `hold-draft`, `swipe-tabs` | `edit-menu`: hold the draft. `six-tabs`: swipe across chat. |
| `swipe-to-close`, `drawer-edge` | Internal: open the sidebar and swipe a row, or compare the drawer edge. |
| `tap-pan-fit`, `hold-chat`, `tap-tab` | Internal: inspect a reply image, hold a message, or switch tabs. |
| `swipe-queued` | Internal `queued-inputs` or `queued-photo`: hold the first request on private loopback, then swipe left on the second message and lift. The photo variant attaches the same synthetic lake image to the second message using the desktop picker. Neither fixture acknowledges a send. |
| `tap-workspace` | Internal `tab-focus`: tap the third tab in workspace 2, then the first tab in that same group. Both layouts share these tap points. |
| `attach-video` | Internal `draft-video`: Add, then choose a generated MP4. `chat-video` shows the controls on a sent message and its reply. Neither simulates the native player. |
| `send-photo` | Internal `media-submitted`: after a short synthetic exchange, tap Send with the loading photo in the draft. Keep both the composer and the submitted thumbnail in view. Check that the poster still shows the loading tile and the moon appears by the end. |

For internal Inkflow comparisons, use `observe` with `tab-activity` (chat) or
`tab-activity-map` (session map). Keep all four tabs in workspace 2 in frame.
The baseline must stay still. On the new build only the first three strokes
should move in both halves of the clip. Omit `video` for a Reduce Motion still.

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
