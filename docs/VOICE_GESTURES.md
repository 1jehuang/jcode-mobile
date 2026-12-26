# Pull to talk from the input line

Look for the microphone and **Pull up to talk** in the empty message field. Tap anywhere on the hint to type, or pull up and keep your finger down while you speak. Lift to send. The hint disappears when you type or start pulling.

Start on the **input line** at any scroll position. Pull up while reading an older reply to record without jumping to the bottom. A swipe that starts in the transcript scrolls it instead. The same recording thresholds apply throughout the chat.

A little sideways drift at the start of a finger pull is fine. Turn upward while still touching the screen. A gesture already claimed by the camera, drawer or a tab swipe won't start recording. Hold through **Starting…** (or **Wait…** at larger text sizes) until the first meter reading. For slow starts on iOS, [check the input and startup times](voice-dictation.md#check-a-slow-start).

## Example: replying to the latest message

At the newest message, drag upward from the input line:

- **START, 32 visible points:** request capture while your finger stays down. A shallower pull never records.
- **Changed your mind?** Return to 16 visible points or less within half a second of START. The mic disappears immediately without sending this recording, even if the return happens as you lift. Your draft, attachments and earlier queued messages stay in place. Lift before trying again.
- **Lift without returning to STOP:** finalize the recording and send the speech to the current chat. A deeper pull never keeps the mic on. Lifting before START does nothing.
- **STOP, 16 visible points:** returning here after the first half second finishes a segment. Pull past START again without lifting to record another segment.

Use the cancel control in the input line to discard. Start and finish have one-shot light haptics. A release after a completed segment never sends it twice.

In a serverless chat, release sends the final transcript without a second tap. If a reply is in progress, the message appears as **Queued** and sends when that turn finishes. Swipe left to take it back before it sends. Serverless accepts text only, so a pull with attachments stays in the draft with its media.

The chat and input line move together to reveal the mic and 24 bars driven by microphone levels. The bars fit the space you reveal, with peaks up to 64 points. The view follows your finger, then springs back on release. Reduce Motion removes the spring without changing how recording works.

## Live transcription

Recognized text appears in the input while recording through the shared `jcode-voice` Nari realtime WebSocket integration. Microphone PCM is streamed during capture, and stopping finalizes that stream rather than uploading the full recording to a batch API. There is no Groq fallback. The authenticated Jcode cloud relay keeps the Nari credential server-side. Pull-to-talk sends only the spoken result, never an unrelated typed draft. Disconnected results stay in the draft for review. Cancel and navigation restore owned provisional text without overwriting user edits. See [Live voice](LIVE_VOICE.md) and [Repeated pull-to-talk](VOICE_REPEAT.md) for details.

Nari authentication or stream failures stop dictation and show an actionable error instead of falling back to another provider. Native audio failures, empty results and stale callbacks never send messages. A finish during permission/startup is remembered and applied when startup completes.

## Linux desktop simulator

Try a drag halfway through a long chat. Measure upward travel from the resting input line at the bottom of the phone, not from the end of the transcript.

The same recognizer runs in the native desktop phone preview with mouse-to-touch emulation. With Wayland GPUI backend support it can also receive hardware touch, which is a separate device acceptance requirement. About 40 raw logical pixels beyond the bottom reaches START.

Capture requires `parec` and a PulseAudio-compatible service such as PipeWire PulseAudio. Linux requests 10 ms capture latency, records mono PCM16 at 16 kHz and meters real 50 ms windows. Audio is bounded to five minutes and 10 MiB. `PULSE_SOURCE` can direct only a test simulator process to a virtual source without changing the system default microphone.

Sign in to Jcode in the simulator or iPhone. Mobile sends the account bearer only to its configured HTTPS cloud API at `/voice/realtime`, using a secure WebSocket. The server owns the Nari credential, so no per-device Nari key is needed. The relay must be deployed and configured before this source path works. Jcode Desktop's separate direct Nari setup is unchanged. Relaunch after rebuilding to load source changes.

## Visual-only preview

```sh
JCODE_VOICE_DEMO=1 justrust run -p jcode-mobile
```

This scripted preview uses the production recognizer and renderer but initializes no account, microphone or service. Its empty-history waveform is static silence, not measured audio. It demonstrates a short reverse-to-finish recording and a deep release-to-send recording. It is not evidence of speech recognition or native device permission behavior.

## Regression tests

```sh
justrust check
justrust test --workspace voice -- --test-threads=1
```

Coverage includes START/STOP boundaries, immediate undo and retry, returns reported only on lift, repeated segments, deep reversal, shallow release, cancellation, startup races, stale completions, typed-draft safety, disconnected/empty results, input-line pulls while reading older messages, waveform bounds, GPUI wheel routing, momentum exclusion, smooth settling, frame-rate consistency and Reduce Motion.
