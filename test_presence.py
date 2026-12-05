import unittest
from presence import read_presence


class PresenceTests(unittest.TestCase):
    def test_lock_is_immediate_and_idle_has_five_minute_threshold(self):
        for idle, locked, away in ((1, True, True), (299, False, False), (300, False, True)):
            with self.subTest(idle=idle, locked=locked):
                result = read_presence(1000, lambda: {"idle_seconds":idle,"locked":locked})
                self.assertEqual(result["away"], away)
                self.assertTrue(result["available"])

    def test_missing_console_is_not_fabricated_as_unlocked(self):
        result = read_presence(1000, lambda: {})
        self.assertIsNone(result["locked"])
        self.assertIsNone(result["idle_seconds"])
        self.assertFalse(result["available"])
        self.assertFalse(result["away"])

    def test_known_lock_is_used_even_when_idle_is_unavailable(self):
        result = read_presence(1000, lambda: {"idle_seconds":float("nan"),"locked":True})
        self.assertTrue(result["away"])
        self.assertFalse(result["available"])


if __name__ == "__main__":
    unittest.main()
