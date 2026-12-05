"""Wire-format and failure tests; no network or physical display is used."""
import base64
from io import BytesIO
import json
import unittest
from unittest.mock import Mock, patch
import urllib.error

from PIL import Image

from times_gate_transport import TimesGate, TimesGateError


class Response:
    def __init__(self, result=None, status=200, raw=None):
        self.status = status
        self.raw = raw if raw is not None else json.dumps(result if result is not None else {"error_code": 0}).encode()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        return False

    def read(self):
        return self.raw


class TimesGateTests(unittest.TestCase):
    def setUp(self):
        self.opener = Mock()
        self.opener.open.return_value = Response()
        self.patch = patch("times_gate_transport.urllib.request.build_opener", return_value=self.opener)
        self.builder = self.patch.start()
        self.addCleanup(self.patch.stop)
        self.device = TimesGate({"ip": "192.0.2.10", "local_token": 123456})
        self.frame = Image.new("RGB", (128, 128), (30, 120, 200))

    def bodies(self):
        return [json.loads(call.args[0].data) for call in self.opener.open.call_args_list]

    def reset(self):
        self.device.reset_pic_counter()
        self.opener.open.reset_mock()

    def test_proxy_is_disabled_and_only_outer_payload_gets_token(self):
        self.assertEqual(self.builder.call_args.args[0].proxies, {})
        self.reset()
        result = self.device.push_frames({0: [self.frame], 4: [self.frame]})
        body = self.bodies()[0]
        self.assertEqual(body["LocalToken"], 123456)
        self.assertEqual(body["Command"], "Draw/CommandList")
        self.assertTrue(all("LocalToken" not in command for command in body["CommandList"]))
        self.assertEqual([command["LcdArray"] for command in body["CommandList"]],
                         [[1, 0, 0, 0, 0], [0, 0, 0, 0, 1]])
        self.assertEqual(result["frames"], 2)
        self.assertEqual(result["requests"], 1)
        self.assertEqual(result["request_bytes"], len(self.opener.open.call_args.args[0].data))
        self.assertEqual(self.opener.open.call_args.args[0].full_url, "http://192.0.2.10/post")
        self.assertEqual(self.opener.open.call_args.kwargs["timeout"], 8)

    def test_payload_is_real_rgb_jpeg_at_exact_dimensions(self):
        self.reset()
        result = self.device.push_frames({2: [self.frame]})
        body = self.bodies()[0]
        jpeg = base64.b64decode(body["PicData"])
        self.assertTrue(jpeg.startswith(b"\xff\xd8"))
        self.assertTrue(jpeg.endswith(b"\xff\xd9"))
        with Image.open(BytesIO(jpeg)) as decoded:
            self.assertEqual((decoded.size, decoded.mode, decoded.format), ((128, 128), "RGB", "JPEG"))
        self.assertEqual(body["LcdArray"], [0, 0, 1, 0, 0])
        self.assertEqual((body["PicNum"], body["PicWidth"], body["PicOffset"]), (1, 128, 0))
        self.assertEqual(result["jpeg_bytes"], len(jpeg))
        self.assertEqual(result["screens"]["2"]["jpeg_bytes"], len(jpeg))

    def test_mixed_upload_ids_follow_send_order_and_animation_offsets(self):
        self.reset()
        # LCD 0 is animated while higher-index LCDs are sent in the first batch.
        self.device.push_frames({0: [self.frame] * 3, 1: [self.frame], 4: [self.frame]}, speed_ms=350)
        bodies = self.bodies()
        self.assertEqual([c["PicID"] for c in bodies[0]["CommandList"]], [1, 2])
        self.assertEqual([c["PicID"] for c in bodies[1:]], [3, 3, 3])
        self.assertEqual([c["PicOffset"] for c in bodies[1:]], [0, 1, 2])
        self.assertTrue(all(c["PicNum"] == 3 and c["PicSpeed"] == 350 for c in bodies[1:]))
        self.device.push_frames({2: [self.frame]})
        self.assertEqual(self.bodies()[-1]["PicID"], 4)

    def test_failed_animation_does_not_retry_or_reuse_its_id(self):
        self.reset()
        self.opener.open.side_effect = [Response(), Response({"error_code": "busy"})]
        with self.assertRaisesRegex(TimesGateError, "Screen 3 frame 2/3"):
            self.device.push_frames({3: [self.frame] * 3})
        self.assertEqual(self.opener.open.call_count, 2)
        self.opener.open.side_effect = None
        self.opener.open.return_value = Response()
        self.device.push_frames({3: [self.frame]})
        self.assertEqual(self.bodies()[-1]["PicID"], 2)

    def test_rejected_or_malformed_responses_are_not_success(self):
        cases = [
            Response({"error_code": "DeviceToken is err"}),
            Response({"error_code": 4}), Response({"error_code": "0"}),
            Response({"error_code": False}), Response({"ReturnCode": 0}),
            Response([]), Response(raw=b"not json"), Response(status=503),
        ]
        for response in cases:
            with self.subTest(response=response.raw):
                self.opener.open.return_value = response
                with self.assertRaises(TimesGateError):
                    self.device.read_conf()

    def test_errors_and_responses_do_not_expose_token(self):
        self.opener.open.return_value = Response({"error_code": "invalid 123456"})
        with self.assertRaises(TimesGateError) as caught:
            self.device.read_conf()
        self.assertNotIn("123456", str(caught.exception))
        self.opener.open.side_effect = urllib.error.URLError("payload LocalToken=123456")
        with self.assertRaises(TimesGateError) as caught:
            self.device.read_conf()
        self.assertNotIn("123456", str(caught.exception))
        self.opener.open.side_effect = None
        self.opener.open.return_value = Response({"error_code": 0, "LocalToken": 123456,
                                                  "nested": {"message": "token 123456"}})
        self.assertNotIn("123456", json.dumps(self.device.read_conf()))

    def test_invalid_frames_fail_preflight_before_any_request(self):
        self.reset()
        cases = [{5: [self.frame]}, {True: [self.frame]}, {0: []},
                 {0: [self.frame] * 25}, {0: [Image.new("RGB", (64, 64))]},
                 {0: [Image.new("RGBA", (128, 128))]},
                 {0: [self.frame], 1: ["invalid"]}]
        for frames in cases:
            with self.subTest(frames=list(frames)):
                with self.assertRaises(ValueError):
                    self.device.push_frames(frames)
        self.opener.open.assert_not_called()

    def test_counter_must_be_reset_and_failed_reset_does_not_mark_ready(self):
        with self.assertRaisesRegex(TimesGateError, "Reset the picture counter"):
            self.device.push_frames({0: [self.frame]})
        self.opener.open.return_value = Response({"error_code": "failed"})
        with self.assertRaises(TimesGateError):
            self.device.reset_pic_counter()
        with self.assertRaisesRegex(TimesGateError, "Reset the picture counter"):
            self.device.push_frames({0: [self.frame]})

    def test_snapshot_only_reads_and_no_implicit_settings_changes(self):
        self.device.snapshot()
        self.reset()
        self.device.push_frames({1: [self.frame]})
        commands = [b["Command"] for b in self.bodies()]
        self.assertEqual(commands, ["Draw/SendHttpGif"])
        self.opener.open.reset_mock()
        self.device.snapshot()
        self.assertEqual([b["Command"] for b in self.bodies()], ["Channel/GetAllConf", "Channel/GetIndex"])

    def test_caller_cannot_supply_token_in_batch_or_top_level(self):
        for command in [
            {"Command": "Channel/GetAllConf", "LocalToken": 1},
            {"Command": "Draw/CommandList", "CommandList": [{"Command": "Channel/GetAllConf", "LocalToken": 1}]},
        ]:
            with self.assertRaises(ValueError):
                self.device.request(command)
        self.opener.open.assert_not_called()


if __name__ == "__main__":
    unittest.main()
