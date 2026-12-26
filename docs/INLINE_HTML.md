# Interactive HTML in Jcode Mobile

A preview is a document attached to a successful `inline_html` tool call. It
runs in a system web view, not in the agent, and is not a saved browser tab.
A list of apartments, for example, can stay in the transcript while you
open a tour in your regular browser. The tour site doesn't get Jcode actions.

## Using a card

- Live previews can load online resources as soon as they appear, including
  when you revisit a chat. No setup or reload is needed.
- **Open ↗** opens a full-screen copy. It reloads the HTML, not the
  selections made in the inline view. Links open outside the preview.
- Scripts can send data from the preview over the network. Only enter
  sensitive information or choose files if you trust the preview and its
  sources. The preview cannot read other files or your chat history.

## Authoring a preview

The tool input is still `{title, html}`, up to 256 KiB of UTF-8 HTML. No special
access field is needed. Keep local data and controls useful on older clients.
Use an ordinary absolute HTTP(S) link for a destination. A real tap, including
on a link with `target="_blank"`, goes to the system handler. The OS may route
an associated link to an installed app. `window.open(url)` uses the same
handoff and returns `null`, not a popup handle. Use `<input type="file">` to
ask the user to choose a file. This doesn't grant access to other files.

Plain HTML gets the app's light or dark ink theme, including in offline
snapshots. The preview bundles its fonts and artwork separately from your
HTML. Use `var(--jc-bg)` and `var(--jc-text)` to match the palette, or write
ordinary unlayered CSS to override the `jcode` layer without `!important`.
Tables get alternating rows. A labeled `<progress value="16" max="38">16</progress>`
uses the website's drawn bars. Add `data-winner` for a darker cross-hatch.
Refresh the three generated stylesheets from the website checkout with
`node tools/preview-theme.mjs --write ../jcode-mobile`.

```html
<a href="https://example.org/tour/42">Open tour</a>
<button id="share" hidden>Share</button>
<button id="ask" hidden>Draft a question</button>
<script>
  const api = window.jcode;
  if (api) {
    const share = document.querySelector('#share');
    const ask = document.querySelector('#ask');
    share.hidden = ask.hidden = false;
    share.onclick = () => api.share('https://example.org/tour/42');
    ask.onclick = () => api.sendPrompt('Compare apartment 42 with my shortlist.');
  }
</script>
```

Call a method directly during a trusted click or Enter/Space activation, not
a timer or after awaiting a request. One action per gesture. Each takes one
nonblank string of up to 4,096 UTF-8 bytes. A promise resolves to whether
the request was accepted, not whether a recipient received anything.

| `window.jcode` | Effect |
| --- | --- |
| `web` | `true` in live previews, `false` for offline snapshots. Not a connectivity check. |
| `openURL(url)` | Hand an HTTP(S) URL without credentials to the system. |
| `copyToClipboard(text)` | Write text. No clipboard reads. |
| `share(text)` | Present the system share sheet. The user picks a destination. |
| `sendPrompt(text)` | Start a separate editable draft. The user reviews and sends it. |

Drafts normalize Windows line endings to newlines and reject other control
characters except tabs and newlines, as well as bidirectional formatting
controls. A URL in the draft is literal text, not a command or deep link.

Live previews support HTTPS scripts, stylesheets, fonts, images, media,
fetch and secure WebSockets. The origin is opaque, so cross-origin rules
still apply. Don't send credentials, assume a logged-in browser session, or
use the preview as a proxy. Page redirects, child browsing contexts, local
paths, native code execution and arbitrary Jcode tool calls are not supported.

## Where the browser code belongs

- **Document component:** `src/app/inline_html/document.rs` builds the same
  wrapper for both platforms without GPUI. Untrusted HTML runs only inside
  the frame. The first injected script binds a private message port before
  author scripts run. The outer document validates actions, separate from
  numeric sizing hints. Rust supplies the same policy to the sandbox and
  native host based on whether the surface is live or a legacy snapshot.
- **Platform hosts:** WebKit on iOS and WebView on Android own rendering,
  lifecycle, native gesture checks, system browser handoff and pickers.
  Non-interactive snapshots stay offline and do not receive actions.
- **Jcode:** owns transcript identity, presentation and draft review. The
  bridge cannot submit prompts or run commands. Navigation to a real site
  belongs in a separate browser context, never a replacement document in
  the privileged wrapper.

Keep this component in the app while the interaction model is changing. If
Desktop adopts the same model, extract the document renderer, action contract
and conformance fixtures to a shared crate. Leave OS adapters in the clients.
A separate repository makes sense when another product needs the component
or it needs independent releases. A future agent-controlled browser can be a
browser provider. That is a separate decision from rendering tool results.

## Keeping previews aligned while scrolling

The transcript owns motion. Each paint sends the document frame and its
visible clip together. The browser keeps its full viewport as the clip changes.
On iOS the bridge applies geometry before the display-link callback returns.
GPUI presents Metal in the same Core Animation transaction as the UIKit
subviews, including the frame that removes the last one. WebView creation
can wait until after paint. On Android 14 and newer, the child window must
not animate its own moves on top of the transcript scroll.

For a device check, scroll slowly past a live card, reverse direction while
it is clipped, then flick it past both edges. The content should stay attached
to the header and neighboring text. Check a button and a horizontal slider,
then scroll inside an overflowing page. Host layout tests alone cannot see
a late native overlay.

## Verification

- `justrust test --locked -p jcode-mobile --lib inline_html` checks the real
  GPUI transcript with a recording native boundary.
- `python3 scripts/test_inline_html_webkit.py` exercises the generated wrapper
  using a private WebKitGTK display and local TLS server, not a phone.
- `android/inline-html-tests/build.sh --run emulator-PORT` exercises Android
  WebView in a separate test package on a disposable emulator.
- Both browser fixtures accept `JCODE_INLINE_HTML_RENDERER` pointing to a
  prebuilt `scripts/inline_html_document.rs` executable for the current sources.
  Otherwise they build this small standalone fixture with `rustc`.
- Run the host Swift tests in `ios-ext/Tests/InlineHTMLTests.swift` and build the
  JcodeBridge target against the iOS SDK. A device is required to verify real
  iOS system sheets, app switching and VoiceOver.
