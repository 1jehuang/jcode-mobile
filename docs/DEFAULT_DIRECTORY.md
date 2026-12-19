# Default directory for new sessions

New sessions started from mobile can open in a chosen cloud directory instead
of the cloud machine's home directory.

## Setting it

On a phone, swipe right from the leftmost 10% of the chat to open the sessions
drawer. Tap the account row at the bottom, then find **New sessions start in**
in Settings:

- Type an absolute path (`/home/you/project`) and tap **Save** or the
  keyboard's Done key.
- **Use current** saves the current session's directory. It appears only when
  that differs from the saved default.
- **Reset** clears the default, so new sessions start in the server default
  (the cloud machine's home) again.

Relative paths such as `src/app` and `~/project` are rejected. The server
uses the path literally and does not expand `~`.

## What it applies to

The default applies to new Cloud sessions without an explicit directory. For
example, pull left past the last tab in a phone row and release when the **+**
fills in, or choose **Settings → New session**. The same default applies to
new Cloud sessions started by deep links or voice. It never overrides:

- a directory picked in the composer's directory sheet or the drawer,
- an explicit repo or home directory, including a long-press shortcut or a
  [session map insertion](../README.md#exploring-the-session-map),
- the destination of a session started on a linked computer,
- a resumed session (it keeps its original directory),
- a forked session (it inherits the source session's directory).

## Storage

`<platform data dir>/jcode-mobile/prefs.json`, beside `account.json`:

```json
{ "default_dir": "/home/jeremy/jcode-mobile" }
```

It is not secret, so it stays out of the Keychain. Missing, corrupt or invalid
values fall back to the server default. Unknown fields are ignored, so later
preferences can be added to the same file. Signing out does not clear it.

## Tests

- `crates/jcode-mobile-core/src/prefs.rs`: persistence, normalization, corrupt
  and invalid files.
- `src/app/default_dir.rs`: precedence (explicit, resume, fork, default),
  invalid input, and real taps on Use current, Reset and Save in Settings.
