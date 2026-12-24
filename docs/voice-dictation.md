# Voice dictation

Mobile dictation streams native microphone audio through the signed-in account's
Jcode cloud relay. It shares `jcode-voice::NariSession` with desktop. There is no
phone provider key, direct-provider fallback, batch preview, or final WAV upload.
The server owns the Nari credential. See `LIVE_VOICE.md` for protocol and rollout
history, and [Voice gestures](VOICE_GESTURES.md) for how to record and send.

## Draft and lifecycle safety

Live recognition revises provisional text beside the original typed draft.
On iOS 26 or later an installed English dictation model can preview words from
the same microphone stream while the relay connects. No model is downloaded.
Only the authoritative relay result can be sent automatically, without the typed
draft or provisional words. Cancel, navigation, Settings, sign-out, backgrounding
and audio interruption stop capture or invalidate stale results. Restoring a
preview never overwrites manual edits.
Errors preserve available speech as an unsent review draft.

Native capture supplies bounded mono PCM16 at 16 kHz, with a five-minute local
safety ceiling. The cloud pilot has stricter duration and start limits documented
in `LIVE_VOICE.md`. iOS normally passes microphone samples directly from Audio
Queue to the worker. If that route cannot start, the recorder fallback reads
a private temporary WAV and attempts to remove it on stop, cancellation or failure.
Linux preview streams `parec` output through a PulseAudio-compatible server.
Audio, waveform history, provider credentials and raw provider responses are not
logged by the dictation implementation.

## First input and repeat recordings on iOS

**Dictation defaults to your phone or a wired microphone.** It skips the
Bluetooth microphone handoff, even if headphones are connected. To use
AirPods for input, tap **Settings → Bluetooth mic: Off** to allow **Auto**.
Earlier versions did not save Auto, so select it again after upgrading if you
want headset input. Your choice is now remembered.

