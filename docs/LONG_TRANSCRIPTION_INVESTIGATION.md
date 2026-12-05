# Long dictation investigation, December 5, 2026

## Finding and evidence

There is a reproducible client/server duration-contract mismatch. This identifies a deterministic failure path for long recordings, **not a recovered log of the reported phone incident**.

- Backend `/home/ec2-user/solosystems-backend/workers/api/src/voice_realtime.js:5-7`: `VOICE_LIMITS` sets `audioBytes: 60 * 32_000` and `durationMs: 120_000`. Mono 16 kHz PCM16 consumes 32,000 bytes per second. The audio cap is therefore 1,920,000 bytes, exactly 60 seconds, including silence. Base64 is decoded before charging this budget.
- Same file, lines 90-95: append increments decoded audio bytes, and exceeding the budget closes the relay before forwarding the excess. Lines 35-49 send the fixed error code `VOICE_SESSION_LIMIT` with message `audio budget`, then close both sockets. Line 111 independently closes after 120 seconds of wall time.
- The deployed diagnostics baseline recorded in backend commit `c7c34ed` contains the same voice limits. This investigation did not inspect the currently running Worker version or change production.
- Before this patch, mobile `src/app/voice.rs:599-602` waited five minutes before automatic stop. Native iOS `src/voice_capture.rs:758,987`, Android line 508, and Linux line 1036 also allowed 300 seconds. Mobile opens one relay session for a recording, without rotation or chunking (`src/voice_stream.rs:49-66`). It therefore sends the 60-second-breaking append well before its own normal stop.
- Shared `/home/ec2-user/.jcode/scratch/ij/jcode/crates/jcode-voice/src/nari.rs:551-557` maps unrecognized provider error codes, including `VOICE_SESSION_LIMIT`, to `VoiceError::NariRejected`. Mobile `src/voice_stream.rs:199-200` describes that as cloud voice not being ready. A duration failure thus appears to be a readiness issue. This needs a distinct error variant in the shared crate to fix accurately, not a blanket rewording of every rejection in mobile.
- The release pin `/home/ec2-user/.local/share/jcode-mobile-build/src/jcode-f54fe43/crates/jcode-voice/src/nari.rs` is byte-identical to the inspected shared transport file. Shared `lib.rs:46-49` permits 300 seconds / 10 MiB, with a 256 KiB response ceiling. Neither that larger duration ceiling nor UI transcript rendering fixes the smaller relay budget.
- Offline backend regressions `audio byte budget counts decoded PCM and closes before forwarding excess` and `session wall timer closes both legs` both passed against the existing checkout. No audio or synthetic diagnostic uploads were sent through production.

Other relay bounds are 128 KiB per message, 2,400 messages per direction, 4 MiB wire bytes per direction, and starts of 12/minute and 200/day. Fifty-millisecond mobile PCM frames do not individually approach the message cap. `src/voice_demo.rs` initializes no capture or network. The legacy backend batch route `workers/api/src/voice.js:3-4,169` has a 10 MiB file cap and a 30-second upstream timeout, but mobile's current realtime path does not use it. This investigation does not claim to rule out a separate provider/transcript error or an earlier limit for a particular device.

## Diagnostics checked and limitations

- `~/.local/share/jcode-mobile/diagnostics-queue.json` contains `{"owner":null,"batches":[]}`. No queued phone incident was recoverable here.
- Existing `~/.jcode/logs/jcode-2026-*.log` files were searched for Nari, transcription failures, and voice errors/limits. No relevant transcription failure line was found. Model-list entries containing transcription model names are not voice failure evidence.
- `docs/DIAGNOSTICS.md`, `scripts/crash_fetch.py`, and the backend diagnostic implementation were inspected. The current backend working branch lacks `MOBILE_DIAGNOSTICS.md`, but it is available through `git show c7c34ed:workers/api/MOBILE_DIAGNOSTICS.md`.
- That contract exposes read-only `GET /internal/ops/mobile-diagnostics?account_id=...`, requires `X-Ops-Token` from `OPS_INTERNAL_TOKEN`, and retains batches for 14 days. No available operator token was found. Current mobile diagnostic label allowlists have no voice-specific events, so those batches are not raw transcription logs.
- A read-only Wrangler D1 table-inventory query was attempted, with compatible Node 22 and the existing local Cloudflare credential. It failed with `Invalid access token [code: 9109]`. No diagnostic payloads or production crash reports were retrieved. No secrets were printed.
- No backend deployment, secret change, database mutation, test audio request, or diagnostics upload was performed.

Still unknown: the reported recording's build, duration, timestamps, provider response, actual deployed relay version, and whether the report also describes an independent recognition-quality issue. Device logs or an authorized read-only incident trace are needed to tie that report to this deterministic failure path.

## Mobile mitigation and scope

Live capture now stops at 55 seconds, leaving five seconds of audio-budget headroom for native stop latency and queued tails. The UI finalization timer and each native capture worker use the same policy. AVAudioRecorder also receives that duration directly. Non-streaming local capture keeps its 300-second ceiling. Existing stop/commit ordering and provisional-draft error handling are unchanged.

This is a bounded-recording mitigation, not support for arbitrarily long dictation, not a mathematical bound on arbitrary scheduling stalls, and not a fix for a recognition-quality issue. Native/device runtime acceptance is still required. Uninterrupted recordings longer than a minute require a coordinator decision on backend policy (including audio, wall, wire, and message budgets) or lossless multi-session segmentation. The shared crate also needs explicit relay-limit error classification. Neither external repository was edited.

## Validation

- `PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH justrust test --lib -- voice_capture`: 22 passed, 0 failed, hosted receipt `20261205-062629373-92082`. Includes new `live_capture_leaves_pcm_tail_room_below_cloud_relay_budget`, exercising 55 seconds of PCM plus a stop tail in irregular native-sized reads, final partial-frame flushing, exact byte preservation, and the offline five-minute ceiling.
- Offline backend: `PATH=$HOME/.local/node22/bin:$PATH node --test --test-name-pattern='audio byte budget|session deadline|wall' test/voice-realtime.test.mjs`: 2 passed, 0 failed.
- Streaming regressions: `PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH justrust test --lib -- voice_stream`: 8 passed, 0 failed, hosted receipt `20261205-062655404-93426`.
- Broader voice regressions: `PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH justrust test --lib -- voice --skip cancel_dictation`: 102 passed, 0 failed, hosted receipt `20261205-062748380-99805`. The reported pre-existing cancel-dictation failure was explicitly excluded.
- `justrust check --lib --target aarch64-apple-ios` was attempted but blocked before compilation: `forced remote target is not supported by the hosted sysroot`. No iOS compile or physical-device microphone acceptance is claimed.
