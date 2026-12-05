"""Pure mock checks: never contact the physical screen."""
import json
from pathlib import Path
import unittest
from unittest.mock import Mock, call

from device import Device


def encoded(value):
    return json.dumps(value).encode()


class BrightnessTests(unittest.TestCase):
    def setUp(self):
        self.device = Device("192.168.31.151", Path("unused-test-runtime"))
        self.device.set = Mock()
        self.device.get = Mock()

    def test_manual_191_disables_night_schedule_and_confirms_brightness(self):
        self.device.get.side_effect = [encoded({"en": 1, "t1": 22, "t2": 7, "b1": 20, "b2": 255}),
                                       encoded({"en": 0}), encoded({"brt": 191})]
        self.device.set_brightness(191)
        self.assertEqual(self.device.set.call_args_list,
                         [call(t1=22, t2=7, b1=191, b2=191, en=0), call(brt=191)])
        self.assertEqual(self.device.get.call_args_list,
                         [call("/timebrt.json"), call("/timebrt.json"), call("/brt.json")])

    def test_disabled_night_schedule_needs_only_brightness_write(self):
        self.device.get.side_effect = [encoded({"en": 0}), encoded({"brt": "191"})]
        self.device.set_brightness(191)
        self.device.set.assert_called_once_with(brt=191)

    def test_schedule_disable_requires_readback_confirmation(self):
        self.device.get.side_effect = [encoded({"en": 1}), encoded({"en": 1})]
        with self.assertRaisesRegex(RuntimeError, "scheduled dimming"):
            self.device.set_brightness(191)
        self.assertNotIn(call(brt=191), self.device.set.call_args_list)

    def test_brightness_mismatch_is_failure_not_success(self):
        self.device.get.side_effect = [encoded({"en": 0}), encoded({"brt": 20})]
        with self.assertRaisesRegex(RuntimeError, "confirm brightness"):
            self.device.set_brightness(191)

    def test_invalid_brightness_does_not_contact_device(self):
        for value in (0, 256, True, "191", 191.0):
            with self.subTest(value=value), self.assertRaises(ValueError):
                self.device.set_brightness(value)
        self.device.get.assert_not_called()
        self.device.set.assert_not_called()


if __name__ == "__main__":
    unittest.main()
