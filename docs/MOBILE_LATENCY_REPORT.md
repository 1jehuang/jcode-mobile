# Offline mobile latency report

`scripts/mobile_latency_report.py` reads a local diagnostics queue or a saved
**single-account** read-only operations response and emits only fixed stage
labels, counts and duration statistics. It performs no network calls, changes
no input files and never prints raw input, account/run/batch identifiers,
release metadata, credentials, paths, error detail or conversation content.
Do not combine exports from different accounts. Do not copy raw logs into
issues or paste credentials into a shell command.

```sh
python3 scripts/mobile_latency_report.py /path/to/diagnostics-queue.json
python3 scripts/mobile_latency_report.py /path/to/account-scoped-export.json
python3 scripts/mobile_latency_report.py --log /path/to/gpui.log
python3 scripts/mobile_latency_report_test.py
```

Inputs are bounded to 16 MiB. JSON input must contain `batches`, matching both
the durable local queue and `GET /internal/ops/mobile-diagnostics` response.
The operator endpoint requires the existing read-only operations token and
an explicit account filter. See `docs/DIAGNOSTICS.md` and the backend's
`workers/api/MOBILE_DIAGNOSTICS.md` for that retrieval contract. An ordinary
account credential cannot retrieve backend diagnostics. This tool deliberately
does not discover credentials or implement remote retrieval.

## Interpretation

- `latency` is ranked by descending p95, then max, then fixed label.
- Each row has `count`, `p50_ms`, `p95_ms`, `max_ms`. Percentiles use nearest
  rank, with no interpolation. For a single sample p50, p95 and max coincide.
- `lifetime` is separate. `session_lost_after` measures how long the connection
  task existed before loss, not how long a request waited.
- Some latency labels are cumulative milestones, such as `session_ready` and
  `ui_open_to_transcript_render`. They overlap stage measurements. Do not sum
  rows or interpret the sum as total user wait. `app_first_render` is elapsed
  from process start, not frame-build work alone.
- JSON retry/overlap samples are deduplicated by run and event sequence when
  both are present. Separate runs remain independent. Local plain-text logs
  lack stable event identities and cannot be deduplicated reliably.
- `--log` reads fixed `conn_timing` and `mic_start` measurements. It also accepts
  exact `[CLOUD_TIMING] stage=mobile_sync_request` lines for `message` and
  `command` with a known outcome and a three-decimal `duration_ms`. Capture
  stderr separately: when another process writes in the middle of a line, the
  parser discards the fragments. Prefer JSON for counts. Do not mix diagnostics
  with the same request's stderr output.
- `mobile_sync_message_success` measures a phone message POST through a parsed
  response, not delivery to the agent. `mobile_sync_command_success` measures
  one status GET, including reads for other command kinds. One message can
  produce several reads. Do not pair them by position or add the percentiles.
  Failure outcomes, such as `rate_limited`, are separate rows.
- Unknown names, malformed durations, negative/nonfinite durations, booleans
  and durations over seven days are excluded. `ignored_samples` counts these
  excluded timing samples. Unknown names are never echoed. Updating client
  instrumentation requires explicitly reviewing this tool's fixed label set.
- A capped backend export (20 newest batches), queued offline events, sparse
  samples and slow-frame-only instrumentation are not population-wide latency
  distributions. Missing samples do not mean an operation was fast.

## Initial local inspection, November 14, 2026 Pacific

Both diagnostic contracts were read. No operations-token environment variable
or backend `.env`/`.dev.vars` file was found in the inspected locations, so no
backend request was attempted and no account was guessed. The existing local
mobile diagnostics queue was read only through the aggregate report. It
contained **zero timing samples**, yielding empty latency and lifetime lists
and zero ignored samples. No account metadata or raw queue content was emitted.

The existing Android emulator logs contain emulator boot measurements of
39,414 ms and 26,110 ms, not mobile app connection or transcript latency. These
are excluded from the report. No `gpui.log` or saved latency/startup report was
found under the inspected mobile checkout, local mobile data directory or iOS
checkout (bounded search).
The initial local-only pass did not establish a user-facing bottleneck. The
subsequent account-scoped backend read below provides actual duration evidence.
No production writes, deployment or inference requests were performed.

