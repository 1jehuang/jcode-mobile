# Synced continuation on mobile

## Which chat am I in?

Open the computer conversation from the drawer or a notification. Mobile opens or focuses its original tab, without SSH, a Cloud workspace wakeup or a change to the session ID. A notification reply can fill an empty draft. It never submits it or replaces existing text.

- **Live computer:** ordinary messages and attachments use the computer's relay. The next queued message sends as soon as the relay accepts the previous one. You do not need to wait for the computer to pick it up or finish its reply.
- **Working on serverless…:** pull up to talk and release to queue a follow-up. It sends automatically when this turn finishes and the same chat is ready. Swipe left on a queued message to take it back. You can also keep typing while you wait.
- **Serverless · same chat · text only:** tap Send or release a voice pull to continue the original conversation on serverless. Remove attachments first. A pull sends only the final transcript, not your typed draft. Mobile does not offer a stop, model switch or machine switch for this transport.
- **Checking, waiting, unavailable or unconfirmed:** the editor remains usable. A stale view, unresolved delivery or unsupported provider does not grant permission to send. Reconnecting does not submit a draft.
- **Check last tool on computer · send paused:** the connection ended before the previous tool's result was confirmed. The tool may already have run. Open the same chat on the computer, check what changed and follow its review instructions. Continue there until a new turn finishes. The phone keeps your draft and attachments and never resends them on its own.
- **Create Cloud copy:** an optional, separate action with its own first message. This copies the last computer sync, which can be older than the hosted history. It does not move files, running tools or the original chat. Open the copy explicitly. The original tab and draft stay put.

The ordinary non-hosted computer and Cloud paths are unchanged. Eligible archived non-hosted chats retain their existing labeled **Continue in cloud** transfer. Once the account has seen a serverless hint for a chat, a missing hint or an error cannot turn its Send button into a transfer.

## Reads and reconnects

The tab fetches authenticated transcript pages. Tool calls stay on one line. Completed calls with result data show estimated output tokens at the right (green below 4k, amber from 4k, red from 12k). Tapping never opens raw command output or moves the reading position. Original synced text and inline images stay intact.

During an active serverless turn, tool calls appear between the assistant's comments in stream order. The phone asks for the stated purpose of each live call with `X-Jcode-Phone-Tool-Intents: 1` alongside `X-Jcode-Continuity-View: mobile` on continuity reads. The gateway sends one `History` row per live call with empty `content`, `tool: {id, name}` and optionally `tool.input: {"intent":"Check the build"}`. The spinner covers preparation (`tool_start`) and execution (`tool_running`). A check marks success (`tool_succeeded`) and a cross marks failure (`tool_failed`). Older gateways can still send name-only previews or a bare `tool` success.

The stated intent appears on one line beside the tool name (up to 200 characters plus an ellipsis), in the activity row and in Latest while the tool is running. Missing or invalid intents leave the name alone.

With `X-Jcode-Phone-Tool-Metrics: 1`, the preview includes `output_bytes` once a result arrives. The phone uses the same estimate and colors as a synced or Cloud result, including for errors. A confirmed empty result shows `~0 tok`. Running calls and results without a known size have no count. Successful file changes can also include `changes: [added, removed]` from the confirmed edit, never the proposal. Neither field exposes raw commands, output or error details. Reopening uses the saved result (`tool` or `tool_error`), keeping failed tools marked with a cross.

An unchanged cursor keeps the cards in place. A full read replaces the preview rather than appending duplicates. If the turn becomes blocked without history, unfinished calls stop spinning and show an unknown outcome. The cards do not confirm delivery or authorize a retry.

   For supported live computer sessions, a row above the editor shows the branch, tracked changes (`~`), untracked files (`?`), upstream differences and available line totals. Tap it for the summary and short HEAD. The opt-in computer heartbeat sends counts and identifiers, not filenames, patches or commit subjects. Mobile never sends computer paths to a Cloud VM for Git inspection.

The relay owns presence, computer command receipts and the laptop's last upload. Its `runtime` field is a routing hint, not authorization. The account-scoped computer tab uses conditional history windows for relay transcripts. It can also probe a busy serverless session before desktop presence expires. There is no second chat or optimistic foreground transcript.

A live computer can appear idle after losing a hosted tool result. Before offering Send in an existing hosted chat, the phone checks the original turn without taking over the transcript. A successful idle check lasts at most 15 seconds for the same login, chat, computer and relay state. A new, verified empty chat needs no previous result. A command receipt ends that exception, even if the transcript has not updated yet. A lost tool result stays blocked across reconnects and tab closure. Neither a delivery acknowledgement nor the older committed reply resolves it.

