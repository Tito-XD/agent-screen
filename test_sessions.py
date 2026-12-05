import json
import subprocess
import unittest
from unittest.mock import patch

from sessions import DEFAULT_STATE_URL, fetch_state, select_screen, select_screens


def session(identifier="one", state="working", **fields):
    return {"id": identifier, "state": state, "source": "codex", "project": "demo", **fields}


class SelectScreenTests(unittest.TestCase):
    def test_internal_approval_reviewer_does_not_take_over_display(self):
        reviewer = session("a", title="Guardian review")
        actual = session("b", state="done", title="User task")
        self.assertEqual(select_screen({"sessions": [reviewer, actual]})["session_id"], "b")
        self.assertEqual(select_screen({"sessions": [reviewer]})["state"], "idle")

    def test_verified_glance_states(self):
        cases = {
            "working": "working", "waiting": "approval", "question": "question",
            "error": "error", "done": "done", "idle": "idle", "stale": "unknown",
            "approval": "unknown", "failed": "unknown", "new-state": "unknown",
        }
        for incoming, expected in cases.items():
            with self.subTest(state=incoming):
                self.assertEqual(select_screen({"sessions": [session(state=incoming)]})["state"], expected)

    def test_attention_precedes_work_and_completion(self):
        ordered = ["waiting", "question", "error", "working", "stale", "done", "idle"]
        for index, expected in enumerate(ordered):
            with self.subTest(state=expected):
                rows = [session(str(i), state) for i, state in enumerate(ordered[index:])]
                self.assertEqual(select_screen({"sessions": list(reversed(rows))})["session_id"], "0")

    def test_polling_age_and_order_do_not_rotate_sessions(self):
        a = session("a", age=100, elapsed=200)
        b = session("b", age=1, elapsed=20)
        first = select_screen({"sessions": [b, a]}, now=100)
        a["age"], b["age"] = 0, 900
        self.assertEqual(first, select_screen({"sessions": [a, b]}, now=9999))
        self.assertEqual(first["session_id"], "a")

    def test_new_workbuddy_activity_takes_over_older_codex_turn(self):
        codex = session("a", started_at=100, updated_at=150)
        workbuddy = session("z", source="workbuddy", activity_at=120, updated_at=140)
        self.assertEqual(select_screen({"sessions": [codex, workbuddy]})["source"], "workbuddy")
        codex.update(started_at=160, updated_at=161)
        self.assertEqual(select_screen({"sessions": [workbuddy, codex]})["source"], "codex")
        codex.update(state="done", updated_at=170)
        self.assertEqual(select_screen({"sessions": [codex, workbuddy]})["source"], "workbuddy")

    def test_activity_timestamp_falls_back_to_update_when_missing(self):
        codex = session("a", updated_at=100)
        workbuddy = session("z", source="workbuddy", activity_at=float("nan"), updated_at=120)
        self.assertEqual(select_screen({"sessions": [codex, workbuddy]})["source"], "workbuddy")
        codex.update(state="waiting")
        self.assertEqual(select_screen({"sessions": [codex, workbuddy]})["source"], "codex")

    def test_carousel_caps_live_sessions_and_excludes_idle_and_history(self):
        rows = [session(str(i), updated_at=i) for i in range(1, 9)]
        rows += [session("attention", state="waiting"), session("idle", state="idle", updated_at=20),
                 session("history", updated_at=30, metadata_only=True)]
        pages = select_screens({"sessions": rows})
        self.assertEqual([p["session_id"] for p in pages], ["attention", "8", "7", "6", "5", "4"])
        self.assertEqual(len(select_screens({"sessions": rows[-2:]})), 1)

    def test_empty_is_idle_but_malformed_is_unknown(self):
        self.assertEqual(select_screen({"sessions": []})["state"], "idle")
        for invalid in (None, {}, {"sessions": {}}, {"sessions": [None]}):
            with self.subTest(payload=invalid):
                self.assertEqual(select_screen(invalid)["state"], "unknown")

    def test_unpaired_hardware_does_not_hide_live_sessions(self):
        self.assertEqual(select_screen({"connected": False, "sessions": [session()]})["state"], "working")

    def test_paused_bridge_is_unknown(self):
        self.assertEqual(select_screen({"paused": True, "sessions": [session(state="done")]})["state"], "unknown")

    def test_failed_local_readers_are_not_idle(self):
        payload = {"sessions": [], "source_status": [
            {"supported": True, "available": True, "status": "unavailable"}]}
        self.assertEqual(select_screen(payload)["state"], "unknown")

    def test_metadata_records_do_not_hide_completed_work(self):
        actual = session("done", state="done")
        metadata = session("metadata", state="stale", metadata_only=True)
        self.assertEqual(select_screen({"sessions": [metadata, actual]})["session_id"], "done")
        self.assertEqual(select_screen({"sessions": [metadata]})["state"], "idle")

    def test_only_display_metadata_and_title_fallback(self):
        result = select_screen({"sessions": [session(title="  ", detail="private", action="command")]})
        self.assertEqual(set(result), {"state", "source", "project", "title", "session_id"})
        self.assertEqual(result["title"], "demo")
        self.assertNotIn("private", json.dumps(result))

    def test_title_is_bounded_and_single_line(self):
        result = select_screen({"sessions": [session(title=" long\n" * 100)]})
        self.assertLessEqual(len(result["title"]), 2048)
        self.assertNotIn("\n", result["title"])


class FetchStateTests(unittest.TestCase):
    @patch("sessions.subprocess.run")
    def test_fetch_discards_non_display_content(self, run):
        run.return_value = subprocess.CompletedProcess([], 0, json.dumps({
            "sessions": [session(title="Title", detail="private", action="raw command")],
            "devices": [{"secret": "ignored"}], "paused": False,
        }), "")
        payload = fetch_state(DEFAULT_STATE_URL)
        self.assertEqual(set(payload), {"sessions", "paused"})
        self.assertEqual(set(payload["sessions"][0]), {"id", "source", "project", "title", "state"})
        self.assertNotIn("private", json.dumps(payload))
        args, kwargs = run.call_args
        self.assertIn(DEFAULT_STATE_URL, args[0])
        self.assertNotIn("shell", kwargs)

    @patch("sessions.subprocess.run")
    def test_failed_or_malformed_fetch_is_not_empty_success(self, run):
        for code, body in ((7, ""), (0, "not JSON"), (0, "{}"), (0, '{"sessions":[null]}')):
            with self.subTest(code=code, body=body):
                run.return_value = subprocess.CompletedProcess([], code, body, "")
                with self.assertRaises(RuntimeError):
                    fetch_state(DEFAULT_STATE_URL)

    @patch("sessions.subprocess.run", side_effect=subprocess.TimeoutExpired("curl", 3))
    def test_timeout_is_reported(self, run):
        with self.assertRaises(RuntimeError):
            fetch_state(DEFAULT_STATE_URL)


if __name__ == "__main__":
    unittest.main()
