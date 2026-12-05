import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import grok_bridge as bridge


class GrokBridgeTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.runtime = Path(self.directory.name)

    def test_disabled_status_and_worker_never_read_credentials(self):
        with patch.object(bridge, "SavedGrokAuth") as auth:
            self.assertFalse(bridge.integration_status(self.runtime)["enabled"])
            self.assertFalse(bridge.start(self.runtime))
            bridge.run(self.runtime)
        auth.assert_not_called()

    def test_only_explicit_connect_enables_consent(self):
        with patch.object(bridge, "stop"), patch.object(bridge, "start") as start:
            result = bridge.connect(self.runtime)
        self.assertTrue(result["pending"])
        self.assertTrue(bridge.consent(self.runtime))
        self.assertFalse(bridge.integration_status(self.runtime)["connected"])
        start.assert_called_once()
        value = json.loads((self.runtime / "grok-consent.json").read_text())
        self.assertEqual(set(value), {"enabled", "origin", "approved_at"})

    def test_disconnect_removes_lifecycle_authorization(self):
        with patch.object(bridge, "stop"), patch.object(bridge, "start"):
            bridge.connect(self.runtime)
            bridge.disconnect(self.runtime)
        self.assertFalse(bridge.consent(self.runtime))
        cache = json.loads((self.runtime / "grok-live-status.json").read_text())
        self.assertFalse(cache["authorized"])
        self.assertEqual(cache["rows"], [])

    def test_denied_keychain_is_not_retried_automatically(self):
        bridge._atomic(self.runtime / "grok-consent.json", {"enabled": True, "origin": bridge.DEFAULT_BASE_URL})
        bridge._atomic(self.runtime / "grok-live-status.json", {"auth_blocked": True})
        with patch.object(bridge, "_worker_pid", return_value=None), \
                patch.object(bridge.subprocess, "Popen") as launch:
            self.assertFalse(bridge.start(self.runtime))
        launch.assert_not_called()

    def test_stale_running_never_counts_previous_completion(self):
        state = {"agent_id": "a", "is_running": True, "live": {"updated_at_ms": 800000,
                 "last_turn_settlement": {"outcome": "success", "settled_at_ms": 790000}}}
        self.assertEqual(bridge.normalize(state, 1000)["state"], "unknown")

    def test_working_ttl_and_waiting_have_distinct_lifetimes(self):
        state = {"agent_id": "a", "live": {"is_running": True, "updated_at_ms": 950000}}
        self.assertEqual(bridge.normalize(state, 1000)["state"], "working")
        self.assertNotIn("started_at", bridge.normalize(state, 1000))
        state["live"]["awaiting"] = {"since_ms": 600000}
        self.assertEqual(bridge.normalize(state, 1200)["state"], "question")

    def test_composing_and_retrying_are_explicit_working_signals(self):
        for field in ("is_composing_message", "is_retrying"):
            state = {"agent_id": "a", "live": {field: True, "updated_at_ms": 950000}}
            self.assertEqual(bridge.normalize(state, 1000)["state"], "working")

    def test_completion_requires_explicit_recent_timestamp(self):
        state = {"agent_id": "a", "live": {"last_turn_settlement": {"outcome": "success"}}}
        self.assertEqual(bridge.normalize(state, 1000)["state"], "idle")
        state["live"]["last_turn_settlement"]["settled_at_ms"] = 950000
        row = bridge.normalize(state, 1000)
        self.assertEqual(row["state"], "done")
        self.assertEqual(row["settled_at"], 950)
        self.assertEqual(bridge.normalize(state, 2000)["state"], "idle")

    def test_transport_rejects_another_origin_before_opening_socket(self):
        with patch.object(bridge.http.client, "HTTPSConnection") as create:
            with self.assertRaises(ValueError):
                bridge.transport("https://example.com/status", {}, b"", 5)
        create.assert_not_called()


if __name__ == "__main__":
    unittest.main()
