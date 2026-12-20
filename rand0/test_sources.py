import json
import subprocess
import unittest
from unittest.mock import patch

if __package__:
    from . import sources
else:
    import sources


class SnapshotTests(unittest.TestCase):
    def setUp(self):
        self.row = {
            "source": "codex", "session_id": "secret-session", "state": "working",
            "project": "/secret-path", "title": "secret-title", "detail": "secret-step",
            "detail_kind": "step", "elapsed_seconds": 179.9,
            "progress": {"kind": "plan", "completed": 1, "total": 3, "label": "secret-plan"},
        }
        self.view = {
            "now": 1000.0, "mode": "work", "pages": [self.row], "source_fresh": True,
            "presence": {"available": True, "locked": False, "away": False},
            "stats": {"completed_today": 9, "today_seconds": 3780.5}, "statistics_live": True,
            "payload": {"session": "secret-data"},
        }

    def read(self, private_text=False, **updates):
        with patch.object(sources.subprocess, "run") as run, patch.object(sources.time, "time", return_value=1002):
            run.return_value.stdout = json.dumps({**self.view, **updates}).encode()
            result = sources.read_snapshot(private_text=private_text)
            self.assertEqual(run.call_args.args[0], [str(sources._BACKEND), "snapshot"])
            self.assertTrue(run.call_args.kwargs["check"])
            return result

    def test_summary_only_by_default(self):
        result = self.read()
        self.assertNotIn("secret", str(result))
        self.assertEqual(result["status"], "live")
        self.assertEqual(result["completed"], 9)
        self.assertEqual(result["today_seconds"], 3780.5)
        row = result["pages"][0]
        self.assertEqual(row["minutes"], 2)
        self.assertEqual(row["request"], "")
        self.assertEqual(row["detail"], "计划进度 1/3")
        self.assertRegex(row["key"], r"^[0-9a-f]{16}$")
        self.row.update(source="/secret-custom-source", progress={"kind": "tools", "completed": 4})
        page = self.read()["pages"][0]
        self.assertEqual(page["source"], "agent")
        self.assertEqual(page["detail"], "工具调用 4")

    def test_opt_in_text_discards_unrelated_details(self):
        page = self.read(private_text=True)["pages"][0]
        self.assertEqual(page["title"], "secret-title")
        self.assertEqual(page["detail"], "secret-step")
        self.assertNotIn("secret-session", str(page))
        self.row["detail"] = "  "
        self.assertEqual(self.read(private_text=True)["pages"][0]["detail"], "secret-plan")
        self.row["progress"]["label"] = None
        self.assertEqual(self.read(private_text=True)["pages"][0]["detail"], "计划进度 1/3")
        self.row["detail"] = "unrelated text"
        self.row["state"] = "question"
        self.assertEqual(self.read(private_text=True)["pages"][0]["detail"], "")
        self.assertEqual(self.read()["pages"][0]["title"], "等待回答")

    def test_page_identity_survives_reordering_and_new_status(self):
        first = self.read()["pages"][0]["key"]
        self.row.update(title="another", state="approval")
        changed = self.read(pages=[dict(self.row, source="claude"), self.row,
                                   dict(self.row, session_id="different")])["pages"]
        self.assertEqual(first, changed[1]["key"])
        self.assertEqual(len({item["key"] for item in changed}), 3)

    def test_new_request_in_same_session(self):
        self.row.update(state="question", detail_kind="question", detail_id="secret-1")
        page = self.read()["pages"][0]
        self.assertRegex(page["request"], r"^[0-9a-f]{16}$")
        self.assertNotIn("secret", str(page))
        self.row["detail"] = "changed"
        self.assertEqual(self.read(private_text=True)["pages"][0]["request"], page["request"])
        self.row["detail_id"] = "secret-2"
        self.assertNotEqual(self.read()["pages"][0]["request"], page["request"])
        self.row.update(state="approval", detail_id="", detail_kind="approval")
        approval = self.read()["pages"][0]
        self.row["detail"] = "second approval"
        second = self.read()["pages"][0]
        self.assertNotEqual(second["request"], approval["request"])
        self.assertEqual(second["key"], page["key"])

    def test_private_even_with_opt_in(self):
        cases = [{"mode": "away"}, {"paused": True}, {"presence": None}]
        for k, v in (("locked", True), ("away", True), ("available", False)):
            cases.append({"presence": {**self.view["presence"], k: v}})
        for overrides in cases:
            with self.subTest(overrides=overrides):
                self.assertEqual(self.read(private_text=True, **overrides),
                                 {"status": "private", "pages": [], "completed": None, "today_seconds": None})

    def test_no_invented_counts_or_duration(self):
        for bad in (-1, True, None, float("nan"), float("inf")):
            self.row.update(elapsed_seconds=bad, progress={"kind": "tools", "completed": bad})
            result = self.read(stats={"completed_today": bad, "today_seconds": bad})
            self.assertIsNone(result["today_seconds"])
            self.assertIsNone(result["completed"])
            self.assertIsNone(result["pages"][0]["minutes"])
            self.assertFalse(result["pages"][0]["detail"])
        for flags in ({"statistics_unavailable": True}, {"statistics_live": False}):
            self.assertEqual(self.read(mode="idle", **flags),
                             {"status": "idle", "pages": [], "completed": None, "today_seconds": None})

    def test_failed_collection_and_expired_pages(self):
        for overrides in ({"now": 20}, {"now": 1100}, {"ok": False}, {"source_fresh": False},
                          {"display_hold": True}, {"pages": [None, {"state": []}]}, {"mode": "unknown"}):
            result = self.read(private_text=True, **overrides)
            self.assertEqual(result["status"], "offline")
            self.assertEqual(result["pages"], [])
        for error in (FileNotFoundError(), subprocess.TimeoutExpired("snapshot", 6),
                      subprocess.CalledProcessError(1, "snapshot")):
            with patch.object(sources.subprocess, "run", side_effect=error):
                self.assertEqual(sources.read_snapshot()["status"], "offline")
        with patch.object(sources.subprocess, "run") as run:
            run.return_value.stdout = b"bad json"
            self.assertEqual(sources.read_snapshot()["status"], "offline")


if __name__ == "__main__":
    unittest.main()
