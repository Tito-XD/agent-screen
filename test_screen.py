"""Run the bridge loop against mocked devices; no network or archive writes."""
from contextlib import ExitStack
import hashlib
from pathlib import Path
import signal
import tempfile
import unittest
from unittest.mock import Mock, patch

import screen
from settings import DEFAULTS


class OfflineStartupTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="screen-loop-test-")
        self.addCleanup(self.directory.cleanup)
        self.runtime = Path(self.directory.name)
        self.events, self.statuses = [], []
        self.archive, self.stock = Mock(), Mock()
        self.stock.state.return_value = {"theme": 3}
        self.stock.get.return_value = b'{"brt":191}'
        self.player = Mock()
        self.player.wait_revision.return_value = True

    def run_three_iterations(self, recovered_native=None, initial_native=None, on_sleep=None):
        clock = {"mono": 100.0, "loops": 0, "renders": 0, "views": 0}
        handlers = {}

        def update(*_):
            clock["views"] += 1
            return {"mode": "work", "holding_request": False, "stats": {}, "summary": {}, "presence": {},
                    "pages": [{"source": "codex", "session_id": "fixture", "state": "working",
                               "title": "Local update {}".format(clock["views"]), "project": "Test"}]}

        def render(view, cfg, native):
            clock["renders"] += 1
            self.events.append(("render", clock["renders"], native))
            path = self.runtime / screen.FILENAME
            path.write_bytes("local preview {}".format(clock["renders"]).encode())
            return path, 1

        def sleep(_):
            clock["loops"] += 1
            clock["mono"] += 20
            if on_sleep:
                on_sleep(clock["loops"])
            if clock["loops"] == 3:
                handlers[signal.SIGTERM]()

        self.player.state.side_effect = lambda: {
            "revision": hashlib.sha256((self.runtime / screen.FILENAME).read_bytes()).hexdigest(), "error": None}
        experience = Mock()
        experience.update.side_effect = update
        probe = Mock(side_effect=[None, recovered_native] if recovered_native is not None else None,
                     return_value=initial_native)
        with ExitStack() as stack:
            for owner, name, value in (
                (screen, "RUNTIME", self.runtime),
                (screen, "probe_native", probe),
                (screen, "Device", Mock(return_value=self.stock)),
                (screen, "PhotoArchive", Mock(return_value=self.archive)),
                (screen, "Experience", Mock(return_value=experience)),
                (screen, "FramePlayer", Mock(return_value=self.player)),
                (screen, "load_settings", Mock(return_value=dict(DEFAULTS))),
                (screen, "fetch_state", Mock(return_value={"sessions": []})),
                (screen, "read_presence", Mock(return_value={})),
                (screen, "sample_metrics", Mock(return_value={})),
                (screen, "get_weather", Mock(return_value={})),
                (screen, "render_view", Mock(side_effect=render)),
                (screen, "save_status", Mock(side_effect=lambda **v: self.statuses.append(v))),
                (screen.time, "monotonic", lambda: clock["mono"]),
                (screen.time, "time", lambda: 1700000000 + clock["mono"]),
                (screen.time, "sleep", sleep),
                (screen.signal, "signal", lambda number, handler: handlers.update({number: handler})),
            ):
                stack.enter_context(patch.object(owner, name, value))
            stack.enter_context(patch("sys.argv", ["screen.py", "run", "--exclusive-album"]))
            stack.enter_context(patch("builtins.print"))
            screen.main()
        self.assertEqual(clock["loops"], 3)
        self.assertFalse((self.runtime / "bridge.pid").exists())
        return probe

    def test_offline_takeover_keeps_rendering_and_reports_pending_delivery(self):
        def unavailable():
            self.events.append(("takeover",))
            raise RuntimeError("mock device offline")

        self.archive.takeover.side_effect = unavailable
        probe = self.run_three_iterations()
        self.assertEqual([event[0] for event in self.events], ["render", "takeover"] * 3)
        updates = [value for value in self.statuses if value["running"]]
        self.assertEqual(len(updates), 3)
        self.assertTrue(all(value["delivered"] is False and value["error"] == "RuntimeError" for value in updates))
        self.assertEqual([value["title"] for value in updates], ["Local update 1", "Local update 2", "Local update 3"])
        self.stock.set_brightness.assert_not_called()
        self.stock.push.assert_not_called()
        self.assertGreaterEqual(probe.call_count, 2)

    def test_takeover_retries_until_success_then_runs_only_once(self):
        attempts = []

        def takeover():
            self.events.append(("takeover",))
            attempts.append(True)
            if len(attempts) == 1:
                raise RuntimeError("mock device offline")

        self.archive.takeover.side_effect = takeover
        self.run_three_iterations()
        self.assertEqual([event[0] for event in self.events], ["render", "takeover", "render", "takeover", "render"])
        self.assertEqual(self.archive.takeover.call_count, 2)
        self.stock.set_brightness.assert_called_once_with(191)
        self.assertEqual(self.stock.push.call_count, 2)
        updates = [value for value in self.statuses if value["running"]]
        self.assertEqual([value["delivered"] for value in updates], [False, True, True])

    def test_offline_stock_start_can_recover_as_native_without_restarting_host(self):
        self.archive.takeover.side_effect = RuntimeError("mock stock endpoint unavailable")
        native = Mock(runtime=self.runtime)
        native.state.return_value = {"brightness": 191}
        probe = self.run_three_iterations(recovered_native=native)
        self.assertEqual(probe.call_count, 2)
        self.assertEqual(self.archive.takeover.call_count, 2)
        self.assertEqual([event[2] for event in self.events], [False, False, True])
        self.player.start.assert_called_once_with()
        self.player.stop.assert_called_once_with()
        native.set_brightness.assert_called_once_with(191)
        updates = [value for value in self.statuses if value["running"]]
        self.assertEqual(updates[-1]["protocol"], "native")
        self.assertTrue(updates[-1]["delivered"])
        self.archive.restore.assert_not_called()

    def test_native_reboot_brightness_is_reapplied_on_next_health_check(self):
        native = Mock(runtime=self.runtime)
        remote = {"brightness": 191}
        reads = []

        def state():
            reads.append(remote["brightness"])
            return dict(remote)

        def set_brightness(value):
            self.events.append(("brightness", value))
            remote["brightness"] = value

        native.state.side_effect = state
        native.set_brightness.side_effect = set_brightness
        self.run_three_iterations(initial_native=native,
                                  on_sleep=lambda loop: remote.update(brightness=255) if loop == 1 else None)
        self.assertEqual(reads, [191, 255, 191])
        self.assertEqual(native.set_brightness.call_count, 2)
        self.assertEqual(remote["brightness"], 191)
        self.assertEqual([event[0] for event in self.events], ["render", "brightness", "render", "brightness", "render"])
        updates = [value for value in self.statuses if value["running"]]
        self.assertTrue(all(value["brightness"] == 191 and value["delivered"] for value in updates))
        self.player.start.assert_called_once_with()
        self.player.stop.assert_called_once_with()

    def test_native_health_failure_does_not_prevent_local_render_or_next_iteration(self):
        native = Mock(runtime=self.runtime)
        native.state.side_effect = [{"brightness": 191}, RuntimeError("mock reboot"), {"brightness": 255}]
        self.run_three_iterations(initial_native=native)
        self.assertEqual([event[0] for event in self.events], ["render"] * 3)
        self.assertEqual(native.set_brightness.call_count, 2)
        updates = [value for value in self.statuses if value["running"]]
        self.assertEqual([value["delivered"] for value in updates], [True, False, True])
        self.assertEqual(updates[1]["error"], "RuntimeError")


if __name__ == "__main__":
    unittest.main()
