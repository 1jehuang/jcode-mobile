# Agent instructions

## TestFlight after edits

Whenever you finish a round of edits to the iOS app, ship a TestFlight build
without waiting to be asked:

1. Commit your changes.
2. Build and sign: `scripts/ios-bundle.sh --testflight`
3. Upload: `scripts/asc_upload.py` (App Store Connect API key under `~/.appstoreconnect`).
4. Report the build number and commit to the user.

Skip only if the change is docs-only or the build fails (then fix it first).
