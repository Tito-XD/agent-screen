"""Display policy and isolation from the original device's bridge."""
from datetime import datetime
from copy import deepcopy
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from unittest.mock import MagicMock

import times_gate as bridge


def at(clock):
    return datetime.fromisoformat("2026-11-07T" + clock + "+08:00").timestamp()


def view(clock="12:00:00", state="working", mode="work"):
    return {"now": at(clock), "mode": mode, "source_fresh": True,
            "pages": [{"state": state, "source": "codex", "session_id": "test"}]}


class PolicyTests(unittest.TestCase):
    def test_night_bounds_override_active_agents(self):
        for clock in ("00:00:00", "03:27:00", "06:59:59"):
            self.assertEqual(bridge.display_policy(view(clock)),
                             {"display": "clock", "night": True, "reason": "night"})
        for clock in ("07:00:00", "23:59:59"):
            self.assertEqual(bridge.display_policy(view(clock))["display"], "agents")

    def test_idle_away_and_offline_are_clock_but_requests_stay_visible(self):
        for state in ("idle", "done", "unknown", "offline"):
            self.assertEqual(bridge.display_policy(view(state=state))["display"], "clock")
        for mode in ("away", "offline"):
            self.assertEqual(bridge.display_policy(view(mode=mode))["display"], "clock")
        for state in ("working", "approval", "question", "error"):
            self.assertEqual(bridge.display_policy(view(state=state))["display"], "agents")

    def test_clock_changes_only_digits_that_changed(self):
        first = bridge.panel_signatures(view("03:27:00"), {}, 0)
        second = bridge.panel_signatures(view("03:27:59"), {}, 59)
        self.assertEqual(first, second)
        next_minute = bridge.panel_signatures(view("03:28:00"), {}, 60)
        self.assertEqual([i for i in range(5) if first[i] != next_minute[i]], [4])
        self.assertNotEqual(bridge.panel_signatures(view("06:59:59"), {}, 0),
                            bridge.panel_signatures(view("07:00:00"), {}, 0))

    def test_pattern_change_refreshes_only_the_two_dot_panels(self):
        sample = view()
        first = bridge.panel_signatures(sample, {"dot_pattern": "agent_status"}, 0)
        second = bridge.panel_signatures(sample, {"dot_pattern": "thinking"}, 0)
        self.assertEqual([i for i in range(5) if first[i] != second[i]], [0, 1])
        self.assertEqual(bridge.panel_signatures(view("03:27:00"), {"dot_pattern": "agent_status"}, 0),
                         bridge.panel_signatures(view("03:27:00"), {"dot_pattern": "thinking"}, 0))

    def test_blink_stays_on_device_and_never_reanimates_digits(self):
        _, frames = bridge.build_frames(view("03:27:00"), {"animation": False}, 0, range(5))
        self.assertEqual([len(frames[i]) for i in range(5)], [1, 1, 8, 1, 1])
        _, stills = bridge.build_frames(view("03:27:00"), {}, 0, range(5), animate=False)
        self.assertTrue(all(len(frames) == 1 for frames in stills.values()))

    def test_stopped_original_device_does_not_hide_live_agents_or_write_stats(self):
        with tempfile.TemporaryDirectory() as folder:
            runtime = Path(folder)
            source = runtime / "experience-state.json"
            source.write_text(json.dumps({"day": "2026-11-07", "stats": {"completed_today": 8}}))
            before = source.read_bytes()
            pages = [{"state": "working", "source": "codex", "session_id": "test"}]
            with patch.object(bridge, "fetch_state", return_value={}), \
                 patch.object(bridge, "select_screens", return_value=pages), \
                 patch.object(bridge, "read_presence", return_value={"locked": False, "idle_seconds": None}), \
                 patch.object(bridge, "sample_metrics", return_value={}), \
                 patch.object(bridge, "weather_status", return_value={}):
                result = bridge.source_view(at("12:00:00"), runtime)
            self.assertEqual(bridge.display_policy(result)["display"], "agents")
            self.assertTrue(result["source_fresh"])
            self.assertFalse(result["statistics_live"])
            self.assertEqual(result["stats"]["completed_today"], 8)
            self.assertEqual(source.read_bytes(), before)
            self.assertFalse((runtime / "status.json").exists())

    def test_live_work_survives_completion_focus_for_clock_policy(self):
        sample = view(state="done")
        sample["has_active"] = True
        self.assertEqual(bridge.display_policy(sample)["display"], "agents")

    def test_brief_idle_gap_keeps_layout_but_never_keeps_fake_working_state(self):
        scheduler = bridge.DisplaySettler()
        active = dict(view(), work_layout="ribbon")
        idle = dict(view(state="done"), work_layout="ribbon")
        scheduler.prepare(active, 0)
        waiting = scheduler.prepare(idle, 1)
        self.assertEqual(bridge.display_policy(waiting)["display"], "agents")
        self.assertEqual(waiting["pages"][0]["state"], "done")
        self.assertEqual(bridge.display_policy(scheduler.prepare(idle, 15))["display"], "agents")
        self.assertEqual(bridge.display_policy(scheduler.prepare(idle, 16))["display"], "clock")
        self.assertNotIn("display_hold", idle)

    def test_new_activity_resets_quiet_timer_and_night_and_lock_are_immediate(self):
        scheduler = bridge.DisplaySettler()
        active = dict(view(), work_layout="ribbon")
        idle = dict(view(state="idle"), work_layout="ribbon")
        scheduler.prepare(active, 0)
        scheduler.prepare(idle, 1)
        scheduler.prepare(active, 12)
        self.assertEqual(bridge.display_policy(scheduler.prepare(idle, 20))["display"], "agents")
        night = dict(view("00:00:00"), work_layout="ribbon")
        self.assertEqual(bridge.display_policy(scheduler.prepare(night, 21))["reason"], "night")
        scheduler.prepare(active, 22)
        away = dict(view(mode="away"), work_layout="ribbon")
        self.assertEqual(bridge.display_policy(scheduler.prepare(away, 23))["reason"], "away")

    def test_same_pixels_do_not_reupload_and_one_changed_screen_is_isolated(self):
        from PIL import Image
        frames = {i: [Image.new("RGB", (128, 128), "black")] for i in range(5)}
        changed, accepted = bridge.changed_frames(frames, {}, 500)
        self.assertEqual(set(changed), set(range(5)))
        self.assertEqual(bridge.changed_frames(frames, accepted, 500)[0], {})
        frames[3][0].putpixel((64, 64), (255, 255, 255))
        self.assertEqual(set(bridge.changed_frames(frames, accepted, 500)[0]), {3})

    def test_clock_animation_speed_change_is_a_real_update(self):
        from PIL import Image
        frames = {2: [Image.new("RGB", (128, 128), "black")]}
        _, accepted = bridge.changed_frames(frames, {}, 500)
        self.assertEqual(set(bridge.changed_frames(frames, accepted, 125)[0]), {2})

    def test_ribbon_static_work_does_not_tick_with_legacy_twelve_second_timer(self):
        sample = dict(view(), work_layout="ribbon")
        sample["pages"][0]["title"] = "远处可读"
        self.assertEqual(bridge.panel_signatures(sample, {}, 0), bridge.panel_signatures(sample, {}, 12))
        panels, frames = bridge.build_frames(sample, {"animation": True}, 0, range(5))
        self.assertEqual([p["word"] for p in panels[:2]], ["on", "it."])
        self.assertEqual([p["name"] for p in panels[2:]], ["clock", "sky", "ambient:system"])
        self.assertTrue(all(len(frames[i]) == 1 for i in (0, 1, 2, 4)))

    def test_auxiliary_panels_still_refresh_without_invalidating_words(self):
        sample = dict(view(), work_layout="ribbon")
        first = bridge.panel_signatures(sample, {}, 0)
        later = bridge.panel_signatures(dict(sample, now=sample["now"] + 60), {}, 60)
        self.assertEqual(first[:2], later[:2])
        self.assertNotEqual(first[2:], later[2:])

    def test_ribbon_setting_does_not_change_accepted_night_clock(self):
        sample = dict(view("03:27:00"), work_layout="ribbon")
        panels, frames = bridge.build_frames(sample, {}, 0, range(5))
        self.assertTrue(all(p["name"].startswith("clock:") for p in panels))
        self.assertEqual([len(frames[i]) for i in range(5)], [1, 1, 8, 1, 1])

    def test_repeated_counter_reset_failures_recover_without_exiting(self):
        from times_gate_transport import TimesGateError
        with tempfile.TemporaryDirectory() as folder:
            runtime = Path(folder)
            (runtime / "config.json").write_text('{"ip":"192.0.2.1","local_token":123456}')
            device = MagicMock()
            device.read_conf.return_value = {"error_code": 0, "Brightness": 16}
            device.read_channel_state.return_value = {"error_code": 0}
            device.reset_pic_counter.side_effect = [TimesGateError("offline"), TimesGateError("offline"), {}]
            handlers = {}
            def uploaded(*args, **kwargs):
                handlers[bridge.signal.SIGTERM]()
                return {"requests": 1}
            device.push_frames.side_effect = uploaded
            with patch.object(bridge, "RUNTIME", runtime), \
                 patch.object(bridge, "source_view", return_value=view()), \
                 patch.object(bridge, "load_settings", return_value={"animation": False}), \
                 patch.object(bridge, "save_previews"), \
                 patch.object(bridge.signal, "signal", side_effect=lambda sig, handler: handlers.update({sig: handler})), \
                 patch.object(bridge.time, "sleep"), \
                 patch("times_gate_transport.TimesGate", return_value=device):
                bridge.run()
            self.assertEqual(device.reset_pic_counter.call_count, 3)
            self.assertEqual(device.push_frames.call_count, 1)
            self.assertFalse((runtime / "bridge.pid").exists())
            self.assertTrue(json.loads((runtime / "status.json").read_text())["acknowledged"])


