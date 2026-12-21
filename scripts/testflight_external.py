#!/usr/bin/env python3
"""Reconcile Jcode iOS uploads with Public Beta on the designated release host.

Apple's feed is the queue. Never advance a latest-build cursor, reuse Apple's
private tester notes, or interpret a successful submission as tester access.
"""
import argparse
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone
import fcntl
import json
import re
import socket
import sys
from urllib.parse import urlencode

import asc_public_beta as beta
import discord_media
import testflight_release as tf


FEED = {
    'filter[app]': tf.APP, 'filter[processingState]': 'VALID', 'filter[expired]': 'false',
    'filter[preReleaseVersion.platform]': 'IOS', 'sort': '-uploadedDate', 'limit': 25,
    'include': 'buildBetaDetail,preReleaseVersion,betaAppReviewSubmission',
    'fields[builds]': 'version,expired,uploadedDate,processingState,buildAudienceType,'
                      'buildBetaDetail,preReleaseVersion,betaAppReviewSubmission',
    'fields[preReleaseVersions]': 'platform,version',
    'fields[buildBetaDetails]': 'internalBuildState,externalBuildState,autoNotifyEnabled',
    'fields[betaAppReviewSubmissions]': 'betaReviewState,submittedDate',
}
READY = 'READY_FOR_BETA_SUBMISSION'
LIVE = 'IN_BETA_TESTING'
FALLBACK = ('Please try signing in, starting a chat and sending a task. '
            'Report any issues through TestFlight.')


class Blocked(ValueError):
    """A safe diagnostic, never containing Apple response bodies or tester notes."""


class Hold(Blocked):
    """Human review needed for this build, not the rest of the queue."""


class InvalidRequest(Blocked):
    """Apple explicitly rejected the metadata or submission for this build."""


def timestamp(value):
    result = datetime.fromisoformat(value.replace('Z', '+00:00'))
    if result.tzinfo is None:
        raise Blocked('Missing time zone')
    return result


def resource_id(obj, kind):
    if obj['type'] != kind or not re.fullmatch(r'[A-Za-z0-9-]+', obj['id']):
        raise Blocked('Unexpected App Store Connect resource')
    return obj['id']


@dataclass(frozen=True)
class Build:
    bid: str
    number: str
    uploaded: datetime
    version: str
    audience: str
    internal: str
    external: str
    notify: bool
    review: str
    submitted: str

    def pending(self):
        return (self.review in ('WAITING_FOR_REVIEW', 'IN_REVIEW') or
                self.external in ('WAITING_FOR_BETA_REVIEW', 'IN_BETA_REVIEW'))


def builds(call, number=None):
    params = dict(FEED)
    if number:
        params['filter[version]'] = number
    result = {}
    total = None
    for page in tf.pages(call, '/v1/builds?' + urlencode(params)):
        count = page['meta']['paging']['total']
        if total is not None and total != count:
            raise Blocked('Upload history changed during scan. Retry next poll.')
        total = count
        included = {(i['type'], i['id']): i['attributes'] for i in page.get('included', [])}
        for item in page['data']:
            bid = resource_id(item, 'builds')
            attrs = item['attributes']
            rel = item['relationships']

            def related(key, kind):
                ref = rel[key]['data']
                if ref is None and key == 'betaAppReviewSubmission':
                    return {}
                return included[kind, resource_id(ref, kind)]

            platform = related('preReleaseVersion', 'preReleaseVersions')
            if (bid in result or platform['platform'] != 'IOS' or attrs['expired'] is not False
                    or attrs['processingState'] != 'VALID' or not tf.BUILD_NUMBER.fullmatch(attrs['version'])):
                raise Blocked('Unexpected or duplicate iOS build in Apple response')
            detail = related('buildBetaDetail', 'buildBetaDetails')
            review = related('betaAppReviewSubmission', 'betaAppReviewSubmissions')
            result[bid] = Build(bid, attrs['version'], timestamp(attrs['uploadedDate']),
                                platform['version'], attrs.get('buildAudienceType'), detail.get('internalBuildState'),
                                detail.get('externalBuildState'), detail.get('autoNotifyEnabled'),
                                review.get('betaReviewState'), review.get('submittedDate'))
    if len(result) != total:
        raise Blocked('Incomplete Apple build inventory')
    return sorted(result.values(), key=lambda b: (b.uploaded, b.bid))


def members(call, group_id):
    path = f'/v1/betaGroups/{group_id}/relationships/builds?limit=200'
    return {resource_id(b, 'builds') for page in tf.pages(call, path) for b in page['data']}


