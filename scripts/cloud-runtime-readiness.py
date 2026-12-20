#!/usr/bin/env python3
"""Read-only mobile cloud rollout compatibility gate. Never starts a turn or VM."""

import argparse
import json
import subprocess
import sys
import urllib.parse
import urllib.request

REQUIRED_CAPABILITIES = frozenset({
    "turns.v1", "exec_worker.v1", "turn_context.v1", "turns.cancel.v1",
    "mobile.cloud.v1", "turns.stream.v1",
})
MAX_HEALTH_BYTES = 65536


def health_url(base):
    parsed = urllib.parse.urlsplit(base)
    if parsed.username or parsed.password or parsed.query or parsed.fragment:
        raise ValueError("Runtime URL must not contain credentials, query, or fragment")
    if parsed.scheme != "https" and not (
        parsed.scheme == "http" and parsed.hostname in {"localhost", "127.0.0.1", "::1"}
    ):
        raise ValueError("Runtime URL must use HTTPS, except loopback test endpoints")
    if not parsed.hostname:
        raise ValueError("Runtime URL requires a hostname")
    return base.rstrip("/") + "/health"


def check_health(health):
    if not isinstance(health, dict) or health.get("ok") is not True:
        raise ValueError("Runtime health did not report ok=true")
    capabilities = health.get("capabilities")
    if not isinstance(capabilities, list) or any(not isinstance(item, str) for item in capabilities):
        raise ValueError("Runtime health has no valid capability list")
    missing = sorted(REQUIRED_CAPABILITIES - set(capabilities))
    return {"compatible": not missing, "missing_capabilities": missing}


def probe(base):
    request = urllib.request.Request(health_url(base), headers={"Accept": "application/json"})
    with urllib.request.urlopen(request, timeout=10) as response:
        body = response.read(MAX_HEALTH_BYTES + 1)
    if len(body) > MAX_HEALTH_BYTES:
        raise ValueError("Runtime health response exceeds 64 KiB")
    return check_health(json.loads(body))


def check_companion(binary):
    # Clap --help exits before authentication/startup, so this never opens a
    # session, uploads credentials, updates a binary, or starts a daemon.
    result = subprocess.run(
        [binary, "--no-update", "--serverless", "api", "--help"],
        capture_output=True, text=True, timeout=10, check=False,
    )
    return result.returncode == 0 and "--require-serverless-context" in result.stdout


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gateway", default="https://runtime.jcode.sh")
    parser.add_argument("--companion", help="Optional local companion binary to inspect without launching it")
    args = parser.parse_args(argv)
    try:
        report = probe(args.gateway)
        if args.companion:
            report["companion_compatible"] = check_companion(args.companion)
            report["compatible"] = report["compatible"] and report["companion_compatible"]
        report["scope"] = "protocol compatibility only, not a deployed inference round trip"
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        # Never print arbitrary endpoint bodies or process output, which may
        # include account data when a misconfigured endpoint serves a login.
        report = {"compatible": False, "error": type(error).__name__}
    print(json.dumps(report, sort_keys=True))
    return 0 if report["compatible"] else 1


if __name__ == "__main__":
    sys.exit(main())
