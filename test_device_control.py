"""Public app/CLI device actions, with no launchd or device side effects."""
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import control
import launcher
import times_gate


class DeviceControlTests(unittest.TestCase):
    def setUp(self):
        self.manager = Mock()
        self.rows = {key: {"id": key, "running": True} for key in ("smalltv", "times-gate")}
        self.manager.status.return_value = self.rows
        self.manager.start_all.return_value = self.rows
        self.manager.stop_all.return_value = self.rows
        self.manager.start.return_value = self.rows["times-gate"]
        self.manager.stop.return_value = self.rows["times-gate"]
        self.manager.set_autostart.return_value = self.rows["times-gate"]
        patcher = patch.dict("sys.modules", {"display_services": self.manager})
        patcher.start()
        self.addCleanup(patcher.stop)

    def command(self, action, payload=None):
        output = io.StringIO()
        stdin = io.StringIO(json.dumps(payload)) if payload is not None else Mock()
        code = 0
        with patch.object(control.sys, "argv", ["control.py", action]), \
                patch.object(control.sys, "stdin", stdin), patch.object(control.sys, "stdout", output):
            try:
                control.main()
            except SystemExit as error:
                code = error.code
        return code, json.loads(output.getvalue()), stdin

    def test_each_device_action_is_scoped_to_the_selected_device(self):
        for action, method in (("device-start", "start"), ("device-stop", "stop")):
            code, result, _ = self.command(action, {"device": "times-gate"})
            self.assertEqual(code, 0)
            self.assertTrue(result["ok"])
            getattr(self.manager, method).assert_called_once_with("times-gate")
        code, _, _ = self.command("device-autostart", {"device": "times-gate", "enabled": False})
        self.assertEqual(code, 0)
        self.manager.set_autostart.assert_called_once_with("times-gate", False)

    def test_invalid_device_or_autostart_input_has_no_service_side_effect(self):
        cases = [("device-start", {"device": "unknown"}),
                 ("device-stop", {"device": "times-gate", "enabled": True}),
                 ("device-autostart", {"device": "times-gate", "enabled": 1}),
                 ("device-autostart", {"device": "times-gate"}),
                 ("device-start", [])]
        for action, payload in cases:
            code, result, _ = self.command(action, payload)
            self.assertEqual(code, 1)
            self.assertFalse(result["ok"])
        self.manager.assert_has_calls([])
        self.assertEqual(self.manager.mock_calls, [])

    def test_all_device_buttons_do_not_read_stdin_and_call_managed_actions(self):
        for action in ("start", "stop"):
            code, result, stdin = self.command(action)
            self.assertEqual(code, 0)
            self.assertEqual(result["devices"], list(self.rows.values()))
            stdin.read.assert_not_called()
            getattr(self.manager, action + "_all").assert_called_once_with()

    def test_service_failure_is_reported_as_failure_instead_of_success(self):
        self.manager.start_all.side_effect = RuntimeError("Times Gate 启动失败")
        code, result, _ = self.command("start")
        self.assertEqual(code, 1)
        self.assertEqual(result, {"ok": False, "error": "Times Gate 启动失败"})

    def test_status_adapts_service_dictionary_to_app_rows(self):
        self.assertEqual(control.device_rows(), list(self.rows.values()))

    def test_old_times_gate_cli_uses_manager_including_preview_options(self):
        with tempfile.TemporaryDirectory() as folder, \
                patch.object(times_gate, "RUNTIME", Path(folder)), \
                patch.object(control.sys, "stdout", io.StringIO()), \
                patch.object(control.sys, "argv", ["times_gate.py", "start", "--clock", "--static", "--layout", "dashboard"]):
            times_gate.main()
        self.manager.start.assert_called_once_with("times-gate", options=["--static", "--clock", "--layout", "dashboard"])
        with tempfile.TemporaryDirectory() as folder, \
                patch.object(times_gate, "RUNTIME", Path(folder)), \
                patch.object(control.sys, "stdout", io.StringIO()), \
                patch.object(control.sys, "argv", ["times_gate.py", "stop"]):
            times_gate.main()
        self.manager.stop.assert_called_once_with("times-gate")

    def test_old_small_screen_stop_unloads_service_instead_of_signalling_worker(self):
        with tempfile.TemporaryDirectory() as folder, \
                patch.object(launcher, "RUNTIME", Path(folder)), \
                patch.object(control.sys, "stdout", io.StringIO()), \
                patch.object(control.sys, "argv", ["launcher.py", "stop"]):
            launcher.main()
        self.manager.stop.assert_called_once_with("smalltv")


if __name__ == "__main__":
    unittest.main()
