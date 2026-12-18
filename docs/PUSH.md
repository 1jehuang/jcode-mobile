# Push notifications contract (jcode mobile)

Shared by: jcode-mobile (iOS app), jcode server (`~/jcode`), and the
subscription API Worker (`~/solosystems-backend/workers/api`).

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
  "origin": "XPS 14",
  "repo": "jcode-mobile",
  "duration_secs": 252
}
```
`session_title`, `session_name` and `body` map to the Apple alert's title,
subtitle and body. `session_name` is the existing wire name for the optional
subtitle, not a second copy of the session title. When omitted, the Worker
uses the kind label below. `origin`, `repo` and `duration_secs` remain optional
metadata outside the alert. Neither the host nor the repo is a display prefix.

Reply `200 {"sent":N,"devices":M}`. `devices:0` lets the server back off
(cache "no devices" for 10 minutes). Allowed for host keys too (add to the
machine-credential allowlist). Rate limit: 60 sends / account / minute.

## Turn previews

The daemon that runs the turn composes the preview. Updating the phone alone
does not change remote alerts from an older daemon. No Worker migration is
needed.

- **Title**: the mobile session title, followed by ` · ` and the turn duration
  when known. The daemon prefers a custom title, saved label, plan title,
  generated title, then the session display name. It removes title emoji and
  reserves space for elapsed time when shortening a long title.
- **Subtitle**: completed/total non-cancelled session todos, then the latest
  human prompt delivered in this turn. Omit the count for an empty or fully
  cancelled plan. A delivered follow-up can replace the initial prompt. Queued
  messages, tool results, reminders and automatic continuations cannot. If no
  prompt text is available, use just the count, or omit the field if empty.
- **Body**: a preview of the final reply, the question needing input, or the
  error. A wake is not a turn: it uses the session title, `Update` and the
  wake message, without an old duration, prompt or plan.

```text
Fix login · 4m 12s
3/4 Can you fix the login bug?
Fixed token refresh. All 12 tests pass.