For a hosted view, the production gateway must advertise `native.continuity.v1` and issue an authenticated tenant grant. `GET /v1/sessions/:id/continuity` supplies a verified `History`, current turn IDs, revision and optional execution environments. Reads can revalidate a cursor without downloading the same history again. A blocked response, read failure, unrelated session or missing page cannot replace the verified conversation. An active or unsettled turn continues to be followed while parked. Reopening a closed tab requires a new full authenticated read.

A returning heartbeat is not enough to replace hosted history. Mobile waits for an idle gateway read while the computer is live, no outstanding work, and an ordered matching visible tail ending in a complete user/assistant exchange. If you repeat a prompt and get the same answer twice, a computer that has only synced one exchange cannot replace both. A complete upload must cover all visible hosted messages. A paginated window can omit earlier messages, but a known prompt count cannot be lower than the visible hosted count. This comparison only selects what to display. It never confirms delivery.

## Sending and recovery

1. The tab must belong to the current login and have fresh relay and gateway state. Only `Ready` with a supported provider, a committed revision, and no active, pending or uncertain work can enable a same-chat send. A list row alone is never sufficient.
2. Each tap or released voice message performs a new authorization, provider, tenant, revision and cursor check. The last network check is an exact single-session relay read with `source: local`, `runtime: serverless`, `live: false`, `busy: false` and `pending_delivery: false`. Missing delivery metadata is not false. A changed tab, login, authority or in-flight computer message invalidates the preflight. An editor change also invalidates a typed send. A queued pull waits for the exact active turn to commit. If the computer stays live, its ordinary outbox can take the message only after matching the hosted history.
3. The single-use permit sends at most one `POST /v1/mobile/native-turn` with the original session ID, expected revision, text and a unique turn ID. There is no automatic retry, Cloud copy or computer enqueue on error. An explicit rejection preserves the draft and refreshes the view.
4. An exact accepted receipt can clear only the unchanged submitted draft. A lost response keeps it. Only that turn's active ID or committed revision on a later authenticated read confirms it. Matching text, elapsed time, a newer revision or a failed turn ID never proves success. An exact failed ID is displayed as a failure, not a retry grant. Unknown outcomes and unsettled sends block both Send and copy.
5. Pending receipts and unresolved editor contents are retained in memory for the same login across tab closure. Older callbacks cannot clear newer edits or another tab. A manual computer-delivery acknowledgement cannot dismiss a hosted receipt.

Computer commands stay on `POST /v1/mobile/commands` with `kind: message`. While a verified batch is outstanding, the same live computer becoming busy or picking up the first message does not stop the queue. The original check still expires. A changed owner, path loss or uncertain submission keeps unsent messages for review. Only the matching command can settle a receipt. Receipt reads never repeat a POST or move a message to a hosted turn. The explicit hosted copy uses `kind: transfer` with `explicit_copy: true` only after a separate fresh gateway and relay check. Active, unknown and unresolved states cannot use that action.

## Validation

Run in an isolated test home with the workspace dependencies available locally:

```sh
rustup run stable cargo --offline test --locked --workspace --lib
rustup run stable cargo --offline test --locked -p jcode-mobile --lib app::synced_sessions::chat::
rustup run stable cargo --offline test --locked -p jcode-mobile-core --lib execution::continuity::
```

The normal GPUI tests inject read and delivery outcomes without an account or network. They exercise missing metadata, prior receipts, stale authorization, mismatched history, active and blocked sessions, desktop catch-up, draft edits, closed and parked tabs, and separate copy ownership. Core tests use local HTTP fixtures to exercise the authorization and single-POST contract. Run `justrust test --remote --locked -p jcode-mobile-core -p jcode-mobile --lib continuity_tools` for the reducer and phone-width tool row checks.

`app::synced_sessions::chat::native::tests::native_continuity_loopback` is ignored by default. Run it only with the isolated Linux debug fixture, `JCODE_TEST_SESSION=1`, synthetic account, relay and gateway ports, original session ID and prompt. The fixture pins both origins to numeric loopback. It opens the external session, follows the active desktop turn, waits for offline readiness, taps the actual composer and checks the exact committed phone turn without a second tab, transfer or retry. This is not a physical-device or production-service test.