## Actual account-scoped backend inspection

The follow-up read used existing configured Wrangler access to perform only a
D1 `SELECT`. Ownership was resolved internally from the SHA-256 hash of the
API key in the existing protected mobile account record, matching exactly one
active account-scoped `keys` row. The diagnostic query selected payloads only
where their `account_id` matched that key's account, restricted retention to
14 days, ordered newest first and capped the read at 20 batches. No account
identifier, key, key hash, raw payload or cross-account data was printed.
`SUBSCRIPTIONS_OPS_TOKEN` was not substituted for `OPS_INTERNAL_TOKEN`.

Twenty retained batches were retrieved. Their event window was
**November 14, 2026 22:54:44 UTC through November 15, 2026 05:23:32 UTC**.
The aggregate-only report gave these largest measured durations (milliseconds,
rounded to two decimal places):

| Fixed stage | Count | p50 | p95 / max |
| --- | ---: | ---: | ---: |
| session_history | 5 | 1915.52 | 21628.50 |
| session_ready | 5 | 1535.18 | 20507.26 |
| session_connect | 5 | 1293.19 | 20337.42 |
| control_plane_ready | 3 | 6304.64 | 10919.57 |
| ssh_authenticated | 5 | 1002.85 | 5085.71 |
| ssh_handshake | 6 | 500.05 | 4084.36 |
| ui_open_to_history | 6 | 21.38 | 2608.05 |
| direct_ssh_failed | 2 | 1502.46 | 1502.77 |
| api_hello | 8 | 345.28 | 1119.05 |
| initial_history | 5 | 394.20 | 1065.34 |
| ui_open_to_transcript_render | 3 | 30.39 | 647.18 |
| ui_history_apply | 6 | 0.04 | 0.20 |

These small samples have nearest-rank p95 equal to max. Connection open,
ready and history timings share the same per-attempt start and are overlapping
milestones. SSH authenticated includes the handshake from the same SSH start,
not authentication alone. Do not sum these durations or subtract unpaired
percentiles to estimate stage costs.

The largest ranked real wait is **21.63 seconds to session history**. The
largest session-connect sample was **20.34 seconds**. Control-plane readiness
reached **10.92 seconds** and SSH
handshake **4.08 seconds**. These are measured candidates for connection-path
optimization, not evidence that every slow sample had the same cause. UI
history application itself peaked at **0.20 ms**, which does not support
blaming history reduction for these observed multi-second waits. The UI
open-to-history and session-history clocks have different origins and may
include cached history, so they are not interchangeable.

The report excluded five unknown/invalid duration samples without emitting
their raw labels. No lifetime samples were present in this export. A capped
read is not a complete account history. No before/after speedup is claimed by
this reporting-only change. No production writes, deployment, synthetic
uploads or inference requests occurred.

## Paired slow-attempt timeline and later snapshot

A later account-scoped SELECT at approximately 05:53 UTC was necessary because
the earlier query's raw payloads were memory-only. It saved an own-account
export outside Git under private scratch with mode `0600`, for subsequent
**offline** analysis. No additional database reads are needed for that snapshot.
The saved export includes run/batch IDs and must remain protected, even though
its events are structured and contain no conversation content or credentials.
Only aggregate output should be shared.

This later newest-20-batch window spans November 14 22:59:10 UTC to November 15
05:52:53 UTC. All 20 batches report `ios aarch64 26.6.1 iPhone16,2`, build
`1794694215`. Counts are batches, not users or distinct devices.

The slowest session-history sample was paired with chronological events in
the **same run and attempt**, using its event uptime minus its cumulative
duration as the attempt origin. Uptime is integer milliseconds, so relative
times and subtraction have about millisecond precision:

