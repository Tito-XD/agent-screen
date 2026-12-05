"""Protocol and recovery checks with local images and mocked HTTP only."""
import hashlib
import json
from pathlib import Path
import struct
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
from urllib.parse import parse_qs

from PIL import Image, ImageChops, PngImagePlugin

import native_transport as native


class CredentialLocationTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.runtime = Path(directory.name) / "runtime"
        self.runtime.mkdir()
        self.legacy = Path(directory.name) / "credentials.local.json"
        self.legacy.write_text(json.dumps({"key": "1" * 64}))
        patched = patch.object(native, "KEY_FILE", self.legacy)
        patched.start()
        self.addCleanup(patched.stop)

    def test_installed_private_credential_takes_precedence(self):
        (self.runtime / "native-credentials.json").write_text(json.dumps({"key": "2" * 64}))
        self.assertEqual(native.NativeDevice("192.168.31.151", self.runtime).auth_key(), "2" * 64)

    def test_source_checkout_keeps_using_existing_firmware_credential(self):
        self.assertEqual(native.NativeDevice("192.168.31.151", self.runtime).auth_key(), "1" * 64)

    def test_invalid_installed_credential_does_not_silently_use_another_key(self):
        (self.runtime / "native-credentials.json").write_text('{"key":"invalid"}')
        with self.assertRaisesRegex(RuntimeError, "missing or invalid"):
            native.NativeDevice("192.168.31.151", self.runtime).auth_key()


class EncodingTests(unittest.TestCase):
    def test_solid_full_frame_is_one_big_endian_rgb565_run(self):
        actual = native.encode_patch(Image.new("RGB", (240, 240), (0, 255, 0)))
        self.assertEqual(actual, b"ASR2" + struct.pack(">HHHHHH", 0, 0, 240, 240, 57600, 0x07E0))

    def test_patch_is_row_major_and_does_not_encode_unrelated_pixels(self):
        image = Image.new("RGB", (240, 240), "black")
        for xy, color in [((5, 7), "red"), ((6, 7), "lime"), ((5, 8), "blue"), ((6, 8), "white")]:
            image.putpixel(xy, Image.new("RGB", (1, 1), color).getpixel((0, 0)))
        expected = b"ASR2" + struct.pack(">HHHH", 5, 7, 2, 2)
        expected += b"".join(struct.pack(">HH", 1, color) for color in (0xF800, 0x07E0, 0x001F, 0xFFFF))
        self.assertEqual(native.encode_patch(image, (5, 7, 7, 9)), expected)

    def test_rgb565_equivalent_rgb_colors_share_one_run(self):
        image = Image.new("RGB", (240, 240))
        image.putpixel((0, 0), (248, 252, 248))
        image.putpixel((1, 0), (255, 255, 255))
        self.assertEqual(native.encode_patch(image, (0, 0, 2, 1))[-4:], struct.pack(">HH", 2, 0xFFFF))

    def test_high_detail_runs_cover_exactly_the_declared_rectangle(self):
        image = Image.new("RGB", (240, 240))
        image.putdata([((x * 17) % 256, (y * 19) % 256, (x + y) % 256)
                       for y in range(240) for x in range(240)])
        encoded = native.encode_patch(image)
        self.assertEqual(struct.unpack(">HHHH", encoded[4:12]), (0, 0, 240, 240))
        self.assertEqual((len(encoded) - 12) % 4, 0)
        runs = list(struct.iter_unpack(">HH", encoded[12:]))
        self.assertTrue(all(1 <= count <= 65535 for count, _ in runs))
        self.assertEqual(sum(count for count, _ in runs), 57600)

    def test_invalid_display_rectangles_are_rejected(self):
        image = Image.new("RGB", (240, 240))
        for box in ((-1, 0, 2, 2), (0, -1, 2, 2), (0, 0, 241, 240),
                    (0, 0, 240, 241), (10, 10, 10, 11), (10, 10, 9, 11),
                    (), (0, 0, 240), (0.0, 0, 240, 240), (True, 0, 240, 240)):
            with self.subTest(box=box), self.assertRaises(ValueError):
                native.encode_patch(image, box)

    def test_smaller_source_is_not_silently_padded_into_a_full_frame(self):
        for size in ((239, 240), (240, 239), (1, 1), (241, 240)):
            with self.subTest(size=size), self.assertRaises(ValueError):
                native.encode_patch(Image.new("RGB", size), (0, 0, 240, 240))


