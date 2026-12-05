"""Control commands use mocked device requests and invented network details."""
import io
import json
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

import control


class WiFiControlTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="wifi-control-test-")
        self.addCleanup(self.directory.cleanup)
        self.runtime = Path(self.directory.name)
        self.display = Mock()
        self.display.configure_wifi.return_value = {"ok": True, "status": "submitted", "connected": False}

    def command(self, action, values=None):
        output = io.StringIO()
        input_data = io.StringIO(json.dumps(values)) if values is not None else Mock()
        code = 0
        with patch.object(control, "RUNTIME", self.runtime), \
                patch.object(control, "NativeDevice", return_value=self.display) as device, \
                patch.object(control.sys, "argv", ["control.py", action]), \
                patch.object(control.sys, "stdin", input_data), \
                patch.object(control.sys, "stdout", output):
            try:
                control.main()
            except SystemExit as exc:
                code = exc.code
        return code, json.loads(output.getvalue()), device, input_data

    def test_wifi_cli_reports_only_submitted_and_invalidates_cached_connectivity(self):
        cache = self.runtime / "device-status.json"
        cache.write_text('{"device":{"reachable":true}}')
        code, result, device, _ = self.command("wifi", {"ssid": "Test network", "password": "invented-password"})
        self.assertEqual(code, 0)
        self.assertEqual(result, {"ok": True, "status": "submitted", "connected": False})
        device.assert_called_once_with("192.168.4.1", self.runtime)
        self.display.configure_wifi.assert_called_once_with("Test network", "invented-password")
        self.assertFalse(cache.exists())

    def test_wifi_cli_failure_never_returns_ok(self):
        self.display.configure_wifi.side_effect = RuntimeError("Device request failed (curl 28)")
        code, result, _, _ = self.command("wifi", {"ssid": "Test network", "password": "invented-password"})
        self.assertEqual(code, 1)
        self.assertFalse(result["ok"])
        self.assertNotIn("invented-password", json.dumps(result))
        self.assertNotIn("status", result)

    def test_invalid_wifi_payload_does_not_contact_device(self):
        for values in ([], {"ssid": "Test network"}, {"ssid": "Test", "password": "", "extra": 1}):
            with self.subTest(values=values):
                code, result, device, _ = self.command("wifi", values)
                self.assertEqual(code, 1)
                self.assertFalse(result["ok"])
                device.assert_not_called()

    def test_wifi_status_is_readonly_ap_probe_and_does_not_read_stdin(self):
        state = {"product": "AgentScreen", "v": 1, "online": False}
        self.display.state.return_value = state
        code, result, device, stdin = self.command("wifi-status")
        self.assertEqual(code, 0)
        self.assertEqual(result, {"ok": True, "device": state})
        device.assert_called_once_with("192.168.4.1", self.runtime)
        stdin.read.assert_not_called()
        self.display.configure_wifi.assert_not_called()
        self.display.state.assert_called_once_with()

    def test_wifi_status_unavailable_is_nonzero_and_safe(self):
        self.display.state.side_effect = RuntimeError("Device request failed (curl 7)")
        code, result, _, _ = self.command("wifi-status")
        self.assertEqual(code, 1)
        self.assertEqual(result, {"ok": False, "error": "Device request failed (curl 7)"})

    def test_cache_cleanup_failure_does_not_hide_acknowledged_submission(self):
        with patch.object(control, "RUNTIME", self.runtime), \
                patch.object(control, "NativeDevice", return_value=self.display), \
                patch.object(Path, "unlink", side_effect=OSError("cache unavailable")):
            result = control.configure_wifi({"ssid": "Test", "password": ""})
        self.assertEqual(result["status"], "submitted")


class ProtocolDiscoveryTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="protocol-discovery-test-")
        self.addCleanup(self.directory.cleanup)
        self.runtime = Path(self.directory.name)
        for name, value in (("RUNTIME", self.runtime), ("load_settings", Mock(return_value={"brightness": 191})),
                            ("current_pid", Mock(return_value=None)),
                            ("device_rows", Mock(return_value=[])),
                            ("weather_status", Mock(return_value={"enabled": False, "status": "disabled"})),
                            ("fetch_state", Mock(return_value={"sessions": [], "source_status": []}))):
            patcher = patch.object(control, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def test_native_is_identified_without_running_bridge_and_replaces_stock_cache(self):
        (self.runtime / "device-kind.json").write_text('{"protocol":"stock"}')
        (self.runtime / "device-status.json").write_text(json.dumps({"checked_at": 0, "device": {
            "ip": control.IP, "protocol": "stock", "reachable": False}}))
        native_state = {"product": "AgentScreen", "v": 1, "brightness": 191}
        with patch.object(control, "curl", side_effect=RuntimeError("stock endpoint missing")) as stock, \
                patch.object(control.NativeDevice, "_request", return_value=native_state) as native:
            result = control.snapshot()
            self.assertFalse(result["running"])
            self.assertFalse(result["delivered"])
            self.assertEqual(result["device"], {"ip": control.IP, "protocol": "native",
                             "reachable": True, "brightness": 191, "theme": "native"})
            self.assertEqual(json.loads((self.runtime / "device-kind.json").read_text()),
                             {"protocol": "native", "ip": control.IP})
            self.assertEqual(json.loads((self.runtime / "device-status.json").read_text())["device"], result["device"])
            self.assertEqual(control.snapshot()["device"], result["device"])
        stock.assert_called_once()
        native.assert_called_once_with("/api/status")

    def test_working_stock_protocol_is_preserved_without_native_probe(self):
        with patch.object(control, "curl", side_effect=[b'{"theme":3}', b'{"brt":191}']), \
                patch.object(control.NativeDevice, "_request") as native:
            result = control.snapshot()
        self.assertEqual(result["device"], {"ip": control.IP, "protocol": "stock",
                         "reachable": True, "brightness": 191, "theme": 3})
        native.assert_not_called()
        self.assertFalse((self.runtime / "device-kind.json").exists())

    def test_non_agent_screen_response_does_not_promote_protocol_or_reachability(self):
        with patch.object(control, "curl", side_effect=RuntimeError("stock endpoint missing")), \
                patch.object(control.NativeDevice, "_request", return_value={"product": "Other", "v": 1}):
            result = control.snapshot()
        self.assertFalse(result["device"]["reachable"])
        self.assertEqual(result["device"]["protocol"], "stock")
        self.assertFalse((self.runtime / "device-kind.json").exists())

    def test_native_protocol_does_not_reuse_recent_stock_status(self):
        (self.runtime / "device-kind.json").write_text('{"protocol":"native"}')
        (self.runtime / "device-status.json").write_text(json.dumps({"checked_at": time.time(), "device": {
            "ip": control.IP, "protocol": "stock", "reachable": True, "brightness": 70, "theme": 3}}))
        with patch.object(control, "curl") as stock, \
                patch.object(control.NativeDevice, "_request", return_value={"product": "AgentScreen", "v": 1, "brightness": 191}) as native:
            result = control.snapshot()
        self.assertEqual(result["device"]["protocol"], "native")
        self.assertEqual(result["device"]["brightness"], 191)
        stock.assert_not_called()
        native.assert_called_once_with("/api/status")

    def test_weather_failure_does_not_hide_device_status_or_raise_sync_error(self):
        with patch.object(control, "curl", side_effect=[b'{"theme":3}', b'{"brt":191}']), \
                patch.object(control, "weather_status", side_effect=RuntimeError("provider unavailable")) as weather:
            result = control.snapshot()
        weather.assert_called_once_with(schedule=True)
        self.assertTrue(result["device"]["reachable"])
        self.assertEqual(result["weather"]["status"], "unavailable")
        self.assertNotIn("error", result)

    def test_service_status_failure_keeps_existing_device_controls_readable(self):
        with patch.object(control, "curl", side_effect=[b'{"theme":3}', b'{"brt":191}']), \
                patch.object(control, "device_rows", side_effect=RuntimeError("launchctl unavailable")):
            result = control.snapshot()
        self.assertTrue(result["device"]["reachable"])
        self.assertEqual(result["devices"], [])
        self.assertEqual(result["devices_error"], "无法读取后台服务状态")
        self.assertNotIn("error", result)

    def test_managed_devices_are_included_without_replacing_legacy_snapshot(self):
        rows = [{"id": "smalltv", "running": False}, {"id": "times-gate", "running": True}]
        with patch.object(control, "curl", side_effect=[b'{"theme":3}', b'{"brt":191}']), \
                patch.object(control, "device_rows", return_value=rows):
            result = control.snapshot()
        self.assertEqual(result["devices"], rows)
        self.assertFalse(result["running"])
        self.assertTrue(result["device"]["reachable"])


class WeatherControlTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="weather-control-test-")
        self.addCleanup(self.directory.cleanup)
        self.runtime = Path(self.directory.name)
        self.weather = Mock()
        self.astronomy = Mock()
        self.astronomy.enrich_weather.side_effect = lambda value: {**value, "astronomy": {"moon_phase_label": "残月"}}
        for patcher in (patch.object(control, "RUNTIME", self.runtime),
                        patch.dict(control.sys.modules, {"weather": self.weather, "sky_context": self.astronomy})):
            patcher.start()
            self.addCleanup(patcher.stop)

    def command(self, action, values=None):
        output = io.StringIO()
        stdin = io.StringIO(json.dumps(values)) if values is not None else Mock()
        code = 0
        with patch.object(control.sys, "argv", ["control.py", action]), \
                patch.object(control.sys, "stdin", stdin), patch.object(control.sys, "stdout", output):
            try:
                control.main()
            except SystemExit as exc:
                code = exc.code
        return code, json.loads(output.getvalue()), stdin

    def test_status_schedules_detached_refresh_and_enriches_cached_data(self):
        self.weather.get_weather.return_value = {"enabled": True, "status": "loading"}
        result = control.weather_status(schedule=True)
        self.weather.get_weather.assert_called_once_with(runtime=self.runtime)
        self.weather.status.assert_not_called()
        self.assertEqual(result["astronomy"]["moon_phase_label"], "残月")

    def test_plain_weather_status_only_reads_cache(self):
        self.weather.status.return_value = {"enabled": False, "status": "disabled"}
        control.weather_status()
        self.weather.status.assert_called_once_with(self.runtime)
        self.weather.get_weather.assert_not_called()

    def test_search_returns_city_results_without_changing_configuration(self):
        city = {"id": 1791247, "name": "武汉", "timezone": "Asia/Shanghai"}
        self.weather.search.return_value = [city]
        code, result, _ = self.command("weather-search", {"query": "武汉"})
        self.assertEqual((code, result), (0, {"ok": True, "results": [city]}))
        self.weather.search.assert_called_once_with("武汉")
        self.weather.configure.assert_not_called()

    def test_setting_preserves_boolean_and_nested_city_and_returns_enriched_snapshot(self):
        values = {"enabled": True, "city": {"id": 1791247, "name": "武汉", "latitude": 30.58333}}
        self.weather.configure.return_value = {"enabled": True, "status": "loading"}
        code, result, _ = self.command("weather-set", values)
        self.assertEqual(code, 0)
        self.weather.configure.assert_called_once_with(values, self.runtime)
        self.assertTrue(result["ok"])
        self.assertIn("astronomy", result["weather"])

    def test_refresh_never_waits_for_stdin(self):
        self.weather.refresh.return_value = {"enabled": True, "status": "stale"}
        code, result, stdin = self.command("weather-refresh")
        self.assertEqual(code, 0)
        stdin.read.assert_not_called()
        self.weather.refresh.assert_called_once_with(self.runtime)
        self.assertEqual(result["weather"]["status"], "stale")

    def test_invalid_command_payload_does_not_reach_weather_provider(self):
        for action, values in (("weather-search", {"query": 5}), ("weather-search", {"query": "武汉", "x": 1}),
                               ("weather-set", {}), ("weather-set", []), ("weather-set", {"brightness": 30})):
            with self.subTest(action=action, values=values):
                code, result, _ = self.command(action, values)
                self.assertEqual(code, 1)
                self.assertFalse(result["ok"])
        self.weather.search.assert_not_called()
        self.weather.configure.assert_not_called()


if __name__ == "__main__":
    unittest.main()
