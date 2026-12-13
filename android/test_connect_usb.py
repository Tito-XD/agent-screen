import contextlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch


spec = importlib.util.spec_from_file_location("connect_usb", Path(__file__).with_name("connect-usb.py"))
connector = importlib.util.module_from_spec(spec)
spec.loader.exec_module(connector)


class ConnectUsbTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.directory = Path(self.temp.name)
        self.token = "a" * 64
        self.token_file = self.directory / "private-token"
        self.token_file.write_text(self.token)
        self.args = ["--adb", "/example/android tools/adb", "--token-file", str(self.token_file),
                     "--apk", str(self.directory / "Agent Screen.apk"), "--port", "18405"]

    def tearDown(self):
        self.temp.cleanup()

    def test_explicit_serial_targets_every_device_operation_and_keeps_token_on_stdin(self):
        devices = "List of devices attached\nfirst\tdevice\nsecond\tdevice\nthird\tunauthorized\n"
        completed = subprocess.CompletedProcess([], 0, "Starting", "")
        output = io.StringIO()
        with patch.object(connector, "bridge_ready", return_value=True) as ready, \
                patch.object(connector.subprocess, "check_output", return_value=devices) as listing, \
                patch.object(connector.subprocess, "run", return_value=completed) as run, \
                contextlib.redirect_stdout(output):
            connector.main(self.args + ["--serial", "second", "--install"])
        ready.assert_called_once_with(18405, self.token)
        listing.assert_called_once_with([self.args[1], "devices"], text=True)
        for call in run.call_args_list:
            self.assertEqual(call.args[0][:3], [self.args[1], "-s", "second"])
            self.assertNotIn(self.token, repr(call.args))
        self.assertEqual(run.call_args_list[0].args[0][3:], ["install", "-r", str(self.directory / "Agent Screen.apk")])
        pairing = [call.kwargs["input"] for call in run.call_args_list if "input" in call.kwargs]
        self.assertEqual(len(pairing), 1)
        self.assertEqual(json.loads(pairing[0]), {"endpoint": "http://127.0.0.1:18405", "token": self.token})
        self.assertNotIn(self.token, output.getvalue())

    def test_multiple_devices_or_missing_selected_device_never_mutates_a_device(self):
        devices = "List of devices attached\nfirst\tdevice\nsecond\tdevice\n"
        for extra in ([], ["--serial", "missing"]):
            with self.subTest(extra=extra), patch.object(connector, "bridge_ready", return_value=True), \
                    patch.object(connector.subprocess, "check_output", return_value=devices), \
                    patch.object(connector.subprocess, "run") as run, \
                    contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit):
                    connector.main(self.args + extra)
                run.assert_not_called()

    def test_single_device_still_works_without_serial_or_install(self):
        devices = "List of devices attached\nonly\tdevice\n"
        completed = subprocess.CompletedProcess([], 0, "Starting", "")
        with patch.object(connector, "bridge_ready", return_value=True), \
                patch.object(connector.subprocess, "check_output", return_value=devices), \
                patch.object(connector.subprocess, "run", return_value=completed) as run, \
                contextlib.redirect_stdout(io.StringIO()):
            connector.main(self.args)
        self.assertTrue(run.call_args_list)
        for call in run.call_args_list:
            self.assertEqual(call.args[0][:3], [self.args[1], "-s", "only"])
            self.assertNotIn("install", call.args[0][3:])

    def test_bridge_check_uses_direct_loopback_and_does_not_follow_redirects(self):
        for status in (200, 302, 307, 401):
            connection = Mock()
            connection.getresponse.return_value.status = status
            with self.subTest(status=status), \
                    patch.dict(connector.os.environ, {"HTTP_PROXY": "http://proxy.invalid:8080", "ALL_PROXY": "http://proxy.invalid:8080"}), \
                    patch.object(connector.http.client, "HTTPConnection", return_value=connection) as client:
                self.assertEqual(connector.bridge_ready(18405, self.token), status == 200)
            client.assert_called_once_with("127.0.0.1", 18405, timeout=10)
            connection.request.assert_called_once_with("GET", "/v1/status", headers={"Authorization": "Bearer " + self.token})
            connection.close.assert_called_once_with()


if __name__ == "__main__":
    unittest.main()
