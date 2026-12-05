import json
import base64
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import patch

import observer
import cursor_hook


class ObserverTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        self.now = 1800000000.0

    def tearDown(self):
        self.directory.cleanup()

    def logs(self, records, source="codex", name="session.jsonl"):
        path = self.root / source / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("".join(json.dumps(row) + "\n" for row in records))
        return path

    def event(self, name, at=None):
        return {"type": "event_msg", "timestamp": self.now if at is None else at,
                "payload": {"type": name, "text": "private conversation"}}

    def meta(self, **extra):
        return {"type": "session_meta", "payload": dict(id="parent", cwd="/workspace/project",
                 source="vscode", base_instructions="secret prompt", **extra)}

    def read(self, source="codex"):
        return observer.fetch_state(now=self.now, paths={source: self.root / source})

    def test_codex_lifecycle_and_private_fields_never_return(self):
        self.logs([self.meta(), self.event("task_started")])
        payload = self.read()
        self.assertEqual(payload["sessions"][0]["state"], "working")
        self.assertEqual(payload["sessions"][0]["title"], "project")
        self.assertNotIn("secret", json.dumps(payload))
        self.assertNotIn("private", json.dumps(payload))
        self.logs([self.meta(), self.event("task_started", self.now-10),
                   self.event("task_complete", self.now-1), self.event("token_count")])
        self.assertEqual(self.read()["sessions"][0]["state"], "done")

    def test_guardian_and_spawned_agents_are_excluded(self):
        for source in ({"subagent": {"other": "guardian"}}, {"subagent": {"thread_spawn": {}}}):
            meta = self.meta()
            meta["payload"]["source"] = source
            self.logs([meta, self.event("task_started")])
            self.assertEqual(self.read()["sessions"], [])

    def test_explicit_approval_then_tool_output_returns_to_work(self):
        call = {"type": "response_item", "timestamp": self.now,
                "payload": {"type": "function_call", "name": "request_permissions",
                            "arguments": "secret arguments"}}
        self.logs([self.meta(), self.event("task_started", self.now-2), call])
        self.assertEqual(self.read()["sessions"][0]["state"], "waiting")
        output = {"type": "response_item", "timestamp": self.now,
                  "payload": {"type": "function_call_output", "output": "secret output"}}
        self.logs([self.meta(), self.event("task_started", self.now-2), call, output])
        self.assertEqual(self.read()["sessions"][0]["state"], "working")

    def async_question(self, name="request_user_input_async", call_id="fixture-call", count=1):
        return {"type": "response_item", "timestamp": self.now-5,
                "payload": {"type": "function_call", "name": name, "call_id": call_id,
                            "arguments": json.dumps({"questions": [{"question": "secret question"}] * count})}}

    def async_consent(self, questions=None, call_id="fixture-call"):
        call = self.async_question(call_id=call_id)
        call["payload"]["arguments"] = json.dumps({"questions": questions or [{
            "title": "是否允许读取已有登录？",
            "options": ["允许读取", "暂不读取"],
            "question": "secret question body must not drive classification",
        }]})
        return call

    def question_output(self, accepted=True, call_id="fixture-call"):
        return {"type": "response_item", "timestamp": self.now-4,
                "payload": {"type": "function_call_output", "call_id": call_id,
                            "output": json.dumps({"accepted": accepted})}}

    def question_reply(self, indexes=(0,), call_id="fixture-call"):
        content = "<send_user_message_question_reply>\n" + json.dumps([
            {"questionItemId": json.dumps(["request_user_input_async", call_id, index]),
             "question": "secret question", "answer": "private answer"} for index in indexes
        ]) + "\n</send_user_message_question_reply>"
        return {"type": "response_item", "timestamp": self.now-1,
                "payload": {"type": "message", "role": "user",
                            "content": [{"type": "input_text", "text": content}]}}

    def test_async_accepted_output_and_background_work_do_not_answer_question(self):
        for name in ("request_user_input_async", "functions.request_user_input_async"):
            with self.subTest(name=name):
                self.logs([self.meta(), self.event("task_started", self.now-10), self.async_question(name),
                           self.question_output(),
                           {"type": "response_item", "timestamp": self.now-3,
                            "payload": {"type": "function_call", "name": "exec", "call_id": "other"}},
                           {"type": "response_item", "timestamp": self.now-2,
                            "payload": {"type": "function_call_output", "call_id": "other", "output": "secret tool output"}},
                           {"type": "response_item", "timestamp": self.now-1,
                            "payload": {"type": "reasoning", "text": "private reasoning"}}, self.event("token_count")])
                payload = self.read()
                self.assertEqual(payload["sessions"][0]["state"], "question")
                self.assertNotIn("secret", json.dumps(payload))
                self.assertNotIn("private", json.dumps(payload))

    def test_async_reply_restores_working_and_invalidates_pending_cache(self):
        records = [self.meta(), self.event("task_started", self.now-10), self.async_question(), self.question_output()]
        path = self.logs(records)
        self.assertEqual(self.read()["sessions"][0]["state"], "question")
        with path.open("a") as stream:
            stream.write(json.dumps(self.question_reply()) + "\n")
            stream.write(json.dumps(self.event("token_count")) + "\n")
        result = self.read()
        self.assertEqual(result["sessions"][0]["state"], "working")
        self.assertNotIn("private answer", json.dumps(result))

    def test_async_consent_waits_for_approval_despite_background_tools(self):
        self.logs([self.meta(), self.event("task_started", self.now-10), self.async_consent(),
                   self.question_output(),
                   {"type": "response_item", "timestamp": self.now-3,
                    "payload": {"type": "function_call", "name": "exec", "call_id": "other"}},
                   {"type": "response_item", "timestamp": self.now-2,
                    "payload": {"type": "function_call_output", "call_id": "other", "output": "secret output"}},
                   self.event("token_count")])
        result = self.read()
        self.assertEqual(result["sessions"][0]["state"], "waiting")
        self.assertNotIn("secret", json.dumps(result))
        self.assertNotIn("允许", repr(observer._ASYNC_QUESTION_CACHE))

    def test_async_consent_reply_and_rejection_restore_working(self):
        base = [self.meta(), self.event("task_started", self.now-10), self.async_consent()]
        for ending in ([self.question_output(), self.question_reply()], [self.question_output(False)]):
            with self.subTest(ending_type=ending[-1]["payload"]["type"]):
                self.logs(base + ending + [self.event("token_count")])
                self.assertEqual(self.read()["sessions"][0]["state"], "working")

    def test_mixed_questions_prioritize_only_unanswered_consent(self):
        questions = [{"title": "选择配色", "options": ["紫色", "蓝色"]},
                     {"title": "是否同意访问登录？", "options": [{"label": "同意"}, {"label": "拒绝"}]}]
        base = [self.meta(), self.event("task_started", self.now-10), self.async_consent(questions),
                self.question_output()]
        for indexes, expected in (((), "waiting"), ((0,), "waiting"), ((1,), "question"), ((0, 1), "working")):
            with self.subTest(indexes=indexes):
                self.logs(base + [self.question_reply(indexes=indexes), self.event("token_count")])
                self.assertEqual(self.read()["sessions"][0]["state"], expected)

    def test_ambiguous_consent_titles_need_opposed_options(self):
        for title, options, expected in (
                ("授权连接", ["授权", "不读取登录"], "waiting"),
                ("批准执行吗", ["批准", "拒绝"], "waiting"),
                ("选择配色", ["同意", "不同意"], "question"),
                ("授权方式", ["本地", "远程"], "question"),
                ("是否允许访问", ["不允许", "暂不读取"], "waiting")):
            with self.subTest(title=title):
                self.assertEqual(observer._async_question_state({"title": title, "options": options,
                                 "question": "是否授权 secret body"}), expected)
        self.assertEqual(observer._async_question_state({"title": "选择偏好", "options": ["是", "否"],
                         "question": "是否允许读取登录"}), "question")

    def test_explicit_permission_title_does_not_depend_on_options(self):
        cases = [
            {"title": "是否允许读取 Grok Bot 登录并接入状态？",
             "options": ["允许接入 Grok Bot 状态", "暂时保留仅记录"]},
            {"title": "是否允许临时移出原相册？", "options": ["允许", "保留原相册"]},
            {"title": "是否允许访问登录？"},
            {"title": "是否同意连接？", "options": []},
            {"title": "是否授权本次读取？"},
            {"title": "是否批准执行？"},
            {"title": "May I access the existing login?"},
            {"title": "Do you approve this connection?"},
            {"title": "Permission to read the existing login"},
        ]
        for question in cases:
            with self.subTest(title=question["title"]):
                self.assertEqual(observer._async_question_state(question), "waiting")
                self.logs([self.meta(), self.event("task_started", self.now-10),
                           self.async_consent([question]), self.question_output(), self.event("token_count")])
                self.assertEqual(self.read()["sessions"][0]["state"], "waiting")

    def test_permission_instructions_and_current_access_are_normal_questions(self):
        for question in (
                {"title": "若 Mac 弹授权请点允许；现在能看到哪些 Wi-Fi？",
                 "options": ["只看到家庭 Wi-Fi", "看到设备热点"]},
                {"title": "Mac 的位置权限现在处于什么状态？", "options": ["已允许", "未允许"]},
                {"title": "Mac 的位置权限目前是允许还是拒绝？", "options": ["允许", "拒绝"]},
                {"title": "你是否已经允许 Mac 访问 Wi-Fi 列表？", "options": ["已经允许", "还未允许"]},
                {"title": "Have you allowed location access?", "options": ["Yes", "No"]},
                {"title": "Do you have permission to access Wi-Fi settings?", "options": ["Yes", "No"]}):
            with self.subTest(title=question["title"]):
                self.assertEqual(observer._async_question_state(question), "question")

    def test_native_approval_events_remain_waiting(self):
        for event in ("approval_request", "exec_approval_request", "request_permissions"):
            with self.subTest(event=event):
                self.logs([self.meta(), self.event("task_started", self.now-10),
                           self.event(event, self.now-1), self.event("token_count")])
                self.assertEqual(self.read()["sessions"][0]["state"], "waiting")
        call = {"type": "response_item", "timestamp": self.now-1,
                "payload": {"type": "function_call", "name": "functions.exec_approval_request"}}
        self.logs([self.meta(), self.event("task_started", self.now-10), call])
        self.assertEqual(self.read()["sessions"][0]["state"], "waiting")

    def test_async_multiple_questions_require_matching_replies(self):
        base = [self.meta(), self.event("task_started", self.now-10), self.async_question(count=2), self.question_output()]
        for reply in (self.question_reply(call_id="another-call"), self.question_reply(indexes=(0,))):
            self.logs(base + [reply, self.event("token_count")])
            self.assertEqual(self.read()["sessions"][0]["state"], "question")
        self.logs(base + [self.question_reply(indexes=(0,)), self.question_reply(indexes=(1,)), self.event("token_count")])
        self.assertEqual(self.read()["sessions"][0]["state"], "working")

    def test_unrelated_user_message_does_not_answer_async_question(self):
        self.logs([self.meta(), self.event("task_started", self.now-10), self.async_question(), self.question_output(),
                   {"type": "response_item", "timestamp": self.now,
                    "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "private steering"}]}}])
        self.assertEqual(self.read()["sessions"][0]["state"], "question")

    def test_rejected_async_request_and_explicit_completion_do_not_leave_pending_question(self):
        self.logs([self.meta(), self.event("task_started", self.now-10), self.async_question(), self.question_output(False)])
        self.assertEqual(self.read()["sessions"][0]["state"], "working")
        for terminal in ("task_complete", "turn_complete", "turn_aborted", "turn_failed"):
            with self.subTest(terminal=terminal):
                self.logs([self.meta(), self.event("task_started", self.now-10), self.async_question(),
                           self.question_output(), self.event(terminal, self.now-2), self.event("task_started")])
                self.assertEqual(self.read()["sessions"][0]["state"], "working")

    def test_async_question_survives_request_falling_outside_display_tail(self):
        filler = {"type": "response_item", "timestamp": self.now-2,
                  "payload": {"type": "message", "role": "assistant", "content": "private" * 100000}}
        self.logs([self.meta(), self.event("task_started", self.now-10), self.async_question(), self.question_output(),
                   filler, self.event("token_count")])
        self.assertEqual(self.read()["sessions"][0]["state"], "question")
        with patch.object(observer, "TIMING_SCAN_BYTES", 4096):
            observer._ASYNC_QUESTION_CACHE.clear()
            self.assertEqual(self.read()["sessions"][0]["state"], "working")

    def test_async_question_in_spawned_agent_is_still_excluded(self):
        meta = self.meta()
        meta["payload"]["source"] = {"subagent": {"thread_spawn": {}}}
        self.logs([meta, self.event("task_started", self.now-10), self.async_question(), self.question_output()])
        with patch.object(observer, "_codex_async_question_pending") as pending:
            self.assertEqual(self.read()["sessions"], [])
        pending.assert_not_called()

    def test_incomplete_writer_line_is_ignored(self):
        path = self.logs([self.meta(), self.event("task_started")])
        with path.open("a") as handle:
            handle.write(json.dumps(self.event("task_complete")))
        self.assertEqual(self.read()["sessions"][0]["state"], "working")

    def test_quiet_activity_becomes_unknown_and_old_session_expires(self):
        self.logs([self.meta(), self.event("task_started", self.now-601)])
        self.assertEqual(self.read()["sessions"][0]["state"], "stale")
        self.logs([self.meta(), self.event("task_started", self.now-1801)])
        self.assertEqual(self.read()["sessions"], [])

    def test_codex_timer_uses_latest_turn_start_and_freezes_when_complete(self):
        first = self.event("task_started", self.now-120)
        first["payload"]["turn_id"] = "turn-one"
        second = self.event("task_started", self.now-40)
        second["payload"]["turn_id"] = "turn-two"
        self.logs([self.meta(), first, second, self.event("token_count")])
        row = self.read()["sessions"][0]
        self.assertEqual(row["started_at"], self.now-40)
        self.assertEqual(row["elapsed_seconds"], 40)
        completed = self.event("task_complete", self.now-10)
        completed["payload"]["turn_id"] = "turn-two"
        self.logs([self.meta(), first, second, completed, self.event("token_count")])
        self.assertEqual(self.read()["sessions"][0]["elapsed_seconds"], 30)

    def test_codex_timer_finds_matching_start_before_display_tail(self):
        started = self.event("task_started", self.now-300)
        started["payload"]["turn_id"] = "turn-current"
        filler = {"type":"response_item", "timestamp":self.now-30,
                  "payload":{"type":"message","role":"assistant","content":"secret"*100000}}
        current = self.event("token_count")
        current["payload"]["turn_id"] = "turn-current"
        self.logs([self.meta(), started, filler, current])
        row = self.read()["sessions"][0]
        self.assertEqual(row["elapsed_seconds"], 300)
        self.assertNotIn("secret", json.dumps(row))

    def test_codex_timer_never_borrows_another_turn_or_file_mtime(self):
        started = self.event("task_started", self.now-300)
        started["payload"]["turn_id"] = "turn-old"
        completed = self.event("task_complete", self.now-200)
        completed["payload"]["turn_id"] = "turn-old"
        current = self.event("token_count")
        current["payload"]["turn_id"] = "turn-new"
        self.logs([self.meta(), started, completed, current])
        row = self.read()["sessions"][0]
        self.assertNotIn("started_at", row)
        self.assertNotIn("elapsed_seconds", row)

    def test_codex_timer_bounded_scan_omits_unavailable_start(self):
        filler = {"type":"response_item", "timestamp":self.now-30,
                  "payload":{"type":"message","role":"assistant","content":"private"*100000}}
        self.logs([self.meta(), self.event("task_started",self.now-100), filler,
                   self.event("token_count")])
        with patch.object(observer, "TIMING_SCAN_BYTES", 4096):
            row = self.read()["sessions"][0]
        self.assertNotIn("elapsed_seconds", row)

    def test_reverse_lifecycle_ignores_large_unfinished_last_record(self):
        path = self.logs([self.meta(), self.event("task_started",self.now-100)])
        with path.open("a") as stream:
            stream.write(json.dumps({"type":"event_msg", "timestamp":self.now,
                                    "payload":{"type":"task_complete","text":"private"*20000}}))
        events = list(observer._reverse_lifecycle(path))
        self.assertEqual([item["payload"]["type"] for item in events], ["task_started"])

    def test_claude_end_turn_and_sidechain(self):
        self.logs([{"type": "assistant", "sessionId": "claude-one", "timestamp": self.now,
                    "cwd": "/work/demo", "message": {"stop_reason": "end_turn", "content": "private"}},
                   {"type": "user", "isSidechain": True, "timestamp": self.now,
                    "message": {"content": "private"}}], source="claude")
        self.assertEqual(self.read("claude")["sessions"][0]["state"], "done")

    def test_database_reads_explicit_title_and_creates_no_journals(self):
        path = self.root / "workbuddy.db"
        with sqlite3.connect(path) as db:
            db.execute("CREATE TABLE sessions(id,status,updated_at,deleted_at,title,body)")
            db.execute("INSERT INTO sessions VALUES(?,?,?,?,?,?)", ("one", "running", self.now, None, "Explicit title", "secret body"))
        payload = observer.fetch_state(now=self.now, paths={"workbuddy": path})
        self.assertEqual(payload["sessions"][0]["state"], "working")
        self.assertEqual(payload["sessions"][0]["title"], "Explicit title")
        self.assertNotIn("secret", json.dumps(payload))
        self.assertFalse(Path(str(path)+"-shm").exists())
        self.assertFalse(Path(str(path)+"-wal").exists())
        self.assertFalse(Path(str(path)+"-journal").exists())

    def test_codex_explicit_name_precedes_fallback_title(self):
        self.logs([self.meta(), self.event("task_started")])
        with sqlite3.connect(self.root / "state_5.sqlite") as db:
            db.execute("CREATE TABLE threads(id,name,title,updated_at,first_user_message)")
            db.execute("INSERT INTO threads VALUES(?,?,?,?,?)", ("parent", "复刻 Glance 方屏设备", "Old title", self.now, "secret body"))
        payload = self.read()
        self.assertEqual(payload["sessions"][0]["title"], "复刻 Glance 方屏设备")
        self.assertEqual(payload["sessions"][0]["project"], "project")
        self.assertNotIn("secret", json.dumps(payload))

    def test_codex_session_index_and_claude_custom_title(self):
        self.logs([self.meta(), self.event("task_started")])
        (self.root / "session_index.jsonl").write_text(json.dumps({"id":"parent","thread_name":"Index name"})+"\n")
        self.assertEqual(self.read()["sessions"][0]["title"], "Index name")
        self.logs([{"type":"assistant","timestamp":self.now,"sessionId":"claude-one",
                    "message":{"stop_reason":"end_turn","content":"secret body"}},
                   {"type":"custom-title","sessionId":"claude-one","customTitle":"A named conversation"}], source="claude")
        payload = self.read("claude")
        self.assertEqual(payload["sessions"][0]["title"], "A named conversation")
        self.assertNotIn("secret", json.dumps(payload))

    def test_workbuddy_reused_session_activity_is_not_task_duration(self):
        path = self.root / "workbuddy.db"
        with sqlite3.connect(path) as db:
            db.execute("CREATE TABLE sessions(id,status,created_at,updated_at,last_activity_at,deleted_at,cwd)")
            db.execute("INSERT INTO sessions VALUES(?,?,?,?,?,NULL,?)", (
                "reused", "working", (self.now-90*86400)*1000,
                (self.now-2)*1000, (self.now-40)*1000, "/private/user/work/demo"))
        payload = observer.fetch_state(now=self.now, paths={"workbuddy":path})
        row = payload["sessions"][0]
        self.assertEqual(row["state"], "working")
        self.assertEqual(row["updated_at"], self.now-2)
        self.assertEqual(row["activity_at"], self.now-40)
        self.assertEqual(row["project"], "demo")
        self.assertNotIn("started_at", row)
        self.assertNotIn("elapsed_seconds", row)
        self.assertNotIn("/private/user", json.dumps(payload))
        with sqlite3.connect(path) as db:
            db.execute("UPDATE sessions SET updated_at=?", ((self.now-601)*1000,))
        self.assertEqual(observer.fetch_state(now=self.now, paths={"workbuddy":path})["sessions"][0]["state"], "working")
        with sqlite3.connect(path) as db:
            db.execute("UPDATE sessions SET updated_at=?", ((self.now-1801)*1000,))
        self.assertEqual(observer.fetch_state(now=self.now, paths={"workbuddy":path})["sessions"][0]["state"], "stale")
        with sqlite3.connect(path) as db:
            db.execute("UPDATE sessions SET status='completed', updated_at=?", ((self.now-720)*1000,))
        self.assertEqual(observer.fetch_state(now=self.now, paths={"workbuddy":path})["sessions"][0]["state"], "done")
        self.assertEqual(observer.fetch_state(now=self.now+181, paths={"workbuddy":path})["sessions"][0]["state"], "idle")

    def test_found_unverified_source_never_claims_session(self):
        payload = observer.fetch_state(paths={"future-agent": self.root, "kimi": self.root/"missing"})
        self.assertEqual(payload["sessions"], [])
        self.assertEqual(payload["source_status"][0]["status"], "unverified")
        self.assertFalse(payload["source_status"][0]["supported"])
        self.assertEqual(payload["source_status"][1]["status"], "missing")

    def test_schema_change_is_explicit_unavailable(self):
        path = self.root / "workbuddy.db"
        with sqlite3.connect(path) as db:
            db.execute("CREATE TABLE unexpected(id)")
        payload = observer.fetch_state(paths={"workbuddy": path})
        self.assertEqual(payload["sessions"], [])
        self.assertEqual(payload["source_status"][0]["status"], "unavailable")

    def test_kimi_known_lifecycle(self):
        self.logs([{"timestamp": self.now, "event": {"type": "TurnBegin"}},
                   {"timestamp": self.now, "event": {"type": "ApprovalRequest"}}],
                  source="kimi", name="session/main/wire.jsonl")
        self.assertEqual(self.read("kimi")["sessions"][0]["state"], "waiting")

    def test_cursor_uses_status_fields_without_message_content(self):
        path = self.root / "cursor.db"
        with sqlite3.connect(path) as db:
            db.execute("CREATE TABLE composerHeaders(composerId,lastUpdatedAt,isArchived,isSubagent,value)")
            db.execute("CREATE TABLE cursorDiskKV(key,value)")
            db.execute("INSERT INTO composerHeaders VALUES(?,?,0,0,?)", ("one", self.now*1000,
                       '{"hasBlockingPendingActions":true,"name":"Cursor session title","messages":"secret content"}'))
            db.execute("INSERT INTO cursorDiskKV VALUES(?,?)", ("composerData:one", '{"status":"generating"}'))
        payload = observer.fetch_state(now=self.now, paths={"cursor": path})
        self.assertEqual(payload["sessions"][0]["state"], "waiting")
        self.assertEqual(payload["sessions"][0]["title"], "Cursor session title")
        self.assertNotIn("secret", json.dumps(payload))

    def cursor_fixture(self, identity="one", updated=None, archived=0, child=0, generation=None):
        path = self.root / "cursor.db"
        with sqlite3.connect(path) as db:
            db.execute("CREATE TABLE IF NOT EXISTS composerHeaders(composerId,lastUpdatedAt,isArchived,isSubagent,value)")
            db.execute("CREATE TABLE IF NOT EXISTS cursorDiskKV(key,value)")
            db.execute("INSERT INTO composerHeaders VALUES(?,?,?,?,?)", (identity, (self.now if updated is None else updated)*1000,
                       archived, child, '{"hasBlockingPendingActions":false,"name":"Cursor session title","messages":"secret content"}'))
            db.execute("INSERT INTO cursorDiskKV VALUES(?,?)", ("composerData:"+identity,
                       json.dumps({"status":"completed", "latestChatGenerationUUID": generation})))
        return path

    def cursor_event(self, event="afterAgentThought", identity="one", generation="turn-1", at=None, **extra):
        directory = self.root / "cursor-events"
        cursor_hook.record_event(dict(hook_event_name=event, conversation_id=identity, generation_id=generation,
                                     workspace_roots=["/workspace/project"], text="private thought", **extra),
                                 directory, now=self.now if at is None else at)
        return directory

    def test_cursor_live_hook_overrides_persisted_completed_and_stop_closes_it(self):
        path = self.cursor_fixture()
        events = self.cursor_event("beforeSubmitPrompt", at=self.now-10)
        self.cursor_event()
        result = observer.fetch_state(now=self.now, paths={"cursor":path}, cursor_hooks=events)
        self.assertEqual(len(result["sessions"]), 1)
        row = result["sessions"][0]
        self.assertEqual((row["state"], row["project"], row["elapsed_seconds"]), ("working", "project", 10))
        self.assertEqual(row["title"], "Cursor session title")
        self.assertNotIn("private", json.dumps(result))
        self.assertNotIn("secret", json.dumps(result))
        self.cursor_event("stop", status="completed")
        result = observer.fetch_state(now=self.now, paths={"cursor":path}, cursor_hooks=events)
        self.assertEqual(result["sessions"][0]["state"], "done")

    def test_cursor_hook_uses_identity_not_project_to_merge_and_excludes_children(self):
        path = self.cursor_fixture()
        self.cursor_fixture("child", child=1)
        self.cursor_fixture("archived", archived=1)
        events = self.cursor_event(identity="another")
        self.cursor_event(identity="child")
        self.cursor_event(identity="archived")
        result = observer.fetch_state(now=self.now, paths={"cursor":path}, cursor_hooks=events)
        self.assertEqual({row["id"]:row["state"] for row in result["sessions"]}, {"one":"done", "another":"working"})

    def test_cursor_fixture_is_isolated_from_real_hook_cache(self):
        path = self.cursor_fixture()
        events = self.cursor_event()
        with patch.object(observer, "CURSOR_HOOK_DIR", events):
            result = observer.fetch_state(now=self.now, paths={"cursor":path})
            self.assertEqual(result["sessions"][0]["state"], "done")
            result = observer.fetch_state(home=self.root, now=self.now)
            self.assertFalse(any(row["source"] == "cursor" for row in result["sessions"]))

    def test_cursor_old_hook_generation_cannot_replace_newer_database_turn(self):
        path = self.cursor_fixture(generation="turn-2")
        events = self.cursor_event(generation="turn-1", at=self.now-5)
        result = observer.fetch_state(now=self.now, paths={"cursor":path}, cursor_hooks=events)
        self.assertEqual(result["sessions"][0]["state"], "done")

    def test_cursor_hook_only_source_and_stale_events_do_not_fake_working(self):
        events = self.cursor_event(at=self.now-601)
        result = observer.fetch_state(now=self.now, paths={"cursor":self.root/"missing.db"}, cursor_hooks=events)
        self.assertEqual(result["sessions"][0]["state"], "stale")
        self.assertEqual(result["source_status"][0]["status"], "readable")

    def test_database_metadata_never_invents_lifecycle(self):
        paths = {}
        for source in ("mimo", "zed", "antigravity"):
            path = self.root / (source + ".db")
            paths[source] = path
            with sqlite3.connect(path) as db:
                if source == "mimo":
                    db.execute("CREATE TABLE role_chat_record(session_id,updated_at,task_status,name)")
                    db.execute("INSERT INTO role_chat_record VALUES('mimo-one',?,'running','secret')", (self.now,))
                elif source == "zed":
                    db.execute("CREATE TABLE threads(id,updated_at,parent_id,summary)")
                    db.execute("INSERT INTO threads VALUES('zed-one',?,NULL,'secret')", (self.now,))
                    db.execute("INSERT INTO threads VALUES('zed-child',?,'zed-one','secret')", (self.now,))
                else:
                    db.execute("CREATE TABLE ItemTable(key,value)")
                    db.execute("INSERT INTO ItemTable VALUES('chat.ChatSessionStore.index',?)",
                               (json.dumps({"version":1,"entries":{"anti-one":{"updatedAt":self.now,"title":"secret"}}}),))
        payload = observer.fetch_state(now=self.now, paths=paths)
        self.assertEqual(len(payload["sessions"]), 3)
        self.assertTrue(all(row["metadata_only"] and row["state"] == "stale" for row in payload["sessions"]))
        self.assertTrue(all(row["capability"] == "metadata" for row in payload["source_status"]))
        self.assertNotIn("secret", json.dumps(payload))

    def test_gemini_copilot_and_nowledge_return_only_record_metadata(self):
        self.logs([{"sessionId":"gemini-one","lastUpdated":self.now,"content":"secret"}],
                  source="gemini", name="hash/chats/session.jsonl")
        self.logs([{"id":"memory-one","event_type":"system_event","created_at":self.now,
                    "title":"secret","metadata":{"status":"running"}}], source="nowledge")
        workspace = self.root / "copilot" / "one" / "workspace.yaml"
        workspace.parent.mkdir(parents=True)
        workspace.write_text('id: copilot-one\nupdated_at: "2027-01-15T08:00:00Z"\nsummary: secret\n')
        payload = observer.fetch_state(paths={source:self.root/source for source in ("gemini","copilot","nowledge")})
        self.assertEqual(len(payload["sessions"]), 3)
        self.assertTrue(all(row["state"] == "stale" for row in payload["sessions"]))
        self.assertNotIn("secret", json.dumps(payload))

    def test_grok_opens_roster_only_and_does_not_read_transcripts_or_auth(self):
        directory = self.root / "grok"
        directory.mkdir()
        transcript = base64.b32encode(b"sand.client.account.transcript.replica.one").decode().rstrip("=").lower()
        account = base64.b32encode(b"sand.client.account.credentials").decode().rstrip("=").lower()
        roster = base64.b32encode(b"sand.client.slice.account.fixture.roster.last-roster").decode().rstrip("=").lower()
        (directory/(transcript+".blob")).write_text(json.dumps({"value":{"persistedAt":self.now,
                                                         "entries":[{"message":"secret"}]}}))
        # Authentication blobs must not be passed to the JSON reader at all.
        (directory/(account+".blob")).write_text("credential data must not be opened")
        (directory/(roster+".blob")).write_text(json.dumps({"value":{"rows":[
            {"id":"fixture", "title":"Named agent", "updatedAt":self.now*1000}]}}))
        import grok_sources
        with patch.object(grok_sources, "_json", wraps=grok_sources._json) as reader:
            payload = observer.fetch_state(paths={"grok":directory})
        reader.assert_called_once_with(directory/(roster+".blob"))
        self.assertEqual(len(payload["sessions"]), 1)
        self.assertEqual(payload["sessions"][0]["state"], "stale")
        self.assertNotIn("secret", json.dumps(payload))
        self.assertNotIn("credential", json.dumps(payload))

    def test_opencode_latest_assistant_completion(self):
        path = self.root / "opencode.db"
        with sqlite3.connect(path) as db:
            db.execute("CREATE TABLE session(id,time_archived)")
            db.execute("CREATE TABLE message(session_id,time_updated,data)")
            db.execute("INSERT INTO session VALUES('one',NULL)")
            db.execute("INSERT INTO message VALUES(?,?,?)", ("one", self.now*1000,
                       json.dumps({"role":"assistant","time":{"completed":self.now*1000},"content":"secret"})))
            db.execute("INSERT INTO message VALUES(?,?,?)", ("one", (self.now-10)*1000,
                       json.dumps({"role":"user","content":"secret"})))
        payload = observer.fetch_state(now=self.now, paths={"opencode": path})
        self.assertEqual(len(payload["sessions"]), 1)
        self.assertEqual(payload["sessions"][0]["state"], "done")
        self.assertNotIn("secret", json.dumps(payload))


if __name__ == "__main__":
    unittest.main()
