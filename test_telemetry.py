import tempfile
import unittest
from unittest.mock import patch

from telemetry import sample_metrics


class TelemetryTests(unittest.TestCase):
    def test_first_cpu_is_unknown_then_real_delta_and_five_second_cache(self):
        with tempfile.TemporaryDirectory() as root, patch("telemetry._read_raw", side_effect=[([100,20,200,0],50),([110,25,235,0],60)]) as probe:
            self.assertIsNone(sample_metrics(root,100)["cpu"])
            self.assertIsNone(sample_metrics(root,103)["cpu"])
            result = sample_metrics(root,105)
            self.assertEqual(result["cpu"],30)
            self.assertEqual(result["memory"],60)
            self.assertEqual(probe.call_count,2)

    def test_history_expires_and_counter_reset_is_not_fake_cpu(self):
        with tempfile.TemporaryDirectory() as root, patch("telemetry._read_raw", side_effect=[([100,20,200,0],50),([10,2,20,0],40)]):
            sample_metrics(root,100)
            result = sample_metrics(root,281)
            self.assertIsNone(result["cpu"])
            self.assertEqual(len(result["history"]),1)

    def test_unavailable_metrics_stay_none(self):
        with tempfile.TemporaryDirectory() as root, patch("telemetry._read_raw", return_value=(None,None)):
            result = sample_metrics(root,100)
            self.assertIsNone(result["cpu"])
            self.assertIsNone(result["memory"])


if __name__ == "__main__":
    unittest.main()
