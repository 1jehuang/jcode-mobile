#!/usr/bin/env python3
"""Offline, fixed-label mobile duration aggregation. Never emits raw input."""
import argparse
from collections import defaultdict
import json
import math
from pathlib import Path
import re
import sys

# Fixed instrumentation labels only. Never derive output labels from arbitrary text.
LABELS = set("""app_launched app_fonts_loaded app_first_render app_prewarm
 direct_ssh direct_ssh_failed control_plane_wake_direct_ssh control_plane_ready
 prewarm_direct_ssh master_revalidated master_revalidation_failed ssh_handshake
 cold_connect_lock_wait control_plane_request wake_direct_ssh_probe
 control_plane_poll_delay ssh_public_key_auth
 execution_discovery execution_health execution_admission execution_grant
 startup_sessions session_runtime_validation
 ssh_authenticated channel_opened api_hello session_connect session_fork
 session_attach session_ready session_lost_after session_connect_failed
 session_connect_error session_history wake_probe_failed wake_probe_timed_out
 ui_history_apply ui_open_to_history ui_slow_frame_build ui_open_to_transcript_render
 ui_local_open_to_history ui_local_open_to_transcript_render
 ui_computer_start_to_tab ui_computer_start_to_submit ui_computer_start_to_ack
 ui_computer_start_to_ready ui_computer_repo_to_history ui_computer_home_to_history
 ui_computer_fork_to_history mobile_sync_session_action_success mobile_sync_live_tail_success
 mobile_sync_lookup_success mobile_sync_transcript_success
 ui_transcript_render wake_probe_succeeded initial_history initial_models
 initial_sessions initial_other""".split())
LABELS.update('request_' + name for name in "message cancel soft_interrupt cancel_soft_interrupts ping history set_model set_reasoning_effort compact rename clear list_sessions".split())
# RequestTiming records one POST per submission, but possibly several status
# reads per receipt. Report those distributions separately, never as pairs.
QUEUE_OUTCOMES = ('success', 'transport_error', 'invalid_json', 'http_error',
                  'unauthorized', 'forbidden', 'session_missing', 'payload_too_large',
                  'rate_limited', 'server_error', 'unavailable')
LABELS.update(f'mobile_sync_{op}_{outcome}' for op in ('message', 'command') for outcome in QUEUE_OUTCOMES)
QUEUE_REQUEST = re.compile(
    r'\[CLOUD_TIMING\] stage=mobile_sync_request operation=(message|command) outcome=('
    + '|'.join(QUEUE_OUTCOMES) + r') duration_ms=([0-9]{1,9}\.[0-9]{3})')
LIFETIMES = {'session_lost_after'}
MAX_MS = 604800000
MIC_FIELDS = ('swipe_to_start', 'start_to_request', 'start_to_pcm', 'swipe_to_pcm')
MIC_START = re.compile(
    r'^[0-9]+\.[0-9]{3} \[INFO\] jcode_mobile::voice_capture: mic_start source=(queue|wav)'
    + ''.join(f' {field}_ms=' + r'([0-9]{1,9}\.[0-9]{2})' for field in MIC_FIELDS)
    + r'\r?$', re.MULTILINE)


def normalize(name):
    return name.replace(' + ', '_').replace(' ', '_') if isinstance(name, str) else ''


def percentile(values, fraction):
    """Nearest-rank percentile, including small samples without interpolation."""
    return values[max(0, math.ceil(len(values) * fraction) - 1)]


def samples(text, log=False):
    if log:
        for line in text.splitlines():
            queue = QUEUE_REQUEST.fullmatch(line)
            if queue:
                operation, outcome, ms = queue.groups()
                yield f'mobile_sync_{operation}_{outcome}', float(ms)
                continue
            match = re.search(r'\bconn_timing (.+?) ([0-9]+(?:\.[0-9]+)?)ms\s*$', line)
            if match:
                yield normalize(match[1]), float(match[2])
        return
    data = json.loads(text)
    if not isinstance(data, dict) or not isinstance(data.get('batches'), list):
        raise ValueError('expected a diagnostics queue or account-scoped batches response')
    seen = set()
    for batch in data['batches']:
        if not isinstance(batch, dict):
            continue
        events = batch.get('events', [])
        if not isinstance(events, list):
            raise ValueError('invalid events container')
        for event in events:
            if not isinstance(event, dict) or event.get('kind') != 'timing':
                continue
            # Retry batches and overlapping exports must not inflate counts.
            identity = (batch.get('run_id'), event.get('seq'))
            if isinstance(identity[0], str) and type(identity[1]) is int:
                if identity in seen:
                    continue
                seen.add(identity)
            yield event.get('name'), event.get('duration_ms')


def report(text, log=False):
    groups = defaultdict(list)
    ignored = 0
    for name, duration in samples(text, log):
        if (not isinstance(name, str) or name not in LABELS or isinstance(duration, bool)
                or not isinstance(duration, (int, float))
                or not 0 <= duration <= MAX_MS or not math.isfinite(duration)):
            ignored += 1
            continue
        groups[name].append(duration)
    # Local-only labels must not be accepted from diagnostics or conn_timing.
    if log:
        for match in MIC_START.finditer(text):
            source, *values = match.groups()
            durations = [float(value) for value in values]
            if max(durations) > MAX_MS:
                continue
            for field, duration in zip(MIC_FIELDS, durations):
                groups[f'mic_{source}_{field}'].append(duration)
    result = {'latency': [], 'lifetime': [], 'ignored_samples': ignored}
    for name, values in groups.items():
        values.sort()
        row = dict(name=name, count=len(values), p50_ms=percentile(values, .5),
                   p95_ms=percentile(values, .95), max_ms=values[-1])
        result['lifetime' if name in LIFETIMES else 'latency'].append(row)
    for section in ('latency', 'lifetime'):
        result[section].sort(key=lambda row: (-row['p95_ms'], -row['max_ms'], row['name']))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('input', help='local queue, scoped ops response, or log file, read only')
    parser.add_argument('--log', action='store_true', help='parse fixed conn_timing, mobile message/receipt and mic_start lines')
    args = parser.parse_args()
    try:
        path = Path(args.input)
        if path.stat().st_size > 16 * 1024 * 1024:
            raise ValueError('input exceeds offline report bound')
        result = report(path.read_text(), args.log)
    except (OSError, ValueError, TypeError, KeyError):
        print('Cannot read valid diagnostics input. No input details emitted.', file=sys.stderr)
        return 2
    print(json.dumps(result, indent=2, allow_nan=False))
    return 0


if __name__ == '__main__':
    sys.exit(main())
