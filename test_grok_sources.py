import base64
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import grok_sources as grok
import observer


class GrokSourceTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="grok-sources-test-")
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.cache = self.root / "live-status.json"
        self.now = 1800000000.0
        self.roster = self.blob("sand.client.slice.account.fixture.roster.last-roster", {
            "schemaVersion": 1, "value": {"rows": [
                {"id": "one", "name": "Agent name", "title": "Explicit conversation title",
                 "path": "/private/work/project", "updatedAt": (self.now - 5) * 1000,
                 "lastEntry": {"text": "private conversation body"}, "description": "private description"},
                {"id": "two", "name": "Second agent", "title": "", "updatedAt": (self.now - 10) * 1000},
            ]}})
        self.transcript = self.blob("sand.client.account.transcript.replica.one", "must not open transcript")
        self.credentials = self.blob("sand.client.account.credentials", "must not open credentials")

    def blob(self, name, value):
        path = self.root / (base64.b32encode(name.encode()).decode().rstrip("=").lower() + ".blob")
        path.write_text(json.dumps(value))
        return path

    def write_cache(self, rows=None, **overrides):
        value = {"version": 1, "authorized": True, "ok": True, "checked_at": self.now,
                 "rows": [{"id": "one", "state": "working"}] if rows is None else rows}
        value.update(overrides)
        self.cache.write_text(json.dumps(value))

    def read(self):
        return grok.read_live_rows(self.root, self.cache, self.now)

    def test_roster_opens_only_allowlisted_blob_and_returns_scalars(self):
        before = {path: path.stat().st_mtime_ns for path in self.root.iterdir()}
        with patch.object(grok, "_json", wraps=grok._json) as read:
            rows = grok.read_roster(self.root)
        read.assert_called_once_with(self.roster)
        self.assertEqual(rows, [
            {"id": "one", "title": "Explicit conversation title", "project": "project", "updated_at": self.now-5},
            {"id": "two", "title": "Second agent", "updated_at": self.now-10},
        ])
        self.assertNotIn("private", json.dumps(rows))
        self.assertEqual(before, {path: path.stat().st_mtime_ns for path in self.root.iterdir()})

    def test_status_candidates_find_unlisted_id_from_filename_without_opening_it(self):
        self.blob("sand.client.slice.account.fixture.transcript.replicas.one", "private body")
        unlisted = self.blob("sand.client.slice.account.fixture.transcript.replicas.unlisted", "private body")
        with patch.object(grok, "_json", wraps=grok._json) as read:
            result = grok.read_status_candidates(self.root)
        read.assert_called_once_with(self.roster)
        self.assertEqual(result["agent_ids"], ["one", "two", "unlisted"])
        self.assertEqual(result["unlisted_ids"], ["unlisted"])
        self.assertEqual(result["account_scope"], "fixture")
        self.assertEqual((result["roster_count"], result["transcript_filename_count"]), (2, 2))
        self.assertNotIn("private", json.dumps(result))
        unlisted.unlink()
        unlisted.symlink_to(self.credentials)
        self.assertEqual(grok.read_status_candidates(self.root)["unlisted_count"], 0)

    def test_multiple_accounts_require_explicit_scope_before_opening_any_roster(self):
        other = self.blob("sand.client.slice.account.other.roster.last-roster", {
            "value": {"rows": [{"id": "another-account", "name": "Other account"}]}})
        self.blob("sand.client.slice.account.other.transcript.replicas.other-task", "private body")
        for method in (grok.read_roster, grok.read_status_candidates):
            with patch.object(grok, "_json", wraps=grok._json) as read:
                with self.assertRaises(ValueError):
                    method(self.root)
                read.assert_not_called()
        with patch.object(grok, "_json", wraps=grok._json) as read:
            result = grok.read_status_candidates(self.root, account_scope="fixture")
        read.assert_called_once_with(self.roster)
        self.assertEqual(result["agent_ids"], ["one", "two"])
        self.assertEqual([x["id"] for x in grok.read_roster(self.root, "other")], ["another-account"])

    def test_hidden_roster_ids_are_distinguished_from_unlisted_transcript_ids(self):
        data = json.loads(self.roster.read_text())
        data["value"]["rows"][0]["isHiddenFromSidebar"] = True
        self.roster.write_text(json.dumps(data))
        self.blob("sand.client.slice.account.fixture.transcript.replicas.one", "private body")
        result = grok.read_status_candidates(self.root)
        self.assertEqual(result["hidden_count"], 1)
        self.assertEqual(result["visible_roster_count"], 1)
        self.assertEqual(result["unlisted_count"], 0)
        self.assertEqual(result["agent_ids"], ["two", "one"])

    def test_no_authorized_cache_keeps_metadata_only(self):
        for revoked in (False, True):
            with self.subTest(revoked=revoked):
                if revoked:
                    self.write_cache(authorized=False)
                rows, status = self.read()
                self.assertEqual(status, {"authorized": False, "capability": "metadata", "status": "readable"})
                self.assertEqual(len(rows), 2)
                self.assertTrue(all(row["metadata_only"] and row["state"] == "stale" for row in rows))

    def test_fresh_authorized_cache_merges_only_known_ids_and_explicit_fields(self):
        self.write_cache(rows=[{"id": "one", "state": "working", "title": "do not trust cached title",
                                "output": "private tool output", "started_at": self.now-100},
                               {"id": "not-in-roster", "state": "working"}])
        rows, status = self.read()
        self.assertEqual(status, {"authorized": True, "capability": "lifecycle", "status": "readable"})
        self.assertEqual(rows[0], {"id": "one", "source": "grok", "state": "working",
                                  "title": "Explicit conversation title", "project": "project", "updated_at": self.now})
        self.assertTrue(rows[1]["metadata_only"])
        self.assertNotIn("not-in-roster", json.dumps(rows))
        self.assertNotIn("private", json.dumps(rows))
        self.assertNotIn("started_at", rows[0])

    def test_explicit_question_error_done_and_idle_are_preserved(self):
        for state in ("question", "error", "done", "idle"):
            with self.subTest(state=state):
                self.write_cache(rows=[{"id": "one", "state": state, "updated_at": self.now-8}])
                rows, status = self.read()
                self.assertEqual(rows[0]["state"], state)
                self.assertEqual(rows[0]["updated_at"], self.now-8)
                self.assertEqual(status["status"], "readable")

    def test_stale_future_failed_and_invalid_caches_never_keep_old_working(self):
        for changes in ({"checked_at": self.now-20.001}, {"checked_at": self.now+1}, {"ok": False},
                        {"authorized": 1}, {"version": 2}, {"checked_at": True}, {"rows": {}}):
            with self.subTest(changes=changes):
                self.write_cache(**changes)
                rows, status = self.read()
                self.assertEqual(rows, [])
                self.assertEqual(status["status"], "unavailable")
        self.write_cache(checked_at=self.now-20)
        self.assertEqual(self.read()[0][0]["state"], "working")

    def test_unknown_state_or_duplicate_id_is_not_inferred_as_working(self):
        for entries in ([{"id": "one", "state": "running"}],
                        [{"id": "one", "state": "working"}, {"id": "one", "state": "idle"}]):
            self.write_cache(rows=entries)
            rows, status = self.read()
            self.assertEqual(rows, [])
            self.assertEqual(status["status"], "unavailable")

    def test_completion_requires_a_real_recent_event_timestamp(self):
        self.write_cache(rows=[{"id": "one", "state": "done"}])
        row = self.read()[0][0]
        self.assertEqual((row["state"], row["updated_at"]), ("stale", 0))
        self.write_cache(rows=[{"id": "one", "state": "done", "settled_at": self.now-900.1}])
        self.assertEqual(self.read()[0][0]["state"], "idle")
        self.write_cache(rows=[{"id": "one", "state": "done", "settled_at": self.now+1}])
        self.assertEqual(self.read()[0][0]["state"], "stale")
        self.write_cache(rows=[{"id": "one", "state": "done", "updated_at": self.now,
                                "settled_at": self.now-8}])
        self.assertEqual(self.read()[0][0]["updated_at"], self.now-8)

    def test_invalid_cache_and_symlinks_do_not_read_credentials(self):
        self.cache.write_text("invalid json")
        self.assertEqual(self.read()[1]["status"], "unavailable")
        self.cache.unlink()
        self.cache.symlink_to(self.credentials)
        with patch.object(Path, "open", side_effect=AssertionError("symlink target must not open")):
            self.assertEqual(self.read()[1]["status"], "unavailable")
        self.roster.unlink()
        self.roster.symlink_to(self.credentials)
        with patch.object(grok, "_json", wraps=grok._json) as read:
            self.assertEqual(grok.read_roster(self.root), [])
        read.assert_not_called()

    def test_observer_exposes_lifecycle_only_with_fresh_authorized_cache(self):
        before = observer.fetch_state(paths={"grok": self.root}, now=self.now, grok_cache=self.cache)
        self.assertEqual(before["source_status"][0]["capability"], "metadata")
        self.write_cache()
        live = observer.fetch_state(paths={"grok": self.root}, now=self.now, grok_cache=self.cache)
        self.assertEqual(live["source_status"][0]["capability"], "lifecycle")
        self.assertEqual(live["source_status"][0]["status"], "readable")
        self.assertEqual(live["sessions"][0]["state"], "working")
        stale = observer.fetch_state(paths={"grok": self.root}, now=self.now+21, grok_cache=self.cache)
        self.assertEqual(stale["source_status"][0]["capability"], "lifecycle")
        self.assertEqual(stale["source_status"][0]["status"], "unavailable")
        self.assertEqual(stale["sessions"], [])

    def test_explicit_paths_and_home_never_open_global_live_cache(self):
        self.write_cache()
        with patch.object(observer, "GROK_LIVE_CACHE", self.cache), \
                patch.object(observer, "source_paths", return_value={"grok": self.root}), \
                patch.object(grok, "_json", wraps=grok._json) as reader:
            for arguments in ({"paths": {"grok": self.root}}, {"home": self.root}):
                with self.subTest(arguments=list(arguments)):
                    payload = observer.fetch_state(now=self.now, **arguments)
                    self.assertEqual(payload["source_status"][0]["capability"], "metadata")
                    self.assertTrue(all(row["metadata_only"] for row in payload["sessions"]))
        self.assertEqual([call.args[0] for call in reader.call_args_list], [self.roster, self.roster])

    def test_default_source_discovery_still_uses_runtime_live_cache(self):
        self.write_cache()
        with patch.object(observer, "GROK_LIVE_CACHE", self.cache), \
                patch.object(observer, "source_paths", return_value={"grok": self.root}):
            payload = observer.fetch_state(now=self.now)
        self.assertEqual(payload["source_status"][0]["capability"], "lifecycle")
        self.assertEqual(payload["sessions"][0]["state"], "working")

    def test_explicit_unknown_is_readable_but_does_not_activate_agent(self):
        from control import agent_rows
        self.write_cache(rows=[{"id": "one", "state": "unknown", "updated_at": self.now-120}])
        payload = observer.fetch_state(paths={"grok": self.root}, now=self.now, grok_cache=self.cache)
        row = next(row for row in payload["sessions"] if row["id"] == "one")
        self.assertEqual(row["state"], "unknown")
        self.assertEqual(row["updated_at"], self.now-120)
        self.assertEqual(payload["source_status"][0]["status"], "readable")
        self.assertFalse(agent_rows(payload)[0]["active"])
        self.assertEqual(agent_rows(payload)[0]["active_session_count"], 0)


if __name__ == "__main__":
    unittest.main()
