# Frame Link: glasses companion core

This is an opt-in Rust client in [jcode-mobile-core](../crates/jcode-mobile-core/src/glasses.rs),
not a switch in the shipped app. The phone owns the normal Cloud connection,
account and subscription. Only a bounded view of one explicitly selected
Serverless chat crosses the link. No stock G2 protocol or installer is included.

## Try it without a device

From this checkout, run the unit tests or build the lab client:

```sh
justrust test -p jcode-mobile-core --lib glasses::
justrust build --release --locked -p jcode-mobile-core --example glasses_link
```

With Frame Kernel as a sibling checkout, run `../rust-kernel/scripts/run-frame-link.sh`.
See its `docs/FRAME-LINK.md` for prerequisites and the wire contract. The default
run uses synthetic SDK events, software BLE controllers and two QEMU guests.
It checks pixels and bidirectional messages at two negotiated MTUs. It does not
read an account or record audio. Building may use a hosted compiler.

The optional `--watch SESSION_ID` mode uses the **desktop preview's** saved
Jcode Mobile account to follow an existing Cloud session for up to 60 seconds.
It can wake a billable workspace. Future reply pages appear in the terminal and
on both virtual lenses. No prompt is sent, no new conversation is created and
there is no local fallback. Use non-sensitive test data. Synthetic inputs cannot
supply Cloud identity in this mode. Audio is disabled in watch mode.

## Connecting the core to a future phone transport

1. Require explicit user selection and authenticated encrypted BLE. Discover
   `SERVICE`, subscribe to `EVENTS`, then create a fresh `Glasses` for that
   connection, a new nonzero tag, the selected session and actual negotiated
   MTU. Leave voice off without separate consent. Do not pass the account to BLE.
2. Feed that Cloud connection's live `ConnectionOutput` to `observe`. Only a
   matching `RuntimeInfo` accepted by the [existing Cloud guard](CLOUD_RUNTIME.md)
   unlocks writes. Never trust fixture JSON, cached transcripts or BLE for identity.
3. Poll `poll_write` at a modest cadence with monotonic elapsed time, even when
   idle. Send each value to `CONTROL` with response. Call `write_complete` exactly
   once per result. While a write is pending, changes coalesce to the latest page.
4. Pass subscribed Events values to `notification` in order. A tap hides or
   restores the page. Swipes browse at most 32 recent pages. Tool and background
   events show generic status or a numeric percentage. A permission request says
   CHECK PHONE, never the command, and never authorizes anything. User text,
   reasoning and raw tool payloads are not mirrored. Assistant replies can still
   contain sensitive information.
5. For an orderly exit call `close` and finish the last write. Drop the client
   and any partial audio on lost BLE, unsubscribe, a notification error, a write
   failure, `closed()` or a tab/account change. Never reuse a client across
   connections or feed it old callbacks. A new client starts locked.

The lab validates synthetic push-to-talk framing only. A future native adapter
must provide Bluetooth lifecycle and permissions, hold-to-record affordances,
voice cancellation, and explicit review before sending. It must not infer speech
throughput from one successful packet or send audio to a recognizer by default.
