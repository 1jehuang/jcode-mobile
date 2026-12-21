#!/usr/bin/env python3
"""Announce a published Jcode Mobile GitHub release. Dry-run unless --execute."""
import argparse
import json
import os
from pathlib import Path
import re
import stat
import sys
import urllib.parse
import urllib.request
import uuid

import discord_media

MARKER = 'jcode-mobile-discord-announced'
LIMIT = 2000
SECTION = re.compile(r'^(?:#{1,6}[ \t]+.+|\*\*.+\*\*:?)[ \t]*$', re.MULTILINE)


def load_webhook():
    """Load an environment override or a private release-machine config file."""
    if 'DISCORD_RELEASE_WEBHOOK' in os.environ:
        return os.environ['DISCORD_RELEASE_WEBHOOK']
    path = Path(os.environ.get('XDG_CONFIG_HOME', Path.home() / '.config')) / 'jcode-mobile' / 'discord-release-webhook'
    try:
        # NOFOLLOW rejects symlinks. NONBLOCK avoids hanging on a FIFO before
        # fstat can reject it. Validate the opened file, not a racy path stat.
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except FileNotFoundError:
        return None
    except OSError:
        raise ValueError('Cannot securely open Discord webhook config') from None
    try:
        with os.fdopen(fd, 'r', encoding='utf-8') as handle:
            info = os.fstat(handle.fileno())
            if (not stat.S_ISREG(info.st_mode) or info.st_mode & 0o077
                    or info.st_uid != os.getuid()):
                raise ValueError('Discord webhook config must be an owner-only regular file owned by this user')
            webhook = handle.read().strip()
    except (OSError, UnicodeError):
        raise ValueError('Cannot read Discord webhook config as UTF-8') from None
    if not webhook:
        raise ValueError('Discord webhook config must not be empty')
    return webhook


def marker(tag):
    return f'<!-- {MARKER}:{tag} -->'


def pending_marker(tag):
    return f'<!-- jcode-mobile-discord-pending:{tag} -->'


def _fit_notes(notes, budget):
    encoded = notes.encode('utf-16-le')
    if len(encoded) <= budget * 2:
        return notes
    # Reserve the ellipsis and drop a trailing half of a surrogate pair.
    excerpt = encoded[:(budget - 1) * 2].decode('utf-16-le', errors='ignore')
    complete, _, last = excerpt.rpartition('\n')
    complete = complete.rstrip()
    while complete and SECTION.fullmatch(complete.rpartition('\n')[2]):
        complete = complete.rpartition('\n')[0].rstrip()
    if complete:
        return complete + '\n…'
    # A single oversized line: prefer a whole word, but keep more than a list marker.
    words = last.rpartition(' ')[0]
    if words and words not in ('-', '*', '+') and not notes[len(excerpt)].isspace():
        excerpt = excerpt[:-len(last)] + words
    return excerpt.rstrip() + '…'


def format_announcement(*, version, channel, notes, label=None, link=None):
    """Fit one Mobile announcement, always preserving the heading and destination."""
    notes = re.sub(r'<!--.*?-->', '', notes, flags=re.DOTALL).strip().replace('\r\n', '\n')
    if not notes:
        raise ValueError('Release must contain release notes before announcing')
    prefix = f'## Jcode Mobile {version}\n{channel}\n\n'
    if not SECTION.search(notes):
        prefix += '**What changed**\n'
        if not re.search(r'^(?:\d+[.)]\s|>|```)', notes, re.MULTILINE):
            lines = (line.strip() for line in notes.splitlines())
            notes = '\n'.join('- ' + re.sub(r'^(?:[-*+]\s+|•\s*)', '', line)
                              for line in lines if line)
    suffix = f'\n\n[{label}](<{link}>)' if link is not None else ''
    budget = LIMIT - len((prefix + suffix).encode('utf-16-le')) // 2
    if budget < 1:
        raise ValueError('Build metadata is too long for Discord')
    return prefix + _fit_notes(notes, budget) + suffix


def format_message(release):
    link = release['html_url']
    if len(link) > 500:
        raise ValueError('Release URL is too long')
    return format_announcement(
        version=release['tag_name'][:120],
        channel='GitHub release' + (' (beta)' if release.get('prerelease') else ''),
        notes=release.get('body') or '', label='Download & release notes', link=link)


