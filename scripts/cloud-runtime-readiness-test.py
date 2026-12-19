#!/usr/bin/env python3
"""Offline tests for the non-mutating mobile runtime rollout gate."""
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("cloud_runtime_readiness", Path(__file__).with_name("cloud-runtime-readiness.py"))
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)


class ReadinessTests(unittest.TestCase):
    def test_current_protocol_is_compatible(self):
        self.assertTrue(gate.check_health({"ok": True, "capabilities": sorted(gate.REQUIRED_CAPABILITIES)})["compatible"])

    def test_old_live_gateway_is_rejected(self):
        report = gate.check_health({"ok": True, "capabilities": ["turns.v1", "exec_worker.v1", "run_hook.v1"]})
        self.assertFalse(report["compatible"])
        self.assertEqual(report["missing_capabilities"], [
            "mobile.cloud.v1", "turn_context.v1", "turns.cancel.v1", "turns.stream.v1",
        ])

    def test_relay_capable_gateway_without_direct_streaming_is_rejected(self):
        for missing in ("mobile.cloud.v1", "turns.stream.v1"):
            with self.subTest(missing=missing):
                capabilities = sorted(gate.REQUIRED_CAPABILITIES - {missing})
                report = gate.check_health({"ok": True, "capabilities": capabilities})
                self.assertEqual(report, {"compatible": False, "missing_capabilities": [missing]})

    def test_unhealthy_or_malformed_health_is_rejected(self):
        for health in [None, [], {}, {"ok": False}, {"ok": 1}, {"ok": True, "capabilities": "turns.v1"}, {"ok": True, "capabilities": [1]}]:
            with self.subTest(health=health), self.assertRaises(ValueError):
                gate.check_health(health)

    def test_url_requires_secure_origin_and_no_credentials(self):
        for url in ["http://runtime.jcode.sh", "https://user:secret@runtime.jcode.sh", "https://runtime.jcode.sh?token=secret", "https://runtime.jcode.sh#secret", "file:///etc/passwd"]:
            with self.subTest(url=url), self.assertRaises(ValueError):
                gate.health_url(url)
        self.assertEqual(gate.health_url("https://runtime.jcode.sh/"), "https://runtime.jcode.sh/health")
        self.assertEqual(gate.health_url("http://127.0.0.1:1234"), "http://127.0.0.1:1234/health")

    def test_probe_only_gets_bounded_public_health(self):
        body = json.dumps({"ok": True, "capabilities": sorted(gate.REQUIRED_CAPABILITIES)}).encode()
        response = io.BytesIO(body)
        with patch.object(gate.urllib.request, "urlopen", return_value=response) as call:
            self.assertTrue(gate.probe("https://runtime.jcode.sh")["compatible"])
        request = call.call_args.args[0]
        self.assertEqual(request.get_method(), "GET")
        self.assertEqual(request.full_url, "https://runtime.jcode.sh/health")
        self.assertIsNone(request.data)
        self.assertNotIn("Authorization", request.headers)
        self.assertEqual(call.call_args.kwargs["timeout"], 10)

    def test_oversized_health_is_rejected(self):
        with patch.object(gate.urllib.request, "urlopen", return_value=io.BytesIO(b" " * (gate.MAX_HEALTH_BYTES + 1))):
            with self.assertRaisesRegex(ValueError, "64 KiB"):
                gate.probe("https://runtime.jcode.sh")

    def test_companion_only_inspects_help_without_starting_or_updating(self):
        result = subprocess.CompletedProcess([], 0, "--require-serverless-context", "")
        with patch.object(gate.subprocess, "run", return_value=result) as call:
            self.assertTrue(gate.check_companion("/path/jcode"))
        self.assertEqual(call.call_args.args[0], ["/path/jcode", "--no-update", "--serverless", "api", "--help"])
        self.assertEqual(call.call_args.kwargs["timeout"], 10)

    def test_old_or_failed_companion_is_rejected(self):
        for result in [subprocess.CompletedProcess([], 0, "old options", ""), subprocess.CompletedProcess([], 1, "--require-serverless-context", "")]:
            with patch.object(gate.subprocess, "run", return_value=result):
                self.assertFalse(gate.check_companion("/path/jcode"))

    def test_gate_has_nonzero_exit_without_leaking_endpoint_error(self):
        output = io.StringIO()
        with patch.object(gate, "probe", side_effect=OSError("private account token")), contextlib.redirect_stdout(output):
            self.assertEqual(gate.main([]), 1)
        self.assertNotIn("private account token", output.getvalue())
        self.assertEqual(json.loads(output.getvalue()), {"compatible": False, "error": "OSError"})

    def test_success_requires_both_runtime_and_companion(self):
        for companion_ok in [True, False]:
            output = io.StringIO()
            with patch.object(gate, "probe", return_value={"compatible": True, "missing_capabilities": []}), patch.object(gate, "check_companion", return_value=companion_ok), contextlib.redirect_stdout(output):
                self.assertEqual(gate.main(["--companion", "/path/jcode"]), 0 if companion_ok else 1)
            self.assertEqual(json.loads(output.getvalue())["companion_compatible"], companion_ok)


if __name__ == "__main__":
    unittest.main()
