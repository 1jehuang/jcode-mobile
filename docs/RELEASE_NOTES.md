# Mobile release notes and Discord announcements

Illustrate **each** change that a real before/after pair can show. Use the
[internal comparison workflow](RELEASE_VISUALS.md#internal-testflight-announcements)
to create a reviewed file with notes, PNGs and playable MP4s for the signed IPA. New
visuals can also be added to an already announced build **without reposting**.
For gestures or animations, review the actual clip as well as its stills. The
sender uploads MP4s as native Discord attachments and verifies their filenames
and descriptions on readback. A video-only notice has no image embeds. Before
staging mixed bundles, update both installed release-tool snapshots together.

For **each item without an asset**, give the reviewer the detailed `text_only`
rationale and readers one brief `no_visual` sentence. Say why a screenshot,
clip or measurement would not show that change. Aim for a few words (8 to
72 UTF-16 units, plain text without links). For example:

> Scrolling stays aligned. *No visual: Our preview can’t show native iPhone scrolling.*

Keep both reasons out of `text`. Only `no_visual` goes to Discord, next to that
item, never to Apple. It follows the same change through Public Beta promotion
only if the English change list still matches. Items with scenes get no tag.
Neither deploying the tools nor updating a plan rewrites previous notices.

Use [performance recipes](RELEASE_VISUALS.md#performance) for measured changes,
including those with no UI difference. They generate the **Performance** section
and a chart or race from the same values. Keep the method, sample count and raw
values in the copy, not just a multiple. If sending notes before review, use the
exact summary printed by `discord_visuals.py --validate --build NUMBER`. Never
add a new section via a visuals-only edit to an existing announcement.

For visible UI changes in a confirmed public build, also follow the
[changelog visual review](RELEASE_VISUALS.md). In the source checkout,
`python3 scripts/testflight_release.py --visuals BUILD_NUMBER` checks that
build's comparisons offline. It never queues, distributes or announces a build.

Use **one Discord message per TestFlight build** in Jcode **#release-notes**.
The `jcode-mobile-releases` webhook can announce internal availability without
making the build public. If the build later qualifies for Public Beta, the
watcher edits that message by ID (`PATCH`) instead of sending a second post.
The watcher only reads App Store Connect. It never uploads, changes tester
access, writes notes to Apple or submits a build for review.

## Upload an iOS build

**Pick a tested commit on Mobile `main`, then ship it.** Refresh `origin/main`,
integrate unpushed work that is ready, and freeze that one commit. Work that
lands later goes in the next build. **Never ask others to stop editing, and
never rebuild just because `main` moved.** For a managed build, export the
commit with `git archive` and the matching `../jcode` path dependencies into a
new isolated directory. Do not sign from the managed machine's default checkout
or copy another build's application outputs.

Run `python3 scripts/testflight_source.py` in the source checkout (Python 3.11+).
It prints the Mobile revision and SHA-256 of the build inputs, including
Swift, assets, `Cargo.lock` and local Jcode crates. It checks local refs, not
the network. `scripts/ios-bundle.sh --testflight` builds with `--locked`,
checks the compiled version stamp and rechecks the inputs before signing
`JcodeSourceRevision` and `JcodeSourceSHA256` into the app plist. Upload with
`asc_upload.py` from a full Mobile checkout, not a frozen archive, with a Jcode
checkout beside it that has the signed dependency commit in its history.

Upload checks the signed commit, not the current files. The commit must be on
`main` (local or fetched `origin/main`), its committed inputs must reproduce the
signed digest, and it must contain the previous release. That last check reads
the previous ordinal's **Signed Mobile** hash in `docs/TESTFLIGHT.md`, so record
each build before the next upload. Later or uncommitted edits never revoke a
signed build. Rebuild only for a failed check, a taken ordinal, or a problem in
the build itself. The upload does not run tests. Confirm they passed on the
signed commit.

**Uploads now target external testers by default.** Starting with #112,
the [external review queue](#automatic-public-beta-distribution) covers every
eligible Jcode iOS upload, including uploads made outside these scripts.
For an explicit internal-only exception, set the hold below **before** upload.

Write a short, public-safe UTF-8 summary of **user-visible changes only**.
Put the most important change first. Omit links, private tester notes, commit
messages, logs and implementation details. Pass the exact signed IPA:

```sh
python3 scripts/asc_upload.py target/ios/JcodeMobile.ipa --discord-visuals-file /path/to/reviewed.json
```

The bundle contains the notes. Its build number and signed IPA digest must
match before upload. Use `--discord-notes-file /path/to/notes.txt` instead
for text-only changes or to announce first and finish visual review later.
Both file options require the build’s `changelog/discord-visuals/build-NUMBER.json`
plan. Check `python3 -S scripts/discord_visuals.py --validate --build NUMBER`.
Supply only the original summary, one change per line, in the same order.
Do **not** copy the annotated Discord preview into the upload notes. The uploader
checks the plan and stages the short reasons separately. For mixed bundles,
review `discord-notes.txt` alongside the plain `notes.txt` and the media.

If visual review finishes later, use the installed client to preview, then
stage the reviewed bundle. No new upload is required:

```sh
jcode-mobile-testflight-watch --prepare-visuals BUILD < /path/to/reviewed.json
jcode-mobile-testflight-watch --prepare-visuals BUILD --execute < /path/to/reviewed.json
```

On the next eligible poll, the watcher checks the receipt, webhook, audience,
notes and live message. If the images changed it edits **only** the visuals on
the confirmed ID. A failed edit can retry without adding duplicate files. The
service never renders, reads a live chat or needs a website checkout or Pillow.

The uploader stages the summary against the IPA's `CFBundleVersion` before
upload. If staging fails, fix the file or host and retry with the same flag.
For another uploader, stage the notes **before uploading**. `BUILD` means
that exact number, not the marketing version or Apple build UUID:

```sh
jcode-mobile-testflight-watch --prepare BUILD --execute < /path/to/notes.txt
```

Once enabled, the watcher discovers new uploads even outside these scripts.
For valid, unexpired iOS builds it announces internal availability when Apple
reports internal `IN_BETA_TESTING` and external `READY_FOR_BETA_SUBMISSION`.
The notice includes the staged summary, never a join link. Without notes,
it sends only the app, version, build and **Internal testers only** label.
Neither staging nor upload completion confirms delivery. Check the
[receipt](#diagnostics-and-recovery).

**Explicit opt-out:** replace either Discord file option with `--no-discord`,
or run `jcode-mobile-testflight-watch --skip BUILD --execute` before using
another uploader. Omitting notes is **not** an opt-out. A skip suppresses
both discovery and queued announcements for that build, including later
public updates. It cannot retract a message already sent.

## Automatic Public Beta distribution

`jcode-cloud` runs a separate Apple writer every five minutes. The Discord
watcher remains read-only toward Apple. The writer checks the complete active
iOS inventory for app `6830033634` and pins the existing external **Public Beta**
group by ID. It never creates groups, changes the join link or invites new
testers. The cutover includes build `1797842895` (#112) and later uploads,
not the historical backlog. No uploader flag or repeat submission is needed.

- Each pass picks at most one eligible build, oldest first. A new upload can
  wait six minutes for an internal announcement. Discord delivery isn't required.
- The public-safe staged summary becomes en-US **What to Test** without the
  internal performance section, files or comments. Without a summary or with
  `--no-discord`, a standard testing checklist is used. Conflicting Apple notes
  require review and are never overwritten automatically.
- The writer checks processing, expiry, audience, internal readiness, automatic
  notification, group membership and submission state. It submits to **TestFlight
  App Review**, never to App Store production review. It respects [Apple's limits](https://developer.apple.com/help/app-store-connect/test-a-beta-version/invite-external-testers/):
  one build per version in review and six submissions in 24 hours. Additional
  builds stay in the queue while eligible, even across restarts. Apple controls
  approval and expiration. A sustained upload rate over the limit creates a backlog.
- Report **live** only when the exact ID belongs to Public Beta and the external
  state is `IN_BETA_TESTING`. Approval alone is insufficient. Check the managed
  host with `jcode-mobile-external-beta --poll` (no writes), then
  `jcode-mobile-release-notes --build BUILD` for the live public copy. Preserve
  the original internal evidence in `docs/TESTFLIGHT.md` and append a dated
  `**External release.**` line like #112 with the same UUID and signed SHA.
  Public comparisons still require independent public pins and review.

**Operator controls on `jcode-cloud`:**

```sh
state=$HOME/.local/share/jcode-mobile/testflight-announcements/external
# Explicit internal-only exception, before upload. BUILD is CFBundleVersion.
touch "$state/hold-${BUILD:?set the exact build number}"
# Read-only status and diagnostics
jcode-mobile-external-beta --poll
systemctl --user list-timers jcode-mobile-external.timer
journalctl --user -u jcode-mobile-external.service -n 20
```

`--no-discord` is **not** an external hold. A hold does not withdraw an existing
submission or revoke access. For an emergency pause, disable the timer with
`systemctl --user disable --now jcode-mobile-external.timer` and check for an
in-flight service. A 422 validation error creates a per-build hold. Resolve the
cause before lifting a hold with the owner's approval. Check rejected builds,
disabled automatic notifications, internal-only binaries, compliance and note
conflicts in App Store Connect. Never reset `external/config.json` to retry:
it records the group, boundary, acknowledgments and rolling reservations.
Uncertain submissions are rechecked against Apple before retrying, with at
least 30 minutes between attempts. Accepted submissions are not replayed.

## Approved Public Beta distribution

**Manual recovery only.** Do not race the automatic writer. Pause it and
verify state first. For an approved, tested and processed candidate, attach the public
**What to Test** notes to the exact build and distribute it:

```sh
python3 scripts/asc_public_beta.py BUILD --notes-file release-notes.md
```

Only include performance numbers approved for that public release in Apple's
notes. The public sender reads Apple's wording, not the internal summary.
Once both builds are externally available, the independent public
`testflight_release.py --visuals BUILD` preflight prints the comparison copy
for review. Public charts link to the measured website section. Never reuse
the internal performance bundle.

The installed equivalent is `jcode-mobile-public-beta`. Unlike the watcher,
this **writes to Apple**: it sets en-US notes, adds the build to Public Beta
and submits for review if needed. The default `--announce-discord` requires
an exact build, `--notes` or `--notes-file` and a valid webhook before Apple
changes. It queues and checks the build after distribution. Honor an explicit
`--no-discord` here too. On a managed client, a failed opt-out stops the
command before distribution changes.

Both discovery and the public queue require all of these checks before a
public post or edit, even for builds submitted directly in App Store Connect:

- Processing is `VALID` and the build is not expired.
- External build state is `IN_BETA_TESTING`, not merely waiting for review.
- The build has nonempty en-US **What to Test** notes read back from Apple.
- Public Beta has an enabled, valid TestFlight join link.
- The exact Apple build ID belongs to that group, following pagination.

Pending review or group assignment is not public availability. Wait for the
timer rather than repeating distribution. No GitHub token or release is needed.

## Public Discord visuals

**The TestFlight audience changes, not the Discord channel.** Public text
comes from Apple's en-US notes and the verified join link. The watcher keeps
the reviewed UI comparisons from the exact signed build on the same message.
It checks that the original text, PNG embeds and native MP4s match, edits just
the text when possible, then checks the response. Missing or changed media
are replaced as a complete set, not appended. If Apple approves the build
before the first announcement, the first public post includes the files too.

The [Discord review](RELEASE_VISUALS.md#internal-testflight-announcements)
records `public_discord_ui: true` for approved UI. This never authorizes
internal `perf-` measurements, private notes, raw frames or a website export.
Legacy and restricted bundles do not have this approval. When there is no
approved native UI, the fallback is the exact `mobile/build-<number>` gallery
in `https://jcode.sh/release-visuals/discord.json`, then plain text. The
watcher can add later gallery cards to a plain release, but a late gallery
or website outage never replaces approved native clips with thumbnails.

**Recover an existing post:** check the original receipt, live Discord ID,
build number, IPA digest and opt-outs. Recheck all comparisons and captions
with the current packager, including the review scope. Keep the original
Discord plan text even if Apple uses different wording. Use the two
`--prepare-visuals` commands [above](#upload-an-ios-build) with the reviewed
bundle. Never add approval by hand, remove a receipt, or resubmit to Apple.
Preview `jcode-mobile-testflight-watch --poll` on the watcher host. It
should name the original message ID. The next pass rechecks Public Beta,
matches Apple text against the public receipt and the live message, then
edits only media. Check `native_ui: true`, `visual_count`, the join link and
actual attachments. A repeated pass should not edit the message again.

## Single watcher on Linux

Use `jcode-cloud` as the **only** watcher and the workstation as a managed
client. Both need `/usr/bin/python3` with `cryptography`, the existing App
Store Connect setup, a running systemd user manager and a private webhook
file. The installer validates configuration locally, not delivery. Keep the
webhook out of Git, logs and shell history. Use an owner-only UTF-8 regular
file (`0600`, not a symlink) at `~/.config/jcode-mobile/discord-release-webhook`
or under `$XDG_CONFIG_HOME` instead of `~/.config`. Leave the environment
override `DISCORD_RELEASE_WEBHOOK` unset on the client. The watcher pins the
webhook fingerprint, so a changed destination stops delivery.

Export only the committed tooling, **including `testflight_watch.py`**, not
credentials, build output or the app checkout:

```sh
rev=$(git rev-parse HEAD)
git archive -o "$rev.tar" "$rev" -- scripts/asc.py scripts/asc_public_beta.py \
  scripts/discord_gallery.py scripts/discord_media.py \
  scripts/post_discord_release.py scripts/testflight_release.py scripts/testflight_watch.py \
  scripts/testflight_external.py scripts/install-release-announcer.sh \
  scripts/systemd/jcode-mobile-discord.* scripts/systemd/jcode-mobile-external.*
```

On each host set `rev` to the full commit SHA, unpack with `tar -xf "$rev.tar"`
in an empty directory and install for that host's role:

- `jcode-cloud`: `scripts/install-release-announcer.sh "$rev"`
- Workstation: `scripts/install-release-announcer.sh "$rev" --managed-client`

The installer switches the `~/.local/bin/jcode-mobile-*` release wrappers
to one verified snapshot and enables `jcode-mobile-discord.timer`. The client
requires `~/.jcode/cloud/ssh_config`, no local watcher and no pending jobs.
It forwards staging, skips and explicit public delivery requests over SSH to
`jcode-cloud`, never falling back to a local post. Do not override the default
state directory or run a second watcher.

Installation alone does **not** enable discovery. On first setup, preview
and explicitly enable discovery **only on `jcode-cloud`**:

```sh
jcode-mobile-testflight-watch --enable
jcode-mobile-testflight-watch --enable --execute
```

There is **no automatic backfill**. By default only uploads after enablement
are watched. To include the current processed build, add `--include-current BUILD`
to both setup commands with its exact number. Never reset the boundary on an
upgrade. Every five minutes, if `watch` or a pending job exists, the timer
runs `jcode-mobile-testflight-watch --poll --execute`. It checks public jobs
first, then revisits uploads to catch late processing and public availability.

The installer also installs `jcode-mobile-external-beta` and its units on the
watcher host only. It does **not** enable the Apple writer. First setup only,
after enabling discovery, preview the scope and activate on `jcode-cloud`:

```sh
jcode-mobile-external-beta --enable
jcode-mobile-external-beta --enable --execute
jcode-mobile-external-beta --poll
systemctl --user enable --now jcode-mobile-external.timer
```

Setup defaults to future uploads. Only for an explicitly approved cutover,
use `--include-from BUILD` on both setup commands to include that build **and
all later uploads**. The managed host is already configured from #112. Do
not repeat setup on upgrade. The `:02/:07/...` timer invokes `--poll --execute`
independently of the `:00/:05/...` Discord timer.

## Diagnostics and recovery

Check on **`jcode-cloud`**, not the client. Without `--execute` the watcher
and `jcode-mobile-release-notes` (installed `scripts/testflight_release.py`)
only preview. The public commands do not preview internal notices.

```sh
systemctl --user list-timers jcode-mobile-discord.timer
journalctl --user -u jcode-mobile-discord.service -n 20
jcode-mobile-testflight-watch --poll       # queue and discovery
jcode-mobile-release-notes --pending       # explicit public jobs only
jcode-mobile-release-notes --build BUILD   # one live public build
```

The owner's durable state is in
`~/.local/share/jcode-mobile/testflight-announcements/`:

- Check `APPLE_BUILD_ID.json` for the exact `build_number`, `state: announced`
  and `message_id`. Verify that message in `#release-notes` when available.
  Report pending, not delivered, without confirmation. An internal receipt
  does not confirm public availability.
- `visual_count` counts the PNG embeds plus native MP4 attachments. A PNG can
  contain more than one pair. `visuals_sha256` fingerprints the reviewed set.
  A plain text receipt has neither field. All confirmed posts retain their
  original message IDs. Verify the posted video by filename and description
  under `attachments`, not `embeds`. Discord may replace the MP4's empty
  `udta/meta` block with a same-size zero-filled `skip` block. If the downloaded
  digest differs, verify that this is the only change and compare the encoded
  payload, decoded frames and timestamps. Never relax the original bundle check.
- `build-BUILD.notes` stores the staged summary and optional reviewed images
  together, not the IPA or source frames. `build-BUILD.skip` or
  `APPLE_BUILD_ID.skip` means opted out. Do not remove these to force a post.
  `APPLE_BUILD_ID.pending` binds a public job to the number and webhook
  fingerprint. Apple read errors leave it queued. Invalid, expired or rejected
  builds are dropped. After a Discord rate limit (HTTP 429), the timer retries
  on its next run.
- `posting_uncertain` blocks another `POST`. Check the channel before any
  retry. If delivered, preserve the receipt, set `state` to `announced` and
  record the confirmed `message_id`. Only remove an uncertain receipt after
  confirming **no** message was sent. A failed public `PATCH` can retry against
  the same internal ID. Never delete a confirmed receipt or switch directories
  to retry.

For an externally submitted build outside discovery or a failed queue handoff,
check the receipt, channel and opt-out first. Adopt the exact build **without
resubmitting it**. This requires public notes and Public Beta membership and
refuses internal-only uploads:

```sh
jcode-mobile-release-notes --queue BUILD            # preview
jcode-mobile-release-notes --queue BUILD --execute  # follow review or deliver if live
```

To pause scheduled checks use `systemctl --user disable --now jcode-mobile-discord.timer`.
Resume with `systemctl --user enable --now jcode-mobile-discord.timer`.

**Public Discord UI (December 21, 2026):** `jcode-cloud` and its managed
client installed `1961dc9` without changing discovery or the Apple review
queue. Rechecked the original signed-build comparisons and restored 16 PNGs
and nine native MP4s on #112–115 without changing their public text, links
or IDs. #116 went public before its first announcement. Message
`1584689523525165076` included three PNGs and two native clips immediately.
All 19 downloaded PNGs matched exactly. Only empty metadata padding changed
in the 11 MP4s. All 1,244 H.264 packets, decoded frames and timestamps matched.
The next discovery preview checked 39 builds and proposed no posts or edits.

**Mixed-media upgrade (December 20, 2026):** `jcode-cloud` and its managed
client switched together to `4df47c0` without changing the discovery boundary.
The previous PNG-only receipt fingerprint was unchanged. Build `1797781439`
confirmed delivery of one native clip and one PNG in the same message.

**Watcher activation (December 19, 2026):** `jcode-cloud` and its workstation
client installed release tooling `5fbc69e`. The owner retained eight confirmed
historical receipts. Discovery started with build `1797669361` (Apple ID
`92c14ed9-6635-4b46-a515-794d65c5b72e`), not the older backlog. Discord
acknowledged message `1583773998721011733` at 09:12:26 UTC. It appeared once
in `#release-notes` as **Internal testers only** without a join link. A second
service run left the receipt unchanged. No Apple distribution changes were made.

**Historical public receipt (November 16, 2026):** preserve the receipt for
build `1794831158`, Apple ID `138864da-e281-443e-be66-d3f796905787`, Discord
message `1571909582672887899`. Do not reannounce it.

## Optional GitHub-release flow

For Android or releases tracked on GitHub, use the body of a published release
in `1jehuang/jcode-mobile`. The `discord-release.yml` workflow posts it with a
**Jcode Mobile** heading. Prereleases are labeled **beta**. Drafts, commits and
tags alone do not post. Do not also announce the same update through TestFlight:
the two flows have independent duplicate protection.
Only an exact `build-<number>` release tag can select a published Mobile gallery.
Other tags keep their regular text announcement.

Set the repository Actions secret `DISCORD_RELEASE_WEBHOOK` to the dedicated
Mobile webhook in the same channel used by the TUI and Desktop. The webhooks
need not be identical. `gh secret set DISCORD_RELEASE_WEBHOOK --repo
1jehuang/jcode-mobile` reads the value from standard input. Secrets cannot be
read back from another repository.

Publish the GitHub release only after the build is actually distributed. Identify
the platform, version/build and availability in the notes. Do not claim Android
availability unless its build is actually distributed.

If a publisher uses `GITHUB_TOKEN` to create the release, it must explicitly queue
the announcement because that token suppresses follow-up release events:

```sh
gh workflow run discord-release.yml --repo 1jehuang/jcode-mobile --ref main \
  -f tag=RELEASE_TAG
```

That command also backfills existing published releases. Runs are serialized per
tag. The sender writes `<!-- jcode-mobile-discord-pending:TAG -->` to the release
body before the webhook request. Acknowledgement replaces it with
`<!-- jcode-mobile-discord-announced:TAG -->` and a Discord message ID. Never
remove confirmed markers. A pending marker blocks retries even if the webhook
reply was lost. Check Discord first. If delivered, replace the pending marker
with the confirmed marker and message ID. Only remove the pending marker and
retry after confirming no message was sent.

## Tests

```sh
python3 -m unittest discover -s scripts -p 'test_*release.py' -v
python3 -m unittest discover -s scripts -p 'test_asc_public_beta.py' -v
```

Both flows disable mentions and shorten long notes to fit one message of up to
2,000 UTF-16 units, preserving the heading and any destination link. Announcement
failure never undoes a shipped build.