def github_request(repository, path, token, payload=None):
    request = urllib.request.Request(
        f'https://api.github.com/repos/{repository}/releases/{path}',
        data=None if payload is None else json.dumps(payload).encode(),
        method='GET' if payload is None else 'PATCH',
        headers={'Authorization': f'Bearer {token}', 'Accept': 'application/vnd.github+json',
                 'Content-Type': 'application/json', 'User-Agent': 'jcode-mobile-release-bot'})
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def webhook_url(webhook):
    try:
        parts = urllib.parse.urlsplit(webhook)
    except ValueError:
        raise ValueError('Expected a Discord HTTPS webhook URL') from None
    if (parts.scheme != 'https' or parts.netloc not in ('discord.com', 'discordapp.com')
            or not re.fullmatch(r'/api/webhooks/[0-9]+/[^/\s]+', parts.path)):
        raise ValueError('Expected a Discord HTTPS webhook URL')
    query = [(key, value) for key, value in urllib.parse.parse_qsl(parts.query) if key != 'wait']
    return urllib.parse.urlunsplit((parts.scheme, parts.netloc, parts.path,
                                   urllib.parse.urlencode(query + [('wait', 'true')]), ''))


def _multipart(payload, files):
    boundary = '----mobile-' + uuid.uuid4().hex
    chunks = [f'--{boundary}\r\nContent-Disposition: form-data; name="payload_json"\r\n'
              'Content-Type: application/json\r\n\r\n'.encode(), json.dumps(payload).encode()]
    for index, (name, data) in enumerate(files):
        if not re.fullmatch(r'[a-z0-9-]+\.(?:png|mp4)', name):
            raise ValueError('Invalid comparison file name')
        mime = 'video/mp4' if name.endswith('.mp4') else 'image/png'
        chunks.extend([f'\r\n--{boundary}\r\nContent-Disposition: form-data; name="files[{index}]"; '
                       f'filename="{name}"\r\nContent-Type: {mime}\r\n\r\n'.encode(), data])
    chunks.append(f'\r\n--{boundary}--\r\n'.encode())
    return b''.join(chunks), f'multipart/form-data; boundary={boundary}'


def _discord_request(url, method, content, *, embeds=None, files=None, videos=None, retain=None):
    payload = {'allowed_mentions': {'parse': []}}
    if retain is not None and (method != 'PATCH' or content is None or
                               any(v is not None for v in (embeds, files, videos))):
        raise ValueError('Retaining comparisons requires a content-only message edit')
    if content is not None:
        payload['content'] = content
    if embeds is not None:
        payload['embeds'] = embeds
    # Passing [] explicitly removes the old files during a public promotion.
    # PATCH with files but without this list would append duplicates on retry.
    if files is not None or videos:
        # File order follows the review, not the PNG-only embed order.
        descriptions = {e['image']['url'].removeprefix('attachment://'): e['description']
                        for e in embeds or [] if e['image']['url'].startswith('attachment://')}
        descriptions.update({v['filename']: v['description'] for v in videos or []})
        if (files is None or len(files) != len(descriptions)
                or descriptions.keys() != {name for name, _ in files}):
            raise ValueError('Comparison files and descriptions do not match')
        payload['attachments'] = [{'id': i, 'filename': name, 'description': descriptions[name]}
                                  for i, (name, _) in enumerate(files)]
    data, mime = _multipart(payload, files) if files else (json.dumps(payload).encode(), 'application/json')
    request = urllib.request.Request(url, method=method, data=data,
                                     headers={'Content-Type': mime, 'User-Agent': 'jcode-mobile-release-bot'})
    with urllib.request.urlopen(request, timeout=30) as response:
        message = json.load(response)
    if not isinstance(message, dict) or not message.get('id'):
        raise ValueError('Discord did not acknowledge the announcement. Inspect channel before retrying')
    if retain is not None:
        # Omit attachments and embeds from the PATCH so their CDN identities
        # survive. Still require Discord to confirm every expected card and clip.
        embeds, videos = retain['embeds'], retain.get('videos')
        if message.get('content') != content:
            raise ValueError('Discord did not confirm the new announcement text')
    if (embeds is not None or videos) and not discord_media.matches(message, embeds or [], videos):
        raise ValueError('Discord did not acknowledge the reviewed comparisons')
    if files == [] and message.get('attachments') != []:
        raise ValueError('Discord did not remove the internal files')
    return message['id']


