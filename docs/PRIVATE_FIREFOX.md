# Private Firefox on iPhone

Use **Settings → Private Firefox** to pair a computer and control an isolated
Firefox window from your iPhone. A normal chat is not a private form. Do not
paste payment details, passwords, a pairing code or a screenshot into chat.

## Pair and take control

1. Have a trusted administrator follow `tools/private-firefox/README.md`
   in the matching Jcode source tree. The Linux helper needs a dedicated
   unprivileged account, not the account running the agent. Keep both
   devices on a trusted LAN or private VPN.
   Never give an agent administrator access, access to that account, or
   control of the pairing terminal.
2. On the computer, generate the one-time QR in a trusted terminal with
   the service stopped. On the phone choose **Scan pairing code**. Compare
   the entire address and port on both devices, then **Pair Computer** with
   Face ID or Touch ID. Never pair from a code supplied in a conversation.
3. Start the computer service after it confirms pairing. Choose
   **Take Control** and authenticate again. The phone connects directly to the
   pinned computer, not through the Jcode server. A new private Firefox
   process starts. Your agent's tab and its cookies are not imported.
4. Use taps and swipes to click and scroll. Pinch to zoom in and pan locally.
   The arrow controls scroll Firefox while zoomed in. **Keys → URL** focuses
   the address bar. **Type** builds a masked local draft of at most 128
   printable ASCII characters. **Insert** types it into the focused control.
   Check focus before inserting. **Enter** can submit a form.
5. Tap **Done** to close. The host closes Firefox when it detects a
   disconnect. Sessions also expire after 2 minutes idle or 15 minutes total.
   Extension sessions and sign-ins may persist in the isolated profile.
   No browser view, keystroke or fill result is returned to the agent.

A chat can offer a review link, such as
`[Review checkout.example](jcode-private://review/checkout.example)`.
Treat the suggestion as untrusted even if the link label looks familiar.
Only a validated hostname is passed to the native screen. Rendering a link
does nothing. Tapping it cannot pair, choose an endpoint, sign in, fill or
submit. You can decline. After authenticating, check the full address and
choose the suggested HTTPS root or **Open Blank Window**. A merchant's
checkout path or a sign-in token cannot be carried by a chat link.

## Use an extension

Install and unlock your chosen trusted Firefox extension in the **separate**
profile. Use its own picker to choose an item and review the result. This
does not require a shortcut. Some extensions need a separate unlock app,
a subscription or an input method not available
in the private window. Try a test account and dummy data first.

**Vault** requests Ctrl+Shift+U on a focused HTTPS page. Enable it only if
that opens the vault menu without filling anything. If it conflicts, tap
the extension icon in Firefox instead.

**Quick Fill last card** requests a separate shortcut on an exact site enabled by the trusted
administrator. A new biometric approval is required. The administrator must
enable the matching option and you must bind the correct extension command.
See **Shortcut Setup** on the paired Settings screen. Bitwarden's last-used
card command is one example. Do not use this option for a vault that lacks
a matching command. On the approved site, close popups and tap outside
text fields to focus the page. If a shortcut is unavailable, use the extension manually.

Check the full site, the frame you are using and the card yourself. A tab
hostname is not proof of a specific field or embedded frame. Sites can read
values as soon as they are filled. The phone cannot verify what an extension
or site did with a shortcut. There is no automatic submission. If a request
is interrupted, check with the site before repeating it.

## Privacy and recovery

- The app shields the browser when focus is lost and ends the session on
  background or detected capture. A screenshot notification comes **after**
  capture and cannot erase a saved image. Do not take screenshots or mirror
  the screen while handling private information.
- Reconnecting never resends an action. Changed frames can invalidate a
  pending action. Check the current page before explicitly trying again.
- If pairing is unavailable, unlock the device and check the local network,
  camera, passcode and biometric permissions. An unreadable Keychain is not
  an empty pairing. Existing records are not replaced automatically.
- **Remove Pairing** forgets the key on this phone. To revoke a lost phone,
  stop the computer service and unpair on the computer. This does not clear
  the browser profile. Lock or sign out of the vault separately.

## Acceptance checks

Offline Rust tests cover GPUI Settings, recording refusal, preserved drafts,
review-link taps and rejection of unsafe destinations. From `ios-ext` on
Linux, the following Swift tests use test-only adapters, no credentials:

```bash
mkdir -p .build
swiftc -swift-version 6 -warnings-as-errors \
  Sources/JcodeBridge/PrivateFirefox{Wire,Controls}.swift \
  Tests/PrivateFirefoxViewTests.swift -o .build/private-view-tests
.build/private-view-tests
swiftc -swift-version 6 -warnings-as-errors \
  Sources/JcodeBridge/PrivateFirefox{Wire,Client}.swift \
  Tests/PrivateFirefoxWireTests.swift -o .build/private-wire-tests
.build/private-wire-tests
```

On a physical iPhone, with a dedicated test host and dummy data only:

- Confirm a chat suggestion cannot open enrollment. Deny camera, networking
  and authentication individually. Check QR expiry, mismatched addresses,
  duplicate enrollment, a changed certificate and revocation on both ends.
- Pair, cancel and reconnect. Check that a fresh biometric prompt is shown
  for control, setup and each fill. Never reuse a canceled or late approval.
- Test a blank tab, an unapproved site, a certificate warning, a changed
  form during approval and an allowed test host. Check the correct shortcut
  row receives the assignment. Check a picker independently of Quick Fill.
- Test large text, screen rotation, keyboard focus, local drafts and zoom.
  Switch apps, lock the phone, lose the network and let a held gesture time
  out. Check the private screen is shielded and no action repeats. Verify no
  synthetic input, pixels or pairing data appear in chat or logs.
