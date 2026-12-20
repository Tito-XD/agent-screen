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
        self.directory = Path(self.temp.name).resolve()
        self.token = "a" * 64
        self.token_file = self.directory / "private-token"
        self.token_file.write_text(self.token)
        # Both implicit credential paths point at disposable fixtures, never this Mac's bridge.
        self.root = self.directory / "android"
        self.managed = self.directory / "Library/Application Support/Agent Screen/runtime/android/bridge-token"
        self.development = self.root / ".local/bridge-token"
        for mock in (patch.object(connector, "__file__", str(self.root / "connect-usb.py")),
                     patch.object(connector.Path, "home", return_value=self.directory)):
            mock.start()
            self.addCleanup(mock.stop)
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

    def test_defaults_keep_ink_and_color_credentials_packages_and_components_separate(self):
        self.managed.parent.mkdir(parents=True)
        self.development.parent.mkdir(parents=True)
        self.managed.write_text("b" * 64 + "\n")
        self.development.write_text("c" * 64 + "\n")
        color, ink = "cafe.tito.agentscreen", "cafe.tito.agentscreen.ink"
        custom = self.directory / "Reader Custom.apk"
        cases = [
            ([], color, "c" * 64, self.root / "dist/agent-screen.apk"),
            (["--ink"], ink, "b" * 64, self.root / "dist/agent-screen-ink.apk"),
            (["--package", ink], ink, "b" * 64, self.root / "dist/agent-screen-ink.apk"),
            (["--apk", str(self.directory / "agent-screen-ink.apk")],
             ink, "b" * 64, self.directory / "agent-screen-ink.apk"),
            (["--ink", "--package", ink, "--token-file", str(self.token_file), "--apk", str(custom)],
             ink, self.token, custom),
            (["--package", "local.test.viewer", "--apk", str(custom)],
             "local.test.viewer", "c" * 64, custom),
        ]
        devices = "List of devices attached\nreader\tdevice\nhandheld\tdevice\n"
        for extra, package, token, apk in cases:
            output = io.StringIO()
            with self.subTest(flags=extra), patch.object(connector, "bridge_ready", return_value=True) as ready, \
                    patch.object(connector.subprocess, "check_output", return_value=devices), \
                    patch.object(connector.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, "", "")) as run, \
                    contextlib.redirect_stdout(output):
                connector.main(["--adb", "fake-adb", "--serial", "reader", "--install"] + extra)
                ready.assert_called_once_with(18404, token)
                cmds = [call.args[0] for call in run.call_args_list]
                for cmd in cmds:
                    self.assertEqual(cmd[:3], ["fake-adb", "-s", "reader"])
                self.assertEqual(cmds[0][3:], ["install", "-r", str(apk)])
                self.assertEqual(cmds[1][3:], ["reverse", "tcp:18404", "tcp:18404"])
                self.assertEqual([cmd[5] for cmd in cmds if cmd[3:5] == ["shell", "run-as"]], [package] * 2)
                activity = "cafe.tito.agentscreen.MainActivity" if package == ink else ".MainActivity"
                self.assertEqual(cmds[-1][3:], ["shell", "am", "start", "-n", package + "/" + activity])
                self.assertNotIn(token, repr(cmds) + output.getvalue())
                pairing = [json.loads(c.kwargs["input"]) for c in run.call_args_list if "input" in c.kwargs]
                self.assertEqual(pairing, [{"endpoint": "http://127.0.0.1:18404", "token": token}])

    def test_boox_auto_freeze_only_reenables_the_exact_ink_package(self):
        adb = ['adb', '-s', 'reader']
        name = connector.INK_PACKAGE
        with patch.object(connector.subprocess, "check_output", side_effect=[
                'ONYX\n', 'package:' + name + '.preview\n',
                'ONYX\n', 'package:' + name + '\n']), \
                patch.object(connector.subprocess, "run") as run, patch.object(connector.time, "sleep"):
            connector.prepare_ink(adb, True)
            run.assert_not_called()
            connector.prepare_ink(adb, False)
            run.assert_called_once_with(adb + ['shell', 'pm', 'enable', '--user', 'current', name],
                                        check=True, stdout=subprocess.DEVNULL)

    def test_ink_reconnect_without_install_preserves_explicit_token_and_port(self):
        with patch.object(connector, "bridge_ready", return_value=True) as ready, \
                patch.object(connector.subprocess, "check_output", return_value="List of devices attached\nreader\tdevice\n"), \
                patch.object(connector.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, "", "")) as run, \
                contextlib.redirect_stdout(io.StringIO()):
            connector.main(self.args + ["--ink"])
        ready.assert_called_once_with(18405, self.token)
        self.assertFalse(any("install" in c.args[0] for c in run.call_args_list))
        self.assertEqual(run.call_args_list[-1].args[0][-1],
                         "cafe.tito.agentscreen.ink/cafe.tito.agentscreen.MainActivity")

    def test_ink_rejects_conflicting_targets_before_any_bridge_or_device_action(self):
        for extra in (["--ink", "--package", "cafe.tito.agentscreen"],
                      ["--ink", "--package", "unexpected.app"],
                      ["--ink", "--apk", "agent-screen.apk"],
                      ["--package", "cafe.tito.agentscreen.ink", "--apk", "agent-screen.apk"],
                      ["--package", "cafe.tito.agentscreen", "--apk", "agent-screen-ink.apk"],
                      ["--package", "custom.app"]):
            with self.subTest(flags=extra), patch.object(connector, "bridge_ready") as ready, \
                    patch.object(connector.subprocess, "check_output") as listing, \
                    patch.object(connector.subprocess, "run") as run, contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit):
                    connector.main(["--install", "--token-file", str(self.token_file)] + extra)
                ready.assert_not_called()
                listing.assert_not_called()
                run.assert_not_called()

    def test_ink_never_falls_back_to_a_different_device_or_development_token(self):
        devices = "List of devices attached\nhandheld\tdevice\nreader\tunauthorized\n"
        self.development.parent.mkdir(parents=True)
        self.development.write_text(self.token)
        with patch.object(connector, "bridge_ready", return_value=True) as ready, \
                patch.object(connector.subprocess, "check_output", return_value=devices) as listing, \
                patch.object(connector.subprocess, "run") as run, contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit):
                connector.main(["--ink", "--install"])
            ready.assert_not_called()
            listing.assert_not_called()
            for extra in ([], ["--serial", "reader"], ["--serial", "missing"]):
                with self.assertRaises(SystemExit):
                    connector.main(self.args + ["--ink", "--install"] + extra)
            run.assert_not_called()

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
