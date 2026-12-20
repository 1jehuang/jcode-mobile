#!/usr/bin/env python3
"""Print the next Jcode iOS TestFlight ordinal, not the Apple build number."""
import re
import sys
from urllib.parse import parse_qs, urlencode, urlsplit


APP = '6830033634'
# Include every marketing version, expired builds and in-flight uploads. A
# processingState=VALID filter would hide a build that could claim this number.
FEED = '/v1/builds?' + urlencode({
    'filter[app]': APP, 'limit': 200, 'sort': '-uploadedDate',
    'include': 'preReleaseVersion', 'fields[builds]': 'processingState,preReleaseVersion',
    'fields[preReleaseVersions]': 'platform',
})


def valid_ordinal(value):
    return isinstance(value, str) and re.fullmatch(r'[1-9][0-9]{0,8}', value) is not None


def _id(resource, kind):
    value = resource['id']
    if resource['type'] != kind or not isinstance(value, str) or not value.strip():
        raise ValueError('Malformed App Store Connect resource')
    return value


def _pages(call):
    path, total = FEED, None
    pages, builds = set(), set()
    while True:
        if path in pages:
            raise ValueError('App Store Connect pagination loop')
        pages.add(path)
        status, page = call('GET', path)
        if status != 200:
            raise ValueError(f'App Store Connect build lookup failed (HTTP {status})')
        reported = page['meta']['paging']['total']
        if type(reported) is not int or reported < 1 or (total is not None and total != reported):
            raise ValueError('Missing or changing App Store Connect build count')
        total = reported
        if not isinstance(page['data'], list) or not page['data'] or 'errors' in page:
            raise ValueError('Missing App Store Connect builds')
        for build in page['data']:
            bid = _id(build, 'builds')
            if bid in builds:
                raise ValueError('Duplicate App Store Connect build')
            builds.add(bid)
        yield page

        link = page['links'].get('next')
        if link is None:
            if len(builds) != total:
                raise ValueError('Incomplete App Store Connect build history')
            return
        url = urlsplit(link)
        if (len(builds) >= total or url.scheme != 'https' or url.netloc != 'api.appstoreconnect.apple.com'
                or url.path != '/v1/builds' or not url.query or url.fragment
                or parse_qs(url.query, keep_blank_values=True).get('filter[app]', [APP]) != [APP]):
            raise ValueError('Unexpected App Store Connect pagination URL')
        path = url.path + '?' + url.query


def next_ordinal(call):
    """Accept only a complete, settled iOS history for this established app."""
    count = 0
    try:
        for page in _pages(call):
            platforms = {}
            for version in page['included']:
                vid = _id(version, 'preReleaseVersions')
                platform = version['attributes']['platform']
                if vid in platforms or platform not in ('IOS', 'MAC_OS', 'TV_OS', 'VISION_OS'):
                    raise ValueError('Ambiguous App Store Connect platform')
                platforms[vid] = platform
            for build in page['data']:
                state = build['attributes']['processingState']
                if state in ('FAILED', 'INVALID'):
                    continue  # Terminal failures never became TestFlight builds.
                ref = build['relationships']['preReleaseVersion']['data']
                if platforms[_id(ref, 'preReleaseVersions')] != 'IOS':
                    continue
                if state != 'VALID':
                    raise ValueError('Unsettled iOS build in App Store Connect. Wait and retry.')
                count += 1
    except (AttributeError, KeyError, TypeError):
        raise ValueError('Malformed App Store Connect build history') from None
    if not count:
        raise ValueError('No valid iOS build history for Jcode Mobile')
    if not valid_ordinal(str(count + 1)):
        raise ValueError('TestFlight ordinal exceeds nine digits')
    return count + 1


if __name__ == '__main__':
    import asc

    try:
        print(next_ordinal(asc.call))
    except (OSError, ValueError) as exc:
        sys.exit(f'Cannot determine TestFlight ordinal: {exc}')
