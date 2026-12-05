import tempfile
import hashlib
import json
import unittest
from pathlib import Path

from experience import Experience, QUIET_SECONDS, RECAP_SECONDS

PRESENT = {"idle_seconds":1,"locked":False,"available":True}
AWAY = {"idle_seconds":1,"locked":True,"available":True}


class ExperienceTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.runtime = Path(self.directory.name)
        self.experience = Experience(self.runtime)
        self.now = 1800000000.0

    def tearDown(self):
        self.directory.cleanup()

    def row(self, identifier, state="working", **values):
        return {"id":identifier,"source":"codex","state":state,"title":"A task",
                "project":"demo","updated_at":self.now,**values}

    def update(self, rows, elapsed=0, presence=PRESENT):
        return self.experience.update({"sessions":rows},presence,self.now+elapsed)

    def test_request_stays_visible_until_resolved_even_when_error_arrives(self):
        request = self.row("original","waiting")
        self.assertEqual(self.update([request])["pages"][0]["session_id"], "original")
        newer = self.row("new","waiting",updated_at=self.now+3)
        view = self.update([newer,request],3)
        self.assertEqual(view["pages"][0]["session_id"], "original")
        self.assertTrue(view["holding_request"])
        view = self.update([newer,request,self.row("failed","error")],6)
        self.assertEqual(view["pages"][0]["session_id"], "original")
        self.assertEqual(self.update([newer,request],9)["pages"][0]["session_id"], "original")
        self.assertEqual(self.update([newer,self.row("original")],12)["pages"][0]["session_id"], "new")
        view = self.update([self.row("new"),self.row("original"),self.row("failed","error")],15)
        self.assertEqual(view["pages"][0]["session_id"], "failed")

    def test_new_done_and_new_request_cannot_interrupt_a_pinned_question(self):
        original = self.row("reading", "question")
        self.assertEqual(self.update([original])["pages"][0]["session_id"], "reading")
        newer = self.row("next", "waiting", updated_at=self.now+3)
        done = self.row("finished", "done", updated_at=self.now+3)
        view = self.update([done,newer,original],3)
        self.assertEqual(view["pages"][0]["session_id"], "reading")
        self.assertTrue(view["holding_request"])
        self.assertEqual(view["stats"]["completed_today"], 1)
        self.assertEqual(len(self.experience.notice_queue), 1)
        view = self.update([self.row("reading"),newer,done],6)
        self.assertEqual(view["pages"][0]["session_id"], "next")
        view = self.update([self.row("reading"),self.row("next"),done],9)
        self.assertEqual(view["pages"][0]["session_id"], "finished")
        self.assertEqual(view["pages"][0]["state"], "done")

    def test_new_completion_has_a_notice_and_is_counted_once_after_restart(self):
        working = self.row("busy",started_at=self.now-10)
        self.update([working])
        done = self.row("finished","done",started_at=self.now-20,updated_at=self.now+3)
        view = self.update([working,done],3)
        self.assertEqual(view["pages"][0]["state"], "done")
        self.assertEqual(view["stats"]["completed_today"], 1)
        view = self.update([working,done],15)
        self.assertEqual(view["pages"][0]["state"], "working")
        self.experience = Experience(self.runtime)
        view = self.update([working,done],20)
        self.assertEqual(view["stats"]["completed_today"], 1)

    def test_away_pauses_pages_and_return_has_completion_summary(self):
        rows = [self.row("one"),self.row("two")]
        self.assertEqual(len(self.update(rows)["pages"]), 2)
        view = self.update(rows,10,AWAY)
        self.assertTrue(view["paused"])
        self.assertEqual(view["mode"], "away")
        self.assertEqual(len(view["pages"]), 1)
        done = self.row("one","done",updated_at=self.now+15)
        self.update([done,rows[1]],15,AWAY)
        view = self.update([done,rows[1]],25)
        self.assertEqual(view["mode"], "recap")
        self.assertEqual(view["summary"], {"needs_you":0,"done":1,"away_seconds":15})
        self.assertEqual(self.update(rows,25+RECAP_SECONDS)["mode"], "work")

    def test_missing_presence_cannot_fabricate_a_return_from_away(self):
        self.update([self.row("one")],0,AWAY)
        view = self.update([self.row("one")],3,{"available":False})
        self.assertEqual(view["mode"], "away")

    def test_quiet_then_idle_and_work_resets_the_timer(self):
        self.assertEqual(self.update([])["mode"], "quiet")
        self.assertEqual(self.update([],QUIET_SECONDS)["mode"], "idle")
        self.assertEqual(self.update([self.row("one")],QUIET_SECONDS+3)["mode"], "work")
        self.assertEqual(self.update([],QUIET_SECONDS+6)["mode"], "quiet")

    def test_stats_count_parallel_wall_time_once_and_exclude_sleep_gap(self):
        rows = [self.row("one"),self.row("two",source="workbuddy")]
        self.update(rows)
        view = self.update(rows,3)
        self.assertEqual(view["stats"]["today_seconds"], 3)
        self.assertEqual(view["stats"]["per_source"]["codex"]["seconds"], 3)
        self.assertEqual(view["stats"]["per_source"]["workbuddy"]["seconds"], 3)
        self.assertEqual(self.update(rows,400)["stats"]["today_seconds"], 3)

    def test_history_metadata_does_not_count_as_work_or_completion(self):
        view = self.update([self.row("record","done",metadata_only=True)])
        self.assertEqual(view["stats"]["completed_today"], 0)
        self.assertEqual(view["mode"], "quiet")

    def test_normal_carousel_remains_limited_to_six(self):
        self.assertEqual(len(self.update([self.row(str(n)) for n in range(9)])["pages"]), 6)

    def test_done_metadata_changes_do_not_count_again_after_restart(self):
        for fields in ({}, {"activity_at":self.now}, {"started_at":self.now-10}):
            with self.subTest(fields=fields), tempfile.TemporaryDirectory() as directory:
                experience = Experience(directory)
                for offset in (0, 3, 6):
                    done = self.row("same", "done", **fields)
                    done.update(updated_at=self.now+offset, title="renamed {}".format(offset))
                    if "activity_at" in done:
                        done["activity_at"] += offset
                    view = experience.update({"sessions":[done]}, PRESENT, self.now+offset)
                    self.assertEqual(view["stats"]["completed_today"], 1)
                    self.assertEqual(view["stats"]["per_source"]["codex"]["completed"], 1)
                    experience = Experience(directory)

    def test_same_session_can_complete_again_only_after_observed_working(self):
        started = self.now - 100
        self.update([self.row("same", "done", started_at=started)])
        self.update([self.row("same", "idle", started_at=started)], 1)
        self.assertEqual(self.update([self.row("same", "done", started_at=started, updated_at=self.now+2)], 2)["stats"]["completed_today"], 1)
        self.update([self.row("same", "working", started_at=started, updated_at=self.now+3)], 3)
        # No thirty-second save interval has elapsed; re-arming must persist.
        self.experience = Experience(self.runtime)
        done = self.row("same", "done", started_at=started, updated_at=self.now+4)
        view = self.update([done], 4)
        self.assertEqual(view["stats"]["completed_today"], 2)
        self.experience = Experience(self.runtime)
        self.assertEqual(self.update([dict(done,updated_at=self.now+5)], 5)["stats"]["completed_today"], 2)

    def test_historical_done_stays_closed_when_timestamp_moves_to_today(self):
        self.update([self.row("old", "done", updated_at=self.now-86400)])
        self.experience = Experience(self.runtime)
        view = self.update([self.row("old", "done", updated_at=self.now+3)], 3)
        self.assertEqual(view["stats"]["completed_today"], 0)

    def test_metadata_working_cannot_rearm_a_finished_episode(self):
        self.update([self.row("same", "done")])
        self.update([self.row("same", "working", metadata_only=True)], 2)
        view = self.update([self.row("same", "done", updated_at=self.now+4)], 4)
        self.assertEqual(view["stats"]["completed_today"], 1)
        self.assertEqual(view["stats"]["today_seconds"], 0)

    def test_pre_away_done_renamed_while_away_is_not_a_new_completion(self):
        self.update([self.row("already-done", "done")])
        self.update([], 10, AWAY)
        view = self.update([self.row("already-done", "done", updated_at=self.now+15)], 15, AWAY)
        self.assertEqual(view["summary"]["done"], 0)
        self.assertEqual(view["stats"]["completed_today"], 1)
        self.assertEqual(self.update([], 20)["summary"]["done"], 0)

    def test_away_requires_observed_work_and_counts_each_real_episode_once(self):
        self.update([self.row("known")], 0, AWAY)
        rows = [self.row("known", "done", updated_at=self.now+3),
                self.row("unobserved", "done", updated_at=self.now+3)]
        view = self.update(rows, 3, AWAY)
        self.assertEqual(view["summary"]["done"], 1)
        self.assertEqual(view["stats"]["completed_today"], 2)
        view = self.update([dict(row,updated_at=self.now+6) for row in rows], 6, AWAY)
        self.assertEqual(view["summary"]["done"], 1)
        self.update([self.row("known")], 9, AWAY)
        view = self.update([self.row("known", "done", updated_at=self.now+12)], 12, AWAY)
        self.assertEqual(view["summary"]["done"], 2)

    def test_previous_day_completion_is_not_recounted_after_midnight(self):
        self.update([self.row("same", "done")])
        view = self.update([self.row("same", "done", updated_at=self.now+86400)], 86400)
        self.assertEqual(view["stats"]["completed_today"], 0)
        self.update([self.row("same")], 86401)
        view = self.update([self.row("same", "done", updated_at=self.now+86402)], 86402)
        self.assertEqual(view["stats"]["completed_today"], 1)

    def test_version_one_migration_keeps_totals_without_guessing_new_completions(self):
        old_token = hashlib.sha256(("codex:same:"+str(self.now)).encode()).hexdigest()
        from experience import _day
        state = {"version":1,"day":_day(self.now),
                 "stats":{"completed_today":1,"today_seconds":15,"per_source":{"codex":{"completed":1,"seconds":15}}},
                 "seen_completions":[old_token]}
        (self.runtime/"experience-state.json").write_text(json.dumps(state))
        self.experience = Experience(self.runtime)
        view = self.update([self.row("same", "done", updated_at=self.now+3)], 3)
        self.assertEqual(view["stats"]["completed_today"], 1)
        self.assertEqual(view["stats"]["today_seconds"], 15)
        self.experience = Experience(self.runtime)
        self.update([self.row("same")], 6)
        view = self.update([self.row("same", "done", updated_at=self.now+9)], 9)
        self.assertEqual(view["stats"]["completed_today"], 2)


if __name__ == "__main__":
    unittest.main()
