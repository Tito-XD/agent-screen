"""Native-size layout, truthful snapshots, and complete task-title rotation."""
import copy
import unittest

from PIL import ImageChops

import times_gate_render as renderer
from settings import DOT_PATTERNS


class TimesGateRenderTests(unittest.TestCase):
    def view(self):
        return {"now": 1794063600, "mode": "work", "holding_request": False,
                "pages": [{"source": "codex", "session_id": "one", "state": "working",
                           "title": "把之前 Agent Screen 上的东西也都投上去"},
                          {"source": "cursor", "session_id": "two", "state": "working", "title": "检查实际运行"}],
                "stats": {"completed_today": 12, "today_seconds": 3600, "per_source": {"codex": {"seconds": 3600}}},
                "metrics": {"cpu": 23, "memory": 66, "history": [{"at": 1794063500, "cpu": 20, "memory": 65},
                                                                    {"at": 1794063600, "cpu": 23, "memory": 66}]},
                "weather": {"enabled": True, "usable": True, "status": "fresh", "timezone": "Asia/Shanghai",
                            "city": {"name": "武汉"}, "current": {"condition": "晴", "temperature_c": 17,
                               "weather_code": 0, "cloud_cover": 0, "wind_speed_kmh": 5}}}

    def test_panels_are_native_size_and_do_not_modify_snapshot(self):
        view = self.view()
        before = copy.deepcopy(view)
        panels = renderer.render_panels(view, {"animation": True})
        self.assertEqual([panel["name"] for panel in panels], ["agent:codex/working", "activity:dots", "clock", "sky", "ambient:system"])
        self.assertTrue(all(panel["image"].mode == "RGB" and panel["image"].size == (128, 128) for panel in panels))
        self.assertEqual(renderer.render_strip(panels).size, (680, 128))
        self.assertEqual(view, before)

    def test_title_pagination_keeps_all_chinese_and_latin_characters(self):
        title = "完整保留每个汉字和 every original character，不把长标题变成省略号。" * 4
        parts = renderer._title_pages(title)
        self.assertEqual("".join(line for part in parts for line in part), title)
        self.assertTrue(all(len(part) <= 2 for part in parts))
        self.assertTrue(all(renderer.font(12, "medium").getlength(line) <= 114 for part in parts for line in part))

    def test_all_tasks_rotate_and_long_titles_advance_next_full_cycle(self):
        view = self.view()
        view["pages"][0]["title"] = "完整标题需要跨越很多行才能显示" * 8
        first = renderer.render_panels(view, {}, 0)[0]
        second = renderer.render_panels(view, {}, 12)[0]
        next_cycle = renderer.render_panels(view, {}, 24)[0]
        self.assertEqual((first["session_id"], second["session_id"], next_cycle["session_id"]), ("one", "two", "one"))
        self.assertEqual(next_cycle["title_page"], 1)

    def test_held_request_does_not_rotate_to_another_task(self):
        view = self.view()
        view["holding_request"] = True
        view["pages"][0]["state"] = "question"
        for elapsed in (0, 12, 24, 60):
            panel = renderer.render_panels(view, {}, elapsed)[0]
            self.assertEqual(panel["session_id"], "one")
            self.assertEqual(panel["state"], "question")

    def test_offline_cannot_keep_working_task_or_active_art(self):
        view = self.view()
        view["mode"] = "offline"
        panels = renderer.render_panels(view, {}, 0)
        self.assertEqual(panels[0]["state"], "offline")
        self.assertEqual(panels[0]["session_id"], "")
        empty = copy.deepcopy(view)
        empty["pages"] = []
        self.assertIsNone(ImageChops.difference(panels[1]["image"], renderer.render_panels(empty, {}, 0)[1]["image"]).getbbox())

    def test_retired_theme_cycles_are_replaced_by_dot_activity_and_system(self):
        view = self.view()
        panels = [renderer.render_panels(view, {}, step * 45) for step in range(6)]
        self.assertEqual({p[1]["theme"] for p in panels}, {"dots"})
        self.assertEqual({p[4]["theme"] for p in panels}, {"system"})

    def test_animation_setting_freezes_art_and_clock_ignores_playback_phase(self):
        view = self.view()
        first = renderer.render_panels(view, {"animation": False}, 0)
        later = renderer.render_panels(view, {"animation": False}, 3)
        for left, right in zip(first, later):
            self.assertIsNone(ImageChops.difference(left["image"], right["image"]).getbbox())
        moving = renderer.render_panels(view, {"animation": True}, 3)
        self.assertIsNotNone(ImageChops.difference(first[1]["image"], moving[1]["image"]).getbbox())
        self.assertIsNone(ImageChops.difference(first[2]["image"], moving[2]["image"]).getbbox())

    def test_explicit_animation_phase_never_changes_task_or_theme_schedule(self):
        view = self.view()
        first = renderer.render_panels(dict(view, _phase=0), {}, 24)
        later = renderer.render_panels(dict(view, _phase=0.45), {}, 24)
        self.assertEqual(first[0]["session_id"], later[0]["session_id"])
        self.assertEqual(first[0]["title_page"], later[0]["title_page"])
        self.assertEqual(first[1]["theme"], later[1]["theme"])
        self.assertIsNotNone(ImageChops.difference(first[0]["image"], later[0]["image"]).getbbox())
        self.assertIsNone(ImageChops.difference(first[2]["image"], later[2]["image"]).getbbox())

    def test_activity_status_prioritizes_real_requests_and_keeps_results_still(self):
        def tile(states, phase=0, pattern="agent_status"):
            view = self.view()
            view["_phase"] = phase
            view["pages"] = [dict(view["pages"][0], state=state) for state in states]
            return renderer.render_panels(view, {"dot_pattern": pattern}, 0)[1]["image"].crop((26, 24, 102, 100)).tobytes()
        self.assertEqual(tile(["working", "question", "error"]), tile(["error"]))
        self.assertEqual(tile(["working", "question"]), tile(["question"]))
        self.assertNotEqual(tile(["working"]), tile(["question"]))
        for state in ("done", "error"):
            self.assertEqual(tile([state], 0), tile([state], .5))
        self.assertNotEqual(tile(["done"]), tile(["idle"]))
        self.assertEqual(tile(["done"], pattern="thinking"), tile(["idle"], pattern="thinking"))

    def test_done_activity_keeps_agent_and_custom_colors(self):
        def tile(source, settings=None):
            view = self.view()
            view["pages"] = [dict(view["pages"][0], source=source, state="done")]
            return renderer.render_panels(view, settings or {}, 0)[1]["image"].crop((26, 24, 102, 100)).tobytes()
        codex = tile("codex")
        self.assertNotEqual(codex, tile("claude"))
        custom = {"color_mode": "custom", "custom_color": "#12AB34"}
        self.assertNotEqual(codex, tile("codex", custom))
        self.assertEqual(tile("codex", custom), tile("claude", custom))
        self.assertEqual(codex, tile("codex", {"color_mode": "custom", "custom_color": "invalid"}))

    def test_every_pattern_freezes_even_with_an_explicit_phase(self):
        view = self.view()
        for pattern in DOT_PATTERNS:
            with self.subTest(pattern=pattern):
                options = {"animation": False, "dot_pattern": pattern}
                first = renderer.render_panels(dict(view, _phase=0.0), options, 0)
                later = renderer.render_panels(dict(view, _phase=0.43), options, 0)
                for index in (0, 1):
                    self.assertEqual(first[index]["image"].tobytes(), later[index]["image"].tobytes())

    def test_modes_share_working_motion_and_only_status_shows_real_outcomes(self):
        view = self.view()
        choices = [renderer.render_panels(view, {"dot_pattern": pattern}, 0) for pattern in DOT_PATTERNS]
        for index in range(5):
            self.assertEqual(choices[0][index]["image"].tobytes(), choices[1][index]["image"].tobytes())
        for state in ("question", "error", "done"):
            view["pages"] = [dict(view["pages"][0], state=state)]
            choices = [renderer.render_panels(view, {"dot_pattern": pattern}, 0) for pattern in DOT_PATTERNS]
            self.assertNotEqual(choices[0][1]["image"].tobytes(), choices[1][1]["image"].tobytes())
            for index in (0, 2, 3, 4):
                self.assertEqual(choices[0][index]["image"].tobytes(), choices[1][index]["image"].tobytes())


if __name__ == "__main__":
    unittest.main()