class PatchPlanTests(unittest.TestCase):
    def test_distant_star_changes_do_not_repaint_the_sky_between_them(self):
        previous = Image.new("RGB", (240, 240), (8, 16, 24))
        current = previous.copy()
        points = [(15, 20), (210, 30), (30, 210), (190, 195)]
        for point in points:
            current.putpixel(point, (248, 252, 248))
        boxes = native.changed_rectangles(current, previous)
        self.assertEqual(len(boxes), 4)
        self.assertEqual(sum(native._area(box) for box in boxes), 4)
        applied = previous.copy()
        for box in boxes:
            applied.paste(current.crop(box), box)
        self.assertIsNone(ImageChops.difference(applied, current).getbbox())

    def test_rgb_changes_below_device_color_precision_do_not_trigger_a_patch(self):
        previous = Image.new("RGB", (240, 240), (248, 252, 248))
        current = Image.new("RGB", (240, 240), (255, 255, 255))
        self.assertEqual(native.changed_rectangles(current, previous), [])

    def test_compact_dot_animation_remains_one_request_and_dense_scene_does_not_fragment(self):
        previous = Image.new("RGB", (240, 240))
        current = previous.copy()
        current.putpixel((160, 100), (255, 255, 255))
        current.putpixel((215, 155), (255, 255, 255))
        self.assertEqual(native.changed_rectangles(current, previous), [(160, 100, 216, 156)])
        self.assertEqual(native.changed_rectangles(Image.new("RGB", (240, 240), "white"), previous),
                         [(0, 0, 240, 240)])

    def test_split_plan_covers_arbitrary_changes_without_exceeding_request_limit(self):
        previous = Image.new("RGB", (240, 240))
        current = previous.copy()
        for index in range(80):
            current.putpixel(((index * 67) % 240, (index * 41) % 240), (248, 252, 248))
        boxes = native.changed_rectangles(current, previous)
        self.assertLessEqual(len(boxes), 4)
        applied = previous.copy()
        for box in boxes:
            applied.paste(current.crop(box), box)
        self.assertIsNone(ImageChops.difference(current, applied).getbbox())


class RequestTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="native-request-test-")
        self.addCleanup(self.directory.cleanup)
        self.device = native.NativeDevice("192.168.31.151", Path(self.directory.name))
        # An invented test token; never read the user's credentials.
        self.key = "ab" * 32
        self.device.key = self.key

    def test_mutating_request_keeps_key_in_stdin_not_argv(self):
        response = SimpleNamespace(returncode=0, stdout=b'{"ok":true}', stderr=b"")
        with patch.object(native.subprocess, "run", return_value=response) as run:
            self.device.heartbeat()
        argv = run.call_args.args[0]
        self.assertNotIn(self.key, " ".join(argv))
        self.assertIn(b"X-AgentScreen-Key: " + self.key.encode(), run.call_args.kwargs["input"])
        self.assertIn("--config", argv)
        self.assertIn("--noproxy", argv)

    def test_public_status_does_not_load_or_send_credentials(self):
        self.device.key = None
        key_file = Mock()
        response = SimpleNamespace(returncode=0, stdout=b'{"product":"AgentScreen","v":1}', stderr=b"")
        with patch.object(native, "KEY_FILE", key_file), patch.object(native.subprocess, "run", return_value=response) as run:
            self.device.state()
        key_file.read_text.assert_not_called()
        self.assertEqual(run.call_args.kwargs["input"], b"")
        self.assertNotIn("--config", run.call_args.args[0])

    def test_curl_failure_discards_server_diagnostics_and_secret(self):
        response = SimpleNamespace(returncode=22, stdout=b"", stderr=("echo " + self.key).encode())
        with patch.object(native.subprocess, "run", return_value=response):
            with self.assertRaises(RuntimeError) as caught:
                self.device.heartbeat()
        self.assertNotIn(self.key, str(caught.exception))
        self.assertNotIn("echo", str(caught.exception))

    def test_frame_uses_multipart_and_removes_temporary_body(self):
        uploaded = []

        def request(argv, **kwargs):
            form = argv[argv.index("--form") + 1]
            self.assertTrue(form.startswith("frame=@"))
            path = Path(form[len("frame=@"):].split(";", 1)[0])
            self.assertEqual(path.read_bytes()[:12], b"ASR2" + struct.pack(">HHHH", 1, 2, 3, 4))
            uploaded.append(path)
            self.assertNotIn(self.key, " ".join(argv))
            return SimpleNamespace(returncode=0, stdout=b'{"ok":true,"frame_id":1}', stderr=b"")

        with patch.object(native.subprocess, "run", side_effect=request):
            self.assertEqual(self.device.frame(Image.new("RGB", (240, 240)), (1, 2, 4, 6))["frame_id"], 1)
        self.assertTrue(uploaded)
        self.assertTrue(all(not path.exists() for path in uploaded))

    def test_rejected_frame_is_not_reported_as_success(self):
        with patch.object(self.device, "_request", return_value={"ok": False}):
            with self.assertRaisesRegex(RuntimeError, "not accepted"):
                self.device.frame(Image.new("RGB", (240, 240)))

    def test_invalid_key_is_rejected_before_starting_curl(self):
        self.device.key = '"\nheader = "injected"'
        with patch.object(native.subprocess, "run") as run:
            with self.assertRaisesRegex(RuntimeError, "key.*invalid"):
                self.device.heartbeat()
        run.assert_not_called()

    def test_wifi_acknowledgement_means_submitted_not_connected(self):
        ssid, password = "测试 & +网络", "invented &+= password"
        uploaded = []

        def request(argv, **kwargs):
            self.assertEqual(argv[-1], self.device.base + "/wifi")
            self.assertNotIn(password, " ".join(argv))
            self.assertNotIn(ssid, " ".join(argv))
            self.assertNotIn(self.key, " ".join(argv))
            self.assertNotIn(password.encode(), kwargs["input"])
            body = argv[argv.index("--data-binary") + 1]
            self.assertTrue(body.startswith("@"))
            path = Path(body[1:])
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(parse_qs(path.read_text()), {"ssid": [ssid], "password": [password]})
            uploaded.append(path)
            return SimpleNamespace(returncode=0, stdout="连接中。成功后设备会显示网络地址。".encode(), stderr=b"")

        with patch.object(native.subprocess, "run", side_effect=request):
            result = self.device.configure_wifi(ssid, password)
        self.assertEqual(result, {"ok": True, "status": "submitted", "connected": False})
        self.assertTrue(uploaded)
        self.assertTrue(all(not path.exists() for path in uploaded))

    def test_wifi_unrecognized_http_success_is_not_submission_success(self):
        with patch.object(self.device, "_request", return_value=b"<html>unrelated login page</html>"):
            with self.assertRaisesRegex(RuntimeError, "无法确认"):
                self.device.configure_wifi("Test network", "invented-password")

    def test_wifi_curl_failure_cleans_up_and_does_not_echo_password(self):
        password = "invented-sensitive-password"
        uploaded = []

        def request(argv, **kwargs):
            uploaded.append(Path(argv[argv.index("--data-binary") + 1][1:]))
            return SimpleNamespace(returncode=28, stdout=password.encode(), stderr=password.encode())

        with patch.object(native.subprocess, "run", side_effect=request):
            with self.assertRaises(RuntimeError) as caught:
                self.device.configure_wifi("Test network", password)
        self.assertNotIn(password, str(caught.exception))
        self.assertIn("curl 28", str(caught.exception))
        self.assertTrue(uploaded)
        self.assertTrue(all(not path.exists() for path in uploaded))

    def test_wifi_invalid_bytes_and_nul_are_rejected_before_http(self):
        invalid = [(None, "example-password"), ("", "example-password"),
                   ("猫" * 11, "example-password"), ("bad\0ssid", "example-password"),
                   ("bad\ud800ssid", "example-password"), ("Test", None),
                   ("Test", "猫" * 22), ("Test", "private\0password"),
                   ("Test", "private\ud800password")]
        with patch.object(self.device, "_request") as request:
            for ssid, password in invalid:
                with self.subTest(ssid=repr(ssid), password_type=type(password).__name__):
                    with self.assertRaises(ValueError) as caught:
                        self.device.configure_wifi(ssid, password)
                    self.assertNotIn("private", str(caught.exception))
        request.assert_not_called()

    def test_wifi_preserves_valid_maximum_name_and_open_network(self):
        with patch.object(self.device, "_request", return_value="连接中。成功后设备会显示网络地址。".encode()):
            result = self.device.configure_wifi("猫" * 10 + "  ", "")
        self.assertEqual(result["status"], "submitted")
        self.assertFalse(result["connected"])


class FrameConnectionTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="frame-connection-test-")
        self.addCleanup(self.directory.cleanup)
        self.device = native.NativeDevice("192.168.31.151", Path(self.directory.name))
        self.device.key = "cd" * 32

    def response(self, close=False):
        response = Mock(status=200, will_close=close)
        response.read.return_value = b'{"ok":true,"needs_frame":false}'
        return response

    def test_heartbeat_and_frames_reuse_one_connection(self):
        socket = Mock()
        socket.getresponse.side_effect = [self.response(), self.response()]
        with patch.object(native.http.client, "HTTPConnection", return_value=socket) as create:
            connection = native.FrameConnection(self.device)
            connection.heartbeat()
            connection.frame(Image.new("RGB", (240, 240)), (2, 3, 4, 5))
        create.assert_called_once()
        self.assertEqual(socket.request.call_count, 2)
        request = socket.request.call_args.args
        self.assertEqual(request[1], "/api/frame")
        self.assertIn(b"ASR2", request[2])
        self.assertEqual(request[3]["X-AgentScreen-Key"], self.device.key)

    def test_server_close_allows_other_clients_then_reconnects(self):
        first, second = Mock(), Mock()
        first.getresponse.return_value = self.response(close=True)
        second.getresponse.return_value = self.response()
        with patch.object(native.http.client, "HTTPConnection", side_effect=[first, second]) as create:
            connection = native.FrameConnection(self.device)
            connection.heartbeat()
            connection.heartbeat()
        self.assertEqual(create.call_count, 2)
        first.close.assert_called_once()

    def test_idle_socket_disconnect_retries_without_losing_the_frame(self):
        first, second = Mock(), Mock()
        first.getresponse.side_effect = native.http.client.RemoteDisconnected()
        second.getresponse.return_value = self.response()
        with patch.object(native.http.client, "HTTPConnection", side_effect=[first, second]):
            connection = native.FrameConnection(self.device)
            result = connection.frame(Image.new("RGB", (240, 240)))
        self.assertTrue(result["ok"])
        first.close.assert_called_once()
        self.assertEqual(second.request.call_args.args[1], "/api/frame")


class FakeStop:
    def __init__(self, until):
        self.now = 0.0
        self.until = until
        self.stopped = False

    def is_set(self):
        return self.stopped or self.now >= self.until

    def set(self):
        self.stopped = True

    def wait(self, duration):
        self.now += duration
        return self.is_set()


class PlayerTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="native-player-test-")
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.path = self.root / "preview.gif"
        self.first = Image.new("RGB", (240, 240), "black")
        self.second = self.first.copy()
        self.second.putpixel((10, 20), (255, 0, 0))
        self.first.save(self.path, save_all=True, append_images=[self.second], duration=80, loop=0)
        self.device = Mock(runtime=self.root)
        self.device.heartbeat.return_value = {"needs_frame": False}
        self.device.frame.return_value = {"ok": True}

    def run_player(self, until):
        player = native.FramePlayer(self.device, self.path)
        stop = FakeStop(until)
        player._stop = stop
        with patch.object(native.time, "monotonic", side_effect=lambda: stop.now), \
                patch.object(native.time, "time", side_effect=lambda: 1700000000 + stop.now):
            player._run()
        return player

    def test_first_frame_full_then_only_the_changed_pixel(self):
        self.run_player(0.11)
        calls = self.device.frame.call_args_list
        self.assertEqual(len(calls), 2)
        self.assertIsNone(calls[0].args[1])
        self.assertEqual(calls[1].args[1], (10, 20, 11, 21))

    def test_network_work_is_included_in_the_animation_interval(self):
        player = native.FramePlayer(self.device, self.path)
        stop = FakeStop(0.34)
        player._stop = stop
        sent_at = []
        def send(*args):
            sent_at.append(stop.now)
            stop.now += 0.05
            return {"ok": True}
        self.device.frame.side_effect = send
        with patch.object(native.time, "monotonic", side_effect=lambda: stop.now), \
                patch.object(native.time, "time", side_effect=lambda: 1700000000 + stop.now):
            player._run()
        self.assertEqual(len(sent_at), 5)
        for index, actual in enumerate(sent_at):
            self.assertAlmostEqual(actual, index * 0.08, places=5)

    def test_new_preview_revision_diffs_existing_ram_instead_of_forcing_full_frame(self):
        self.path = self.root / "preview.png"
        self.first.save(self.path)
        replacement = self.first.copy()
        replacement.putpixel((17, 19), (255, 255, 255))

        def send(frame, box):
            if self.device.frame.call_count == 1:
                replacement.save(self.path)
            return {"ok": True}

        self.device.frame.side_effect = send
        self.run_player(0.11)
        self.assertEqual([call.args[1] for call in self.device.frame.call_args_list],
                         [None, (17, 19, 18, 20)])

    def test_metadata_only_preview_rewrite_does_not_repaint_unchanged_pixels(self):
        self.path = self.root / "preview.png"
        self.first.save(self.path)

        def send(frame, box):
            metadata = PngImagePlugin.PngInfo()
            metadata.add_text("snapshot", "new minute")
            self.first.save(self.path, pnginfo=metadata)
            return {"ok": True}

        self.device.frame.side_effect = send
        player = self.run_player(0.11)
        self.device.frame.assert_called_once()
        self.assertEqual(player.state()["revision"], hashlib.sha256(self.path.read_bytes()).hexdigest())

    def test_failed_sparse_patch_group_restores_full_frame_before_advancing_revision(self):
        for xy in ((15, 20), (210, 30), (30, 210), (190, 195)):
            self.second.putpixel(xy, (255, 255, 255))
        self.first.save(self.path, save_all=True, append_images=[self.second], duration=80, loop=0)
        self.device.frame.side_effect = [{"ok": True}, {"ok": True}, RuntimeError("patch failed"), {"ok": True}]
        player = self.run_player(1.11)
        boxes = [call.args[1] for call in self.device.frame.call_args_list]
        self.assertEqual(len(boxes), 4)
        self.assertIsNone(boxes[0])
        self.assertIsNotNone(boxes[1])
        self.assertIsNotNone(boxes[2])
        self.assertIsNone(boxes[3])
        self.assertIsNone(player.state()["error"])

    def test_rerendered_titles_keep_current_carousel_page(self):
        colors = ["red", "green", "blue", "white"]
        frames = [Image.new("RGB", (240, 240), color) for color in colors]
        meta = {"transport": "native", "session_keys": [["codex", "a", "working"],
                ["workbuddy", "b", "working"]], "page_frame_counts": [2, 2]}
        def write(changed=False):
            rendered = [frame.copy() for frame in frames]
            if changed:
                for frame in rendered: frame.putpixel((1, 1), (20, 30, 40))
            rendered[0].save(self.path, save_all=True, append_images=rendered[1:],
                             duration=80, loop=0,
                             comment=b"agent-screen-carousel:" + json.dumps(meta).encode())
        write()
        seen = []
        def send(frame, box):
            seen.append(frame.getpixel((100, 100)))
            if len(seen) == 3: write(True)
            return {"ok": True}
        self.device.frame.side_effect = send
        self.run_player(0.22)
        self.assertGreaterEqual(len(seen), 4)
        self.assertEqual(seen[3], (255, 255, 255))

    def test_identical_static_frames_are_not_uploaded_again(self):
        self.path = self.root / "preview.png"
        self.first.save(self.path)
        self.run_player(2.1)
        self.device.frame.assert_called_once()

    def test_needs_frame_forces_full_resend_even_when_pixels_unchanged(self):
        self.path = self.root / "preview.png"
        self.first.save(self.path)
        self.device.heartbeat.side_effect = [{"needs_frame": False}, {"needs_frame": True}]
        self.run_player(4.1)
        self.assertEqual(self.device.frame.call_count, 2)
        self.assertTrue(all(call.args[1] is None for call in self.device.frame.call_args_list))

    def test_failed_patch_retries_as_full_and_clears_error_immediately(self):
        self.device.frame.side_effect = [{"ok": True}, RuntimeError("temporary device failure"), {"ok": True}]
        player = self.run_player(1.11)
        self.assertEqual(self.device.frame.call_count, 3)
        self.assertEqual([call.args[1] for call in self.device.frame.call_args_list],
                         [None, (10, 20, 11, 21), None])
        self.assertIsNone(player.state()["error"])
        self.assertEqual(player.state()["revision"], hashlib.sha256(self.path.read_bytes()).hexdigest())
        self.assertNotIn("temporary device failure", (self.root / "player-status.json").read_text())

    def test_wait_revision_does_not_accept_stale_success_with_error(self):
        player = native.FramePlayer(self.device, self.path)
        player._state.update(revision="previously-delivered", error="RuntimeError")
        self.assertFalse(player.wait_revision("previously-delivered", timeout=0.01))

    def test_needs_frame_then_failed_restore_drops_old_delivery_revision(self):
        self.path = self.root / "preview.png"
        self.first.save(self.path)
        self.device.heartbeat.side_effect = [{"needs_frame": False}, {"needs_frame": True}]
        self.device.frame.side_effect = [{"ok": True}, RuntimeError("unreachable")]
        player = self.run_player(4.1)
        self.assertEqual(player.state()["revision"], "")
        self.assertIsNotNone(player.state()["error"])
        self.assertTrue(all(call.args[1] is None for call in self.device.frame.call_args_list))

    def test_player_creates_nested_runtime_before_first_network_attempt(self):
        self.device.runtime = self.root / "new" / "runtime"
        native.FramePlayer(self.device, self.path)
        self.assertTrue(self.device.runtime.is_dir())
        self.device.heartbeat.assert_not_called()

    def test_diagnostic_write_error_does_not_escape_and_kill_playback(self):
        player = native.FramePlayer(self.device, self.path)
        with patch.object(Path, "write_text", side_effect=OSError("storage unavailable")):
            player._report(revision="delivered", last_success=123, error=None)
        self.assertEqual(player.state()["revision"], "delivered")
        self.assertIsNone(player.state()["error"])


if __name__ == "__main__":
    unittest.main()
