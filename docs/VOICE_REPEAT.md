# Repeated pull-to-talk

One held finger can send several voice messages in a row:

1. Pull up from the input line at any scroll position. Recording starts when
   the input line has moved up 32 visible points.
2. Speak, then move back down until 16 points or less remain. After the first
   half second, that finishes the segment and sends it in the background.
   For a shorter message, lift instead of swiping back down.
3. Without lifting, pull back up to 32 points to record the next segment.
4. Repeat as often as you like. Lifting during a recording sends that segment
   exactly once, no matter how deeply you pulled.

## How it works

- `voice_gesture.rs` emits `Reverse` when a recording crosses STOP, even on
  the final touch. A lift without crossing STOP emits `Finish`. The distinct
  START/STOP thresholds prevent jitter from triggering a new recording.
- `app/ios_feel.rs` uses actual finger positions rather than fling momentum.
  Returning within 500 ms of START discards just this recording, including
  a pending start. The mic disappears immediately. The rest of that touch is
  ignored, so lift and start a fresh swipe to retry. Older sends stay queued.
- `app/voice.rs`: on release, `transcribe_voice` calls `Recording::request_stop`
  before moving an auto-send recording into the `segments` queue. The gesture
  is free immediately. Segments finalize in the background. `voice_segment_done`
  delivers results in spoken order, even if a later one finishes first. Failed
  segments keep their live preview in the draft for review.
- On iOS, the release signal marks the native worker as stopping in the same
  gesture turn. The next START goes straight to its own worker, even if the
  previous finalizer has not run. Only `MicSlot` controls exclusive capture:
  after a release or quick undo, the new worker can wait up to one second for
  teardown. Cancellation or interruption aborts the wait. If the owner is
  still recording, the new start fails rather than waiting or taking over.
- Blocking backends still start on the background executor and wait up to
  3 s on `MicGate` for `Recording::release_microphone`, not for transcription.
  On every backend, only a successful capture join commits the final audio.
- After a deliberate later reversal, pulling up again while startup is still
  pending reuses that capture instead of starting another worker.
- The cancel (×) button and navigation discard every queued segment too.

## Backend

Each segment is a separate realtime voice session. The relay limits were
raised from 3/min, 30/day to 12/min, 200/day (`workers/api/src/voice_realtime.js`).
Past that limit a segment fails with "Cloud voice is not ready" style errors.

## Tests

- `voice_controls_tests::quick_voice_reversal_discards_startup_and_recording_even_on_lift`
- `voice_controls_tests::quick_voice_reversal_keeps_a_previously_finished_message`
- `voice_motion_tests::voice_native_quick_return_dismisses_before_lift_and_next_pan_can_record`
- `voice_gesture::tests::reverse_stop_rearms_so_one_held_finger_records_repeatedly`
- `voice_gesture::tests::rearm_needs_start_again_and_hysteresis_ignores_jitter`
- `voice_controls_tests::one_held_finger_sends_each_pulled_message_in_order`
- `voice_controls_tests::cancel_discards_every_queued_voice_message`
- `voice_controls_tests::failed_queued_segment_keeps_its_live_preview_for_review`
- `voice_controls_tests::reverse_during_startup_then_pull_again_keeps_the_same_capture`
- `voice::tests::voice_release_signals_stop_before_the_segment_finalizer`
- `voice::tests::voice_start_dispatches_in_the_gesture_turn_only_for_native_handoff`
- `voice_stream::tests::mic_gate_waits_for_release_and_opens_on_every_exit`
