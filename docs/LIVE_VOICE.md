# Live voice in the composer

## Nari streaming, shared with desktop

Mobile and the desktop simulator use the transport-only `jcode-voice` crate, the same `NariSession` protocol implementation used by Jcode Desktop. Native microphone capture supplies bounded mono 16 kHz signed PCM16 frames through the signed-in account's authenticated Jcode cloud realtime relay. The cloud connects only to Nari. There are no batch previews, overlap merging, full-recording transcription uploads, or Groq fallback.

Nari sends full aggregate transcript revisions, including corrections and retractions. Live previews replace provisional speech after the original typed draft. Stopping capture flushes the final PCM tail and finalizes the existing stream. Network setup and finalization run off the UI thread. Response latency still depends on the network and recognition service.

Mobile uses the account's Jcode bearer credential only against that account's HTTPS cloud API, upgraded to `wss` at `/voice/realtime`. The server owns `NARI_API_KEY`, authenticates and authorizes requests, and relays the bounded Nari protocol. No provider key is loaded or embedded on the phone, and there is no direct-provider fallback. Desktop's independent direct Nari configuration remains unchanged. Cloud rollout and a server-owned Nari credential are prerequisites, source changes alone do not activate the deployed endpoint.

The cloud relay limits each session to 60 seconds of audio and 120 seconds of wall time, with account-wide start limits. A continuous recording can run up to the existing five-minute native safety ceiling. Mobile rotates relay sessions at 55 seconds of PCM or wall time without stopping or restarting capture. Each sample belongs to exactly one session, including a native read spanning a boundary. The previous session finalizes concurrently with the next handshake. Bounded queues retain microphone audio during setup, and the native worker keeps the full original recording until stop. There is no audio overlap or transcript deduplication heuristic.

Live text aggregates per-session revisions in capture order. Corrections replace only that session's text. Stop waits for every session's authoritative final text, ordered even when finalizations complete out of order. Any session failure fails the recording rather than returning a successful prefix, and the existing unsent-review-draft behavior preserves available provisional text. Cancellation interrupts active sessions and pending finalization. No backend policy change or deployment is required. This does not bypass account rate limits or claim physical-device boundary recognition acceptance.

## From the swipe to the first words

After sign-in a background task resolves the shared iOS audio session. It does not query permission, configure or activate the session, open input, or contact the relay. An eligible upward pull on the input line prepares an iOS worker and interruption observers. If permission is already granted and the app's audio session is still at its idle default, the worker can set recording preferences during the pull. It skips this step if another recording is still using the session or START has already arrived. Only crossing START (32 visible points, 40 raw points from rest) can request permission, activate audio or record. A shallow pull doesn't use the microphone or either recognizer.

START dispatches before copying the draft. A new iOS worker waits only for native setup or release, not for the previous segment's background finalizer. It rechecks the shared session's category, mode and options before activation, including after video playback. By default, **Settings → Devices → Bluetooth mic: Off** omits the hands-free option during both preparation and start. This avoids negotiating a Bluetooth input route when using the phone or a wired microphone. Switch to **Auto** to let iOS choose from AirPods and other hands-free microphones as well. If iOS rejects the hands-free option, the worker tries the ordinary recording configuration once before activation. The app doesn't poll for a headset or force a second route change.

For streaming, iOS requests a 5 ms hardware I/O interval before activation. This is a preference, not a guarantee. Audio Queue starts with two 5 ms mono PCM16 buffers, then reuses 10 ms buffers. A bounded callback handoff replaces polling a growing WAV file. The worker posts the first level and hands the first live packet to transcription without waiting for a 50 ms window. It sends the rest of that window separately, normally 80 then 720 samples, and returns to 800-sample frames. The worker keeps its startup priority through that first handoff and launches the input probe afterwards. An already stopped queue drains without an extra split. A successful start and either a running queue or actual input are required before the ready signal. Unsupported setup can use AVAudioRecorder and the WAV tail reader instead, but never switch mid-recording. Overflow stops capture rather than dropping speech.

