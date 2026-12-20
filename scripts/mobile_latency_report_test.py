#!/usr/bin/env python3
"""Offline synthetic tests. No credentials, network calls or device needed."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import mobile_latency_report as latency

MIC_LINE = ('1797777000.007 [INFO] jcode_mobile::voice_capture: mic_start source=queue '
            'swipe_to_start_ms=50.02 start_to_request_ms=0.28 start_to_pcm_ms=84.11 '
            'swipe_to_pcm_ms=134.13')


def payload(events):
    return json.dumps({'owner': 'private', 'batches': [
        {'run_id': 'run-a', 'batch_id': 'private', 'events': [
            dict(seq=i, kind='timing', name=name, duration_ms=value)
            for i, (name, value) in enumerate(events)]}]})


class ReportTests(unittest.TestCase):
    def test_percentiles_and_ranking(self):
        result = latency.report(payload([('direct_ssh', i) for i in range(1, 101)]
                                        + [('api_hello', 200)]))
        self.assertEqual(result['latency'][0]['name'], 'api_hello')
        self.assertEqual(result['latency'][1], dict(name='direct_ssh', count=100,
                         p50_ms=50, p95_ms=95, max_ms=100))

    def test_lifetime_is_separate(self):
        result = latency.report(payload([('session_lost_after', 500000), ('session_ready', 12)]))
        self.assertEqual(result['latency'][0]['max_ms'], 12)
        self.assertEqual(result['lifetime'][0]['max_ms'], 500000)

    def test_privacy_and_invalid_values(self):
        events = [('private-user-message', 999), ('direct_ssh', True),
                  ('direct_ssh', -1), ('direct_ssh', float('nan')),
                  ('direct_ssh', float('inf')), ('direct_ssh', 604800001),
                  (['secret'], 5), ('direct_ssh', 10 ** 1000), ('direct_ssh', 0)]
        result = latency.report(payload(events))
        self.assertEqual(result['ignored_samples'], 8)
        self.assertEqual(result['latency'][0]['count'], 1)
        self.assertNotIn('private', json.dumps(result))
        self.assertNotIn('secret', json.dumps(result))

    def test_retries_and_independent_runs(self):
        data = json.loads(payload([('direct_ssh', 4)]))
        batch = data['batches'][0]
        data['batches'].append(batch)
        data['batches'].append(dict(batch, run_id='run-b'))
        self.assertEqual(latency.report(json.dumps(data))['latency'][0]['count'], 2)

    def test_log_allowlist_and_no_raw_lines(self):
        text = ('user content\nINFO conn_timing direct ssh 12.5ms\n'
                'INFO conn_timing session lost after 9999.0ms\n'
                'INFO conn_timing private-token 500.0ms\n'
                'INFO conn_event session fatal private-error\n')
        result = latency.report(text, log=True)
        self.assertEqual(result['latency'][0]['p95_ms'], 12.5)
        self.assertEqual(result['ignored_samples'], 1)
        self.assertNotIn('private', json.dumps(result))

    def test_mobile_queue_keeps_post_and_receipt_reads_separate(self):
        data = json.loads(payload([('mobile_sync_message_success', 212.5),
                                   ('mobile_sync_command_success', 91),
                                   ('mobile_sync_command_success', 102),
                                   ('mobile_sync_message_rate_limited', 118),
                                   ('mobile_sync_message_private', 4096)]))
        data['batches'] *= 2
        result = latency.report(json.dumps(data))
        self.assertEqual([(r['name'], r['count'], r['p95_ms']) for r in result['latency']], [
            ('mobile_sync_message_success', 1, 212.5),
            ('mobile_sync_message_rate_limited', 1, 118),
            ('mobile_sync_command_success', 2, 102),
        ])
        self.assertEqual(result['ignored_samples'], 1)
        self.assertNotIn('private', json.dumps(result))

    def test_mobile_request_log_is_exact_and_private(self):
        line = ('[CLOUD_TIMING] stage=mobile_sync_request operation=message '
                'outcome=success duration_ms=12.375')
        lines = [line, line.replace('message', 'command').replace('success', 'transport_error'),
                 'startup_trace ' + line, line + ' private', line.replace('success', 'private'),
                 line.replace('message', 'private'), line.replace('12.375', '-1.000'),
                 line.replace('12.375', '604800000.001'), line[:-1]]
        result = latency.report('\r\n'.join(lines), log=True)
        self.assertEqual([(r['name'], r['count'], r['p50_ms']) for r in result['latency']], [
            ('mobile_sync_command_transport_error', 1, 12.375),
            ('mobile_sync_message_success', 1, 12.375),
        ])
        self.assertEqual(result['ignored_samples'], 1)
        self.assertNotIn('private', json.dumps(result))

    def test_interleaved_worker_hint_is_not_a_mobile_sample(self):
        # Another process can write a whole hint in the middle of a timing.
        text = ('[CLOUD_TIMING] stage=mobile_sync_request operation='
                '[CLOUD_TIMING] operation=mobile_command_events stage=notify outcome=ok duration_ms=1\n'
                'message outcome=success duration_ms=11.276\n')
        self.assertEqual(latency.report(text, log=True)['latency'], [])

    def test_mic_percentiles_by_source(self):
        lines = [MIC_LINE.replace('50.02', f'{i}.02').replace('134.13', f'{84 + i}.13')
                 for i in range(1, 21)]
        lines.extend(['INFO conn_timing direct ssh 9ms', MIC_LINE.replace('queue', 'wav')])
        result = latency.report('\r\n'.join(lines), log=True)
        rows = {row['name']: row for row in result['latency']}
        self.assertEqual(rows['mic_queue_swipe_to_pcm'], dict(name='mic_queue_swipe_to_pcm',
                         count=20, p50_ms=94.13, p95_ms=103.13, max_ms=104.13))
        self.assertEqual(rows['mic_wav_swipe_to_pcm']['count'], 1)
        self.assertEqual(rows['mic_wav_swipe_to_pcm']['p95_ms'], 134.13)
        self.assertEqual(rows['mic_queue_start_to_request']['max_ms'], 0.28)
        self.assertEqual(rows['mic_queue_start_to_pcm']['max_ms'], 84.11)
        self.assertEqual(rows['mic_queue_swipe_to_start']['max_ms'], 20.02)
        self.assertEqual(rows['direct_ssh']['max_ms'], 9)

    def test_mic_is_local_only_and_rejects_malformed_rows(self):
        lines = [MIC_LINE.replace('queue', 'private'), MIC_LINE + ' private', MIC_LINE[:-1],
                 MIC_LINE.replace('0.28', '-0.28'), MIC_LINE.replace('84.11', '604800000.01'),
                 MIC_LINE.replace('voice_capture', 'private'), 'conn_timing mic_queue_swipe_to_pcm 1ms']
        result = latency.report('\n'.join(lines), log=True)
        self.assertEqual(result['latency'], [])
        self.assertNotIn('private', json.dumps(result))
        self.assertEqual(latency.report(payload([('mic_queue_swipe_to_pcm', 1)]))['latency'], [])

    def test_precise_startup_labels_are_fixed_and_private(self):
        names = ['cold_connect_lock_wait', 'control_plane_request',
                 'wake_direct_ssh_probe', 'control_plane_poll_delay', 'ssh_public_key_auth',
                 'execution_discovery', 'execution_health', 'execution_admission', 'execution_grant',
                 'startup_sessions', 'session_runtime_validation',
                 'ui_computer_start_to_tab', 'ui_computer_start_to_submit', 'ui_computer_start_to_ack',
                 'ui_computer_start_to_ready', 'ui_computer_repo_to_history', 'ui_computer_home_to_history',
                 'ui_computer_fork_to_history', 'mobile_sync_session_action_success', 'mobile_sync_live_tail_success',
                 'mobile_sync_command_success', 'mobile_sync_lookup_success', 'mobile_sync_transcript_success',
                 'ui_local_open_to_history', 'ui_local_open_to_transcript_render']
        result = latency.report(payload([(name, 1) for name in names]
                                        + [(name + '_private_error', 100) for name in names]))
        self.assertEqual({row['name'] for row in result['latency']}, set(names))
        self.assertEqual(result['ignored_samples'], len(names))
        self.assertNotIn('private_error', json.dumps(result))

    def test_empty_queue(self):
        self.assertEqual(latency.report('{"batches": []}'),
                         {'latency': [], 'lifetime': [], 'ignored_samples': 0})

    def test_bad_container(self):
        for text in ('[]', '{}', '{"batches": [{"events": null}]}'):
            with self.assertRaises(ValueError):
                latency.report(text)

    def test_cli_error_does_not_echo_input(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'private-secret.json'
            path.write_text('private-user-message')
            process = subprocess.run([sys.executable, str(Path(latency.__file__)), str(path)],
                                     text=True, capture_output=True)
            self.assertEqual(process.returncode, 2)
            self.assertNotIn('private', process.stderr)
            self.assertEqual(process.stdout, '')


if __name__ == '__main__':
    unittest.main()
