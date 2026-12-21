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

## Record the /mobile tutorials

Use Linux with Python 3.11+, Pillow (WebP and XCB), Gdk 3 via PyGObject,
Bubblewrap, Xvfb, xdotool, Mesa lavapipe and ffmpeg/ffprobe with libx264.
The isolated recorder uses /usr/bin/python3, so install the Python packages
there too. Allow several GiB of local scratch space, separate from both the
website and the private artifacts. Run from jcode-mobile:

```sh
tour=scripts/release_visuals/tutorials.py
python3 "$tour" --validate
python3 -m unittest discover -s scripts/release_visuals

# Only preparation reads the signed inputs. Use the original private archive.
python3 "$tour" --prepare --release-dir "$SIGNED_RELEASE" --jcode ../jcode \
  --artifacts "$PREVIEW_BINS"

# Record into a fresh review folder. Add --scene switch for one lesson.
python3 "$tour" --artifacts "$PREVIEW_BINS" --output "$REVIEW/mobile-media"
python3 "$tour" --artifacts "$PREVIEW_BINS" --output "$REVIEW/mobile-media" --check
```

The [scene table](../scripts/release_visuals/tutorial_scenes.py) uses 390 × 844
points, 3× native GPUI rendering and 30 input samples per second. Both the
light and dark modes are the app's own. Git uses the shipped demo state. The
voice meter receives the Discord PCM fixture at 50 ms intervals without a mic
or transcription. The [trail project](../scripts/release_visuals/tutorial_project.py)
serves synthetic sessions and results over isolated loopback and accepts one
exact follow-up. No real tests run in that sample conversation. Photo Library
uses the preview's injected attachment rather than an iOS system picker.
Git and voice show fixed detail crops. The other films show the full screen.

Each lesson launches twice using the same private display setup and touch
recorder as Discord. The recorder rejects stalls, blank screens, missed
required session transitions and a static gesture target **before** drawing
any finger mark. Inputs, not pixels, are interpolated. The existing video
helper compares all frame samples in both directions with up to two frames
of paint jitter. It decodes and checks the single silent H.264 stream at
native resolution and cadence, then compares each downsampled frame against
the marked take. A clean, lossless WebP comes from the selected unmarked
frame. Rendering uses CRF 14, faststart and no B-frames. Checks do not repair
or replace anything. Rendering is reproducible by replay tolerance, not by
requiring independent GPUI launches to paint byte-identical transitions.

Review every film and poster manually, including the return gesture, text,
colors and touch targets. Compare the clips with their captions. Only the
three allowlisted files per lesson (`preview.mp4`, `poster.webp`, `capture.json`)
belong under the website's `public/mobile-media/`. Repeat `--check` on that
directory and run the website's mobile media checks. Re-review all recipes
when changing the sample project or scene script. A new public build requires
a new signed source pin, verified private preparation and new site review.
This process does not sign, distribute, announce or deploy anything.