| Event | Attempt-relative end (ms) | Recorded duration (ms) |
| --- | ---: | ---: |
| ui_history_apply | 13.50 | 0.12 |
| ui_open_to_history | 14.50 | 21.38 |
| ui_open_to_transcript_render | 14.50 | 21.96 |
| direct_ssh_failed | 3514.50 | 1502.46 |
| control_plane_ready | 14435.50 | 10919.57 |
| ssh_handshake | 18520.50 | 4084.36 |
| ssh_authenticated | 19522.50 | 5085.71 |
| channel_opened | 19732.50 | 208.84 |
| api_hello | 20335.50 | 602.41 |
| session_connect | 20337.50 | 20337.42 |
| session_attach | 20505.50 | 167.91 |
| session_ready | 20506.50 | 20507.26 |
| initial_models | 20929.50 | 421.90 |
| initial_sessions | 21008.50 | 500.27 |
| initial_history | 21573.50 | 1065.34 |
| session_history | 21628.50 | 21628.50 |

This paired timeline places the failed direct SSH attempt's start near
**2012 ms after the attempt origin**, followed by its 1502 ms failure and the
10,920 ms control-plane wait. It establishes a preceding approximately
**2.01-second gap**, but does not identify the cause. Prewarm-lock waiting is
a hypothesis for code inspection, not an instrumented fact. Handshake and
successful authentication then finish near 18.52 and 19.52 seconds. Cached
history was already applied near 14 ms, so the 21.63-second fresh-history
milestone is not proof that the transcript was blank for that whole interval.

The later snapshot also contains a new **476,186.30 ms**
`ui_open_to_transcript_render` milestone at November 15 05:49:49.227 UTC.
Its inferred start aligns within one millisecond with `app_first_render` in
that run. Before this milestone, a `session_lost_after` lifetime of
**389,798.18 ms** was recorded, followed by another failed direct SSH attempt.
SSH/control-plane and attach-failure events occur after the UI milestone.
Thus this unusually long value spans a long-lived UI/open epoch and must not
be presented as a measured 476-second connection request or verified blank
screen. Missing events in the capped export prevent reconstructing the full
interval. This is an instrumentation interpretation concern to investigate,
not a measured latency improvement. The original table above remains the
**earlier snapshot**, not an assertion about all subsequently arriving events.

## Measurement epoch correction

The UI marker previously remained armed after a successful **empty** history,
so a message rendered minutes later could be labeled open-to-transcript latency.
The measurement now retires that epoch on empty history, retry, disconnect or
failure, when parking/closing the active tab, and when rendering a non-chat
screen. Normal nonempty transcript rendering consumes its epoch exactly once.
The history-application timings now exclude parked-tab and stale-auth batches;
a background first history also consumes its first-history accounting so a
later refresh cannot include tab-idle time. These changes correct telemetry,
not connection speed, and add no timeout-based censoring of real slow opens.

Six dedicated GPUI regressions cover empty history, the real asynchronous pump,
normal one-shot consumption, hidden screens, retry/terminal phases and tab
parking. All six passed in the coordinator's full current-source hosted app
suite at 06:20 UTC: **467 passed, 0 failed, 11 ignored**, receipt
`20261114-221715263-6127`. The full core suite also passed **139 tests** and the
workspace test check passed. The coordinator recovered source-backed builds
using the supported hosted SSH transport and fresh reconciliation, without
local compilation or a battery-policy override. See
`MOBILE_LATENCY_OPTIMIZATION_2026_11_15.md` for complete receipts and boundaries.

The offline report now additionally accepts the five reviewed fixed stages
`cold_connect_lock_wait`, `control_plane_request`, `wake_direct_ssh_probe`,
`control_plane_poll_delay` and `ssh_public_key_auth`, while rejecting dynamic
suffixes. These will help separate the previously uninstrumented pre-SSH gap
and cumulative authentication markers in future builds.

Validation: nine offline synthetic tests pass, covering ranking and nearest
rank percentiles, lifetime separation, malformed/unknown/private labels,
nonfinite values, overlapping batches, independent runs, plain-text parsing,
empty inputs and privacy-safe CLI errors.

## Common repos and forks, December 20, 2026 UTC

Separate **when typing can start** from **when the computer is ready**.
`ui_computer_start_to_tab` measures draft setup, not the first displayed
frame. `ui_computer_start_to_submit`, `ui_computer_start_to_ack` and
`ui_computer_start_to_ready` are cumulative times to POST response, child
identity and verified binding. Never add them. `ui_computer_repo_to_history`,
`ui_computer_home_to_history` and `ui_computer_fork_to_history` record an
active editor that received history with the binding, including a verified
empty history. Legacy metadata-only replies and parked editors may not
produce that last sample. Use `ui_local_open_to_history` for the separate
history read, not as a substitute for tap-to-history.

