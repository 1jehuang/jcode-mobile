# Push notifications contract (jcode mobile)

Shared by: jcode-mobile (iOS app), jcode server (`~/jcode`), and the
subscription API Worker (`~/solosystems-backend/workers/api`).

**Deployment status:** the new alert subtitles and Live Activity positions
describe local Worker changes (`4e6b998`, `3535aeb`), not a production rollout.
The app also accepts payloads without positions.

## Flow

1. iOS app gets an APNs device token, then `POST /v1/push/devices` with the
   account API key (the same `jck_live_` key it signs in with).
2. The jcode server (cloud host or any machine signed in to a Jcode account,
   `JCODE_API_KEY` + `JCODE_API_BASE`) calls `POST /v1/push/send` when
   something needs the user. It never talks to Apple.
3. The Worker signs an ES256 JWT with the APNs .p8 key and POSTs to
   `https://api.push.apple.com/3/device/<token>` (or sandbox) for every device
   registered on that account. 410 / BadDeviceToken / Unregistered rows are
   deleted.

## Completion and automatic continuation

For daemon-backed sessions, the jcode daemon owns todo auto-poke. A model
response ending is not itself a finished harness request: the daemon evaluates
unfinished todos and runs any allowed continuations before emitting the final
`Done` event, updating finished status or sending `turn_done` push. Continuation
progress notices are not completion alerts. The mobile app must not implement
another todo-poke loop or infer completion from an individual model message end.

The same boundary protects the app's local fallback: it alerts on `TurnDone`,
not on intermediate assistant responses. The TUI sends `/poke` controls to the
daemon instead of dispatching continuation prompts itself. Retry budgets,
explicit off state and pauses are session-scoped, so reattaching another client
does not reset them. Both daemon and TUI need the updated jcode build for this
ownership contract. Standalone `jcode run` owns an in-process Agent and retains
its own local continuation loop.

## Endpoints (all Bearer `jck_live_...`, JSON)