def public_notes(root, build):
    # Only the build-bound, public-safe summary. No attachments, private test
    # metadata, or internal benchmark section. A Discord skip is not a beta hold.
    path = root / f'build-{build.number}.notes'
    if tf.opted_out(tf.receipt_path(root, build.bid), build.number) or not path.exists():
        return FALLBACK
    try:
        with path.open('rb') as stream:
            bundle = discord_media.read_bundle(stream)
        if set(bundle) != {'notes'}:
            discord_media.unpack(bundle, build.number)
        notes = re.sub(r'<!--.*?-->', '', bundle['notes'], flags=re.DOTALL)
        if not notes.strip() or len(notes) > 4000 or '<!--' in notes:
            raise ValueError
        return notes.split('**Performance**', 1)[0].strip() or FALLBACK
    except (KeyError, TypeError, ValueError):
        raise Hold('Invalid staged public summary') from None


def ensure_notes(call, bid, notes, execute):
    path = f'/v1/builds/{bid}/betaBuildLocalizations'
    localizations = [loc for page in tf.pages(call, path) for loc in page['data']]
    en = []
    for loc in localizations:
        resource_id(loc, 'betaBuildLocalizations')
        a = loc['attributes']
        if a['locale'] == 'en-US':
            en.append(loc)
        existing = (a.get('whatsNew') or '').strip()
        if existing and (a['locale'] != 'en-US' or existing != notes):
            raise Hold('Existing Apple notes require manual review')
    if len(en) > 1:
        raise Hold('Multiple en-US localizations')
    if execute and not (en and (en[0]['attributes'].get('whatsNew') or '').strip()):
        checked(beta.set_notes(call, bid, en[0] if en else None, notes), 'Set What to Test')


def checked(response, action):
    status, _ = response
    if status == 422:
        raise InvalidRequest(f'{action} failed validation (HTTP 422)')
    if not 200 <= status < 300:
        raise Blocked(f'{action} failed (HTTP {status}). Recheck on next poll.')


def distribute(root, call, build, config, execute, clock):
    # Recheck the exact app-scoped binary, including eligibility, immediately
    # before writing. Never publish another upload with the same build number.
    if builds(call, build.number) != [build]:
        raise Hold('Ambiguous build or Apple status changed')
    bid, group = build.bid, config['group']
    notes = public_notes(root, build)
    ensure_notes(call, bid, notes, execute)
    if not execute:
        print(f'Preview: submit {build.number} to Public Beta ({len(notes)} characters)')
        return
    if bid not in members(call, group):
        checked(beta.add_to_group(call, bid, group), 'Add to Public Beta')
        if bid not in members(call, group):
            raise Blocked('Waiting for Apple to confirm Public Beta membership')
    # Adding a build can coincide with submission from another client. Never
    # resubmit a waiting, approved, rejected or already available binary.
    status, response = call('GET', f'/v1/builds/{bid}/betaAppReviewSubmission')
    if status not in (200, 404):
        raise Blocked(f'Cannot confirm review state (HTTP {status})')
    if status == 200 and response['data'] is not None:
        config['attempts'].setdefault(bid, clock().isoformat())
        config['acknowledged'].append(bid)
        tf.save_state(root / 'external/config.json', config, replace=True)
        print(f'{build.number}: review already exists')
        return
    detail = tf.get_page(call, f'/v1/builds/{bid}/buildBetaDetail')['data']['attributes']
    if detail['externalBuildState'] != READY or detail['autoNotifyEnabled'] is not True:
        raise Blocked('Apple distribution status changed')
    # Reserve before POST. A lost response or process death must not immediately
    # replay the submission or lose its place in the rolling 24-hour budget.
    if bid in config['attempts']:
        config['previous'].append(config['attempts'][bid])
    config['attempts'][bid] = clock().isoformat()
    tf.save_state(root / 'external/config.json', config, replace=True)
    checked(beta.submit_review(call, bid), 'Submit beta review')
    # A successful response is definitive even if a later GET is stale.
    config['attempts'][bid] = clock().isoformat()
    config['acknowledged'].append(bid)
    tf.save_state(root / 'external/config.json', config, replace=True)
    print(f'{build.number}: submitted to TestFlight review. External access not yet confirmed.')


def run(root, call, *, enable=False, include_from=None, execute=False, now=None):
    if not (root / 'watch').is_file() or (root / 'managed-host').exists():
        raise Blocked('Only the designated release host can manage Public Beta')
    # Independent of the read-only Discord service. Serialize preview, setup and
    # timer invocations on this host without creating any files in preview mode.
    with (root / 'watch').open('rb') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return reconcile(root, call, enable, include_from, execute, lambda: now or datetime.now(timezone.utc))


