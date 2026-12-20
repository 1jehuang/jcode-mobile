# Repeated pull-to-talk

One held finger can send several voice messages in a row:

1. Pull up from the input line at any scroll position. Recording starts when
   the input line has moved up 32 visible points.
2. Speak, then move back down until 16 points or less remain. After the first
   half second, that finishes the segment and sends it in the background.
   For a shorter message, lift instead of swiping back down.
3. Without lifting, pull back up to 32 points to record the next segment.
4. To end the gesture, lift. If a recording is still active, a lift at any
   depth finishes it once.

## How it works

- `voice_gesture.rs` emits `Reverse` when a recording crosses STOP, even on
  the final touch. A lift without crossing STOP emits `Finish`. The distinct
  START/STOP thresholds prevent jitter from triggering a new recording.
- `app/ios_feel.rs` uses actual finger positions rather than fling momentum.
  Returning within 500 ms of START discards just this recording, including
  a pending start. The mic disappears immediately. The rest of that touch is
  ignored, so lift and start a fresh swipe to retry. Older sends stay queued.
- `app/voice.rs`: an auto-send recording that finishes is moved into a
  `segments` queue (`queue_voice_segment`). The gesture and mic are free at
  once. Each segment finalizes on a background task and results are delivered
  strictly in spoken order (`voice_segment_done`), even if a later one finishes
  first. Failed segments keep their live preview in the draft for review.
- `voice_stream.rs`: `Recording::release_microphone` stops capture without
  closing the network session. A `MicGate` makes the next segment's startup wait
  (off the UI thread, at most 3 s) until the previous capture released the
  microphone, because iOS capture is exclusive.
- After a deliberate later reversal, pulling up again while startup is still
  pending reuses that capture. After a quick undo, a new iOS worker can wait
  up to one second for a stopping recorder to release the mic. This wait never
  blocks the UI and does not queue a recording behind a live owner.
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
- `voice_stream::tests::mic_gate_waits_for_release_and_opens_on_every_exit`
