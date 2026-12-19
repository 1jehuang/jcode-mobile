# Agent instructions

## TestFlight after edits

Whenever you finish a round of edits to the iOS app, ship a TestFlight build
without waiting to be asked:

1. Commit your changes.
2. Build and sign: `scripts/ios-bundle.sh --testflight`
3. Upload: `scripts/asc_upload.py` (App Store Connect API key under `~/.appstoreconnect`).
4. Report the build number and commit to the user.

Skip only if the change is docs-only or the build fails (then fix it first).

## Public changelog visuals

For each visible UI change in an externally available Public Beta, follow
[the visual review guide](docs/RELEASE_VISUALS.md). Compare the frozen public
sources with the same synthetic inputs, review the real Linux GPUI phone
previews, then check `python3 scripts/testflight_release.py --visuals BUILD`.
Do not label these as device screenshots. Keep nonvisual changes text-only.
Visual tooling and recipes are not iOS app edits. Never sign, upload, announce
or distribute a build just to update the gallery.
