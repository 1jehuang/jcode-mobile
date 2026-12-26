# Private Firefox on iPhone

Seeing **Local** and your laptop's name in chat means you can send messages
through that computer. You do not need to reconnect chat. Private Firefox
uses a separate connection so your browser screen and typing stay out of chat.

If a link says **Set up Private Firefox** (or **No paired computer** on older
versions), set up the Linux helper first. Then open **Settings → Private
Firefox → Scan pairing code** on your iPhone. Never paste payment details,
passwords, a pairing code or a private screenshot into chat.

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

## Review a product from chat

The optional `/private-checkout` skill finds products on public store pages.
It does not use a commerce API or look inside your private session. Treat
each suggestion as untrusted, regardless of the text on the link.

1. Tap the review link. The native screen shows a store, public listing ID
   and suggested quantity, or just a hostname. No link can pair a phone,
   change your computer, import a checkout URL, fill a form or pay a store.
2. Check the address and tap **Take Control**. After authentication, choose
   **Open listing in Firefox**, **Open Blank Window** or **Decline**.
   The updated computer constructs the URL from a US Home Depot, Amazon,
   Walmart or Target ID. Home Depot opens an item search. Other stores can
   be suggested by hostname only, e.g. `jcode-private://review/shop.example`.
   **Older computer (no identity)** is for blank or hostname sessions only.
3. Check the final address, seller, variant, quantity and existing cart in
   Firefox. Add the item yourself. Use the site's checkout and your own
   vault. Confirm shipping, total and payment method, then submit yourself.
   The merchant and its payment provider handle the payment, not Jcode.
   The agent receives no private screen, filled values or receipt.

## Return to the same chat

1. Start from a regular site or product link in chat. On the suggested HTTPS
   host, tap **Return to agent**. The option is not available for a blank
   window, Settings, the offline test store or a different site. A redirect
   may require returning to the original site first.
2. Check the exact outgoing text. **Send and return** sends only that normal
   chat message. It names the public suggestion, not the URL now open in
   Firefox. **Back to Firefox** cancels the review. **Done** disconnects
   without sending. The app never sends a screenshot, credentials, cookies,
   private URL, purchase status or form data to the agent.
3. The agent can continue its public task and suggest a step. Your private
   window keeps running on the same paired computer, hidden and no longer
   streaming to your phone. Tap the original link or **Resume Private Firefox**
   and authenticate again. For a suggested scroll, choose **Review step**,
   inspect the live page and confirm the direction, or resume manually.
   A changed page, an unsupported computer or missing page-focus evidence
   makes the step unavailable. The focus check uses an existing enabled menu
   or fill capability as a signal, never as permission to fill.

There is one live private tab at a time. Only the same chat, login and route
can resume it. Leaving the chat, switching accounts, backgrounding, capture,
or expiry ends the handoff. It still expires after 2 minutes without browser
input or 15 minutes total. The phone never automatically resends a return if
the chat is busy, disconnected, or has received another request. Check the
conversation. Reopen the link to try again only if needed. The private profile
may retain sign-ins even after the window closes.

The three exact links are `jcode-private://step/resume`,
`jcode-private://step/down` and `jcode-private://step/up`. They have no
arguments, click coordinates or identifiers. They cannot submit a form,
open a vault, read the page, launch a new browser, or approve a purchase.

## Use an extension

Install and unlock your chosen trusted Firefox extension in the **separate**
profile. Use its own picker to choose an item and review the result. This
does not require a shortcut. Some extensions need a separate unlock app,
a subscription or an input method not available
in the private window. Try a test account and dummy data first.

**Vault** requests Ctrl+Shift+U on a focused HTTPS page. Enable it only if
that opens the vault menu without filling anything. If it conflicts, tap
the extension icon in Firefox instead.

**Quick Fill** has independent last-used identity (Ctrl+Shift+8) and card
(Ctrl+Shift+7) commands. Each requires its own enabled HTTPS hostname,
extension binding and fresh biometric approval. See **Shortcut Setup** on
the paired Settings screen. If a vault lacks a matching command, or a key
conflicts, use its picker instead. On the approved site, close popups and
tap outside text fields to focus the page. Approval to fill is not approval
to place an order.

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

For a test installation only, `--sandbox-checkout` on the Linux helper
enables the `jcode-private://item/v1/sandbox/flat-stone-34-white/1` test link.
It opens a **Simulation only** review for one fixed $64.31 USD test order,
not a real product or card. A separate approval binds the exact test terms.
Try canceling, then approving once, then revisiting to verify a status
instead of a second order. No payment, network merchant or live vault is
involved. The offline demo is disabled by default.

Offline Rust tests cover GPUI Settings, recording refusal, preserved drafts,
review and step taps, the exact message shown in Swift, duplicate and stale
returns, cancellation, changed routes and no computer-to-Cloud transfer.
On a paired test phone, check that **Done** sends nothing, return once,
then tap the original link and verify the same test page after a new unlock.
Repeat with a changed tab and backgrounded app to confirm revocation. Use
dummy details only, never a production account. From `ios-ext` on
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
- Verify item review, decline, open blank and open listing separately.
  Try identity-only, card-only and both. Verify that a changed screen or
  another command's approval cannot authorize either fill.
- Test large text, screen rotation, keyboard focus, local drafts and zoom.
  Switch apps, lock the phone, lose the network and let a held gesture time
  out. Check the private screen is shielded and no action repeats. Verify no
  synthetic input, pixels or pairing data appear in chat or logs.