The relay worker waits for native success, hands the capture to the UI and starts connecting without waiting for a UI poll. Denial, failed activation or an abandoned handoff cannot start a relay session. On iOS 26 or later, the first valid frame can also start an on-device English preview. It uses only a compatible installed model and the same samples, with no second microphone, download or additional service. At most 32 frames (1.6 seconds) can wait for the device analyzer. If unavailable, busy or behind, the app keeps streaming normally to the relay.

The first source to produce words drives the editor. A local preview can be corrected or retracted. A fresh cloud revision after 1.5 seconds without a device update, or a device failure, hands the preview to the cloud for the rest of the recording. Hypotheses are never spliced together. Revisions wake the UI directly, independently of the meter timer (16 ms for four startup ticks, then 50 ms).

Release requests native stop immediately. Only a successful stop, including the last partial PCM frame, opens the relay commit gate. For an accepted session the device analyzer is discarded at PCM EOF without waiting for its result. Only the ordered relay final can auto-send. If that fails, the displayed preview can still be kept as an unsent review draft.

### When cloud voice reaches a limit

A 429 can mean either a minute or a daily limit. The response does not distinguish the two. The app explains when to try again, including the daily reset at 00:00 UTC. It does not retry, replay audio or change the account limit.

If the relay refuses a start while compatible iOS recognition is available, keep speaking until you finish. **Draft only** beside the mic means the device is still listening, but release will not send. A quick release can precede the relay decision. In that case the device preview stays available until the decision, not until the cloud transcript arrives. On refusal it has up to two seconds after input closes to correct or retract its last words. If the recognizer is missing, has stopped or has already yielded to the cloud, only existing provisional words can be recovered.

Review the text and any photos in the composer before tapping Send. Cancel discards the capture, including any pending correction. A press on Cancel cannot become a send on lift. If a previous pull finishes while another is recording, recovered words stay before the newer preview and survive cancellation of that preview.

### Checking latency

