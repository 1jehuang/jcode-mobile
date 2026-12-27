# Agent instructions

**Ship a new TestFlight build after every Jcode Mobile app update.** This
includes small fixes, UI changes, and changes to defaults. Do not wait for a
separate request or batch finished updates into a future release. Follow the
[release checklist](#testflight-after-every-app-update) below.

## Match the surrounding UI

Before adding a control, find the closest existing interaction on that screen.
Reuse its component, material, typography and motion, not just its colors.
For brief chat feedback, prefer the shared glass pill over a new header row.
Compare the whole screen before, during and after the change. Check that
feedback does not shift the reader or block touches, including with larger
text, Reduce Motion and Reduce Transparency.

## TestFlight after every app update

For each completed update, build and upload a fresh iOS build. Coordinate
one upload per update if several agents are working on it:

1. Commit your changes.
2. Pick one tested commit on `main` and build and sign it:
   `scripts/ios-bundle.sh --testflight`. Upload it even if `main` has moved on.
   Later work goes in the next build, so do not freeze the checkout or wait
   for other sessions.
3. Every eligible Jcode iOS upload from #112 onward goes to the existing
   **Public Beta** group through the [managed review queue](docs/RELEASE_NOTES.md#automatic-public-beta-distribution).
   Treat the staged summary as public **What to Test** copy. If the user
   explicitly wants an internal-only build, place the separate external hold
   **before uploading**. `--no-discord` only affects announcements.
4. Write short, public-safe notes about **user-visible changes only**. For
   **every** item that can be shown, [review and bundle a comparison](docs/RELEASE_VISUALS.md#internal-testflight-announcements)
   against the prior signed build. Include each distinct state, not just one
   hero screenshot. Show the **whole app on a regular-size phone** in that
   state, never a cropped strip. Outline the change with `focus`. For performance changes, measure both versions under
   matched conditions and [add a performance graphic](docs/RELEASE_VISUALS.md#performance)
   even if the UI looks identical. Let the recipe generate the multiple and
   **Performance** section. If there is no comparable evidence, give a specific
   `text_only` reason and do not estimate a speedup. For **every** item with
   no comparison, also write a short public `no_visual` sentence (at most 72
   UTF-16 units) explaining why. Check the Discord preview. Never paste the
   reason into `text` or Apple’s What to Test. Use the current
   `discord_visuals.py` for both preview and `--reviewed`. Check the
   `public-discord-ui.txt` scope and all UI files for the same Discord post
   **before and after Public Beta promotion**. Upload the exact
   IPA you just built (App Store Connect key under `~/.appstoreconnect`):

   ```sh
   python3 scripts/asc_upload.py target/ios/JcodeMobile.ipa --discord-visuals-file /path/to/reviewed.json
   ```

   For text-only changes or pending visual review, keep the same item plan
   and use `--discord-notes-file /path/to/notes.txt` with just the ordered
   change text, one per line. The uploader adds the reasons for Discord.
   If review was pending, finish the comparisons
   and use `--prepare-visuals` for that same build and wording. Honor an explicit
   opt-out with `--no-discord` **instead of** either flag. A plain upload still
   triggers a notice. Fix staging failures rather than dropping the flag.
5. Report the build number and commit. Check the [delivery receipt](docs/RELEASE_NOTES.md#diagnostics-and-recovery)
   and verify the Discord message for that build when available. Report the
   confirmed message ID and comparison count, pending delivery or the explicit opt-out.

Do not post manually or race the external review queue with a second submission.
Report internal, queued, in review or externally available accurately. Confirm
the exact Apple build ID is in Public Beta **and** the external state is
`IN_BETA_TESTING` before reporting external access. The announcement watcher
updates the existing message with the join link only after confirmation.
Verify that reviewed UI images and playable clips survived that edit. If a
legacy post lacks them, [restage its reviewed files](docs/RELEASE_NOTES.md#public-discord-visuals)
without reposting, uploading another IPA or changing tester access.

Documentation-only edits are not app updates. If the build fails, fix it and
resume the checklist before marking the update complete.

## Public changelog visuals

For each visible UI change in an externally available Public Beta, follow
[the visual review guide](docs/RELEASE_VISUALS.md). Compare the frozen public
sources with the same synthetic inputs, review the real Linux GPUI phone
previews, then check `python3 scripts/testflight_release.py --visuals BUILD`.
Do not label these as device screenshots. For public performance comparisons
use fresh measurements of both public versions. Keep other nonvisual changes text-only.
Visual tooling and recipes are not iOS app edits. Never sign, upload, announce
or distribute a build just to update the gallery. Never put internal-only
captures or their source pins on the public website.
