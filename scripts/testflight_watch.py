#!/usr/bin/env python3
"""Discover newly available iOS TestFlight builds on one designated release host."""
import argparse
from datetime import datetime, timezone
import json
import sys
from urllib.parse import urlencode

import discord_media
from post_discord_release import format_announcement, load_webhook, webhook_url
import testflight_release as tf

# A bounded page keeps the included relationships below Apple's separate limits.
FEED = '/v1/builds?' + urlencode({
    'filter[app]': tf.APP, 'filter[processingState]': 'VALID', 'filter[expired]': 'false',
    'sort': '-uploadedDate', 'limit': 25, 'include': 'buildBetaDetail,preReleaseVersion',
    'fields[builds]': 'version,expired,uploadedDate,processingState,buildBetaDetail,preReleaseVersion',
    'fields[preReleaseVersions]': 'version,platform',
    'fields[buildBetaDetails]': 'internalBuildState,externalBuildState',
})


def upload_time(build):
    return datetime.fromisoformat(build['attributes']['uploadedDate'].replace('Z', '+00:00'))


def enable(root, call, webhook, execute=False, include_current=None):
    """Start from now, optionally including one explicitly chosen current build."""
    if (root / 'managed-host').exists() or (root / 'watch').exists():
        raise ValueError('This host is already configured. Do not reset the discovery boundary.')
    if not webhook:
        raise ValueError('Missing Discord release webhook')
    webhook_url(webhook)
    since = datetime.now(timezone.utc)
    builds = tf.get_page(call, FEED)['data']
    config = {'since': since.isoformat(), 'webhook_sha256': tf.webhook_hash(webhook)}
    if include_current:
        if not builds or builds[0]['attributes']['version'] != include_current:
            raise ValueError('Only the current processed build may be included at setup')
        config['include_id'] = builds[0]['id']
        config['since'] = upload_time(builds[0]).isoformat()
    print(f"Watching iOS uploads after {config['since']}" +
          (f' and current build {include_current}' if include_current else ''))
    if execute:
        tf.save_state(root / 'watch', config)
    return config


def prepare(root, number, notes=None, *, bundle=None, execute=False):
    """Stage approved Discord copy and optional comparison cards as one atomic file."""
    if not number or not tf.BUILD_NUMBER.fullmatch(number):
        raise ValueError('Invalid TestFlight build number')
    if bundle is not None:
        if notes is not None:
            raise ValueError('The visual bundle already includes its notes')
        media = discord_media.unpack(bundle, number)
        notes = bundle['notes']
        if not execute:
            if 'no_visual' in bundle:
                print(discord_media.annotated_notes(notes, bundle['no_visual']))
            discord_media.preview(media)
    if notes is not None:
        notes = notes.strip()
        if not notes or len(notes) > 4000:
            raise ValueError('Provide 1 to 4000 characters of public-safe Discord notes')
        format_announcement(version='preview', channel='preview', notes=notes)
    action = '--skip' if notes is None else '--prepare'
    if bundle is not None:
        action = '--prepare-visuals'
    if execute:
        if tf.delegate(root, action, number, notes=json.dumps(bundle) if bundle else notes):
            return
        if not (root / 'watch').is_file():
            raise ValueError('Stage notes and opt-outs on the configured TestFlight watcher or its managed client')
        suffix = 'skip' if notes is None else 'notes'
        path = root / f'build-{number}.{suffix}'
        if bundle and path.is_file():
            with path.open('rb') as stream:
                prior = discord_media.read_bundle(stream)
            if 'ipa_sha256' in prior and prior['ipa_sha256'] != bundle.get('ipa_sha256'):
                raise ValueError('Visuals are for a different signed IPA than the staged build')
        tf.save_state(path, bundle or {'notes': notes}, replace=True)
    print(f'Discord {action} for TestFlight build {number}')


def candidates(call, config):
    # Re-read the whole active window, not just the latest number. Uploads can
    # finish out of order, and any internal build may later become public.
    since = datetime.fromisoformat(config['since'])
    for page in tf.pages(call, FEED):
        included = {(item['type'], item['id']): item['attributes']
                    for item in page.get('included', [])}
        for build in page['data']:
            uploaded = upload_time(build)
            if uploaded < since:
                return
            if uploaded == since and build['id'] != config.get('include_id'):
                continue
            attrs = build['attributes']
            if attrs.get('processingState') != 'VALID' or attrs.get('expired') is not False:
                continue
            yield build, included