For a slow start, [compare microphone settings](voice-dictation.md#check-a-slow-start) under **Settings → Devices**. Startup timings are internal, not shown in Settings. The recording threshold starts the clock, not the ready callback. Instrumentation tracks:

- Native readiness and the first retained audio separately. A callback can arrive before `AudioQueueStart` returns. The longest mic step only counts time through that first audio, even in that case. If a successful queue start is followed by neither a running signal nor audio, local input gets 120 ms from the return of the start call before trying the fallback. Auto retains the one-second budget from the call for slower headset routes. Neither limit bounds the OS call itself or applies once the queue runs or delivers input.
- The first nonempty meter history (including silence) and first live words adopted by the editor, if observed. These time UI updates, not pixels reaching the display. For the recorder fallback, the native meter may precede **First audio file data**, which times the first complete readable WAV sample.
- A best-effort input class sampled after readiness, not a device name or ID. The read runs separately from capture and transcription. A late result after stop or handoff is discarded. An unknown input does not invalidate a timing. Only the input preference is saved to disk by this control.

To check microphone startup separately from recognition, run `python3 scripts/mobile_latency_report.py --log <local-ios-log>` offline. The `mic_start` line is written after capture, not from the audio callback. It contains the source and four durations only. Keep raw logs private. Compare counts, p50 and p95 separately for `mic_queue_*` and `mic_wav_*`:

- `swipe_to_start`: first eligible pan movement to crossing START, not time since touch-down. For a recovered sideways drift this includes travel before the upward turn.
- `start_to_request`: START to dispatch of the native request.
- `start_to_pcm`: START to the first retained input, including any wait for the previous recorder. Direct input uses the arrival time of the first nonempty callback whose samples the worker retained. The WAV fallback measures the first complete readable sample instead.
- `swipe_to_pcm`: total time from that first upward movement to the same sample. This does not measure the acoustic onset, delivery to the transcription worker or the first recognized word. Pulls with no retained samples have no startup measurement.

With local `JCODE_MOBILE_PERF=1`, compare these additional fixed-label durations:

- `voice.ios.mic_wait` measures native slot acquisition. `voice.ios.configure` measures only configuration remaining after START. Compare both with `voice.ios.activate`, which can include the system switching a Bluetooth route.
- `voice.ios.ready_hfp`, `voice.ios.ready_builtin` and `voice.ios.ready_other` split `voice.ios.request_to_record` by the input iOS reports after the first live handoff (after readiness for the file fallback). This is a route class, not a headset name or ID. It doesn't track later route changes or measure the first audible word.
- `voice.ios.queue_to_callback`: queue start to first nonempty callback. `voice.ios.request_to_record` and `voice.ios.first_pcm`: native request to readiness and to the first queued audio processed by the worker. Compare `voice.ios.activate`, `voice.ios.queue_start` and the recorder fallback's `voice.ios.record`.
- `voice.start_to_ui` and `voice.start_to_words`: committed gesture to accepted ready callback and first nonempty editor update, including any previous-mic wait. These are not screen presentation measurements.
- `voice.relay_configure` and `voice.relay_first_words`: connection setup and the first cloud words measured from network startup. Neither is a device preview time.
- `voice.release_to_result` includes scheduling and shutdown. Compare `voice.ios.queue_stop`, `voice.ios.deactivate` and `voice.eof_to_final` (commit gate to relay worker return). This excludes chat or laptop delivery.

On an iPhone, compare first permission with already-authorized starts, with and without an installed model. Try a shallow pull, a quick start, a second segment, cancellation and an interruption. Check for clipped first or last words, corrections and final-only sending. Timing targets and synthetic fixtures are not physical iPhone measurements.

The [paired PCM replay](../scripts/bench-voice-pcm/README.md) measures a different interval. It starts at a successful **simulated** queue start and times delivery to a waiting transcription input. A separate stalled case times the decision to fall back, not the time to start the replacement recorder. Neither measures iPhone microphone startup or speech recognition.

## Waveform and gestures

Voice works from the input line at any scroll position. Starting a pull there doesn't jump to the latest message or turn on automatic scrolling. A swipe that starts in the transcript scrolls the conversation instead.

The microphone appears below the input line, flanked by 24 ink marks. Faint dots show silence. As you speak, the strokes grow taller and darker on light backgrounds or brighter on dark backgrounds. Peaks grow with the space revealed by the pull, up to 64 points. A square-root scale makes normal speech easier to see without amplifying the recording. Small, stable differences in pen shape do not smooth the measured levels. A missing meter snapshot holds the previous marks until a new reading arrives. Linux and direct iOS capture measure PCM in 50 ms windows. The iOS recorder fallback uses native metering. Native objects remain off the UI thread.

Pull upward from the input line, speak while holding, then release at any depth to finish and send. After speaking for more than half a second, moving back down also finishes that segment. Cancel immediately discards capture and provisional speech.

**Quick undo:** returning to 16 visible points or less within 500 ms of START immediately hides the mic and discards only this pull, even during startup or if the return is first reported at lift. It does not wait for recognition. A quick lift without that return still sends. A later return finishes a segment for [repeated dictation](VOICE_REPEAT.md).

## Draft and lifecycle safety

- Provisional text is separate from the saved original draft, selection and scroll state.
- Cancel or navigation restores the original only while the editor still contains our exact provisional text. Manual edits are never overwritten.
- Final recognition replaces provisional speech rather than appending it twice.
- Pull-to-talk sends only the final spoken text, never the typed draft. Disconnected results remain available for review.
- Failed or empty final recognition preserves available provisional speech as an unsent review draft.
- Generation, tab and capture-phase checks reject stale revisions. Cancellation also interrupts a pending network finalization.
- The PCM queue and latest-revision mailbox are bounded. Queue overflow fails closed rather than silently dropping speech.
- A retained sender gates stream EOF until capture stops successfully. Capture errors and cancellation raise the cancellation flag before releasing that guard, preventing an accidental successful commit.
- Audio and waveform history are ephemeral. This adds no audio/transcript logging or persistence.

## Native Wayland trackpad lifecycle

The desktop launcher's local GPUI backend must include commit `a535f3f` or later. Previously it emitted only scroll movement and ignored compositor axis-stop events, so a stationary speaking pause could be mistaken for release.

The backend now emits `Started` for the first finger delta and zero-delta `Ended` only after all active native axes stop. Pauses remain held. Mouse wheels retain legacy unphased behavior. Backend and application regressions cover pauses, diagonal stops, deep reversal and release-to-send at every depth.

## Validation boundaries

Offline tests cover draft ownership, aggregate corrections and retractions, cancellation, stale results, authoritative final replacement, waveform bounds, bounded PCM, final tail draining and commit ordering. Native simulator acceptance uses an isolated display and dedicated PipeWire monitor with synthetic speech, without touching the physical microphone or speakers. Current migration results are recorded after execution below.

No physical iOS gesture or device GPU frame-pacing claim is made. Source changes are not a TestFlight release.

## Migration acceptance, November 8, 2026

- The actual native simulator passed real Nari recognition, not a mocked transcription service. Synthetic speech reached `parec` through an isolated PipeWire monitor, appeared live beside the preserved typed draft, and finalized after continuous upward-then-downward movement. Deep release kept capture running, and Cancel stopped it without discarding the pre-gesture draft. The measured waveform was visible. Evidence is in the local scratch `voice-simulator/nari-*.png` files and acceptance task `387289567o`.
- All 90 mobile voice regressions passed against the launcher's local GPUI backend, hosted run `20261108-011514606-1192689`.
- The full iOS target check passed, run `20261108-011634186-1203765`, using the configured local Apple SDK fallback because the hosted sysroot does not support that target. This does not validate a physical iPhone microphone or provision its Nari credential.
- The unfiltered full workspace attempt reached 369 passing application tests, 11 ignored and one existing selection-overlay fixture failure: `selection_is_read_only_copyable_and_done_releases_focus`, asserting that its fixture exercises overlapping hit regions. Run `20261108-011714940-1223853`. No voice regression failed.
- Repeating the complete workspace with only that known fixture excluded passed 447 tests, with 14 ignored and one filtered out, hosted run `20261108-011940134-1242911`: `justrust test --workspace -- --test-threads=1 --skip selection_is_read_only_copyable_and_done_releases_focus`. This is not an unfiltered green suite.
- The old managed-cloud speech route was removed in cloud source commit `eec4834`, with 424 worker tests passing. Production was not redeployed and no secrets or billing settings were changed. The new simulator talks directly to Nari and does not depend on that route.

## Cloud relay follow-up, November 8, 2026

The preceding acceptance records describe the earlier direct-Nari implementation, not production acceptance of the cloud relay.

- Mobile cloud routing was committed as `92e2aa7`, using the account API origin and bearer. Shared transport support is `b0ae6557d`, with 15 focused hosted protocol tests passing, receipt `20261108-014208096-1406426`.
- All 93 mobile voice tests passed, hosted receipt `20261108-014252837-1410221`. The iOS target compiled using the configured Apple SDK fallback. No device microphone runtime claim is made.
- Full workspace validation passed **454 tests, 14 ignored, one known unrelated selection-overlay fixture excluded**, hosted receipt `20261108-014558842-1435211`. A duplicate composer/transcript connection-status selector exposed by this run was fixed in `8313cc1` before the successful run.
- Read-only production probe returned HTTP 404 for `/v1/voice/realtime`. Server secret-name inspection found no `NARI_API_KEY`. The Worker source deployment guard also reports missing existing production repairs and must not be bypassed. A dedicated server credential and safe production-source reconciliation are required before activation and live cloud acceptance.
- No personal desktop key was copied to the cloud, no provider credential was embedded on the phone, and no Worker deployment or replacement TestFlight is claimed for this follow-up. Build `1794130164` predates these cloud-client changes.
