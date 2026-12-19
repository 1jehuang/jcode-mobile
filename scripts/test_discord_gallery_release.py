"""The public manifest is optional, never a source of arbitrary URLs or pings."""
import contextlib
import io
import json
import unittest
from unittest.mock import patch

import discord_gallery as gallery


CARD = {'slug': 'header', 'title': 'Room for tabs', 'description': 'Linux GPUI phone preview.',
        'sha256': 'a' * 64}


class GalleryTests(unittest.TestCase):
    def setUp(self):
        gallery.catalog.cache_clear()
        self.addCleanup(gallery.catalog.cache_clear)
        self.err = self.enterContext(contextlib.redirect_stderr(io.StringIO()))
        self.client = self.enterContext(patch.object(gallery.http.client, 'HTTPSConnection'))
        self.response = self.client.return_value.getresponse.return_value
        self.response.status = 200

    def index(self, releases):
        gallery.catalog.cache_clear()
        self.response.read.return_value = json.dumps({'schema': 1, 'releases': releases}).encode()

    def test_exact_release_and_canonical_product_links(self):
        self.index({'mobile': {'build-42': [CARD, dict(CARD, slug='footer')]},
                    'jcode': {'v1.0.0': [CARD]}, 'desktop': {'v1.0.0': [CARD]}})
        self.assertEqual(gallery.release_embeds('mobile', 'build-41'), [])
        self.assertEqual(gallery.release_embeds('mobile', 'v1.0.0'), [])
        mobile = gallery.release_embeds('mobile', 'build-42')
        self.assertEqual(len(mobile), 2)
        self.assertEqual(mobile[0]['url'], 'https://jcode.sh/mobile/updates#visual-mobile-build-42-header')
        self.assertEqual(mobile[1]['image']['url'],
                         'https://jcode.sh/release-visuals/discord/mobile/build-42/footer.png?v=' + 'a' * 16)
        self.assertEqual(gallery.release_embeds('jcode', 'v1.0.0')[0]['url'],
                         'https://jcode.sh/releases#visual-v1.0.0-header')
        self.assertEqual(gallery.release_embeds('desktop', 'v1.0.0')[0]['url'],
                         'https://jcode.sh/desktop/updates#visual-desktop-v1.0.0-header')
        self.client.assert_called_once_with('jcode.sh', timeout=5)
        self.response.read.assert_called_once_with(gallery.INDEX_LIMIT + 1)

    def test_no_ambiguous_release_or_cross_product_lookup(self):
        for product, version in [('other', 'v1.2.3'), ('jcode', 'v1.2.3-beta.1'),
                                 ('mobile', 'build-42/../1'), ('desktop', 'build-42')]:
            self.assertEqual(gallery.release_embeds(product, version), [])
        self.client.assert_not_called()

    def test_never_publish_a_partial_or_invalid_card_set(self):
        valid = [dict(CARD, slug=f'item-{i}', title='📱' * 80, description='a' * 380) for i in range(10)]
        self.index({'mobile': {'build-42': valid}})
        self.assertEqual(len(gallery.release_embeds('mobile', 'build-42')), 10)
        for bad in [None, {}, [CARD, CARD], valid + [CARD], [dict(CARD, slug='../path')],
                    [dict(CARD, sha256='123')], [dict(CARD, description='📱' * 191)],
                    [dict(CARD, title='@everyone')], [dict(CARD, title='https://other.example')],
                    [dict(CARD, image='other.png')]]:
            with self.subTest(bad=bad):
                self.index({'mobile': {'build-42': bad}})
                self.assertEqual(gallery.release_embeds('mobile', 'build-42'), [])

    def test_failed_reads_never_block_a_release_or_disclose_data(self):
        for response in [b'not json', b'[]', b'{"schema": 0}', b'x' * (gallery.INDEX_LIMIT + 1)]:
            gallery.catalog.cache_clear()
            self.response.read.return_value = response
            self.assertEqual(gallery.release_embeds('mobile', 'build-42'), [])
        gallery.catalog.cache_clear()
        self.response.status = 302
        self.response.read.reset_mock()
        self.assertEqual(gallery.catalog(), {})
        self.response.read.assert_not_called()
        gallery.catalog.cache_clear()
        self.client.return_value.request.side_effect = TimeoutError('private details')
        self.assertEqual(gallery.catalog(), {})
        self.assertNotIn('private details', self.err.getvalue())
