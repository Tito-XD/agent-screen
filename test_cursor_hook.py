import json
from pathlib import Path
import stat
import subprocess
import tempfile
import unittest

import cursor_hook


class CursorHookTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.directory = Path(self.temporary.name) / "events"
        self.now = 1800000000.0

    def tearDown(self):
        self.temporary.cleanup()

    def payload(self, event="afterAgentThought", generation="turn-1", **extra):
        return dict(hook_event_name=event, conversation_id="conversation-1", generation_id=generation,
                    workspace_roots=["/private/work/project"], prompt="secret prompt",
                    text="secret thought", command="secret command", user_email="secret email", **extra)

    def record(self, event="afterAgentThought", generation="turn-1", offset=0, **extra):
        return cursor_hook.record_event(self.payload(event, generation, **extra), self.directory, self.now + offset)

    def test_only_allowlisted_metadata_is_persisted(self):
        for event in cursor_hook.EVENTS - {"stop"}:
            self.record(event)
        stored = "".join(path.read_text() for path in self.directory.glob("*.json"))
        self.assertNotIn("secret", stored)
        self.assertNotIn("/private/work", stored)
        row = cursor_hook.read_events(self.directory)[0]
        self.assertEqual(row["project"], "project")
        self.assertEqual(row["state"], "working")
        self.assertEqual(stat.S_IMODE(next(self.directory.glob("*.json")).stat().st_mode), 0o600)

    def test_submit_explicitly_continues_post_events_do_not_inject_outputs(self):
        self.assertEqual(self.record("beforeSubmitPrompt"), {"continue": True})
        for event in cursor_hook.EVENTS - {"beforeSubmitPrompt"}:
            self.assertEqual(self.record(event, status="completed"), {})

    def test_explicit_terminal_states(self):
        for index, (status, expected) in enumerate((('completed', 'done'), ('aborted', 'idle'), ('error', 'error'), ('other', 'stale'))):
            generation = "turn-" + str(index)
            self.record("beforeSubmitPrompt", generation, index * 2)
            self.record("stop", generation, index * 2 + 1, status=status)
            self.assertEqual(cursor_hook.read_events(self.directory)[0]["state"], expected)

    def test_old_generation_stop_and_late_post_event_do_not_replace_new_turn(self):
        self.record("beforeSubmitPrompt")
        self.record("beforeSubmitPrompt", "turn-2", 1)
        self.record("stop", "turn-1", 2, status="completed")
        self.record("afterShellExecution", "turn-1", 3)
        row = cursor_hook.read_events(self.directory)[0]
        self.assertEqual((row["generation_id"], row["state"]), ("turn-2", "working"))
        self.record("stop", "turn-2", 4, status="completed")
        self.record("afterAgentResponse", "turn-2", 5)
        self.assertEqual(cursor_hook.read_events(self.directory)[0]["state"], "done")

    def test_midrun_first_event_has_no_invented_start(self):
        self.record()
        self.assertNotIn("started_at", cursor_hook.read_events(self.directory)[0])

    def test_cursor_thinking_callback_suffix_is_same_turn_and_stop_finishes(self):
        generation = "9dc9df63-edea-4972-9d94-8ef168470a33"
        self.record("beforeSubmitPrompt", generation)
        self.record("afterAgentThought", generation + "-0-zyjj", 1)
        self.record("afterAgentThought", generation + "-1-oc58", 2)
        row = cursor_hook.read_events(self.directory)[0]
        self.assertEqual(row["generation_id"], generation)
        self.assertEqual(row["started_at"], self.now)
        self.record("stop", generation, 3, status="completed")
        self.assertEqual(cursor_hook.read_events(self.directory)[0]["state"], "done")

    def test_subagent_paths_and_explicit_flag_are_ignored(self):
        self.record(transcript_path="/project/agent-transcripts/parent/subagents/child.jsonl")
        self.record(is_subagent=True)
        self.assertEqual(cursor_hook.read_events(self.directory), [])

    def invoke(self, data):
        return subprocess.run(["/usr/bin/python3", str(Path(cursor_hook.__file__)), "--state-dir", str(self.directory)],
                              input=data, text=True, capture_output=True, timeout=3)

    def test_cli_valid_response_and_fail_open_without_private_error_output(self):
        result = self.invoke(json.dumps(self.payload("beforeSubmitPrompt")))
        self.assertEqual((result.returncode, json.loads(result.stdout), result.stderr), (0, {"continue": True}, ""))
        for data in ('secret invalid input', json.dumps(self.payload("beforeShellExecution"))):
            result = self.invoke(data)
            self.assertEqual((result.returncode, result.stdout, result.stderr), (1, "", ""))

    def test_invalid_cli_arguments_never_use_cursors_exit_two_deny_signal(self):
        result = subprocess.run(["/usr/bin/python3", str(Path(cursor_hook.__file__)), "--invalid-argument"],
                                input="", text=True, capture_output=True, timeout=3)
        self.assertEqual((result.returncode, result.stdout, result.stderr), (1, "", ""))

    def test_complete_json_returns_before_cursor_closes_stdin(self):
        process = subprocess.Popen(["/usr/bin/python3", str(Path(cursor_hook.__file__)),
                                    "--state-dir", str(self.directory)],
                                   stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            # Deliberately retain the input pipe, as the real Cursor hook runner
            # can do while it waits for the response. No trailing newline/EOF.
            process.stdin.write(json.dumps(self.payload("beforeSubmitPrompt")).encode("utf-8"))
            process.stdin.flush()
            process.wait(timeout=1)
            self.assertEqual(process.returncode, 0)
            self.assertEqual(json.loads(process.stdout.read()), {"continue": True})
            self.assertEqual(process.stderr.read(), b"")
            self.assertEqual(cursor_hook.read_events(self.directory)[0]["state"], "working")
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
            process.stdin.close()
            process.stdout.close()
            process.stderr.close()

    def test_chunked_multiline_utf8_input_and_bounded_size(self):
        class Stream:
            def __init__(self, data):
                self.chunks = [data[index:index+1] for index in range(len(data))]

            def read1(self, size):
                return self.chunks.pop(0) if self.chunks else b""

        payload = self.payload(text_value="中文")
        encoded = json.dumps(payload, ensure_ascii=False, indent=2).encode("utf-8")
        self.assertEqual(cursor_hook._read_payload(Stream(encoded)), payload)
        from unittest.mock import patch
        with patch.object(cursor_hook, "MAX_INPUT", 16):
            with self.assertRaises(ValueError):
                cursor_hook._read_payload(Stream(encoded))


if __name__ == "__main__":
    unittest.main()
