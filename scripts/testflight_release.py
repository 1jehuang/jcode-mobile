#!/usr/bin/env python3
"""Preview or announce one TestFlight build or drain pending public releases."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import sys
import tempfile
from urllib.parse import urlencode, urlsplit

from post_discord_release import format_announcement, load_webhook, post_to_discord, webhook_url

APP = '6830033634'
REVIEW_STATES = {'WAITING_FOR_BETA_REVIEW', 'IN_BETA_REVIEW', 'BETA_APPROVED', 'READY_FOR_BETA_TESTING'}


class NotReady(ValueError):
    """Apple has not made this public release available yet."""


class BuildEnded(ValueError):
    """The build can no longer be distributed."""


def state_root(state_dir):
    return Path(state_dir or Path.home() / '.local/share/jcode-mobile/testflight-announcements')


def receipt_path(state_dir, bid):
    if not re.fullmatch(r'[a-zA-Z0-9-]+', bid):
        raise ValueError('Invalid App Store Connect build ID')
    return state_root(state_dir) / f'{bid}.json'


def job_data(build_number, webhook):
    # An override used during distribution must never silently fall back to a
    # different webhook in the service. Do not persist the URL or release notes.
    return {'build_number': build_number, 'webhook_sha256': hashlib.sha256(webhook.encode()).hexdigest()}


def queue_release(bid, build_number, webhook, state_dir=None):
    path = receipt_path(state_dir, bid).with_suffix('.pending')
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    data = job_data(build_number, webhook)
    # Publish a complete job atomically, never redirect an existing one.
    with tempfile.NamedTemporaryFile(dir=path.parent, mode='w', delete=False) as tmp:
        try:
            json.dump(data, tmp)
            tmp.flush()
            os.fsync(tmp.fileno())
            try:
                os.link(tmp.name, path)
            except FileExistsError:
                if json.loads(path.read_text()) != data:
                    raise ValueError('Queued release already has a different build or webhook') from None
        finally:
            Path(tmp.name).unlink(missing_ok=True)
    return path


def cancel_pending(bid, state_dir=None):
    receipt_path(state_dir, bid).with_suffix('.pending').unlink(missing_ok=True)


def load_release(build_number, call, *, queued_id=None, for_queue=False):
    def get_page(path):
        status, response = call('GET', path)
        if status != 200:
            raise ValueError(f'App Store Connect read failed (HTTP {status})')
        return response

    def get(path):
        return get_page(path)['data']

    def all_items(path):
        seen = set()
        while path:
            if path in seen:
                raise ValueError('App Store Connect pagination loop')
            seen.add(path)
            page = get_page(path)
            yield from page['data']
            next_url = page.get('links', {}).get('next')
            if next_url:
                parts = urlsplit(next_url)
                if parts.scheme != 'https' or parts.netloc != 'api.appstoreconnect.apple.com':
                    raise ValueError('Unexpected App Store Connect pagination URL')
                path = parts.path + ('?' + parts.query if parts.query else '')
            else:
                path = None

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
    groups = all_items(f'/v1/apps/{APP}/betaGroups')
    group = next((g for g in groups if g['attributes'].get('name') == 'Public Beta'), None)
    if not group or group['attributes'].get('publicLinkEnabled') is not True:
        raise ValueError('Public Beta group has no enabled public link')
    link = group['attributes'].get('publicLink', '')
    parts = urlsplit(link)
    if (parts.scheme != 'https' or parts.netloc != 'testflight.apple.com'
            or not re.fullmatch(r'/join/[a-zA-Z0-9]+', parts.path) or parts.query or parts.fragment):
        raise ValueError('Invalid TestFlight public link')
    members = all_items(f"/v1/betaGroups/{group['id']}/relationships/builds?limit=200")
    if not any(member['id'] == bid for member in members):
        raise NotReady('Build has not been assigned to the Public Beta group')
    return {'build_id': bid, 'build_number': attrs['version'], 'version': version,
            'notes': notes, 'public_link': link}


def format_message(release):
    return format_announcement(
        version=f"{release['version']} (build {release['build_number']})",
        channel='iOS TestFlight beta', notes=release['notes'],
        label='Join the TestFlight beta', link=release['public_link'])


def follow_public_beta(build_number, call, webhook=None, execute=False, state_dir=None):
    """Adopt a specific externally submitted build without redistributing it."""
    release = load_release(build_number, call, for_queue=True)
    content = format_message(release)
    if not execute:
        print('Preview only. Delivery waits for verified external availability.')
        print(content)
        return
    if not webhook:
        raise ValueError('Missing DISCORD_RELEASE_WEBHOOK')
    webhook_url(webhook)
    job = queue_release(release['build_id'], build_number, webhook, state_dir)
    check_pending(job, call, webhook, execute=True)


def announce(build_number, call, webhook=None, execute=False, state_dir=None, *, queued_id=None):
    release = load_release(build_number, call, queued_id=queued_id)
    bid = release['build_id']
    content = format_message(release)
    if not execute:
        print(content)
        return
    if not webhook:
        raise ValueError('Missing DISCORD_RELEASE_WEBHOOK')
    webhook_url(webhook)  # A bad URL is not an uncertain delivery.
    receipt = receipt_path(state_dir, bid)
    receipt.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    if queued_id is not None:
        # Distribution may have been cancelled or redirected during Apple reads.
        pending = receipt.with_suffix('.pending')
        if not pending.exists() or json.loads(pending.read_text()) != job_data(build_number, webhook):
            raise ValueError('Queued announcement cancelled or webhook configuration changed')
    record = {**release, 'state': 'posting_uncertain'}
    try:
        # Exclusive creation is a cross-process lock and a durable retry barrier.
        fd = os.open(receipt, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    except FileExistsError:
        saved = json.loads(receipt.read_text())
        if saved.get('state') == 'announced':
            print(f"TestFlight build {build_number} already announced, skipping")
            return
        raise ValueError('Previous post may have succeeded. Inspect Discord and receipt before retrying') from None
    with os.fdopen(fd, 'w') as handle:
        json.dump(record, handle, indent=2)
        handle.flush()
        os.fsync(handle.fileno())
    # Do not automatically retry an ambiguous timeout, even across invocations.
    message_id = post_to_discord(webhook, content)
    record.update(state='announced', message_id=str(message_id))
    with receipt.open('w') as handle:
        json.dump(record, handle, indent=2)
        handle.flush()
        os.fsync(handle.fileno())
    print(f'Posted TestFlight build {build_number} as Discord message {message_id}')
    return message_id


def check_pending(path, call, webhook, execute):
    """Retry eligibility checks only, never an unacknowledged Discord POST."""
    receipt = receipt_path(path.parent, path.stem)
    try:
        if receipt.exists():
            if json.loads(receipt.read_text()).get('state') != 'announced':
                raise ValueError('Inspect uncertain Discord delivery before retrying')
            return
        data = json.loads(path.read_text())
        number = data['build_number']
        if not re.fullmatch(r'[0-9]+(?:\.[0-9]+){0,2}', number):
            raise ValueError('Invalid queued TestFlight build number')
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
        # Once a receipt exists, even posting_uncertain, the timer is done.
        if execute and receipt.exists():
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
