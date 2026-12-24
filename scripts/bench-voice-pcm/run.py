#!/usr/bin/env python3
"""Paired Linux replay of the capture worker, not microphone or transcript timing."""

import argparse
import json
import math
import os
from pathlib import Path
import platform
import re
import statistics
import subprocess
import tempfile
import tomllib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
METRICS = ["callback_ns", "first_ns", "full_800_ns", "full_1600_ns", "eof_ns"]


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT)


def build(work, side, sha, mocks):
    dest = work / side
    dest.mkdir()
    archive = git("archive", sha, "Cargo.lock", "src/perf.rs", "src/voice_capture.rs", "src/voice_capture")
    subprocess.run(["tar", "xf", "-"], input=archive, cwd=dest, check=True)
    # cfg(test) imports the real queue and substitutes native calls on Linux.
    tests = dest / "src/voice_capture/audio_queue/tests.rs"
    for name, wrapper in [("AudioQueueStart", "mock_start"), ("AudioQueueGetProperty", "mock_property")]:
        if mocks.count(f"fn {name}(") != 1:
            raise ValueError(f"expected one native stand-in: {name}")
        mocks = mocks.replace(f"fn {name}(", f"fn {wrapper}(")
    probe = (HERE / "replay.rs").read_text()
    queue = (dest / "src/voice_capture/audio_queue.rs").read_text()
    if re.search(r"fn start\([^)]*\bMic\b", queue):
        probe = probe.replace("Queue::start(control, ", "Queue::start(control, crate::voice_capture::Mic::default(), ")
    tests.write_text(mocks + "\n" + probe)
    (dest / "src/lib.rs").write_text("#![allow(dead_code)]\nmod perf;\nmod voice_capture;\n")
    (dest / "Cargo.toml").write_text(f'''[workspace]
[package]
name = "voice-pcm-{side}"
version = "0.0.0"
edition = "2024"
[dependencies]
futures = "0.3"
log = "0.4"
syn = {{ version = "2", features = ["full"] }}
tokio = {{ version = "1", features = ["sync"] }}
''')
    # Cargo prunes the application lockfile. Reject any new registry input.
    def dependencies():
        packages = tomllib.loads((dest / "Cargo.lock").read_text())["package"]
        return {(p["name"], p["version"], p["checksum"]) for p in packages if "checksum" in p}

    original = dependencies()
    subprocess.run(["cargo", "metadata", "--offline", "--format-version=1"], cwd=dest,
                   stdout=subprocess.DEVNULL, check=True)
    if not dependencies() <= original:
        raise ValueError("dependencies outside application lock")
    output = subprocess.check_output([
        "justrust", "test", "--remote", "--locked", "--release", "--lib", "--no-run",
        "--message-format=json-render-diagnostics",
    ], cwd=dest, text=True)
    binary, = [m["executable"] for m in map(json.loads, output.splitlines()) if m.get("executable")]
    return binary, dependencies()


def trial(binary, stalled):
    prefix = "voice_capture::audio_queue::sys::replay_"
    names = [prefix + "pcm"] + ([prefix + "stalled"] if stalled else [])
    log = subprocess.check_output([binary, "--exact", *names, "--nocapture", "--test-threads=1"],
                                  env=dict(os.environ, JCODE_MOBILE_PERF="0"), timeout=10, text=True)
    result = json.loads(re.search(r"REPLAY (\[.*\])", log)[1])
    row = dict(zip([*METRICS, "packet_samples"], result, strict=True))
    if stalled:
        row["stalled_ns"] = int(re.search(r"STALLED (\d+)", log)[1])
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before")
    parser.add_argument("after")
    parser.add_argument("--pairs", type=int, default=30)
    parser.add_argument("--no-stalled", action="store_true")
    args = parser.parse_args()
    if args.pairs < 1:
        parser.error("--pairs must be positive")
    commits = {s: git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}").decode().strip()
               for s, ref in [("before", args.before), ("after", args.after)]}
    work = Path(tempfile.mkdtemp(prefix="pcm-replay.", dir=os.environ["JCODE_SCRATCH_DIR"])).resolve()
    print(f"Linux synthetic PCM replay, not device startup or words: {work}", flush=True)
    # Use identical native mocks and buffer delivery from the before commit.
    source = git("show", commits["before"] + ":src/voice_capture/audio_queue/tests.rs").decode()
    mocks, marker, _ = source.partition("fn start() -> ")
    if not marker:
        raise ValueError("cannot locate the end of the original queue stand-ins")
    binaries = {side: build(work, side, sha, mocks) for side, sha in commits.items()}
    if binaries["before"][1] != binaries["after"][1]:
        raise ValueError("unmatched dependencies")
    (work / "home").mkdir()
    os.environ["JCODE_HOME"] = str(work / "home")
    rows = {side: [] for side in commits}
    with (work / "trials.jsonl").open("w") as raw:
        for pair in range(args.pairs + 1):  # pair 0 warms both, never included in summaries
            order = list(commits) if pair % 2 else list(reversed(commits))
            for index, side in enumerate(order):
                row = trial(binaries[side][0], not args.no_stalled)
                print(json.dumps(dict(pair=pair, position=index + 1, side=side, sha=commits[side], **row)), file=raw, flush=True)
                if pair:
                    rows[side].append(row)
    summary = dict(commits=commits, pairs=args.pairs, platform=platform.system() + " " + platform.machine(),
                   builder=subprocess.check_output(["justrust", "--version"], text=True).strip())
    for metric in METRICS + ([] if args.no_stalled else ["stalled_ns"]):
        a, b = [[row[metric] for row in trials] for trials in rows.values()]
        summary[metric.removesuffix("_ns") + "_ms"] = {
            side: dict(median=statistics.median(xs) / 1e6, p95=sorted(xs)[math.ceil(.95 * len(xs)) - 1] / 1e6)
            for side, xs in zip(commits, [a, b])
        } | {"median_paired_before_minus_after": statistics.median(x - y for x, y in zip(a, b)) / 1e6}
    text = json.dumps(summary, indent=2)
    (work / "summary.json").write_text(text + "\n")
    print(text)


if __name__ == "__main__":
    main()
