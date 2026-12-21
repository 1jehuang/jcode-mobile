"""Offline integration tests for the single external TestFlight writer."""
import contextlib
from datetime import datetime, timedelta, timezone
import fcntl
import io
import json
from pathlib import Path
import tempfile
import unittest
from urllib.parse import parse_qs, urlsplit

import testflight_external as external


NOW = datetime(2026, 12, 21, 17, tzinfo=timezone.utc)
URL = 'https://api.appstoreconnect.apple.com'
REVIEW = '/v1/betaAppReviewSubmissions'
MEMBERS = '/v1/betaGroups/public/relationships/builds'


class Apple:
    """Simulate the JSON:API relationships and independent review transitions."""
    def __init__(self):
        self.group = {'id': 'public', 'type': 'betaGroups', 'attributes': {
            'name': 'Public Beta', 'isInternalGroup': False, 'publicLinkEnabled': True,
            'publicLink': 'https://testflight.apple.com/join/abc'}}
        self.items = {}
        self.members = set()
        self.notes = {}
        self.writes = []
        self.review_reply = (200, {'data': None})
        self.failure = None
        self.invalid = None
        self.race = False

    def add(self, number, *, version='1.0', uploaded=None, state=external.READY,
            audience='APP_STORE_ELIGIBLE', notify=True, review=None, submitted=None):
        bid = f'id-{number}'
        attrs = {'version': str(number), 'expired': False, 'processingState': 'VALID',
                 'uploadedDate': (uploaded or NOW - timedelta(hours=3) + timedelta(seconds=number)).isoformat(),
                 'buildAudienceType': audience}
        refs = {}
        included = []

        def ref(name, kind, values):
            resource = {'type': kind, 'id': bid}
            refs[name] = {'data': resource if values else None}
            if values:
                included.append({**resource, 'attributes': values})
        ref('preReleaseVersion', 'preReleaseVersions', {'platform': 'IOS', 'version': version})
        ref('buildBetaDetail', 'buildBetaDetails', {'externalBuildState': state,
            'internalBuildState': external.LIVE, 'autoNotifyEnabled': notify})
        ref('betaAppReviewSubmission', 'betaAppReviewSubmissions',
            {'betaReviewState': review, 'submittedDate': submitted} if review else None)
        self.items[bid] = ({'id': bid, 'type': 'builds', 'attributes': attrs, 'relationships': refs}, included)
        return bid

    def __call__(self, method, url, body=None):
        path = urlsplit(url).path
        args = parse_qs(urlsplit(url).query)
        if method != 'GET':
            self.writes.append((method, path, body['data']))
            if self.failure == path:
                raise TimeoutError
            if self.invalid == path:
                return 422, {'errors': ['private input']}
        if path == f'/v1/apps/{external.tf.APP}/betaGroups' and method == 'GET':
            return 200, {'data': [self.group]}
        if path == '/v1/builds' and method == 'GET':
            assert args['filter[app]'] == [external.tf.APP]
            items = list(reversed(self.items.values()))
            if 'filter[version]' in args:
                items = [(row, inc) for row, inc in items if row['attributes']['version'] in args['filter[version]']]
                if self.race:
                    items = []
            total = len(items)
            nxt = None
            if 'cursor' in args:
                items = items[2:]
            elif total > 2:
                items = items[:2]
                nxt = URL + url + '&cursor=second'
            return 200, {'data': [row for row, _ in items], 'included': [i for _, inc in items for i in inc],
                         'links': {'next': nxt}, 'meta': {'paging': {'total': total}}}
        if path == MEMBERS:
            if method == 'POST':
                self.members.add(body['data'][0]['id'])
                return 204, {}
            return 200, {'data': [{'type': 'builds', 'id': bid} for bid in self.members]}
        if path.endswith('/betaBuildLocalizations') and method == 'GET':
            bid = path.split('/')[3]
            return 200, {'data': [{'type': 'betaBuildLocalizations', 'id': bid,
                         'attributes': {'locale': 'en-US', 'whatsNew': self.notes[bid]}}] if bid in self.notes else []}
        if path.startswith('/v1/betaBuildLocalizations') and method in ('POST', 'PATCH'):
            data = body['data']
            bid = data.get('id') or data['relationships']['build']['data']['id']
            self.notes[bid] = data['attributes']['whatsNew']
            return 201, {}
        if path.endswith('/betaAppReviewSubmission') and method == 'GET':
            return self.review_reply
        if path.endswith('/buildBetaDetail') and method == 'GET':
            return 200, {'data': self.items[path.split('/')[3]][1][1]}
        if path == REVIEW and method == 'POST':
            return 201, {'data': {'attributes': {'betaReviewState': 'WAITING_FOR_REVIEW'}}}
        raise AssertionError((method, url, body))

    @property
    def submissions(self):
        return [data['relationships']['build']['data']['id'] for method, path, data in self.writes if path == REVIEW]


class ExternalReleaseTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (self.root / 'watch').touch()
        self.path = self.root / 'external/config.json'
        self.apple = Apple()
        self.out = self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.err = self.enterContext(contextlib.redirect_stderr(io.StringIO()))

    def poll(self, *, execute=True, now=NOW, **kwargs):
        external.run(self.root, self.apple, execute=execute, now=now, **kwargs)

    def enable(self, number=112, **kwargs):
        self.poll(enable=True, include_from=str(number) if number else None, **kwargs)

    def test_setup_and_preview_do_not_publish_or_reset(self):
        self.apple.add(112)
        self.enable(execute=False)
        self.assertFalse(self.path.exists())
        self.enable()
        original = self.path.read_bytes()
        self.assertEqual(self.path.stat().st_mode & 0o077, 0)
        self.poll(execute=False)
        self.assertIn('Preview: submit 112', self.out.getvalue())
        with self.assertRaisesRegex(external.Blocked, 'Already enabled'):
            self.enable()
        self.assertEqual(original, self.path.read_bytes())
        self.assertFalse(self.apple.writes)

    def test_no_implicit_backfill_and_new_upload_outside_the_uploader(self):
        self.apple.add(111)
        self.enable(None)
        self.apple.add(112, uploaded=NOW + timedelta(seconds=1))
        self.poll(now=NOW + timedelta(minutes=2))
        self.assertFalse(self.apple.writes)
        self.poll(now=NOW + timedelta(minutes=8))
        self.assertEqual(self.apple.notes, {'id-112': external.FALLBACK})
        self.assertEqual(self.apple.submissions, ['id-112'])

    def test_reconcile_multiple_pages_oldest_first_without_replaying_history(self):
        for n in range(109, 116):
            self.apple.add(n)
        self.enable()
        self.apple.notes['id-112'] = None
        (self.root / 'build-112.notes').write_text(json.dumps({'notes': 'Try swiping.<!--private-->\n**Performance**\nprivate'}))
        self.poll()
        self.assertEqual(self.apple.notes['id-112'], 'Try swiping.')
        self.assertEqual(self.apple.writes[0][:2], ('PATCH', '/v1/betaBuildLocalizations/id-112'))
        self.assertEqual(self.apple.members, {'id-112'})
        self.assertEqual(self.apple.submissions, ['id-112'])
        self.apple.add(112, state='WAITING_FOR_BETA_REVIEW', review='WAITING_FOR_REVIEW')
        self.poll()
        self.assertEqual(self.apple.submissions, ['id-112'])
        self.apple.add(112, state=external.LIVE, review='APPROVED')
        self.poll()
        self.assertEqual(self.apple.submissions, ['id-112', 'id-113'])
        self.assertNotIn('private', self.path.read_text() + str(self.apple.writes))

    def test_live_requires_membership_and_review_alone_is_not_live(self):
        self.apple.add(112, state=external.LIVE, review='APPROVED')
        self.apple.members.add(self.apple.add(113, state='BETA_APPROVED', review='APPROVED'))
        self.apple.members.add(self.apple.add(114, state=external.LIVE, review='APPROVED'))
        self.enable()
        self.poll(execute=False)
        self.assertIn('1/3 live', self.out.getvalue())
        self.assertIn('114: live in Public Beta', self.out.getvalue())
        self.poll()
        self.assertFalse(self.apple.writes)

    def test_review_of_same_version_outside_cutover_blocks_only_that_version(self):
        self.apple.add(111, state='IN_BETA_REVIEW', review='IN_REVIEW')
        self.apple.add(112)
        self.apple.add(113, version='1.1')
        self.enable()
        self.poll()
        self.assertEqual(self.apple.submissions, ['id-113'])

    def test_invalid_held_private_rejected_and_internal_only_are_not_released(self):
        self.apple.add(112, audience='INTERNAL_ONLY')
        self.apple.add(113, state='BETA_REJECTED', review='REJECTED')
        self.apple.add(114, state='MISSING_EXPORT_COMPLIANCE')
        self.apple.add(115, notify=False)
        self.apple.add(116)
        self.apple.notes[self.apple.add(117)] = 'private testing request'
        self.apple.add(118)
        self.apple.add(119)
        self.enable()
        (self.path.parent / 'hold-116').touch()
        (self.root / 'build-118.notes').write_text('{"notes":"private", "build_number":"117"}')
        self.poll()
        self.assertEqual(self.apple.submissions, ['id-119'])
        self.assertEqual(self.apple.members, {'id-119'})
        self.assertNotIn('private', str(self.apple.writes) + self.out.getvalue() + self.err.getvalue())

    def test_discord_opt_out_is_not_a_public_beta_opt_out(self):
        self.apple.add(112)
        self.enable()
        (self.root / 'build-112.skip').touch()
        (self.root / 'build-112.notes').write_text('{"notes":"stale"}')
        self.poll()
        self.assertEqual(self.apple.notes, {'id-112': external.FALLBACK})
        self.assertTrue((self.root / 'build-112.skip').exists())
        self.assertEqual(self.apple.submissions, ['id-112'])

    def test_six_submissions_per_rolling_day_including_unknown_submission_dates(self):
        for n in range(112, 118):
            self.apple.add(n, state=external.LIVE, review='APPROVED')
        self.apple.add(118)
        self.enable()
        self.poll(now=NOW + timedelta(hours=23, minutes=59))
        self.assertFalse(self.apple.writes)
        self.poll(now=NOW + timedelta(days=1, minutes=1))
        self.assertEqual(self.apple.submissions, ['id-118'])

    def test_lost_review_reply_reserves_capacity_across_restarts(self):
        self.apple.add(112)
        self.apple.add(113)
        self.enable()
        self.apple.failure = REVIEW
        with self.assertRaises(TimeoutError):
            self.poll()
        self.apple.failure = None
        self.poll(now=NOW + timedelta(minutes=10))
        self.assertEqual(self.apple.submissions, ['id-112'])
        self.apple.add(112, state='IN_BETA_REVIEW', review='IN_REVIEW')
        self.poll(now=NOW + timedelta(hours=1))
        self.assertEqual(self.apple.submissions, ['id-112'])
        self.assertEqual(len(self.apple.writes), 3)

    def test_older_upload_with_recent_review_counts_but_is_not_redistributed(self):
        for n in range(106, 112):
            self.apple.add(n, state=external.LIVE, review='APPROVED', submitted=NOW.isoformat())
        self.apple.add(112)
        self.enable()
        self.poll()
        self.assertFalse(self.apple.writes)
        self.poll(now=NOW + timedelta(days=1, minutes=5))
        self.assertEqual(self.apple.submissions, ['id-112'])

    def test_uncertain_post_also_blocks_older_late_arrival_of_same_version(self):
        self.apple.members.add(self.apple.add(112, state=external.LIVE, review='APPROVED'))
        self.apple.add(114)
        self.enable()
        self.apple.failure = REVIEW
        with self.assertRaises(TimeoutError):
            self.poll()
        self.apple.failure = None
        self.apple.add(113)
        self.poll(now=NOW + timedelta(minutes=5))
        self.assertEqual(self.apple.submissions, ['id-114'])

    def test_unacknowledged_retries_still_consume_daily_capacity(self):
        self.apple.add(112)
        self.enable()
        self.apple.failure = REVIEW
        for i in range(6):
            with self.assertRaises(TimeoutError):
                self.poll(now=NOW + timedelta(hours=i))
        self.poll(now=NOW + timedelta(hours=7))
        self.assertEqual(len(self.apple.submissions), 6)

    def test_successful_request_is_not_replayed_when_apple_reads_are_stale(self):
        self.apple.add(112)
        self.enable()
        self.poll()
        self.poll(now=NOW + timedelta(hours=1))
        self.poll(now=NOW + timedelta(days=2))
        self.assertEqual(self.apple.submissions, ['id-112'])
        self.assertIn('Not resubmitting', self.out.getvalue())

    def test_later_apple_timestamp_supersedes_earlier_reservation(self):
        self.apple.add(112)
        self.enable()
        self.poll()
        for n in range(112, 118):
            self.apple.add(n, state=external.LIVE, review='APPROVED',
                           submitted=(NOW + timedelta(seconds=n-92)).isoformat())
        self.apple.add(118)
        self.poll(now=NOW + timedelta(days=1))
        self.assertEqual(self.apple.submissions, ['id-112'])
        self.poll(now=NOW + timedelta(days=1, seconds=21))
        self.assertEqual(self.apple.submissions, ['id-112', 'id-118'])

    def test_validation_error_quarantines_one_candidate_not_the_whole_queue(self):
        self.apple.add(112)
        self.apple.add(113)
        self.enable()
        self.apple.invalid = REVIEW
        with self.assertRaisesRegex(external.Blocked, '422'):
            self.poll()
        hold = self.path.parent / 'hold-112'
        self.assertTrue(hold.exists())
        self.assertNotIn('private', hold.read_text())
        self.apple.invalid = None
        self.poll(now=NOW + timedelta(hours=1))
        self.assertEqual(self.apple.submissions, ['id-112', 'id-113'])

    def test_resume_after_group_failure_without_rewriting_notes(self):
        self.apple.add(112)
        self.enable()
        self.apple.failure = MEMBERS
        with self.assertRaises(TimeoutError):
            self.poll()
        self.apple.failure = None
        self.apple.members.add('id-112')
        self.poll()
        self.assertEqual([p for _, p, _ in self.apple.writes], ['/v1/betaBuildLocalizations', MEMBERS, REVIEW])

    def test_existing_submission_or_uncertain_read_never_posts_again(self):
        self.apple.add(112)
        self.enable()
        self.apple.review_reply = (503, {'errors': ['private']})
        with self.assertRaisesRegex(external.Blocked, '503'):
            self.poll()
        self.apple.review_reply = (200, {'data': {'id': 'server-review'}})
        self.poll()
        self.assertFalse(self.apple.submissions)
        self.assertNotIn('private', self.out.getvalue() + self.err.getvalue())

    def test_group_change_untrusted_link_and_changed_exact_build_fail_closed(self):
        self.apple.add(112)
        self.enable()
        self.apple.group['id'] = 'changed'
        with self.assertRaises(external.Blocked):
            self.poll()
        self.apple.group['id'] = 'public'
        self.apple.race = True
        self.poll()
        self.apple.race = False
        self.apple.group['attributes']['publicLink'] = 'https://wrong.example/join/abc'
        with self.assertRaises(ValueError):
            self.poll()
        self.assertFalse(self.apple.writes)

    def test_missing_config_wrong_host_and_parallel_writer_are_rejected(self):
        self.apple.add(112)
        with self.assertRaisesRegex(external.Blocked, 'Not enabled'):
            self.poll()
        with (self.root / 'watch').open() as fd:
            fcntl.flock(fd, fcntl.LOCK_EX)
            with self.assertRaises(BlockingIOError):
                self.enable()
        (self.root / 'managed-host').touch()
        with self.assertRaises(external.Blocked):
            self.enable()
        self.assertFalse(self.path.exists())
        self.assertFalse(self.apple.writes)


if __name__ == '__main__':
    unittest.main()
