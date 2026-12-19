# Agent instructions

## TestFlight after edits

Whenever you finish a round of edits to the iOS app, ship a TestFlight build
without waiting to be asked:

1. Commit your changes.
2. Build and sign: `scripts/ios-bundle.sh --testflight`
3. Write a short, public-safe summary of **user-visible changes only**. Upload
   the exact IPA you just built (App Store Connect key under `~/.appstoreconnect`):

   ```sh
   python3 scripts/asc_upload.py target/ios/JcodeMobile.ipa --discord-notes-file /path/to/notes.txt
   ```

   Honor an explicit opt-out with `--no-discord` **instead of** the notes flag.
   A plain upload still triggers a notice. Fix staging failures rather than
   dropping the flag.
4. Report the build number and commit. Check the [delivery receipt](docs/RELEASE_NOTES.md#diagnostics-and-recovery)
   and verify the Discord message for that build when available. Report the
   confirmed message ID, pending delivery or the explicit opt-out.

Do not post manually or distribute to Public Beta as part of this workflow.
The watcher announces internal availability without a join link.

Skip only if the change is docs-only or the build fails (then fix it first).

## Public changelog visuals

For each visible UI change in an externally available Public Beta, follow
[the visual review guide](docs/RELEASE_VISUALS.md). Compare the frozen public
sources with the same synthetic inputs, review the real Linux GPUI phone
previews, then check `python3 scripts/testflight_release.py --visuals BUILD`.
Do not label these as device screenshots. Keep nonvisual changes text-only.
Visual tooling and recipes are not iOS app edits. Never sign, upload, announce
or distribute a build just to update the gallery.
