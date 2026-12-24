"""Summarize two complete `justrust log` files from one Mobile revision."""
import json
from pathlib import Path
import re
from statistics import median
import sys


def read_log(path):
    log = Path(path).read_text()
    if log.count('test result: ok. 1 passed; 0 failed; 0 ignored;') != 1:
        raise SystemExit(f'{path}: expected one passing test')
    return log


if len(sys.argv) != 3:
    raise SystemExit('usage: summary.py REPO_LOG CLOUD_LOG')
repo, cloud = map(read_log, sys.argv[1:])
taps = re.findall(
    r'repo_destination first_frame=(true|false) visible_ms=(\d+\.\d+)\n'
    r'shortcut_replay fork=false claim_ms=330 publish_ms=400 requests=(\d+) '
    r'press_ms=\d+\.\d+ editor_ms=(\d+\.\d+) ready_ms=(\d+)\b', repo)
if not (len(taps) == repo.count('repo_destination first_frame=') == repo.count('shortcut_replay fork=') == 5):
    raise SystemExit('Expected five paired Common repos samples with matched delays')

rows = [json.loads(line.split('SSH_HANDOFF_SAMPLE ', 1)[1])
        for line in cloud.splitlines() if 'SSH_HANDOFF_SAMPLE ' in line]
cases = ('blocked', 'ready', 'fresh')
if [(r['trial'], r['case']) for r in rows] != [(n, c) for n in range(1, 6) for c in cases]:
    raise SystemExit('Expected five ordered blocked/ready/fresh Cloud trials')

first, visible, requests, editor, ready = zip(*taps)
print('repo first_frame:', first.count('true'), '/ 5, requests:', list(map(int, requests)))
for metric, column, cast in [('visible_ms', visible, float), ('editor_ms', editor, float), ('ready_ms', ready, int)]:
    times = list(map(cast, column))
    print(f'repo    {metric:12} {times}  median {median(times)} ms')
for case in cases:
    for metric in ('open_us', 'open_ping_us'):
        times = [r[metric] for r in rows if r['case'] == case]
        print(f'{case:7} {metric:12} {times}  median {median(times) / 1000:.3f} ms')