def reconcile(root, call, enable, include_from, execute, clock):
    now = clock()
    path = root / 'external/config.json'
    if enable and path.exists():
        raise Blocked('Already enabled. Do not reset the boundary.')
    if not enable and not path.is_file():
        raise Blocked('Not enabled')
    group = tf.public_group(call)
    gid = resource_id(group, 'betaGroups')
    if group['attributes']['isInternalGroup'] is not False:
        raise Blocked('Public Beta is not an external group')
    all_builds = builds(call)
    if enable:
        config = {'app': tf.APP, 'group': gid, 'since': now.isoformat(),
                  'attempts': {}, 'previous': [], 'acknowledged': []}
        if include_from:
            matches = [b for b in all_builds if b.number == include_from]
            if len(matches) != 1:
                raise Blocked('Expected one exact initial iOS build')
            config.update(since=matches[0].uploaded.isoformat(), include_id=matches[0].bid)
    else:
        config = json.loads(path.read_text())
        if config['app'] != tf.APP or config['group'] != gid:
            raise Blocked('Configured app or Public Beta group changed')
    since = timestamp(config['since'])
    current = [b for b in all_builds if b.uploaded > since or
               (b.uploaded == since and b.bid == config.get('include_id'))]
    assigned = members(call, gid)
    busy = {b.version for b in all_builds if b.pending()}
    attempts = config['attempts']
    acknowledged = set(config['acknowledged'])
    cutoff = now - timedelta(days=1)
    config['previous'] = [t for t in config['previous'] if timestamp(t) > cutoff]
    # Review capacity is app-wide. An older upload can be submitted by hand
    # today without becoming eligible for automatic distribution.
    for b in all_builds:
        if b.submitted and timestamp(b.submitted) > timestamp(attempts.get(b.bid, cutoff.isoformat())):
            attempts[b.bid] = b.submitted
        if (not b.review and b.bid in attempts and b.external == READY
                and now - timestamp(attempts[b.bid]) < timedelta(minutes=30)):
            busy.add(b.version)  # Unknown POST result, even if an earlier upload just finished processing.
            print(f'{b.number}: allowing time for Apple to reconcile the last request')
    ready = []
    live = 0
    for b in current:
        # Apple may omit submittedDate even on a newly approved submission.
        if b.review:
            attempts.setdefault(b.bid, b.submitted or now.isoformat())
            acknowledged.add(b.bid)
        if b.external == LIVE and b.bid in assigned:
            live += 1
            if not execute:
                print(f'{b.number}: live in Public Beta')
        elif (path.parent / f'hold-{b.number}').exists():
            print(f'{b.number}: held by operator')
        elif b.pending():
            print(f'{b.number}: in review')
        elif b.bid in acknowledged and b.external == READY:
            print(f'{b.number}: review acknowledged, awaiting Apple state. Not resubmitting.')
        elif (b.audience == 'APP_STORE_ELIGIBLE' and b.internal == LIVE and b.external == READY
              and b.review is None and b.notify is True):
            ready.append(b)
        else:
            print(f'{b.number}: needs attention ({b.audience}, {b.external}, notify={b.notify}, '
                  f'review={b.review}, assigned={b.bid in assigned})')
    config['acknowledged'] = sorted(acknowledged)
    recent = sum(timestamp(t) > cutoff for t in attempts.values()) + len(config['previous'])
    print(f'Public Beta since {config["since"]}: {live}/{len(current)} live, '
          f'{len(ready)} queued, {recent}/6 recent submissions or reservations')
    if execute and (enable or json.loads(path.read_text()) != config):
        tf.save_state(path, config, replace=not enable)
    if enable or not ready:
        return
    if recent >= 6:
        print('Waiting for TestFlight review capacity')
        return
    for b in ready:
        if b.version in busy:
            continue
        # Give the independent five-minute announcement watcher a chance to
        # capture internal availability. Discord must not gate beta access.
        receipt = tf.receipt_path(root, b.bid)
        if (now - b.uploaded < timedelta(minutes=6) and not receipt.exists()
                and not tf.opted_out(receipt, b.number)):
            print(f'{b.number}: waiting one announcement interval')
            continue
        try:
            distribute(root, call, b, config, execute, clock)
        except InvalidRequest as exc:
            tf.save_state(path.parent / f'hold-{b.number}', {'reason': str(exc)})
            raise Blocked(f'{b.number}: held until resolved: {exc}') from None
        except Hold as exc:
            print(f'{b.number}: needs attention: {exc}', file=sys.stderr)
            continue
        except Blocked as exc:
            raise Blocked(f'{b.number}: {exc}') from None
        return  # At most one new submission per tick, oldest eligible first.


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument('--enable', action='store_true', help='Pin the group and upload boundary, no Apple writes')
    action.add_argument('--poll', action='store_true', help='Check external access and select one eligible build')
    parser.add_argument('--include-from', metavar='BUILD', help='Explicitly include this upload and later ones at setup')
    parser.add_argument('--execute', action='store_true', help='Commit setup or perform the planned Apple changes')
    args = parser.parse_args(argv)
    if args.include_from is not None and (not args.enable or not tf.BUILD_NUMBER.fullmatch(args.include_from)):
        parser.error('--include-from requires --enable and an exact build number')
    socket.setdefaulttimeout(25)
    try:
        run(tf.state_root(None), beta.call, enable=args.enable, include_from=args.include_from, execute=args.execute)
    except Blocked as exc:
        sys.exit(str(exc))
    except Exception as exc:
        sys.exit(f'Public Beta check failed ({type(exc).__name__}). Reconcile Apple state before retrying.')


if __name__ == '__main__':
    main()
