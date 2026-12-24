# First PCM at the transcription input

This is a **paced Linux model**, not a microphone startup, device, first-word,
network or end-to-end benchmark. It excludes the gesture, permission, route,
audio session, actual hardware, consumer startup, recognition and transport.

From the Mobile root, supply two trusted local commits. Use a private
`JCODE_SCRATCH_DIR`, Python 3.11+, Git, tar, cached Cargo registry dependencies
and a signed-in hosted Linux JustRust client:

```sh
python3 scripts/bench-voice-pcm/run.py "$BEFORE" "$AFTER" --pairs 30
```

The runner archives `voice_capture.rs`, its modules, `perf.rs` and `Cargo.lock`
from each commit. Only the Linux test module is replaced, using the **same**
AudioToolbox stand-ins from `BEFORE` and `replay.rs` on both sides. Each release
test crate uses the same subset of locked registry dependencies.
No full app, sibling repository, phone, audio device, account or transcription
service participates in playback. The two binaries run **locally**, serially,
with alternating A/B and B/A order. Builds and process startup are untimed.

- Zero is the successful mocked `AudioQueueStart` return, with `IsRunning`
  immediately true. A separate thread feeds identical mono PCM16 at 16 kHz
  against absolute deadlines: two 80-sample callbacks, nine 160-sample
  callbacks, then 37 samples. Linux scheduling jitter is included.
- `callback` is the retained first input timestamp. `first` is the first
  **nonempty delivery** to an independent waiting Tokio receiver (400 slots).
  `full_800` and `full_1600` mean cumulative samples, not packet sizes. The
  same Rust callback, `Queue::record`, `PcmStream` and finish path must yield
  all 1,637 unique samples in order, matching WAV bytes, a short tail and EOF.
- `stalled` is a **separate** successful mock start where `IsRunning` stays
  false and there is no input. It ends at `Queue::start` returning `Ok(None)`
  after disposal, not a working fallback recorder. It uses the local/default
  selection where supported. Skip this case with `--no-stalled`.

Keep `trials.jsonl` and `summary.json` from the printed directory. Raw times
are nanoseconds, including the excluded warm-up pair 0. Summary values are
milliseconds: medians, nearest-rank p95 and median paired before-minus-after.
No timed trials are filtered. Compare the same endpoints on both sides.
