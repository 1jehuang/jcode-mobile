# Default directory for new sessions

New Cloud sessions normally start in the server's home directory. Choose a
different destination for an individual session in the directory sheet.

## Choices saved in earlier versions

The app still honors a saved folder on its original workspace, and a saved
**Last on phone** preference still keeps a newer computer focus from taking
over. Settings no longer offers a folder editor or an opening tab picker.

Expand **Account & privacy** in Settings to see any saved choices. **Use defaults**
clears both the folder (including its workspace) and the opening tab preference.
Newer computer focus can then take precedence again. This does not switch the
current tab, discard a draft or reset other preferences. If neither choice was
saved, there is no reset button.

## What it applies to

The saved folder applies to new Cloud sessions without an explicit directory
on the matching workspace. It never overrides:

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

Older paths without `default_dir_execution` belong to the original cloud
machine. A true value identifies the on-demand workspace. `mobile_tab_only`
records the phone-only choice independently. Missing, corrupt or invalid
values fall back to the server default. Unknown fields are ignored, so later
preferences can be added to the same file. Signing out does not clear it.

## Tests

- `crates/jcode-mobile-core/src/prefs.rs`: persistence, normalization, corrupt
  and invalid files.
- `src/app/default_dir.rs`: routing precedence, legacy choices and failed saves.
- `src/app/tab_handoff_tests.rs`: foreground and cold-start focus routing.
- `src/app/simulator_keyboard_tests.rs`: touch reset with a draft on a narrow phone.
