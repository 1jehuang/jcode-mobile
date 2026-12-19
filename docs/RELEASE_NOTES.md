# Mobile release notes and Discord announcements

For visible UI changes in a confirmed public build, also follow the
[changelog visual review](RELEASE_VISUALS.md). In the source checkout,
`python3 scripts/testflight_release.py --visuals BUILD_NUMBER` checks that
build's comparisons offline. It never queues, distributes or announces a build.

Jcode Mobile sends **one message per public release** to Jcode Discord
**#release-notes** through `jcode-mobile-releases`. Like the TUI, it shows
the version, release channel, user-visible changes and a link. Write the
most important changes first. Long notes are shortened for Discord, not
split into follow-up posts. Full notes stay in TestFlight or on GitHub.

- **iOS:** distributing a specific build with `asc_public_beta.py` queues the
  announcement by default. The host waits for external availability. Uploading
  an IPA or testing internally does not publish or announce it. If you submitted
  a public build directly in App Store Connect, use `--queue` below.
- **Other Mobile updates:** publishing a GitHub Release in `1jehuang/jcode-mobile`
  triggers the release workflow. Drafts, commits and tags alone do not post.

## Preferred iOS flow: notes belong to the TestFlight build

Write release-specific notes once, then attach them to the exact TestFlight
build's **What to Test** field when distributing it:

```sh
python3 scripts/asc_public_beta.py BUILD_NUMBER --notes-file release-notes.md
```

This uses the existing distribution process: sets en-US notes for that build,
adds it to Public Beta, and submits for beta review if needed. It does not build
or upload an IPA. Run it only for an approved, tested candidate whose upload has
already processed successfully. `BUILD_NUMBER` is the IPA's `CFBundleVersion`,
not the marketing version `1.0` or an Apple build UUID.

This command queues the build after successful distribution and checks it
immediately. The announcement uses the notes **read back from Apple** at the
time of posting. Public distribution requires an exact build, explicit `--notes`
or `--notes-file`, and a valid webhook configuration. Missing or malformed
configuration stops the command **before any Apple changes**, instead of
silently skipping the announcement. `--announce-discord` is the default.
Only use `--no-discord` for an intentional opt-out. It suppresses posting and
cancels any pending job for that exact build in the same state directory.
It cannot retract a post already sent.

The Discord post identifies Jcode Mobile, marketing version, build number, iOS
TestFlight beta, the attached notes, and the Public Beta join link. It only posts
after Apple confirms all of the following:

- Processing is `VALID` and the build is not expired.
- External build state is `IN_BETA_TESTING`, not merely waiting for review.
- Public Beta has an enabled TestFlight public link.
- The exact Apple build ID belongs to that group, following pagination.

If beta review or group assignment is still pending, the user timer checks
every five minutes while the release host is running, catching up after downtime.
It performs **only Apple reads**, never resubmits, and never scans for historical
builds to backfill. The timer skips an empty queue. To preview the whole queue,
check one build, or make a deliberate manual announcement:

```sh
python3 scripts/testflight_release.py --pending
python3 scripts/testflight_release.py --build BUILD_NUMBER
python3 scripts/testflight_release.py --build BUILD_NUMBER --execute
```

No GitHub release or GitHub token is needed for this flow. Use the same host and
receipt directory for distribution, scheduled checks and manual recovery.

### Already submitted in App Store Connect?

First confirm the update wasn't announced or explicitly opted out. On **one**
release host, hand the exact build to the same timer without resubmitting it:

```sh
python3 scripts/testflight_release.py --queue BUILD_NUMBER            # preview
python3 scripts/testflight_release.py --queue BUILD_NUMBER --execute  # queue or post if live
```

This path only reads Apple. It requires an externally submitted build, notes
and membership in the enabled Public Beta group. It refuses internal-only
uploads. If the build is still in review, the timer checks it again. If already
live, the command verifies availability and posts once. The installed
`jcode-mobile-release-notes` wrapper accepts the same flags.

### Scheduled follow-up on Linux

The workstation and managed release VM use `jcode-mobile-discord.timer`. To
install or update the tools, export only this committed release tooling, not app
sources or credentials:

```sh
rev=$(git rev-parse HEAD)
git archive -o "$rev.tar" "$rev" -- scripts/asc.py scripts/asc_public_beta.py \
  scripts/post_discord_release.py scripts/testflight_release.py \
  scripts/install-release-announcer.sh scripts/systemd/jcode-mobile-discord.*
# On the configured release host, unpack the archive in an empty directory.
tar -xf "$rev.tar"
scripts/install-release-announcer.sh "$rev"
```

The installer switches both `~/.local/bin/jcode-mobile-*` release wrappers to a
verified copy under `~/.local/share/jcode-mobile-release-tools/COMMIT/scripts/`
via the `current` symlink. It enables the per-user timer, which runs
`jcode-mobile-release-notes --pending --execute` against the default directory.
It requires `/usr/bin/python3` with `cryptography`, the existing private config
and a running systemd user manager. It does not provision credentials. Check or
pause automatic delivery with:

