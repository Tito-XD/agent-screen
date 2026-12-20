import json
import time
import unittest
from unittest.mock import patch

import display
from display import Buttons, Reader, drive
from panel import render
from preview import examples


def page(key, request=""):
    return dict(key=key, title="如果任务标题很长" * 10, detail="当前步骤" * 50, minutes=0,
                state="approval" if request else "working", source="codex", request=request)


def live(*pages):
    return {"status": "live", "pages": list(pages)}


class DisplayTests(unittest.TestCase):
    def test_real_gesture_timing(self):
        for traces, expected in (
            ([(28035, "up"), (29062, "down"), (32721, "down"), (32780, "up")],
             ["up", "down", "both"]),
            ([(20090, "up"), (32844, "down"), (32844, "up"), (35181, "down"),
              (35197, "up"), (37833, "up"), (37833, "down"), (39966, "down")],
             ["up", "both", "both", "both", "down"]),
        ):
            keys = Buttons()
            actions = [keys.push(key, ms/1000) for ms, key in traces]
            actions.append(keys.flush(60))
            self.assertEqual(list(filter(None, actions)), expected)

    def test_independent_short_presses(self):
        keys = Buttons()
        self.assertIsNone(keys.push("up", 1))
        self.assertIsNone(keys.flush(1.05))
        self.assertEqual(keys.push("up", 1.06), "up")
        self.assertEqual(keys.flush(1.17), "up")
        self.assertIsNone(keys.flush(4))

    def test_selection_and_private_detail(self):
        r = Reader()
        a, b = page("a"), page("b")
        r.replace(live(a, b))
        title = r.frame(1)
        a["detail"] = "新的步骤内容"
        self.assertEqual(title, r.frame(1))
        r.press("both", 2)
        self.assertNotEqual(title, r.frame(3))
        self.assertEqual(title, r.frame(32))
        r.press("up", 33)
        self.assertEqual(r.index, 1)
        r.press("both", 34)
        r.replace(live(b, a))
        self.assertEqual(r.index, 0)
        self.assertGreater(r.detail_until, 34)
        r.replace(live(b, page("a", "new")))
        self.assertEqual((r.index, r.detail_until), (1, 0))
        r.press("down", 35)
        r.replace(live(b, page("a", "new")))
        self.assertEqual(r.index, 0)
        r.replace(live(b, page("a", "newer")))
        self.assertEqual(r.index, 1)
        r.press("both", 36)
        r.replace({"status": "private", "pages": []})
        self.assertEqual(r.detail_until, 0)
        self.assertFalse(r.view["pages"])

    def test_packed_frames(self):
        for im in [*examples(), render(live(page("a"))), render(live(page("a")), expanded=True)]:
            self.assertEqual(im.mode, "1")
            self.assertEqual(im.size, (200, 200))
            data = im.tobytes()
            self.assertEqual(len(data), 5000)
            self.assertFalse(all(x == 255 for x in data))
            for x, y in ((0, 0), (5, 14), (66, 87), (123, 121), (198, 197)):
                self.assertEqual(bool(data[y*25 + x//8] & (128 >> (x % 8))), bool(im.getpixel((x, y))))

    def test_socket_dedup_and_key(self):
        class Peer:
            stopped = False
            sent = []
            keys = ["up", "down"]
            def exists(self):
                return self.stopped
            def send(self, frame):
                self.sent.append(frame)
            def recv(self, timeout):
                if len(self.sent) == 2:
                    self.stopped = True
                elif self.sent and self.keys:
                    return json.dumps(dict(type="key", key=self.keys.pop(), action="short"))
                time.sleep(0.004)
                if time.monotonic() - start > 2:
                    raise AssertionError("mock timed out")
                raise TimeoutError
        peer = Peer()
        view = live(page("a"))
        start = time.monotonic()
        with patch.object(display, "read_snapshot", return_value=view), \
             patch.object(display, "MIN_REFRESH", .04), patch.object(display, "POLL", .01):
            drive(peer, False, peer)
        self.assertEqual(len(peer.sent), 3)
        self.assertEqual(peer.sent[0], render(view).tobytes())
        self.assertEqual(peer.sent[1], render(view, expanded=True).tobytes())
        self.assertNotIn(peer.sent[2], peer.sent[:2])

    def test_lan_only(self):
        self.assertEqual(display.private_ip("192.168.10.5"), "192.168.10.5")
        for address in ("127.0.0.1", "8.8.8.8", "192.168.0.1/ws", "example.org"):
            with self.assertRaises((display.argparse.ArgumentTypeError, ValueError)):
                display.private_ip(address)


if __name__ == "__main__":
    unittest.main()