### Paced GPUI replay, not iPhone timings

**Common repos, tap to visible destination.** The editor itself may already
exist under an opening screen. To measure when the user can see which repo
they are editing, run the following test on both revisions with the same
`src/app/session_shortcut_benchmark.rs` test harness and pinned sibling:

```sh
justrust test --remote --locked -p jcode-mobile --lib benchmark_repo_destination -- --ignored --nocapture --test-threads=1
```

Five trials tap Start with a 330 ms pickup, 500 ms create, 400 ms publish
and 180 ms per HTTP response. Report the median `visible_ms` separately
from `ready_ms`. The replay checks the folder and editor together, with no
loader or suggestions, at touch-up and again on the first verified window.
This fixture supplies the child and empty history together. `first_frame`
distinguishes showing the selected folder at touch-up from waiting for that
window. This does not measure keyboard animation, screen presentation or a
faster computer. Separate hit tests exercise typing, tab switches, failed
starts and a Send press spanning attachment.

#### Public Beta 119 and 120

The old editor existed quickly but was not focused and did not show the
chosen folder. The new view uses the local selection immediately. It still
waits for a confirmed session before enabling Send. In the public replay the
folder and editor were visible together at touch-up in **0/5** trials on #119
and **5/5** on #120. Each trial used six requests.

| Hosted simulation, median of five per build | #119 | #120 |
| --- | ---: | ---: |
| Computer: touch-up handler returned, regardless of focus | 12.25 ms | 11.89 ms |
| Computer: selected folder and editor visible together | 1,442 ms | 11.89 ms |
| Computer: child and history ready | 1,442 ms | 1,438 ms |
| Warm SSH: stalled spare, channel open through first pong | 1,999.581 ms | 253.505 ms |
| Warm SSH: ready spare, same endpoint | 1.635 ms | 1.446 ms |
| Warm SSH: no spare, same endpoint | 3.555 ms | 3.689 ms |

The visible destination took 11.85–17.44 ms on #120 even as history took
1,436–1,731 ms. These five trials do not establish faster provisioning.
The Cloud speedup applies only to joining a stalled background channel on
an already authenticated connection. It does not measure a VM launch.

To [replay both public versions](../scripts/bench-repo-open/README.md), use
the Mobile root, a private `JCODE_SCRATCH_DIR` and the shared Linux sibling:

```sh
scripts/bench-repo-open/measure.sh f557fdfc8ebd dab256f7e5c4 6f3dd2be37d3
```

