"""Original English status words across LCDs, with unchanged trailing scenes."""
import copy
import unittest

from PIL import ImageChops

import times_gate_ribbon as ribbon
from times_gate_render import render_panels as dashboard


class RibbonTests(unittest.TestCase):
    def view(self):
        return {"mode": "work", "holding_request": False, "now": 1794136800,
                "pages": [{"state": "working", "source": "codex", "session_id": "one",
                           "title": "让五块屏幕共同显示完整状态"},
                          {"state": "question", "source": "grok", "session_id": "two", "title": "ToBot"}]}

    def test_original_phrases_split_into_whole_words(self):
        expected = {"working": ["on", "it."], "approval": ["your", "turn."],
                    "question": ["over", "to", "you."], "error": ["check."],
                    "done": ["all", "set."], "unknown": ["still", "there?"],
                    "offline": ["link", "lost."], "idle": ["all", "quiet."]}
        for state, words in expected.items():
            view = self.view()
            view["pages"][0]["state"] = state
            before = copy.deepcopy(view)
            panels = ribbon.render_ribbon_panels(view, {})
            self.assertEqual([p["word"] for p in panels[:len(words)]], words)
            self.assertEqual([p["name"] for p in panels[:len(words)]],
                             ["ribbon:word-{}".format(i + 1) for i in range(len(words))])
            self.assertTrue(all(p["word_count"] == len(words) for p in panels[:len(words)]))
            self.assertEqual(ribbon.ribbon_content_key(view, {})["word_count"], len(words))
            self.assertEqual(view, before)
            self.assertTrue(all(p["image"].mode == "RGB" and p["image"].size == (128, 128) for p in panels))

    def test_unused_panels_are_exactly_the_existing_dashboard_at_same_indices(self):
        for state in ("working", "question", "error"):
            view = self.view()
            view["pages"][0]["state"] = state
            panels = ribbon.render_ribbon_panels(view, {}, 5)
            old = dashboard(view, {}, 5)
            count = panels[0]["word_count"]
            for index in range(count, 5):
                self.assertEqual(panels[index]["name"], old[index]["name"])
                self.assertEqual(set(panels[index]), set(old[index]))
                self.assertIsNone(ImageChops.difference(panels[index]["image"], old[index]["image"]).getbbox())

    def test_title_pagination_keeps_text_and_characters_clear_of_each_seam(self):
        title = "优化 Agent Screen 和每一块屏幕 LongUnbrokenFilenameOfManyLetters.py，保持完整任务标题。" * 4
        for count in (1, 2, 3):
            pages = ribbon.title_pages(title, count)
            self.assertEqual("".join(part for page in pages for part in page), title)
            face = ribbon.font(ribbon.TITLE_SIZE, "medium")
            self.assertTrue(all(len(page) <= count * 2 for page in pages))
            self.assertTrue(all(ribbon._width(part, face) <= 112 for page in pages for part in page))

    def test_complete_title_flows_across_two_rows_of_only_word_screens(self):
        view = self.view()
        view["pages"] = view["pages"][:1]
        view["pages"][0]["title"] = "保留项目名字和每一段原任务名"
        panels = ribbon.render_ribbon_panels(view, {})
        count = panels[0]["word_count"]
        text = "".join(panels[i]["title_lines"][row] for row in range(2) for i in range(count))
        self.assertEqual(text, view["pages"][0]["title"])
        self.assertTrue(all(p["title_lines"] == ["", ""] for p in ribbon.render_ribbon_panels(view, {"show_title": False})[:count]))
        view["pages"][0].update(title="", project="Project fallback")
        self.assertEqual(ribbon.render_ribbon_panels(view, {})[0]["title"], "Project fallback")

    def test_words_align_left_at_shared_size_with_only_one_app_icon(self):
        for state in ribbon.STATE_WORDS:
            view = self.view()
            view["pages"][0]["state"] = state
            panels = ribbon.render_ribbon_panels(view, {})
            count = panels[0]["word_count"]
            self.assertEqual(len({p["word_size"] for p in panels[:count]}), 1)
            for index, panel in enumerate(panels[:count]):
                body = panel["image"].crop((0, 27, 128, 92))
                empty = ribbon._blank().crop((0, 27, 128, 92))
                left, top, right, bottom = ImageChops.difference(body, empty).getbbox()
                self.assertGreaterEqual(left, 7)
                # Font bearings leave a small ink inset at a shared text origin.
                self.assertLessEqual(left, ribbon.PADDING + 4)
                self.assertLessEqual(right, 121)
                self.assertGreaterEqual(top, 1)
                self.assertLessEqual(bottom, 64)
                header = ImageChops.difference(panel["image"].crop((0, 0, 128, 25)),
                                               ribbon._blank().crop((0, 0, 128, 25))).getbbox()
                if index == 0:
                    self.assertIsNotNone(header)
                    self.assertLessEqual(header[2] - header[0], 18)
                else:
                    self.assertIsNone(header)

    def test_task_dwell_is_thirty_seconds_and_title_pages_advance_per_cycle(self):
        view = self.view()
        view["pages"][0]["title"] *= 8
        self.assertEqual(ribbon.render_ribbon_panels(view, {}, 29)[0]["session_id"], "one")
        self.assertEqual(ribbon.render_ribbon_panels(view, {}, 30)[0]["session_id"], "two")
        at_sixty = ribbon.render_ribbon_panels(view, {}, 60)[0]
        self.assertEqual((at_sixty["session_id"], at_sixty["title_page"]), ("one", 1))

    def test_held_request_stays_selected_while_long_title_advances(self):
        view = self.view()
        view["holding_request"] = True
        view["pages"][0].update(state="approval", title="完整任务标题需要依次显示全部内容" * 7)
        for elapsed in (0, 30, 60, 90):
            panels = ribbon.render_ribbon_panels(view, {}, elapsed)
            self.assertEqual(panels[0]["session_id"], "one")
            self.assertEqual([p["word"] for p in panels[:2]], ["your", "turn."])
        self.assertEqual(ribbon.render_ribbon_panels(view, {}, 30)[0]["title_page"], 1)

    def test_offline_does_not_keep_a_working_identity_or_title(self):
        view = self.view()
        view["mode"] = "offline"
        panels = ribbon.render_ribbon_panels(view, {})
        self.assertEqual(panels[0]["source"], "")
        self.assertEqual(panels[0]["title"], "")
        self.assertEqual([p["word"] for p in panels[:2]], ["link", "lost."])
        for mode in ("quiet", "idle"):
            view["mode"] = mode
            self.assertEqual([p["word"] for p in ribbon.render_ribbon_panels(view, {})[:2]], ["all", "quiet."])

    def test_static_word_content_has_no_time_or_animation_phase_invalidation(self):
        view = self.view()
        view["pages"] = view["pages"][:1]
        view["pages"][0]["title"] = "确认远处可读"
        key = ribbon.ribbon_content_key(view, {}, 0)
        first = ribbon.render_ribbon_panels(view, {})
        for elapsed in (1, 29, 30, 60, 3600):
            changed_phase = dict(view, _phase=0.75, now=9999999)
            self.assertEqual(ribbon.ribbon_content_key(changed_phase, {}, elapsed), key)
            later = ribbon.render_ribbon_panels(changed_phase, {}, elapsed)
            self.assertTrue(all(ImageChops.difference(first[i]["image"], later[i]["image"]).getbbox() is None
                                for i in range(key["word_count"])))
        self.assertNotEqual(key, ribbon.ribbon_content_key(view, {"show_title": False}))


if __name__ == "__main__":
    unittest.main()
