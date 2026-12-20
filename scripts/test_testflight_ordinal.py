import contextlib
import io
import runpy
import sys
import unittest
from unittest.mock import Mock, call, patch
from urllib.parse import parse_qs, urlsplit

import testflight_ordinal as ordinal


def build(bid, state='VALID', version='ios-1', expired=False):
    return {
        'type': 'builds', 'id': bid,
        'attributes': {'processingState': state, 'expired': expired},
        'relationships': {'preReleaseVersion': {'data': {'type': 'preReleaseVersions', 'id': version}}},
    }


NEXT = 'https://api.appstoreconnect.apple.com/v1/builds?cursor=next'


def page(*rows, total=None, link=None):
    return {
        'data': list(rows), 'links': {'next': link},
        'meta': {'paging': {'total': len(rows) if total is None else total}},
        'included': [
            {'type': 'preReleaseVersions', 'id': vid, 'attributes': {'version': version, 'platform': platform}}
            for vid, version, platform in (('ios-1', '1.0', 'IOS'), ('ios-0', '0.1.0', 'IOS'), ('mac', '1.0', 'MAC_OS'))
        ],
    }


class TestFlightOrdinalTests(unittest.TestCase):
    def test_all_valid_ios_builds_across_versions_and_expirations(self):
        current = [build(str(100 + i)) for i in range(79)]
        older = [build(str(i), version='ios-0', expired=True) for i in range(7)]
        ignored = [build('a', 'FAILED'), build('b', 'INVALID'), build('c', version='mac'),
                   build('d', 'PROCESSING', version='mac')]
        read = Mock(side_effect=[(200, page(*current, *ignored, total=90, link=NEXT)),
                                 (200, page(*older, total=90))])
        self.assertEqual(ordinal.next_ordinal(read), 87)
        self.assertEqual(read.mock_calls, [call('GET', ordinal.FEED), call('GET', '/v1/builds?cursor=next')])
        feed = urlsplit(ordinal.FEED)
        self.assertEqual(feed.path, '/v1/builds')
        filters = {k: v for k, v in parse_qs(feed.query).items() if k.startswith('filter[')}
        self.assertEqual(filters, {'filter[app]': ['6830033634']})

    def test_unsettled_ios_history_is_never_rounded_down(self):
        for state in ('PROCESSING', 'UNKNOWN', None):
            with self.subTest(state=state), self.assertRaisesRegex(ValueError, 'Unsettled'):
                ordinal.next_ordinal(Mock(return_value=(200, page(build('new', state), build('old')))))

    def test_bad_or_uncertain_replies(self):
        valid = page(build('old'))
        for reply in [None, {}, page(), page(build('a', 'INVALID')), page(build('a', version='missing')),
                      page(build('a', version='mac')), page(build('a'), build('a')), page(build('')),
                      {**valid, 'errors': []}, {**valid, 'data': {}}, {**valid, 'links': []},
                      {**valid, 'meta': {}}, {**valid, 'included': valid['included'] * 2},
                      page(build('a'), total=True), page(build('a'), total='1')]:
            with self.subTest(reply=reply), self.assertRaises(ValueError):
                ordinal.next_ordinal(Mock(return_value=(200, reply)))

    def test_pagination_must_be_complete_and_consistent(self):
        first = (200, page(build('a'), total=2, link=NEXT))
        for replies in [[(200, page(build('a'), total=2))], [(200, page(build('a'), link=NEXT))],
                        [first, (503, {})], [first, (200, page(build('b'), total=3))],
                        [first, (200, page(build('a'), total=2))],
                        [(200, page(build('a'), total=3, link=NEXT)), (200, page(build('b'), total=3, link=NEXT))]]:
            with self.subTest(replies=replies), self.assertRaises(ValueError):
                ordinal.next_ordinal(Mock(side_effect=replies))

    def test_pagination_cannot_change_host_endpoint_or_app(self):
        for link in [NEXT.replace('https:', 'http:'), NEXT.replace('apple.com', 'example.org'),
                     NEXT.replace('/builds', '/apps'), NEXT + '&filter%5Bapp%5D=other', '', 42]:
            read = Mock(return_value=(200, page(build('a'), total=2, link=link)))
            with self.subTest(link=link), self.assertRaises(ValueError):
                ordinal.next_ordinal(read)
            read.assert_called_once_with('GET', ordinal.FEED)

    def test_cli_prints_only_an_ordinal_and_never_a_partial_result(self):
        asc = Mock()
        asc.call.side_effect = [(200, page(build('old'))), (503, {})]
        output = io.StringIO()
        with patch.dict(sys.modules, {'asc': asc}), contextlib.redirect_stdout(output):
            runpy.run_path(ordinal.__file__, run_name='__main__')
            self.assertEqual(output.getvalue(), '2\n')
            output.seek(0)
            output.truncate()
            with self.assertRaisesRegex(SystemExit, 'HTTP 503'):
                runpy.run_path(ordinal.__file__, run_name='__main__')
            self.assertEqual(output.getvalue(), '')


if __name__ == '__main__':
    unittest.main()