These measurements are independent of the pre-upload comparisons in the
[TestFlight record](TESTFLIGHT.md#build-1798074700-start-typing-from-home-december-24-2026-utc).

#### Earlier editor and history benchmark

Run each sample in a fresh process. The first case taps the first Common
repos item from a new tab. Later cases share the process's warm caches.
The loopback service advances independently of polling and checks that the
client submits only one command. The editor measurement ends when the GPUI
touch handler returns to a usable draft. Ready includes the verified child,
history and a draw. Neither endpoint measures physical screen presentation.

```sh
cargo test --locked -p jcode-mobile --lib benchmark_computer_shortcuts -- --ignored --nocapture --test-threads=1
```

Medians of three runs per version (baseline `b2bbcd6`, optimized `4b16ef1`).
Both sides use the same 500 ms creation delay, 400 ms repo or 2,700 ms fork
publication delay, 180 ms HTTP responses and 450 ms final fork history read.
Pickup times are replay inputs, not measured post-deployment claims.

| Case | Pickup | Editor, before → after | Ready, before → after | Requests |
| --- | ---: | ---: | ---: | ---: |
| First repo | 330 ms | 97.02 → 12.05 ms | 1,837 → 1,443 ms | 7 → 6 |
| Fork | 4,486 ms | 9.28 → 9.20 ms | 9,025 → 8,622 ms | 14 → 14 |
| Warm repo | 200 ms | 11.90 → 11.95 ms | 1,566 → 1,316 ms | 6 → 6 |
| Fork | 200 ms | 9.26 → 9.30 ms | 4,643 → 3,960 ms | 10 → 10 |

One cold trace spent 85 ms computing the 240 × 240 loading mask. The build
now generates this mask and the 176 × 176 empty-editor mask with the same
renderer. A byte comparison covers both. Other poses, scales and opacities
still use the live renderer. The signed integration `739fe5c` independently
replayed at 12.16 ms for the first editor and 1,444 ms for its history.

### Live API and isolated component checks

Worker 257 refused an additional authenticated wake listener with HTTP 429.
After Worker 258 propagated, five simultaneous read-only upgrades all returned
101. In an isolated workerd test, five receivers saw a hint but only the one
reporting the source could claim the command. A subscription alone does not
measure how quickly the owner will claim a real action.

For the same live computer session and newest 64 rows, median elapsed time
for metadata plus history was 440.5 ms over eight reads before rollout and
289.5 ms over eight reads after propagation, using one combined request
instead of two. These are workstation HTTP timings. No live sessions were
created for this comparison. Network conditions were not controlled.

As a control, eight additional pairs alternated which path ran first on
Worker 258. Every pair had the same revision, messages, prior prompt,
prompt count and older-page flag. Medians were 425 ms for two requests and
290.5 ms for one. The combined path won all eight pairs, with a median
within-pair saving of 111.5 ms. Only timings were recorded.

In separate loopback tests, a 672-message phone fork needed two serial
uploads instead of four (465.1 → 263.5 ms with 100 ms per acknowledgment).
Direct Cloud fork history took 594 → 494 ms with simulated 80 ms round trips.
Neither result should be added to the GPUI or live API measurements.

### What reached the laptop without a restart

The laptop had eight independent daemons. Looking only at the two entries in
the server registry missed the owner of the measured repo. Read-only checks
of the local sockets, their peer PIDs and running binaries placed the project
sessions on `c7eee1bd8` and `444db876c`. Only a daemon reporting the source
can claim its action. A spare daemon cannot take its place.

The laptop's `mobile_runner` log recorded 120 failed `event_connect` attempts
from 19:11 to 19:26 UTC on December 20. After Worker 258 rolled out, four
connections succeeded between 19:27:24 and 19:27:29. From 19:28 to 19:43
there were no further connection attempts or logged disconnects. These are
machine-wide counts. The log does not identify individual owners or give an
HTTP status for every error.

One **physical iPhone** repo start on internal build `1797794884` (#101)
recorded these cumulative milestones after rollout:

| Draft prepared | POST returned | Child ID confirmed | Bound | History available |
| ---: | ---: | ---: | ---: | ---: |
| 1.49 ms | 429.44 ms | 935.86 ms | 1,427 ms | 1,427.49 ms |

The five events were in one run. Their inferred start times agreed within
0.63 ms. In the same interval one account-scoped project start on the laptop
was claimed after 379 ms and completed after 736 ms with a distinct local
child. Those are server-side times from enqueue. The clocks and identifiers
are not shared with device diagnostics. This was an organic action, not a
test command. One observation is not a before/after comparison, a measure
of screen presentation or a physical-device fork measurement.

### Existing-owner replay with the old and deployed Workers

The backend's `workers/api/scripts/replay-mobile-owner.sh` (`d99e372`) runs a
native Linux daemon with the supplied frozen Worker in workerd and local D1.
It uses a disposable filesystem, loopback-only network and dummy account.
No model request is needed. For example, from `workers/api`, run each bundle
with the **same** daemon executable:

```sh
bash scripts/replay-mobile-owner.sh "$DAEMON" "$WORKER_257" 4 250 repo
bash scripts/replay-mobile-owner.sh "$DAEMON" "$WORKER_258" 4 250 repo
```

Four listeners subscribed before the actual owner. Eight paired runs per
action used the two running binary versions above and delays of 250, 1,200,
2,300 and 3,500 ms after the preceding readiness check. Worker order was
counterbalanced and the first action alternated between repo and fork.
Each run used a fresh process. The observation clock starts before enqueue
and ends after reading the verified live child's newest window, including
fixture polling time. It does not include an internet round trip or UI draw.

| Action | Median enqueue to claim, 257 → 258 | Median observed through history, 257 → 258 |
| --- | ---: | ---: |
| New repo | 3,157.5 → 12 ms | 3,490 → 292.5 ms |
| Fork of 672 messages | 3,085.5 → 11.5 ms | 3,619 → 436.5 ms |

Worker 258 was faster in all 16 pairs. Both versions created distinct local
children in the expected directory, with an empty repo history and the exact
last 64 messages for the fork. With **no** preceding listeners, both Workers
claimed within 5 to 14 ms. With seven preceding listeners, both old owner
binaries still claimed within 21 ms on Worker 258. The large savings are
specific to avoiding the five-second fallback when the old listener cap was
exhausted, not a general speedup for every request.

The separate `574b380b8` build also passed the eighth-listener replay. Its
500-row first upload is **staged, not running** on the laptop. Neither the
client launcher nor the shared-server channel was changed. The improvements
above did not require interrupting any running session.

## Queued messages to an existing laptop session, December 20, 2026

Worker 259 changed the server, not the signed app or the laptop. The phone
can send the next queued message as soon as the preceding POST returns an
accepted command. It does **not** wait for a status read or the model. Local
admission now needs one database round trip after authentication instead of
five. The wake hint runs after commit without delaying the response. Local
completion takes one round trip instead of two before the next claim.

### Live observations

Read-only queries for one account counted iPhone timings by event time,
deduplicated by run and sequence, and local message commands by creation time.
The windows below are UTC on December 20, excluding rollout and propagation.
Each cell shows count and median in ms. No test messages were sent live.

| Measurement | 19:30 to 20:35, Worker 258 | 20:41 to 20:46, Worker 259 |
| --- | ---: | ---: |
| iPhone message POST | 29 / 488.10 | 1 / 206.19 |
| iPhone command status GET, all command kinds | 72 / 158.30 | 9 / 169.50 |
| Local message created to laptop claim | 29 / 398 | 1 / 291 |
| Local message created to successful handoff | 29 / 611 | 1 / 461 |

The single post-rollout iPhone sample **does not establish a speedup**.
The phone and server distributions are not joined. In particular, nine status
reads do not imply nine polls for that message. All observed local messages
finished with `done`, which can mean queued behind a busy turn. These samples
do not distinguish idle from busy, or measure inference or UI presentation.

### Offline eight-message bursts with a busy receiver

The backend's `workers/api/test/mobile-queue-replay.mjs` ran each frozen
Worker with local D1 and a WebSocket receiver. Two runs reversed which
Worker started first, each with 40 measured pairs alternating burst order
after warmup. Times start at the first POST. Pickup ends at the eighth claim
response, not at completion. Values are nearest-rank p50 in ms.

| Worker start order | All eight accepted, 258 → 259 | Last pickup, 258 → 259 |
| --- | ---: | ---: |
| 258 first | 598.27 → 351.96 | 937.23 → 645.39 |
| 259 first | 563.53 → 350.10 | 850.94 → 643.58 |

A separate loopback replay used the Rust submission and receipt code from
build #103 on Linux, not an iPhone. A local mock held a real native turn
open. Four pairs per laptop binary (`444db876c` and `c7eee1bd8`) used fresh
isolated daemons with Worker order balanced within each binary. These are
ordinary medians of eight bursts per Worker, not per-request percentiles.

| Native replay interval | Median ms, 258 → 259 | Pairs faster on 259 |
| --- | ---: | ---: |
| First POST to eight accepted commands | 122.5 → 74 | 7 of 8 |
| First to eighth native queue insertion | 135.5 → 98 | 5 of 8 |
| First POST to eight confirmed receipts | 275.5 → 258.5 | 4 of 8 |

Every run had eight distinct successful receipts and nine reads. A pending
receipt can still add 200 ms before the first recheck. Submission improved
more consistently than receipt confirmation. The intervals overlap and
should not be added or compared across harnesses.

Each native burst reached queue depth eight before the mock was released.
The same ordered messages, including two identical entries, reached one
follow-up request and the synced transcript. No replay appeared through
idle plus 5.5 seconds and an extra empty claim. A separate 20-way concurrent
POST test also passed, checking delivery in claim order, not caller order.
