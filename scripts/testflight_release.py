#!/usr/bin/env python3
"""Preview or announce one TestFlight build or drain pending public releases."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from urllib.error import HTTPError
from urllib.parse import urlencode, urlsplit

import discord_media
from post_discord_release import (edit_discord_message, format_announcement, load_webhook,
                                  post_to_discord, read_discord_message, webhook_url)

APP = '6830033634'
BUILD_NUMBER = re.compile(r'[0-9]+(?:\.[0-9]+){0,2}')
REVIEW_STATES = {'WAITING_FOR_BETA_REVIEW', 'IN_BETA_REVIEW', 'BETA_APPROVED', 'READY_FOR_BETA_TESTING'}


class NotReady(ValueError):
    """Apple has not made this public release available yet."""


class BuildEnded(ValueError):
    """The build can no longer be distributed."""


def state_root(state_dir):
    return Path(state_dir or Path.home() / '.local/share/jcode-mobile/testflight-announcements')


def delegate(state_dir, action, number, *, notes=None):
    """Only a configured client forwards actions. Never fall back to a second POST."""
    if not (state_root(state_dir) / 'managed-host').is_file():
        return False
    staging = ('--prepare', '--prepare-visuals', '--skip')
    if action not in (*staging, '--queue', '--build') or not number or not BUILD_NUMBER.fullmatch(number):
        raise ValueError('Invalid managed TestFlight operation')
    if action != '--skip' and 'DISCORD_RELEASE_WEBHOOK' in os.environ:
        raise ValueError('A local webhook override cannot redirect the managed watcher')
    tool = 'testflight-watch' if action in staging else 'release-notes'
    # Remote command arguments must be fixed strings or strictly numeric. Only
    # reviewed notes and their optional media go over stdin, never credentials or the IPA.
    subprocess.run(['ssh', '-F', str(Path.home() / '.jcode/cloud/ssh_config'), '-o', 'BatchMode=yes',
                    'jcode-cloud', f'.local/bin/jcode-mobile-{tool}', action, number, '--execute'],
                   input=notes or '', text=True, timeout=90, check=True)
    return True


def opted_out(receipt, number):
    if not BUILD_NUMBER.fullmatch(number):
        raise ValueError('Invalid TestFlight build number')
    return receipt.with_suffix('.skip').exists() or (receipt.parent / f'build-{number}.skip').exists()


def receipt_path(state_dir, bid):
    if not re.fullmatch(r'[a-zA-Z0-9-]+', bid):
        raise ValueError('Invalid App Store Connect build ID')
    return state_root(state_dir) / f'{bid}.json'


def webhook_hash(webhook):
    return hashlib.sha256(webhook.encode()).hexdigest()


def check_destination(state_dir, webhook):
    root = state_root(state_dir)
    if (root / 'managed-host').exists() and 'DISCORD_RELEASE_WEBHOOK' in os.environ:
        raise ValueError('A local webhook override cannot redirect the managed watcher')
    watch = root / 'watch'
    if watch.exists() and json.loads(watch.read_text())['webhook_sha256'] != webhook_hash(webhook):
        raise ValueError('Configured webhook does not match the TestFlight watcher')


def job_data(build_number, webhook):
    # An override used during distribution must never silently fall back to a
    # different webhook in the service. Do not persist the URL or release notes.
    return {'build_number': build_number, 'webhook_sha256': webhook_hash(webhook)}


def save_state(path, data, *, replace=False):
    """Publish complete owner-only state. By default an existing record wins."""
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    with tempfile.NamedTemporaryFile(dir=path.parent, mode='w', delete=False) as tmp:
        try:
            json.dump(data, tmp)
            tmp.flush()
            os.fsync(tmp.fileno())
            if replace:
                os.replace(tmp.name, path)
            else:
                os.link(tmp.name, path)
            directory = os.open(path.parent, os.O_DIRECTORY | os.O_RDONLY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
        finally:
            Path(tmp.name).unlink(missing_ok=True)


def queue_release(bid, build_number, webhook, state_dir=None):
    path = receipt_path(state_dir, bid).with_suffix('.pending')
    data = job_data(build_number, webhook)
    try:
        save_state(path, data)
    except FileExistsError:
        if json.loads(path.read_text()) != data:
            raise ValueError('Queued release already has a different build or webhook') from None
    return path


def cancel_pending(bid, state_dir=None):
    receipt = receipt_path(state_dir, bid)
    if (receipt.parent / 'watch').exists():
        # The discovery pass must not undo an explicit --no-discord later.
        save_state(receipt.with_suffix('.skip'), {}, replace=True)
    receipt.with_suffix('.pending').unlink(missing_ok=True)


def get_page(call, path):
    status, response = call('GET', path)
    if status != 200:
        raise ValueError(f'App Store Connect read failed (HTTP {status})')
    return response


def pages(call, path):
    seen = set()
    while path:
        if path in seen:
            raise ValueError('App Store Connect pagination loop')
        seen.add(path)
        page = get_page(call, path)
        yield page
        next_url = page.get('links', {}).get('next')
        if not next_url:
            return
        parts = urlsplit(next_url)
        if parts.scheme != 'https' or parts.netloc != 'api.appstoreconnect.apple.com':
            raise ValueError('Unexpected App Store Connect pagination URL')
        path = parts.path + ('?' + parts.query if parts.query else '')


def public_group(call):
    matches = [g for page in pages(call, f'/v1/apps/{APP}/betaGroups') for g in page['data']
               if g['attributes'].get('name') == 'Public Beta']
    if len(matches) != 1 or matches[0]['attributes'].get('publicLinkEnabled') is not True:
        raise ValueError('Public Beta group has no unique enabled public link')
    group = matches[0]
    parts = urlsplit(group['attributes'].get('publicLink', ''))
    if (parts.scheme != 'https' or parts.netloc != 'testflight.apple.com'
            or not re.fullmatch(r'/join/[a-zA-Z0-9]+', parts.path) or parts.query or parts.fragment):
        raise ValueError('Invalid TestFlight public link')
    return group


def load_release(build_number, call, *, queued_id=None, for_queue=False):
    def get(path):
        return get_page(call, path)['data']

    def all_items(path):
        for page in pages(call, path):
            yield from page['data']

    builds = get('/v1/builds?' + urlencode({'filter[app]': APP,
                 'filter[version]': build_number, 'limit': 2}))
    if len(builds) != 1:
        raise ValueError('Expected exactly one matching TestFlight build')
    build = builds[0]
    attrs = build['attributes']
    if str(attrs.get('version')) != str(build_number):
        raise ValueError('Apple returned a different build number')
    bid = build['id']
    if queued_id is not None and bid != queued_id:
        raise ValueError('Apple returned a different build ID than the queued release')
    if attrs.get('expired') is True or attrs.get('processingState') in ('FAILED', 'INVALID'):
        raise BuildEnded('TestFlight build is invalid or has expired')
    if attrs.get('processingState') != 'VALID' or attrs.get('expired') is not False:
        raise ValueError('TestFlight build is not valid or has expired')
    detail = get(f'/v1/builds/{bid}/buildBetaDetail')
    external = detail['attributes'].get('externalBuildState')
    if external in ('EXPIRED', 'BETA_REJECTED'):
        raise BuildEnded('TestFlight beta review rejected or expired')
    # The queue preview may inspect a submitted build. Every actual send goes
    # back through this function with the stricter, live-only default.
    if external != 'IN_BETA_TESTING' and not (for_queue and external in REVIEW_STATES):
        raise NotReady('Build is not yet available to external TestFlight testers')
    version = get(f'/v1/builds/{bid}/preReleaseVersion')['attributes']['version']
    localizations = all_items(f'/v1/builds/{bid}/betaBuildLocalizations')
    notes = next(((loc['attributes'].get('whatsNew') or '').strip() for loc in localizations
                  if loc['attributes'].get('locale') == 'en-US'), '')
    if not notes:
        raise ValueError('Build has no en-US What to Test release notes')
    group = public_group(call)
    members = all_items(f"/v1/betaGroups/{group['id']}/relationships/builds?limit=200")
    if not any(member['id'] == bid for member in members):
        raise NotReady('Build has not been assigned to the Public Beta group')
    return {'build_id': bid, 'build_number': attrs['version'], 'version': version,
            'notes': notes, 'public_link': group['attributes']['publicLink']}


def format_message(release):
    notes = release['notes']
    if 'no_visual' in release:
        notes = discord_media.annotated_notes(notes, release['no_visual'])
    if release.get('audience') == 'internal':
        title = f"{release['version']} (build {release['build_number']})"
        channel = 'iOS TestFlight · **Internal testers only**'
        return (format_announcement(version=title, channel=channel, notes=notes)
                if notes else f'## Jcode Mobile {title}\n{channel}')
    return format_announcement(
        version=f"{release['version']} (build {release['build_number']})",
        channel='iOS TestFlight beta', notes=notes,
        label='Join the TestFlight beta', link=release['public_link'])


def public_announcement(release, root):
    media, reasons = discord_media.public_material(release['build_number'], root=root, notes=release['notes'])
    if reasons:
        release = {**release, 'no_visual': reasons}
    return release, media


def preview_public(release, root):
    release, media = public_announcement(release, root)
    print(format_message(release))
    discord_media.preview(media)


def follow_public_beta(build_number, call, webhook=None, execute=False, state_dir=None):
    """Adopt a specific externally submitted build without redistributing it."""
    release = load_release(build_number, call, for_queue=True)
    if not execute:
        print('Preview only. Delivery waits for verified external availability.')
        preview_public(release, state_root(state_dir))
        return
    if not webhook:
        raise ValueError('Missing DISCORD_RELEASE_WEBHOOK')
    webhook_url(webhook)
    job = queue_release(release['build_id'], build_number, webhook, state_dir)
    check_pending(job, call, webhook, execute=True)


def announce(build_number, call, webhook=None, execute=False, state_dir=None, *, queued_id=None):
    release = load_release(build_number, call, queued_id=queued_id)
    if not execute:
        preview_public(release, state_root(state_dir))
        return
    return deliver(release, format_message(release), webhook, state_dir, queued_id is not None)


def deliver(release, content, webhook, state_dir, queued=False, *, media=None, visuals_only=False):
    """One POST per Apple build. Public availability upgrades the same message."""
    bid, build_number = release['build_id'], release['build_number']
    if not webhook:
        raise ValueError('Missing DISCORD_RELEASE_WEBHOOK')
    webhook_url(webhook)  # A bad URL is not an uncertain delivery.
    receipt = receipt_path(state_dir, bid)
    if (receipt.parent / 'managed-host').exists():
        raise ValueError('Discord delivery is managed on jcode-cloud')
    if release.get('public_link') and media is not None:
        raise ValueError('Public announcement media must come from the reviewed build or gallery')
    # Serialize edits as well as posts. A late internal comparison must not race
    # a queue worker promoting that very message to a public announcement.
    receipt.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd = os.open(receipt.parent, os.O_DIRECTORY | os.O_RDONLY)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        return _deliver_locked(receipt, release, content, webhook, queued, media or {}, visuals_only)
    finally:
        os.close(fd)


def _deliver_locked(receipt, release, content, webhook, queued, media, visuals_only):
    bid, build_number = release['build_id'], release['build_number']
    if opted_out(receipt, build_number):
        raise ValueError('Discord explicitly disabled for this build')
    check_destination(receipt.parent, webhook)
    if queued:
        # Distribution may have been cancelled or redirected during Apple reads.
        pending = receipt.with_suffix('.pending')
        if not pending.exists() or json.loads(pending.read_text()) != job_data(build_number, webhook):
            raise ValueError('Queued announcement cancelled or webhook configuration changed')
    if release.get('public_link'):
        release, media = public_announcement(release, receipt.parent)
        if 'no_visual' in release:
            content = format_message(release)
    record = {**release, 'webhook_sha256': webhook_hash(webhook), 'state': 'posting_uncertain'}
    if release.get('public_link') and media.get('files'):
        record['native_ui'] = True
    if media:
        record.update(visuals_sha256=discord_media.fingerprint(media),
                      visual_count=len(media['embeds']) + len(media.get('videos', [])))
    if visuals_only:
        # Never create a receipt or fall through to POST from a refresh.
        saved = json.loads(receipt.read_text())
        if (not media or saved.get('state') != 'announced' or not saved.get('message_id')
                or any(saved.get(k) != record.get(k) for k in (
                    'build_id', 'build_number', 'version', 'audience', 'public_link', 'webhook_sha256'))
                or saved.get('notes', '').split() != release['notes'].split()):
            raise ValueError('Visuals do not match the confirmed announcement')
        if saved.get('native_ui') and not record.get('native_ui'):
            return
        if saved.get('visuals_sha256') == record['visuals_sha256']:
            return
        message = read_discord_message(webhook, saved['message_id'])
        if message.get('content') != format_message(saved):
            raise ValueError('The original announcement changed. Inspect it before updating visuals.')
        # A previous PATCH may have reached Discord but lost its reply. Reconcile
        # that delivery without re-uploading the same files or rewriting copy.
        message_id = saved['message_id']
        if not discord_media.matches(message, media['embeds'], media.get('videos')):
            if media.get('files'):
                _check_attachments(message, build_number)
            message_id = edit_discord_message(webhook, message_id, None, **media)
        saved.update(visuals_sha256=record['visuals_sha256'], visual_count=record['visual_count'])
        if record.get('native_ui'):
            saved['native_ui'] = True
        save_state(receipt, saved, replace=True)
        print(f'Updated visuals for TestFlight build {build_number} on Discord message {message_id}')
        return message_id
    try:
        save_state(receipt, record)
    except FileExistsError:
        saved = json.loads(receipt.read_text())
        if saved.get('state') != 'announced':
            raise ValueError('Previous post may have succeeded. Inspect Discord and receipt before retrying') from None
        if saved.get('audience') != 'internal' or not release.get('public_link'):
            print(f"TestFlight build {build_number} already announced, skipping")
            return
        if (saved['build_id'] != bid or saved['build_number'] != build_number or saved['version'] != release['version']
                or saved['webhook_sha256'] != record['webhook_sha256']):
            raise ValueError('Internal receipt does not match build or webhook')
        message_id = _promote(saved, webhook, content, media)
        verb = 'Updated'
    else:
        # Do not automatically retry an ambiguous POST, even across invocations.
        try:
            message_id = post_to_discord(webhook, content, **media)
        except HTTPError as error:
            if error.code == 429:
                # Discord explicitly rejected this request. Let the next timer
                # tick try again instead of treating it like a lost response.
                receipt.unlink()
            raise
        verb = 'Posted'
    record.update(state='announced', message_id=str(message_id))
    save_state(receipt, record, replace=True)
    print(f'{verb} TestFlight build {build_number} as Discord message {message_id}')
    return message_id


def _check_attachments(message, number):
    if any(not re.fullmatch(rf'mobile-{re.escape(number)}-[a-z0-9-]+-[a-f0-9]{{16}}\.(?:png|mp4)',
                            item.get('filename', '')) for item in message.get('attachments', [])):
        raise ValueError('Unexpected attachment on the announcement')


def _promote(saved, webhook, content, media):
    """Keep the original message and unchanged, approved Discord files in place."""
    mid = saved['message_id']
    if not media.get('files'):
        # Legacy or restricted media. A previous edit might have landed without
        # a receipt, so explicitly clear attachments even for an empty gallery.
        return edit_discord_message(webhook, mid, content, files=[], **({'embeds': []} | media))
    message = read_discord_message(webhook, mid)
    if message.get('content') not in (format_message(saved), content):
        raise ValueError('The announcement was edited outside the release watcher')
    _check_attachments(message, saved['build_number'])
    if discord_media.matches(message, media['embeds'], media.get('videos')):
        if message['content'] == content:
            return mid  # Previous PATCH landed but the receipt write failed.
        return edit_discord_message(webhook, mid, content, retain=media)
    # Late UI review, a mixed benchmark bundle, or a partial prior delivery.
    return edit_discord_message(webhook, mid, content, **media)


def check_pending(path, call, webhook, execute):
    """Retry eligibility checks only, never an unacknowledged Discord POST."""
    receipt = receipt_path(path.parent, path.stem)
    try:
        if receipt.with_suffix('.skip').exists():
            if execute:
                path.unlink(missing_ok=True)
            return
        if receipt.exists():
            saved = json.loads(receipt.read_text())
            if saved.get('state') != 'announced':
                raise ValueError('Inspect uncertain Discord delivery before retrying')
            if saved.get('audience') != 'internal':
                return
        data = json.loads(path.read_text())
        number = data['build_number']
        if opted_out(receipt, number):
            if execute:
                path.unlink(missing_ok=True)
            return
        if execute and (not webhook or data != job_data(number, webhook)):
            raise ValueError('Missing or changed Discord webhook for queued release')
        announce(number, call, webhook, execute=execute, state_dir=path.parent, queued_id=path.stem)
    except NotReady:
        print(f'TestFlight build {number} queued until Public Beta is live')
    except BuildEnded:
        print(f'TestFlight build {number} is no longer eligible for announcement')
        if execute:
            path.unlink(missing_ok=True)
    finally:
        # Internal receipts may still have a pending Public Beta promotion.
        if execute and receipt.exists():
            saved = json.loads(receipt.read_text())
            if saved.get('state') != 'announced' or saved.get('audience') != 'internal':
                path.unlink(missing_ok=True)


def drain_pending(call, webhook, execute=False, state_dir=None):
    failed = False
    for path in sorted(state_root(state_dir).glob('*.pending')):
        try:
            check_pending(path, call, webhook, execute)
        except Exception as error:
            # Do not log release notes, webhook URLs or raw network exceptions.
            print(f'Pending TestFlight announcement {path.stem} failed ({type(error).__name__}). '
                  'Check the webhook, receipt and channel.', file=sys.stderr)
            failed = True
    return int(failed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument('--build', help='Exact CFBundleVersion, never defaults to newest')
    target.add_argument('--queue', metavar='BUILD', help='Follow a Public Beta build submitted outside the release tool')
    target.add_argument('--pending', action='store_true', help='Check only explicitly queued public builds')
    target.add_argument('--visuals', metavar='BUILD', help='Check public changelog visuals offline in a source checkout')
    parser.add_argument('--execute', action='store_true', help='Queue or post to Discord, default previews only')
    parser.add_argument('--state-dir', help='Persistent shared receipt directory on the release machine')
    args = parser.parse_args()
    if args.visuals is not None:
        if args.execute or args.state_dir is not None:
            parser.error('--visuals is an offline source review, not a distribution command')
        # The installed announcement service intentionally contains no visual tooling.
        if not (Path(__file__).parent / 'release_visuals/render.py').is_file():
            parser.error('Run --visuals in the Mobile source checkout')
        from release_visuals.render import release_plan
        try:
            release_plan(args.visuals)
        except (OSError, ValueError) as error:
            parser.error(str(error))
        return 0
    from asc import call
    try:
        if args.pending:
            return drain_pending(call, load_webhook(), args.execute, args.state_dir)
        if args.execute and delegate(args.state_dir, '--queue' if args.queue else '--build',
                                     args.queue or args.build):
            return 0
        if args.queue is not None:
            follow_public_beta(args.queue, call, load_webhook(), args.execute, args.state_dir)
        else:
            announce(args.build, call, load_webhook(), args.execute, args.state_dir)
        return 0
    except ValueError as error:
        print(str(error), file=sys.stderr)
        return 1
    except Exception as error:
        print(f'TestFlight announcement failed ({type(error).__name__}). Inspect receipt and channel before retrying.', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main())
