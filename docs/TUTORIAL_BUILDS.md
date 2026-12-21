# Tutorial build provenance

Tutorials show the shared Rust app in a **Linux GPUI phone preview**, not an
iPhone recording or an execution of the signed IPA. The [public release
record](TESTFLIGHT.md) for build `1796813801` identifies the shipped Mobile
source and signed IPA digest. The [tutorial pin](../scripts/release_visuals/tutorial_build.py)
keeps its sibling voice checkout (`0f1c1cf`) separate from the Git SDK
(`5e60d7d`). Do not substitute the [comparison gallery](RELEASE_VISUALS.md)
build, which uses different sibling and lock inputs and a debug profile.

`prepare` checks the local `availability.json` and the SHA-256 of
`JcodeMobile.ipa` against that public build, even on cache hits. Only frozen
Git sources go to `justrust build --remote --locked --release --bin jcode-mobile`.
The committed lock must match before and after the build. Neither the app
checkout nor the signed archive is modified.

Keep the executable and receipt together in a trusted private directory
outside the checkout. `verified` checks the current public record, all source
pins and the executable hash without opening the private release archive.
If any check fails, prepare a fresh directory and review the new recordings.
Only the public proof returned by `verified` belongs in clip metadata. Never
copy private receipts, archive contents, paths or build logs to the website.