```sh
systemctl --user list-timers jcode-mobile-discord.timer
journalctl --user -u jcode-mobile-discord.service -n 20
systemctl --user disable --now jcode-mobile-discord.timer  # pause follow-up
systemctl --user enable --now jcode-mobile-discord.timer   # resume
```

### Credentials and duplicate protection

The release machine needs the existing App Store Connect key used by `asc.py`
(Python `cryptography` dependency). Do not move or change the Apple key setup.
All three release scripts automatically load the announcements-channel webhook
from `~/.config/jcode-mobile/discord-release-webhook`, or
`$XDG_CONFIG_HOME/jcode-mobile/discord-release-webhook` when set. Provision this
UTF-8 file securely outside the repository on each release machine, including
the managed VM. It must be a nonempty regular file owned by the current user
with owner-only permissions (for example, `0600`), not a symlink. Surrounding
whitespace is stripped. Invalid or insecure files fail before distribution
changes. The installer checks the destination format without contacting Discord.

`DISCORD_RELEASE_WEBHOOK`, when present, takes precedence over the file (an
empty override counts as missing configuration). Keep the webhook outside Git
and never print it or put its value in command history. The GitHub Actions
secret is configured separately and is not automatically available to local
release scripts. This does not change the direct TestFlight release process.

The default directory is `~/.local/share/jcode-mobile/testflight-announcements/`.
`APPLE_BUILD_ID.pending` holds only the build number and a webhook fingerprint.
Requeueing cannot redirect a pending job. If the configured webhook is missing
or different under systemd, delivery stops rather than switching channels.
Apple read errors leave the request queued.
Expired, invalid or rejected builds are dropped. A receipt `APPLE_BUILD_ID.json`
takes precedence over the queue. Exclusive creation prevents concurrent commands
from posting the same build twice.

Use one release machine per build. If using a custom shared directory, pass
`--announcement-state-dir` to the distribution command and `--state-dir` to
the standalone command. Schedule `--pending --execute --state-dir DIRECTORY`
yourself for that directory. The supplied timer only watches the default path.

Before sending, the receipt is durably marked `posting_uncertain`. If the network
fails or a process exits during posting, future attempts refuse to repost until
an operator checks Discord. If a message exists, set the receipt's state to
`announced` and save its `message_id`. Only remove an uncertain receipt after
confirming that no message was delivered. Do not delete receipts or use ephemeral
state directories to retry. There is no automatic cross-machine deduplication
unless those machines share the receipt directory.

For iOS, choose this build-linked flow **or** the GitHub-release flow below,
not both for the same update, since their deduplication keys are different.

## Configured managed release host, November 16, 2026

The existing Jcode Discord `#release-notes` channel now has a dedicated
`jcode-mobile-releases` webhook. Its private URL is configured in the mobile
repository's `DISCORD_RELEASE_WEBHOOK` Actions secret and in the owner-only
config file on the workstation and account-managed `jcode-cloud` VM. No Apple
key was moved to Actions, and hosted justrust is not part of Discord delivery.

The first real announcement was posted on November 16, 2026 at 15:27 UTC for
already-public TestFlight build `1794831158` (Apple ID
`138864da-e281-443e-be66-d3f796905787`). Discord acknowledged message
`1571909582672887899`, and the browser independently verified its sender, build
number, attached notes and TestFlight link in `#release-notes`. The delivery
receipt is retained on the VM and synchronized to the workstation to prevent
reposting that build. No IPA was uploaded and no Apple distribution state was
changed by this setup.

The managed VM's app checkout has a separate release-candidate history and local
changes. Use the separately installed commands for approved builds, independent
of the frozen app checkout:

```sh
# Attach notes, distribute an already processed and approved build, and queue
# the availability-gated Discord announcement.
~/.local/bin/jcode-mobile-public-beta BUILD_NUMBER --notes-file release-notes.md

# Preview existing build notes, or add --execute after Apple review clears.
~/.local/bin/jcode-mobile-release-notes --build BUILD_NUMBER
```

These commands automatically read the private config and share the VM's durable
announcement receipts. Do not invoke the workstation announcement command for
the same build unless its receipt has been synchronized from the VM. The earlier
checkout-level commands remain useful on a checkout containing the current
release scripts. When updating the standalone tools, install a new immutable
script snapshot and repoint both wrappers together, without copying build output
or changing the candidate's source checkout.

## Optional GitHub-release flow

For Android or releases tracked on GitHub, use the body of a published release
in `1jehuang/jcode-mobile`. The `discord-release.yml` workflow posts it with a
**Jcode Mobile** heading. Prereleases are labeled **beta**.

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

Both flows disable mentions and reserve space for the identity and destination
link within 2,000 UTF-16 units. Announcement failure never undoes a shipped build.