### POST /v1/push/devices
```json
{"token":"<hex>","environment":"production"|"sandbox","bundle_id":"sh.jcode.mobile.rust","device_name":"iPhone"}
```
Upsert by token (a token moves to the caller's account). `200 {"ok":true}`.
Machine-scoped keys (cloud machines) are rejected.

### DELETE /v1/push/devices
`{"token":"<hex>"}` -> `200 {"ok":true}`. Sign-out calls this.

### POST /v1/push/badge
`{"count":0}` -> resets the account's unread counter (app foregrounded).

### POST /v1/push/send
```json
{
  "kind": "turn_done",
  "session_id": "session_...",
  "session_title": "Fix login · 4m 12s",
  "session_name": "3/4 Can you fix the login bug?",
  "body": "Fixed token refresh. All 12 tests pass.",
  "turn_id": 42,
  "origin": "Cloud",
  "repo": "jcode-mobile",
  "duration_secs": 252
}
```
`session_title` and `body` supply the alert title and body. `session_name`
is the daemon's optional subtitle input, not a second title. The Worker
chooses the [displayed subtitle](#position-and-alert-subtitles). `origin`,
`repo` and `duration_secs` are optional. Send a session ID, not coordinates.

Reply `200 {"sent":N,"devices":M}`. `devices:0` lets the server back off
(cache "no devices" for 10 minutes). Allowed for host keys too (add to the
machine-credential allowlist). See **Alert bursts** below for quiet delivery
and the per-account limit.

## Turn previews

The daemon running the turn composes the following inputs. Updating the phone
alone changes neither those inputs nor the Worker's remote alert formatting.

- **Title**: the mobile session title, followed by ` · ` and the turn duration
  when known. The daemon prefers a custom title, saved label, plan title,
  generated title, then the session display name. It removes title emoji and
  reserves space for elapsed time when shortening a long title.
- **Subtitle input** (`session_name`): completed/total non-cancelled todos,
  then the latest human prompt delivered in this turn. Omit the count for
  an empty or fully cancelled plan. A delivered follow-up can replace the
  initial prompt. Queued messages, tool results, reminders and automatic
  continuations cannot. Without prompt text, use the count alone or omit
  the field if empty.
- **Body**: a preview of the final reply, the question needing input, or the
  error. A wake uses the session title and wake message, without an old
  duration, prompt or plan.

Title and subtitle inputs have separate 120-character budgets. The body is
capped at 180 characters. The daemon excludes `session_name` from its push
attempt log. Local or older alerts can still show prompt text on the Lock Screen.

A provider failover prompt is reworded for the body (`Anthropic (a) is
unavailable. Open the session to continue on Anthropic (b).`). An error
identical to the last one pushed for the same session is not pushed again for
10 minutes, unless another notification for that session arrives in between.

The daemon's `~/.jcode/logs/mobile-push.jsonl` records attempts and skips,
not what appeared on a phone. A final question can yield `payload.kind`
of `needs_input` even when `requested_kind` is `turn_done`.
`delivered` means APNs accepted at least one send (`sent > 0`),
not that a banner was shown or read. Other outcomes include `skipped` (see
`detail`), `no_devices`, `undelivered` (no confirmed sends), `rejected`
(HTTP rejection) and `error` (transport or response failure). Keep this log
private: even without the subtitle it can contain IDs, titles, bodies and
source excerpts. The previews below use synthetic data, not this log.

## Position and alert subtitles

The local Worker looks up the session in the same account's live computer
inventory, using its presence and companion expiry rules. It never trusts a
sender-supplied position. A `position` contains only four one-based integers
(`output`, `workspace`, `column`, `row`, each 1–65535), not window IDs or
focus flags. Missing, invalid, expired and Cloud locations are omitted.
Coordinates describe a snapshot, never a tap or reply destination.

- **Located:** any kind, including a remote wake, gets status and location.
  In the error example, the third square marks column 3. `W2 D1` means
  workspace 2 on display 1, and `C3 R2` gives the column and row.
- **Unlocated:** a titled, timed turn gets status, task progress if present
  and origin if known, rather than the prompt. Legacy or untitled alerts
  retain the supplied subtitle or kind label. An unlocated wake shows `Update`.

```text
Fix login · 4m 12s
Finished · 3/4 tasks · Cloud
Fixed token refresh. All 12 tests pass.

iOS build · 51s
Failed · W2 D1 · □□■□ C3 R2
Signing failed. The distribution certificate has expired.
```

## Opening a notification

The signed-in app routes by account-wide `session_id`, not the alert kind,
title or currently selected tab. It reuses known computer sessions and open
tabs, then resolves unknown IDs through authenticated mobile sync. A failed
lookup offers tap-to-retry rather than guessing a Cloud host. A failed Cloud
resume must not create a blank replacement session.

**Reply**, **Answer** and **Continue** all follow the same destination rules:

- **Cloud:** send to the target session, queue a soft interrupt if it's busy,
  or defer until it's connected. This does not replace the composer's draft.
- **Laptop:** the reply fills an empty composer in the computer chat or synced
  history. If there's already draft text, the app keeps it and discards the
  incoming reply. The notification never starts SSH, sends a command or
  transfers the session. Pressing **Send** in the app messages a live computer
  or, when the composer says **Sends to Cloud**, requests a Cloud continuation.

Release acceptance still requires a real iPhone notification tap for a laptop
session and a Cloud session, both with the app suspended and force-quit. Also
check sync disabled/missing, lookup failure and retry, repeated taps, and an
inline reply while another Cloud tab has an unsent draft. Automated HTTP and
app-routing tests do not establish APNs delivery or release-device behavior.

## APNs payload built by the Worker

Example for the laptop error above:

```json
{
  "aps": {
    "alert": {
      "title": "iOS build · 51s",
      "subtitle": "Failed · W2 D1 · □□■□ C3 R2",
      "body": "Signing failed. The distribution certificate has expired."
    },
    "sound": "default", "badge": 2,
    "thread-id": "session_preview_build", "target-content-id": "session_preview_build",
    "category": "JCODE_TURN", "interruption-level": "active", "relevance-score": 0.8
  },
  "session_id": "session_preview_build", "kind": "turn_error", "turn_id": 43,
  "origin": "Laptop", "duration_secs": 51,
  "position": {"output": 1, "workspace": 2, "column": 3, "row": 2}
}
```

`position` is optional and outside `aps`. The badge is the account unread
count, incremented per send. Kind defaults before quiet delivery:

| kind        | fallback subtitle | category    | interruption   | relevance |
|-------------|-------------------|-------------|----------------|-----------|
| turn_done   | "Finished"        | JCODE_TURN  | active         | 0.6       |
| turn_error  | "Stopped with an error" | JCODE_TURN | active      | 0.8       |
| needs_input | "Needs your input"| JCODE_INPUT | time-sensitive | 1.0       |
| wake        | "Update"          | JCODE_TURN  | active         | 0.5       |

The body supplies the result, failure, or question. The Worker removes
repeated leading titles, subtitles, app names, and status labels from the body
before applying its length limit. It does not remove matching words inside
substantive prose. Empty or status-only bodies receive a kind-specific prompt
to review the result, inspect/retry the failure, respond, or see the update.
Blank titles fall back to `jcode`, as do titles identical to the status subtitle.
Text is whitespace-normalized and Unicode-safe, with truncation preserving
complete emoji and combining-character sequences.

For example, from an older server with no `session_name`, `session_title: "Fix login"` and
`body: "Fix login: Finished: Fixed token refresh; 12 tests pass."` produce:

```text
Fix login
Finished
Fixed token refresh; 12 tests pass.
```

Headers: `apns-push-type: alert`, `apns-priority: 10`, `apns-topic: <bundle_id>`,
`apns-expiration: now+86400`, `apns-collapse-id: <session_id>:<turn_id>` (only
when turn_id present, max 64 bytes).

## Categories registered by the app

Apple's [UNNotificationCategory.actions](https://developer.apple.com/documentation/usernotifications/unnotificationcategory/actions)
specifies that banners show only the **first two** registered actions.

| Category | Actions in registration order | Banner actions |
|---|---|---|
| `JCODE_TURN` | Reply, Continue, Open | Reply, Continue |
| `JCODE_INPUT` | Answer, Open | Answer, Open |

Tap the notification body or **Open** (`OPEN`) to foreground the app on that
session. **Reply** and **Answer** (`REPLY`) accept nonblank text. **Continue**
(`CONTINUE`) supplies the literal `Continue`. These reply actions don't ask
iOS to foreground the app. Dismissal and responses without a session ID do nothing.

In the foreground, the iOS delegate suppresses presentation for the visible
session. Otherwise it requests a banner, list entry and sound. Actual display
depends on iOS settings, Focus and the payload. Both categories request
`HiddenPreviewsShowTitle`, so hiding previews may still reveal a session title.

## Simulating alerts

### Desktop preview (offline)

On Linux/Wayland, run either command from the repo root:

```sh
scripts/mobile-simulator.sh --notifications  # Notification Center
scripts/mobile-simulator.sh --activities     # Live Activity & Dynamic Island
```

The installed `jcode-mobile-simulator` accepts the same flags. Put the mode
first, optionally followed by `--dry-run` or `--rebuild`. The launcher may
need network access to build and won't fall back to a stale binary. It logs
build and runtime output, not push history, to
`${XDG_STATE_HOME:-$HOME/.local/state}/jcode-mobile/simulator.log`.
With a current Linux or macOS binary, run
`JCODE_MOBILE_DEMO=notifications target/release/jcode-mobile` directly.
For activities add `JCODE_MOBILE_ACTIVITY_PREVIEW=1` alongside the demo
variable. The activity flag alone does **not** enable offline mode.

Both modes use in-memory chats and [synthetic fixtures](../src/app/notification_demo/).
They exercise `PushEvent` and deep-link routing without sign-in, network or
real sends. They approximate iOS layout and don't test the native delegate,
ActivityKit, badges, sounds or APNs delivery.

- **Notifications:** tap a card to open its chat. Hold or right-click for the
  full text and actions. **Cancel** discards inline input only. **Send** and
  **Continue** return to the list. Use **View chat** to compare a simulated
  Cloud reply (**Fix login**) with a laptop draft (**iOS build**).
  **Notifications** returns to the list. **Replay all** restores dismissed
  cards without resetting chats or drafts. Reply again to the laptop to see
  its existing draft preserved.
- **Banners:** use the arrows to compare completion, error, input and wake.
  Hold or right-click for the two banner actions. **Quiet** (passive, in
  Notification Center) and **Chat on screen** deliberately show no banner.
  **Local wake** models the background fallback without the remote `Update`
  subtitle. These are examples, not live suppression tests.
- **Live Activity & Dynamic Island:** cycle through eight states: Mixed,
  Running, Waiting, Failed, Plan, Workspace, Busy and Ended. Switch between
  **Lock**, **Compact**, **Expanded**, **Minimal** and **Banner** (an activity
  alert on a phone without Dynamic Island). Hold or right-click compact or
  minimal to expand. Tap a row for its chat or the island for the top session.
  Compare **Workspace** (`W2 D1 +2`) with **Plan** (no location, 3/7 tasks).
  Try both minimal placements. On **Busy**, choose **Inspect all supplied rows**
  on Lock or Banner: six rows are supplied for eight agents. **Ended** has
  only the final **All agents idle** Lock Screen snapshot.

For an offline data check, run `scripts/test-notification-demo.sh` with
Node 20+, the matching local `../solosystems-backend` and `swiftc`. It checks
fixtures against the Worker alert builder and account status handler, then
tests the shared Swift helpers with an ActivityKit stub, not the native UI.

### Apple Simulator (Mac with Xcode)

The five `.apns` fixtures add `Simulator Target Bundle` to the Worker's
alert payload. Install and open the Simulator build with a **test account**,
allow notifications (the first Cloud composer send requests permission), then
background it. Drag a fixture onto Simulator or run with one Simulator booted:

```sh
xcrun simctl push booted sh.jcode.mobile.rust src/app/notification_demo/needs_input.apns
```

Substitute `turn_done`, `turn_error`, `wake` or `quiet` for `needs_input`.
`turn_error` includes a laptop position. `quiet` is a passive `turn_done`
with no sound, not a fifth kind. Injection bypasses APNs, **not** the app's
real services. Sample IDs don't name real chats. In a private copy, set
`session_id`, `aps.thread-id` and `aps.target-content-id` to the same test ID
to check routing. Cloud replies can send real prompts.

### Native Live Activity preview (Mac with Xcode)

```sh
python3 scripts/ios-activity-previews.py > "$TMPDIR/JcodeActivityPreviews.swift"
```

In a separate Xcode project, use the generated file as the **only Swift file**
in a blank iOS Widget Extension target (iOS 16.2+). It includes the shipping
attributes and widget, including `@main`. Select an iPhone with Dynamic Island
and open the Debug preview canvas. There are **29 previews**: eight Lock
Screens and compact, minimal and expanded islands for seven active states.
Compare [native rendering](IOS_EXTENSIONS.md#live-activity--dynamic-island)
without sign-in or APNs. This checks layout, not live updates or delivery.

## Local fallback previews

On iOS the app can post a local `JCODE_TURN` alert while its connection stays
alive in the background. Receiving an APNs token disables this fallback for
the process. It isn't a retry for missed pushes. Local alerts use the daemon's
header format, not the Worker's spatial subtitle. They report duration only
if the app observed the send, never from a reconnect. The app uses the todo
snapshot when available and otherwise reconstructs progress from the transcript.

The preview uses the latest nonempty assistant response after the current
user message, never a previous turn's result. Queued follow-ups do not hide
the current result. A turn with no text response says "Finished without a text
response" instead of recycling stale text.

Local previews collapse whitespace, strip heading/list/code-emphasis layout,
and include identical lines only once. They are capped at 180 Unicode characters
and prefer whole-word truncation. Identical alerts already waiting to be posted
are coalesced, but an identical result from a later turn remains deliverable.

## Worker secrets

`APNS_KEY_P8` (PEM contents), `APNS_KEY_ID`, `APNS_TEAM_ID=TAS6ARKDN7`.
Without them `/v1/push/send` returns `503 push_not_configured`.

## Release validation

December 17, 2026: a private daemon and iOS protocol client exercised a
completion and a question with synthetic prompts. Both requests passed through
the API Worker's push handler with a test registration and intercepted APNs
transport. The alerts, category, grouping, collapse ID and badges matched.
This checks the payload, not delivery to a phone.

Validated on November 6, 2026:

- Mobile core: 47 library tests passed, including stale-turn prevention,
  queued-follow-up context, duplicate coalescing, and preview formatting.
- API Worker: 13 push tests and 415 total API tests passed.
- Wrangler 4.107.0 `deploy --dry-run` bundled the configured Worker successfully
  without uploading or changing remote resources.
- Eight isolated workerd runtime cases passed with the production
  `2025-01-01` compatibility date and `nodejs_compat` flag. Coverage includes
  all four event kinds, repeated labels/Markdown/lines, preserved caveats and
  negative values, session/turn routing metadata, and complete emoji clusters.

These checks do not establish delivery or appearance on a physical iPhone.
The local device probe could not connect to usbmuxd. The API checkout also
contains a broader managed-cloud branch, so a production rollout must review
the whole release rather than blindly deploy a notification-only change.
No production deployment or live test push was performed.

With the updated daemon and mobile build installed,
use an owner's test account and paired iPhone to check:

1. Background/lock the phone and trigger completion, error, input-needed, and
   wake events in a clearly named test session. Check that title, subtitle,
   and body each add distinct information, including long and emoji previews.
2. Check foreground behavior: the visible session suppresses its banner,
   while an event for another session can still present one.
3. Tap a banner to verify its target. Try Reply, Answer and Continue. Check
   Cloud delivery, laptop draft-only handling and preservation of existing drafts.
4. Confirm local fallback and APNs do not both announce the same event, and
   that later turns with identical results are still deliverable.
5. Inspect grouped notifications and badge reset behavior after foregrounding.
6. With a matching test Worker and a Dynamic Island iPhone, move a live
   computer session. Check the tile and alert subtitle, stale fallback,
   unchanged row links, large text and final idle snapshot.

Do not send test pushes to other users or use production secrets in test logs.

## Many agents (v2)

Users run many agents at once. Two rules follow:

1. One aggregate Live Activity for the whole account, not one per session.
   It shows counts and the most urgent sessions. APNs can update it even
   while the app is suspended.
2. Alerts degrade instead of dropping. Bursts become quiet, grouped
   notifications rather than 429s.

### POST /v1/agents/status (jcode server, host or user key)

Full snapshot of one host's non-idle sessions. Idempotent. The server sends
it on any state change (debounced ~2 s) and as a heartbeat every 5 minutes
while any session is non-idle, then one final empty snapshot.

```json
{
  "host": "<stable host id, 1..64 [A-Za-z0-9_.:-]>",
  "sessions": [
    {"session_id": "session_...", "title": "Fix login", "state": "running" | "waiting" | "error", "detail": "bash", "since": 1762590000}
  ]
}
```

Max 200 sessions per snapshot, titles <= 80 chars, detail <= 60 chars.
Swarm workers owned by another session are included (they are agents too).
`state`: `running` (thinking, responding or tools), `waiting` (needs input),
`error` (last turn failed and nobody has replied yet). Idle sessions are omitted.
A host whose snapshot is older than 15 minutes counts as empty.
Reply `200 {"ok":true,"pushed":N}`.

### GET /v1/agents/status (app)

`200 {"state": <ContentState>}`. The Worker merges host snapshots and adds
optional [positions](#position-and-alert-subtitles) by session ID. The APNs
version may contain fewer rows than this response.

### POST /v1/push/live-tokens (app)

```json
{"token":"<hex>","kind":"update"|"start","environment":"production"|"sandbox","bundle_id":"sh.jcode.mobile.rust","device_token":"<alert token hex, optional>"}
```
`device_token` identifies the phone (falls back to the API key) so sign-out
via `DELETE /v1/push/devices` can also drop its live tokens.
`update` is the per-activity push token (`Activity.pushTokenUpdates`). The
Worker keeps the newest `update` token per device and drops older ones.
`start` is the iOS 17.2+ push-to-start token (`pushToStartTokenUpdates`).
`DELETE` with `{"token":"..."}` removes one. Sign-out deletes both kinds.

### Merged ContentState (JSON keys exactly as Swift Codable)

```json
{
  "running": 0, "waiting": 0, "errored": 1,
  "items": [{
    "id": "session_preview_build", "title": "iOS build", "state": "error",
    "detail": "Signing failed", "origin": "Laptop", "since": 1797580749,
    "position": {"output": 1, "workspace": 2, "column": 3, "row": 2}
  }],
  "todosDone": 0, "todosTotal": 0, "more": 0, "updatedAt": 1797580800
}
```
`items` has at most six entries, ordered waiting, then error, then running
(newest `since` first within a state). `origin`, `since`, `position`, `plan`
and per-item `done`, `active`, `total` are optional. `more` counts sessions
absent from `items`, not rows hidden by the widget. `todosDone` and
`todosTotal` include omitted sessions.
Times are Unix seconds (Int), never `Date`, because ActivityKit's push
decoder uses the default JSON decoder.
Attributes type: `JcodeAgentsAttributes` with `{"title":"jcode"}`.

### Live Activity pushes (Worker)

- Skip unchanged content, ignoring `updatedAt`. A move counts as a change
  but a focus change alone does not. Drop trailing items as needed to fit the
  APNs payload, updating `more` without changing counts or overall progress.
- Topic `<bundle_id>.push-type.liveactivity`, `apns-push-type: liveactivity`.
- `apns-priority: 10` when `waiting` or `errored` rose, otherwise `5`.
- Payload `aps: {timestamp, event: "update", content-state, stale-date: now+1200}`.
  A rise in `waiting` also includes `alert: {title, body}` so the island expands.
- If nothing is active any more: `event: "end"` with `dismissal-date: now+900`.
- If agents are active, no update token is registered and a `start` token
  exists, send `event: "start"` with `attributes-type: "JcodeAgentsAttributes"`,
  `attributes: {"title":"jcode"}`, the content-state and an alert.
- On 410/BadDeviceToken, delete the token.

### Alert bursts (Worker `/v1/push/send`)

- The first 4 alerts per account per rolling 60 s are normal.
- Further alerts in the window are sent with `interruption-level: passive`,
  no sound and relevance 0.2, so they sit in the session's thread quietly.
  `needs_input` and `turn_error` are never demoted.
- The hard cap is 240 per minute. Beyond that the reply is 429.

### App

- The app overlays its own live tabs on `GET /v1/agents/status`. A mirrored
  computer transcript is not authoritative for the agent's status. Cloud
  continuations and locally owned tabs never inherit computer coordinates.
- On merge, known computer sessions use only live layouts observed within
  45 seconds. For IDs not yet in the inventory, the app keeps a Worker
  position only if the status snapshot is at most 45 seconds old.
- Independently, the [iOS widget](IOS_EXTENSIONS.md#live-activity--dynamic-island)
  hides all positions when ActivityKit marks the activity stale. Routing
  still uses `jcode://session/<id>`, never the displayed tile.
