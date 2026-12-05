import json
import os
from pathlib import Path
import shlex
import stat
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import configure_cursor_hooks as configure
from cursor_hook import EVENTS


class ConfigureCursorHooksTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.config = self.root / "cursor config" / "hooks.json"
        self.backups = self.root / "backups"
        self.script = self.root / "script with spaces.py"
        self.script.write_text("#!/usr/bin/python3\n")
        self.script.chmod(0o700)
        self.deployed = self.config.parent / "agent-screen" / "cursor_hook.py"
        self.command = configure.hook_command(self.deployed)

    def tearDown(self):
        self.temporary.cleanup()

    def run_action(self, action="install", **extra):
        return configure.configure(action, self.config, self.backups, self.script, **extra)

    def write(self, value):
        self.config.parent.mkdir()
        self.config.write_text(json.dumps(value))
        return self.config.read_bytes()

    def test_install_new_config_quotes_paths_and_uses_only_observation_events(self):
        result = self.run_action()
        self.assertTrue(result["changed"])
        data = json.loads(self.config.read_text())
        self.assertEqual(data["version"], 1)
        self.assertEqual(set(data["hooks"]), EVENTS)
        for entries in data["hooks"].values():
            self.assertEqual(entries, [{"command":self.command, "timeout":3, "failClosed":False}])
        self.assertEqual(shlex.split(self.command), ["/usr/bin/python3", str(self.deployed)])
        self.assertEqual(stat.S_IMODE(self.config.stat().st_mode), 0o600)
        self.assertEqual(self.deployed.read_bytes(), self.script.read_bytes())
        self.assertEqual(stat.S_IMODE(self.deployed.stat().st_mode), 0o700)
        self.assertFalse(self.backups.exists())

    def test_install_preserves_unrelated_settings_and_backs_up_exact_bytes(self):
        other = {"command": "echo private-existing-command", "matcher": "Shell", "custom": 3}
        original = self.write({"version":1, "custom_top":{"secret":"untouched"}, "hooks":{
            "afterFileEdit":[other], "customEvent":[{"type":"prompt", "prompt":"private prompt"}]}})
        result = self.run_action()
        data = json.loads(self.config.read_text())
        self.assertEqual(data["custom_top"], {"secret":"untouched"})
        self.assertEqual(data["hooks"]["afterFileEdit"][0], other)
        self.assertEqual(data["hooks"]["customEvent"], [{"type":"prompt", "prompt":"private prompt"}])
        backup = Path(result["backup"])
        self.assertEqual(backup.read_bytes(), original)
        self.assertEqual(stat.S_IMODE(backup.stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(self.backups.stat().st_mode), 0o700)
        self.assertNotIn("private", json.dumps(result))

    def test_duplicate_owned_entries_removed_and_repeated_install_is_noop(self):
        self.write({"version":1, "hooks":{"stop":[{"command":self.command}, {"command":self.command}],
                                         "beforeShellExecution":[{"command":self.command}]}})
        self.run_action()
        installed = self.config.read_bytes()
        backup_count = len(list(self.backups.iterdir()))
        self.assertFalse(self.run_action()["changed"])
        self.assertEqual(self.config.read_bytes(), installed)
        self.assertEqual(len(list(self.backups.iterdir())), backup_count)
        self.assertEqual(json.loads(installed)["hooks"]["beforeShellExecution"], [])

    def test_remove_only_matches_exact_command_and_does_not_require_script(self):
        self.write({"version":1, "hooks":{"stop":[{"command":self.command},
                   {"command":self.command + " --different"}, {"command":"other_cursor_hook.py"}]}, "extra":True})
        self.script.unlink()
        self.run_action("remove")
        data = json.loads(self.config.read_text())
        self.assertEqual(data["hooks"]["stop"], [{"command":self.command+" --different"}, {"command":"other_cursor_hook.py"}])
        self.assertTrue(data["extra"])
        self.assertFalse(self.run_action("remove")["changed"])

    def test_dry_run_never_creates_config_or_backup_directories(self):
        self.assertTrue(self.run_action("dry-run")["changed"])
        self.assertTrue(self.run_action(dry_run=True)["dry_run"])
        self.assertFalse(self.config.parent.exists())
        self.assertFalse(self.backups.exists())
        self.assertFalse(self.run_action("remove")["changed"])
        self.run_action()
        original = self.config.read_bytes()
        self.assertTrue(self.run_action("remove", dry_run=True)["changed"])
        self.assertEqual(self.config.read_bytes(), original)
        self.assertFalse(self.backups.exists())

    def test_invalid_config_or_missing_executable_is_never_overwritten(self):
        self.config.parent.mkdir()
        for data in (b"private invalid JSON", b"[]", b'{"version":1,"hooks":[]}',
                     b'{"version":1,"hooks":{"stop":["bad"]}}', b'{"version":2,"hooks":{}}'):
            self.config.write_bytes(data)
            with self.assertRaises(configure.ConfigurationError):
                self.run_action()
            self.assertEqual(self.config.read_bytes(), data)
            self.assertFalse(self.backups.exists())
        self.config.unlink()
        self.script.chmod(0o600)
        with self.assertRaises(configure.ConfigurationError):
            self.run_action()
        self.assertFalse(self.config.exists())

    def test_failed_atomic_replace_preserves_original_and_private_backup(self):
        original = self.write({"version":1,"hooks":{},"extra":"preserved"})
        replace = os.replace
        def fail_config_only(source, target):
            if Path(target) == self.config:
                raise OSError("failure")
            return replace(source, target)
        with patch.object(configure.os, "replace", side_effect=fail_config_only):
            with self.assertRaises(OSError):
                self.run_action()
        self.assertEqual(self.config.read_bytes(), original)
        self.assertEqual(next(self.backups.iterdir()).read_bytes(), original)
        self.assertFalse(list(self.config.parent.glob(".agent-screen-hooks-*")))

    def test_migrates_legacy_workspace_command_to_self_contained_user_helper(self):
        legacy = configure.hook_command(self.script)
        self.write({"version":1,"hooks":{"stop":[{"command":legacy,"timeout":10,"failClosed":False}]}})
        self.run_action(timeout=10)
        data = json.loads(self.config.read_text())
        self.assertEqual(data["hooks"]["stop"], [{"command":self.command,"timeout":10,"failClosed":False}])
        self.assertNotIn(legacy, json.dumps(data))
        self.assertTrue(self.deployed.exists())
        self.script.write_text("#!/usr/bin/python3\n# updated\n")
        result = self.run_action(timeout=10)
        self.assertFalse(result["changed"])
        self.assertTrue(result["helper_changed"])
        self.assertEqual(self.deployed.read_bytes(), self.script.read_bytes())

    def test_cli_dry_run_only_outputs_summary_and_malformed_config_error_is_safe(self):
        tool = str(Path(configure.__file__))
        command = ["/usr/bin/python3", tool, "dry-run", "--config", str(self.config),
                   "--backup-dir", str(self.backups), "--script", str(self.script)]
        result = subprocess.run(command, capture_output=True, text=True, timeout=3)
        self.assertEqual(result.returncode, 0)
        self.assertTrue(json.loads(result.stdout)["dry_run"])
        self.assertFalse(self.config.exists())
        self.config.parent.mkdir()
        self.config.write_text("private invalid content")
        result = subprocess.run(command, capture_output=True, text=True, timeout=3)
        self.assertEqual(result.returncode, 1)
        self.assertFalse(json.loads(result.stdout)["ok"])
        self.assertNotIn("private", result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