class SelectiveRefreshTests(unittest.TestCase):
    def setUp(self):
        self.keys = ["word-a", "word-b", "clock", "sky", "system"]
        self.sent = dict(enumerate(self.keys))
        self.uploaded = dict.fromkeys(range(5), 0)

    def test_unchanged_panels_are_never_selected_even_at_a_transition(self):
        self.assertEqual(bridge.due_screens(self.keys, self.sent, self.uploaded, 100,
                                          transition=True, word_count=2), [])

    def test_word_change_does_not_select_or_wait_for_unrelated_panels(self):
        keys = ["new-a", "new-b", *self.keys[2:]]
        self.uploaded[4] = 4
        self.assertEqual(bridge.due_screens(keys, self.sent, self.uploaded, 4,
                                          word_count=2, previous_word_count=2), [0, 1])
        self.sent[1] = keys[1]
        self.assertEqual(bridge.due_screens(keys, self.sent, self.uploaded, 4,
                                          word_count=2, previous_word_count=2), [0])

    def test_word_group_cadence_and_auxiliary_cadence_remain_independent(self):
        keys = ["new-a", "new-b", *self.keys[2:]]
        self.uploaded[1] = 1
        self.assertEqual(bridge.due_screens(keys, self.sent, self.uploaded, 3,
                                          word_count=2), [])
        self.assertEqual(bridge.due_screens(keys, self.sent, self.uploaded, 3,
                                          word_count=2, urgent=True), [0, 1])
        keys = [*self.keys[:3], "new-weather", self.keys[4]]
        self.assertEqual(bridge.due_screens(keys, self.sent, self.uploaded, 9,
                                          word_count=2, urgent=True), [])
        self.assertEqual(bridge.due_screens(keys, self.sent, self.uploaded, 10,
                                          word_count=2), [3])

    def test_shorter_phrase_returns_its_old_screen_without_touching_the_tail(self):
        old = {0: "over", 1: "to", 2: "you", 3: "sky", 4: "system"}
        self.assertEqual(bridge.due_screens(self.keys, old, self.uploaded, 3,
                                          word_count=2, previous_word_count=3), [0, 1, 2])
        longer = ["over", "to", "you", *self.keys[3:]]
        self.assertEqual(bridge.due_screens(longer, self.sent, self.uploaded, 3,
                                          word_count=3, previous_word_count=2), [0, 1, 2])

    def test_clock_digit_changes_bypass_throttle_without_selecting_other_digits(self):
        self.sent[4] = "previous-minute"
        self.assertEqual(bridge.due_screens(self.keys, self.sent, self.uploaded, 0,
                                          clock=True), [4])

    def test_title_change_does_not_restart_weather_or_move_system_chart(self):
        from test_times_gate_render import TimesGateRenderTests
        first = TimesGateRenderTests().view()
        first.update(work_layout="ribbon", source_fresh=True)
        first["pages"] = first["pages"][:1]
        first["pages"][0]["title"] = "ToBot"
        first["weather"]["current"].update(condition="多云", weather_code=3, cloud_cover=80)
        settings = {"animation": True}
        _, original = bridge.build_frames(first, settings, 0, range(5))
        _, accepted = bridge.changed_frames(original, {}, 500)
        later = deepcopy(first)
        later["now"] += 4
        later["pages"][0]["title"] = "TitoDex"
        sent = dict(enumerate(bridge.panel_signatures(first, settings, 0)))
        keys = bridge.panel_signatures(later, settings, 4)
        indices = bridge.due_screens(keys, sent, self.uploaded, 4,
                                     word_count=2, previous_word_count=2)
        _, frames = bridge.build_frames(later, settings, 4, indices)
        changed, _ = bridge.changed_frames(frames, accepted, 500)
        # Only the title on LCD 1 changed; LCD 2's matching phrase pixels also stay put.
        self.assertEqual(set(changed), {0})
        # Full regeneration would produce incidental movement on unrelated LCDs.
        _, all_frames = bridge.build_frames(later, settings, 4, range(5))
        incidental, _ = bridge.changed_frames(all_frames, accepted, 500)
        self.assertEqual(set(incidental), {0, 3, 4})

    def _run_recovery_case(self, fail_upload):
        from times_gate_transport import TimesGateError
        with tempfile.TemporaryDirectory() as folder:
            runtime = Path(folder)
            (runtime / "config.json").write_text(json.dumps({
                "ip": "192.0.2.1", "local_token": 123456, "work_layout": "ribbon"}))
            device = MagicMock()
            device.read_conf.return_value = {"error_code": 0, "Brightness": 16}
            device.read_channel_state.return_value = {"error_code": 0}
            handlers, uploads, calls, clock = {}, [], [0], [0.0]

            def source():
                calls[0] += 1
                if calls[0] >= 10 or (not fail_upload and calls[0] == 4):
                    handlers[bridge.signal.SIGTERM]()
                if not fail_upload and calls[0] == 2:
                    raise RuntimeError("temporary source failure")
                snapshot = view()
                snapshot["pages"][0]["title"] = "TitoDex" if fail_upload and calls[0] > 1 else "ToBot"
                return snapshot

            def uploaded(frames, **kwargs):
                uploads.append(set(frames))
                if fail_upload and len(uploads) == 2:
                    raise TimesGateError("temporary upload failure")
                if fail_upload and len(uploads) == 3:
                    handlers[bridge.signal.SIGTERM]()
                return {"requests": 1}

            def sleep(seconds):
                clock[0] += max(3, seconds)

            device.push_frames.side_effect = uploaded
            with patch.object(bridge, "RUNTIME", runtime), \
                 patch.object(bridge, "source_view", side_effect=source), \
                 patch.object(bridge, "load_settings", return_value={"animation": False}), \
                 patch.object(bridge, "save_previews"), \
                 patch.object(bridge.signal, "signal", side_effect=lambda sig, handler: handlers.update({sig: handler})), \
                 patch.object(bridge.time, "sleep", side_effect=sleep), \
                 patch.object(bridge.time, "monotonic", side_effect=lambda: clock[0]), \
                 patch("times_gate_transport.TimesGate", return_value=device):
                bridge.run()
            self.assertLess(calls[0], 10, "recovery did not converge")
            self.assertEqual(device.reset_pic_counter.call_count, 1)
            self.assertTrue(json.loads((runtime / "status.json").read_text())["acknowledged"])
            return uploads

    def test_partial_upload_failure_retries_only_affected_screen_without_global_reset(self):
        self.assertEqual(self._run_recovery_case(True), [set(range(5)), {0}, {0}])

    def test_source_failure_keeps_all_previous_screen_acknowledgements(self):
        self.assertEqual(self._run_recovery_case(False), [set(range(5))])


if __name__ == "__main__":
    unittest.main()