def post_to_discord(webhook, content, **media):
    return _discord_request(webhook_url(webhook), 'POST', content, **media)


def _message_url(webhook, message_id):
    message_id = str(message_id)
    if not re.fullmatch(r'[0-9]+', message_id):
        raise ValueError('Expected a numeric Discord message ID')
    parts = urllib.parse.urlsplit(webhook_url(webhook))
    query = [(key, value) for key, value in urllib.parse.parse_qsl(parts.query) if key == 'thread_id']
    url = parts._replace(path=f'{parts.path}/messages/{message_id}', query=urllib.parse.urlencode(query))
    return url.geturl()


def read_discord_message(webhook, message_id):
    request = urllib.request.Request(_message_url(webhook, message_id),
                                     headers={'User-Agent': 'jcode-mobile-release-bot'})
    with urllib.request.urlopen(request, timeout=30) as response:
        message = json.load(response)
    if (not isinstance(message, dict) or message.get('id') != str(message_id)
            or message.get('webhook_id') != urllib.parse.urlsplit(webhook).path.split('/')[3]):
        raise ValueError('Discord returned a different message')
    return message


def edit_discord_message(webhook, message_id, content, **media):
    """Update the original announcement and verify Discord acknowledged that message."""
    message_id = str(message_id)
    if _discord_request(_message_url(webhook, message_id), 'PATCH', content, **media) != message_id:
        raise ValueError('Discord acknowledged a different message. Inspect channel before retrying')
    return message_id


def announce(repository, tag, token, webhook=None, execute=False):
    path = 'tags/' + urllib.parse.quote(tag, safe='')
    release = github_request(repository, path, token)
    if release.get('tag_name') != tag or release.get('draft') or not release.get('published_at'):
        raise ValueError('Only the requested published release can be announced')
    body = release.get('body') or ''
    if marker(tag) in body:
        print(f'{tag} already announced, skipping')
        return
    pending = pending_marker(tag)
    if pending in body:
        raise ValueError('Uncertain Discord delivery. Inspect the release and channel before retrying')
    content = format_message(release)
    # A marketing version is not a TestFlight build number. Never guess which
    # comparison to show for a GitHub release without an exact build tag.
    media = discord_media.public_media(tag[6:]) if re.fullmatch(r'build-[0-9]+', tag) else {}
    if not execute:
        print(content)
        discord_media.preview(media)
        return
    if not webhook:
        raise ValueError('Missing DISCORD_RELEASE_WEBHOOK')
    webhook_url(webhook)
    # The workflow serializes runs by tag. Persist intent before the only POST:
    # a lost reply or failed final PATCH must not allow a second announcement.
    github_request(repository, str(release['id']), token, {'body': body.rstrip() + f'\n\n{pending}\n'})
    message_id = post_to_discord(webhook, content, **media)
    print(f'Posted Jcode Mobile {tag} as Discord message {message_id}')
    try:
        # Preserve edits made while posting. Include message ID for manual recovery.
        latest = github_request(repository, path, token)
        body = latest.get('body') or ''
        if latest['id'] != release['id'] or pending not in body:
            raise ValueError('Discord checkpoint changed during delivery')
        receipt = f'<!-- Discord message: {message_id} -->'
        if marker(tag) not in body:
            receipt = f'{marker(tag)}\n{receipt}'
        github_request(repository, str(release['id']), token, {'body': body.replace(pending, receipt)})
    except Exception:
        # Do not invite an automatic retry after the public side effect succeeded.
        print(f'::warning::Discord message {message_id} posted, but recording the release marker failed. '
              'Record the marker manually before rerunning.', file=sys.stderr)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--tag', required=True)
    parser.add_argument('--repository', default=os.environ.get('GITHUB_REPOSITORY', '1jehuang/jcode-mobile'))
    parser.add_argument('--execute', action='store_true', help='Actually post, default only previews')
    args = parser.parse_args()
    token = os.environ.get('GH_TOKEN') or os.environ.get('GITHUB_TOKEN')
    if not token:
        parser.error('GH_TOKEN or GITHUB_TOKEN required')
    try:
        announce(args.repository, args.tag, token, load_webhook(), args.execute)
        return 0
    except Exception as error:
        # Network exceptions can contain the webhook token. Never print their URLs or bodies.
        print(f'Announcement failed ({type(error).__name__}). Inspect release and channel before retrying.', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main())