Session 7 · 38s
Check the tests again
Should I deploy it now?
```

Title and subtitle have separate 120-character budgets. The body is capped at
180 characters. The subtitle may expose prompt text in lock-screen previews.
The daemon excludes this field from its push attempt log.

A provider failover prompt is reworded for the body (`Anthropic (a) is
unavailable. Open the session to continue on Anthropic (b).`). An error
identical to the last one pushed for the same session is not pushed again for
10 minutes, unless another notification for that session arrives in between.
The skip is recorded in `~/.jcode/logs/mobile-push.jsonl`.

## Opening a notification

Notification session IDs are account-wide, not cloud-host-local. For an
unopened target, the app first resolves the exact ID through the authenticated
mobile-sync session endpoint. A local target opens its computer-session view,
using live computer chat when available or the read-only synced transcript,
without starting SSH or silently transferring it. A cloud target opens its
cloud tab. Existing open tabs are focused directly. Lookup failures stay in a
bounded error state with a tap-to-retry action, not an indefinite cloud opener.
An explicit cloud resume failure must never create a blank replacement session.

Read-only synced conversations load all transcript pages. Inline replies for a
read-only laptop transcript remain a draft for an explicit cloud continuation.
For live computer chat they remain a composer draft until Send is pressed.
Neither path sends a reply to an unrelated cloud session.

Release acceptance still requires a real iPhone notification tap for a laptop
session and a cloud session, both with the app suspended and force-quit. Also
check sync disabled/missing, lookup failure and retry, repeated taps, and an
inline reply while another cloud tab has an unsent draft. Automated HTTP and
app-routing tests do not establish APNs delivery or release-device behavior.

## APNs payload built by the Worker

```json
{
  "aps": {
    "alert": {"title": "<session_title or 'jcode'>", "subtitle": "<session_name or kind label>", "body": "<body, max 180 chars>"},
    "sound": "default",
    "badge": <account unread count, incremented per send>,
    "thread-id": "<session_id>",
    "category": "JCODE_TURN" | "JCODE_INPUT",
    "interruption-level": "active" | "time-sensitive",
    "relevance-score": 0.0..1.0,
    "target-content-id": "<session_id>"
  },
  "session_id": "...", "kind": "...", "turn_id": 42
}
```

Kind mapping:

| kind        | subtitle without `session_name` | category    | interruption   | relevance |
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

- `JCODE_TURN`: actions `REPLY` (text input, "Reply"), `CONTINUE` (reply with
  the text "Continue") and `OPEN` ("Open", foreground).
- `JCODE_INPUT`: actions `REPLY` (text input, "Answer") and `OPEN`.

Tapping opens the app on `session_id`. Reply sends the text to that session.
The app suppresses banners in the foreground only for the session on screen.

## Simulating alerts

### Desktop preview (offline)

```sh
scripts/mobile-simulator.sh --notifications
```

On Linux this opens a simulated Notification Center in the phone preview.
The installed `jcode-mobile-simulator` command takes the same option. The
launcher may need to build the executable first. The demo itself needs no
credentials or network. With an up-to-date Linux or macOS desktop binary,
run `JCODE_MOBILE_DEMO=notifications target/release/jcode-mobile` directly.

- Tap a card or **Open** to visit its sample conversation. The cards show
  completion, error, input needed and wake, with their actions already expanded.
- Try **Reply**, **Answer** or **Continue**. The app routes the response to
  the matching in-memory tab and shows it there. **Cancel** discards only the
  inline reply. **Notifications** returns to the samples for another pass.
- **Done** goes back to the current tab without opening an alert. Scroll to
  reach later cards on smaller screens or at larger text sizes.

This is an approximation of iOS presentation using the same `.apns` examples
as below. It exercises the app's `PushEvent` handling, not the iOS delegate,
foreground suppression, badges, sounds, Live Activities or APNs delivery.
No simulated action is sent to a device or a server.

### Apple Simulator (Mac with Xcode)

The [four `.apns` files](../src/app/notification_demo/) are synthetic examples
of the Worker's `buildApnsPayload` output, plus `Simulator Target Bundle` for
drag and drop. Install and open the Simulator build, allow notifications (the
app asks on the first message send), then background it. Drag a file onto
Simulator, or run from the repo root with one Simulator booted:

```sh
xcrun simctl push booted sh.jcode.mobile.rust src/app/notification_demo/needs_input.apns
```

Substitute `turn_done`, `turn_error`, or `wake` for `needs_input`. This
injects the alert into Simulator, not APNs. The sample IDs don't refer to
real chats. The installed app can still use real services, so only use a
test account. To check routing there, use a private copy with `session_id`,
`aps.thread-id` and `aps.target-content-id` set to the same test session ID.
Reply, Answer and Continue can send real prompts in a signed-in app.

## Local fallback previews

When APNs is not live, the app can post a local banner while its connection
remains alive in the background. On iOS it uses the same header formatter and
native subtitle field. It only reports a duration if it observed the send,
never timing from a reconnect. It uses the todo snapshot when available and
otherwise reconstructs progress from the transcript.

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
3. Tap a banner and verify the correct session opens. Use inline Reply/Answer
   and verify it reaches that session, not the currently selected tab.
4. Confirm local fallback and APNs do not both announce the same event, and
   that later turns with identical results are still deliverable.
5. Inspect grouped notifications and badge reset behavior after foregrounding.

Do not send test pushes to other users or use production secrets in test logs.

## Many agents (v2)

Users run many agents at once. Two rules follow:

1. One aggregate Live Activity for the whole account, not one per session.
   It shows counts plus the most urgent few sessions, and it is updated by
   APNs (`apns-push-type: liveactivity`) so it stays current with the app
   suspended or killed.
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

`200 {"state": <ContentState>}`, the same merged state that is pushed.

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
  "running": 7, "waiting": 1, "errored": 0,
  "items": [{"id": "session_...", "title": "Fix login", "state": "waiting", "detail": ""}],
  "updatedAt": 1762590123
}
```
`items` has at most 3 entries, ordered waiting, then error, then running
(newest `since` first within a state). Times are Unix seconds (Int), never
`Date`, because ActivityKit's push decoder uses the default JSON decoder.
Attributes type: `JcodeAgentsAttributes` with `{"title":"jcode"}`.

### Live Activity pushes (Worker)

- Merge every fresh host snapshot for the account. If the ContentState
  (ignoring `updatedAt`) equals the last one pushed, push nothing.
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

- The app runs one activity. When it starts the activity, it requests
  `pushType: .token` and reports each token. It seeds the activity from
  `GET /v1/agents/status` and overlays the live state of its own open tabs.
  It starts the activity when anything is active and ends it when the merged
  state is empty.
- The tap URL is `jcode://session/<id>` for the top item, and the item rows
  link to their own sessions on the Lock Screen.