def check_build(root, build, included, call, webhook, execute):
    bid, number = build['id'], build['attributes']['version']
    path = tf.receipt_path(root, bid)
    if tf.opted_out(path, number) or path.with_suffix('.pending').exists():
        return  # Explicit publication jobs own this release until review clears.
    previous = json.loads(path.read_text()) if path.exists() else None
    if previous is not None and previous.get('state') != 'announced':
        raise ValueError('Uncertain delivery requires manual inspection')

    def related(name, kind):
        ref = build['relationships'][name]['data']
        if ref['type'] != kind:
            raise ValueError('Unexpected Apple relationship')
        return included[kind, ref['id']]

    version = related('preReleaseVersion', 'preReleaseVersions')
    if version.get('platform') != 'IOS' or not tf.BUILD_NUMBER.fullmatch(version['version']):
        return
    detail = related('buildBetaDetail', 'buildBetaDetails')
    external = detail.get('externalBuildState')
    refresh = previous is not None
    if external == 'IN_BETA_TESTING':
        refresh = refresh and previous.get('audience') != 'internal'
        media = discord_media.public_media(number, root=root) if refresh else {}
        if refresh and previous.get('native_ui') and not media.get('files'):
            return  # A missing bundle or a late website gallery must not evict native clips.
        if refresh and (not media or previous.get('visuals_sha256') == discord_media.fingerprint(media)):
            return  # No new pictures. Avoid re-reading every release from Apple.
        # Even a build live in some other external group is not necessarily a
        # public release. Recheck the exact ID, English notes, link and membership.
        release = tf.load_release(number, call, queued_id=bid)
    elif (detail.get('internalBuildState') == 'IN_BETA_TESTING'
          and external == 'READY_FOR_BETA_SUBMISSION'):
        if previous and previous.get('audience') != 'internal':
            return  # Never downgrade an announcement.
        # Never copy private tester notes, commit messages, or build logs to Discord.
        notes_file = root / f'build-{number}.notes'
        staged = {'notes': ''}
        if notes_file.exists():
            with notes_file.open('rb') as stream:
                staged = discord_media.read_bundle(stream)
        media = {} if set(staged) == {'notes'} else discord_media.unpack(staged, number)
        if refresh and (not media or previous.get('visuals_sha256') == discord_media.fingerprint(media)):
            return
        release = {'build_id': bid, 'build_number': number, 'version': version['version'],
                   'audience': 'internal', 'notes': staged['notes']}
        if 'no_visual' in staged:
            release['no_visual'] = staged['no_visual']
    else:
        return
    if execute:
        # Public files are resolved again from the reviewed bundle under the delivery lock.
        tf.deliver(release, tf.format_message(release), webhook, root, media=None if release.get('public_link') else media,
                   visuals_only=refresh)
    else:
        if refresh:
            print(f"Update comparisons only on Discord message {previous['message_id']}")
        if release.get('public_link'):
            tf.preview_public(release, root)
        else:
            print(tf.format_message(release))
            discord_media.preview(media)


def poll(root, call, webhook, execute=False, *, config=None):
    if config is None:
        if not (root / 'watch').exists():
            return 0  # Other hosts still service only their explicit public queues.
        config = json.loads((root / 'watch').read_text())
    if (root / 'managed-host').exists() or not webhook or config['webhook_sha256'] != tf.webhook_hash(webhook):
        raise ValueError('Wrong announcement host or changed Discord webhook')
    failed = False
    builds = list(candidates(call, config))
    for build, included in reversed(builds):
        try:
            check_build(root, build, included, call, webhook, execute)
        except tf.NotReady:
            continue
        except Exception as error:
            print(f"TestFlight check for {build['id']} failed ({type(error).__name__}). "
                  'Inspect eligibility, receipt and channel.', file=sys.stderr)
            failed = True
    print(f'Checked {len(builds)} TestFlight builds in the announcement window')
    return int(failed)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument('--enable', action='store_true', help='Start watching future uploads on this host')
    action.add_argument('--poll', action='store_true', help='Drain the public queue and check for new builds')
    action.add_argument('--prepare', metavar='BUILD', help='Stage public-safe internal summary from stdin')
    action.add_argument('--prepare-visuals', metavar='BUILD', help='Stage reviewed JSON with notes, item reasons and optional media')
    action.add_argument('--skip', metavar='BUILD', help='Suppress this build before upload')
    parser.add_argument('--include-current', metavar='BUILD', help='Also include this exact latest build at setup')
    parser.add_argument('--state-dir')
    parser.add_argument('--execute', action='store_true', help='Allow state changes and Discord delivery')
    args = parser.parse_args(argv)
    if args.include_current and not args.enable:
        parser.error('--include-current requires --enable')
    if not args.execute:
        print('Preview only. No state changes or Discord sends.')
    root = tf.state_root(args.state_dir)
    try:
        if args.prepare_visuals is not None:
            bundle = discord_media.read_bundle(sys.stdin)
            if not isinstance(bundle, dict):
                raise ValueError('Expected a reviewed comparison bundle')
            prepare(root, args.prepare_visuals, bundle=bundle, execute=args.execute)
            return 0
        if args.prepare is not None or args.skip is not None:
            notes = sys.stdin.read(4001) if args.prepare is not None else None
            prepare(root, args.prepare or args.skip, notes, execute=args.execute)
            return 0
        from asc import call
        webhook = load_webhook()
        if args.enable:
            config = enable(root, call, webhook, args.execute, args.include_current)
            if not args.execute:
                return poll(root, call, webhook, config=config)
            return 0
        result = tf.drain_pending(call, webhook, args.execute, root)
        return max(result, poll(root, call, webhook, args.execute))
    except ValueError as error:
        print(str(error), file=sys.stderr)
    except Exception as error:
        print(f'TestFlight watcher failed ({type(error).__name__}). Check host and receipt state.', file=sys.stderr)
    return 1


if __name__ == '__main__':
    sys.exit(main())