**The 5 ms in Public Beta #118 was not the time to open the microphone.**
The [test](TESTFLIGHT.md#build-1798070236-dictation-startup-and-airpods-december-24-2026-utc)
started with a ready recorder and supplied its first simulated audio 5 ms
later. The meter updated immediately. If setup takes 1,995 ms, the same test
still reports 5 ms even though it took 2,000 ms from the recording request.
Those are example delays, not measurements of your phone.

Pull up and hold. **Starting…** (**Wait…** with larger text) disappears
when the first meter reading arrives. Quiet input counts. You don't need to
wait for words to appear. If you don't see the microphone at all, start the
pull on the message field, not in the transcript.

### Check a slow start

1. After granting permission, dictate a short phrase. Open **Settings** and
   find **Last dictation** under **Bluetooth mic**. The reading stays in
   memory, contains no audio or speech, and clears when you sign out.
2. Check **Swipe to start** separately. The other times run from crossing
   the recording threshold. **First audio** tells you when the app received
   audio, not when it recognized speech. Compare it with **Mic ready**,
   **meter** and **live words**. A late first word alone isn't a slow mic.
3. Note the input and **Longest mic step**. If you're using a Bluetooth
   headset, leave it connected. Compare a few starts with **Bluetooth mic**
   set to **Off** and **Auto** under the same conditions. Keep first use
   and immediate repeats separate. Check whether the reported input changed
   and restore your preferred setting afterwards.

Only the most recent reading is shown. To report the issue, the input type,
step and times are enough. Don't share audio, transcripts or raw device logs.

| What you see | What it tells you |
| --- | --- |
| **Swipe to start** is long, **First audio** is short | Most of the wait happened before the recording request. The swipe timer begins with the first eligible movement, not touch-down. |
| **First audio** is late and **iOS activation** or **Starting input** dominates | The wait is in audio setup, before transcription. If it consistently shrinks when the input changes from Bluetooth to built-in, the route is a likely contributor. |
| **Recorder fallback** is the longest step | The preferred input path did not start normally. The fallback times the first readable file sample, so the meter can appear earlier. |
| **First audio** and **meter** are early, **live words** are late | Input reached the app. Check when you began speaking and when recognition produced text, rather than assuming the mic opened late. |

### Capture behavior

The first level wakes the composer directly. If audio arrived before the
composer subscribed, the initial poll reads the stored level. Subsequent
levels use the normal meter timer. Live transcription gets the first direct
audio packet immediately, then the rest of the first 50 ms window. The
following windows are unchanged. The iOS audio session is not activated
until you start dictating.

On release, the recording worker flushes, stops and disposes of the input
queue, then deactivates the audio session. A new recording can take the mic
while the old worker processes its private, already copied samples. Those
samples must still pass validation before the first message can be sent.
The app does not keep an idle microphone open to make the next pull faster.
If the first recording is still **starting** when you lift, wait for it to
finish starting before making another pull. A separate swipe during that
interval is not saved for later.

## TLS certificate trust

The shared voice transport uses an explicit Rustls connector with the bundled
Mozilla/WebPKI root set. Certificate chains, validity and hostnames are still
verified. It does not disable TLS verification or accept arbitrary certificates.
The explicit connector also avoids changing backend behavior through Cargo
feature unification.

This corrects the November 8, 2026 iPhone error **Unable to reach the voice
transcription service**: the previous `rustls-native-certs` dependency selected
Unix/OpenSSL certificate-file discovery on iOS, which has no such system CA
bundle. The cloud relay itself was reachable.

A credential-free production probe reproduced the old failure with an empty
system trust store (`SSL_CERT_FILE=/dev/null`, `SSL_CERT_DIR` pointing to an empty
directory). Under those same conditions the corrected connector completed TLS
and reached the relay's expected HTTP 401 for an intentionally invalid bearer.
The probe used no microphone, valid credential, audio or billable transcription.
This validates public-certificate transport, not a physical iPhone recording.

## Automated validation

- `justrust test --workspace voice -- --test-threads=1` exercises mobile voice,
  draft ownership, capture limits, streaming finalization and cancellation.
  Automated tests do not open the physical microphone.
- In the shared jcode repository, focused `jcode-voice` tests verify the bundled
  root set, explicit Rustls connector, relay authentication and streaming protocol.
- With the Apple SDK/compiler environment from `scripts/ios-bundle.sh`,
  `justrust check --target aarch64-apple-ios` validates native APIs.
- `justrust build --target aarch64-apple-ios --release --target-dir target`
  also validates native linking. The binary must link AVFoundation and AudioToolbox.
  Check the bridge's `jcode_voice_preview_*` exports and weak Speech imports
  in the packaged IPA, not just the Rust executable.
- The bundle must include `NSMicrophoneUsageDescription`, generated by
  `scripts/ios-bundle.sh`. A TestFlight update is needed for native code fixes.

## Physical iPhone acceptance checklist

1. Install the corrected TestFlight build and sign in with a voice-enabled Jcode
   account. While reading an earlier message, pull up from the input line. Check
   that recording starts without jumping to the bottom. Confirm the permission
   prompt and orange microphone indicator. Denial must preserve the draft.
2. Record a short phrase. Time the first waveform response, the first visible
   words and the delay from release to send separately. Compare a cold start
   with a second phrase, and try both with and without installed English dictation.
   Confirm the first and last words are intact, the final text is sent once and
   the typed draft is unchanged. See `VOICE_GESTURES.md` for send behavior.
3. Pull farther and pause while holding. Confirm the mic stays on through the
   pause. Lift to send the segment once, even on a deep pull. Check that the
   microphone indicator turns off after finalization.
4. Start again and tap **×** to cancel dictation. Repeat while switching or
   closing tabs, opening Settings and signing out. No canceled speech should be
   sent.
5. Background the app or cause an audio interruption while recording. Confirm
   capture stops and the interrupted recording is not committed as successful.
6. Start again immediately after cancel. A temporary busy error is acceptable
   while cleanup finishes, but simultaneous capture sessions must never occur.
7. Confirm network/service errors preserve the draft and allow retry. Test both
   Wi-Fi and cellular to exercise the native certificate path on actual hardware.
8. Compare the phone mic, a wired mic and connected AirPods. With AirPods
   selected, put the phone out of speaking range and verify the first word of
   a short phrase. Try a second pull immediately, then play and close a video
   and try again. Disconnect the headset between pulls and check the phone mic
   still works. A shallow pull must not open the mic or interrupt other audio.
   Compare [startup timings](LIVE_VOICE.md#checking-latency) on the same route.
   Repeat the [Auto and Off comparison](#check-a-slow-start). Verify the setting
   survives restart, and that the timing does not.

Native compilation, rootless TLS probes and automated gesture tests do not
substitute for this physical-device acceptance checklist.
