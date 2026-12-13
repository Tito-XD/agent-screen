import importlib.util
import json
from pathlib import Path
import shlex
import stat
import tempfile
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("approval_installer", Path(__file__).with_name("install-approval-hook.py"))
installer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(installer)


class ApprovalHookInstallerTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.directory = Path(self.temp.name)
        self.root = self.directory / "Agent Screen"
        self.root.mkdir()
        self.binary = self.root / "agent-screen"
        self.binary.write_text("#!/bin/sh\nexit 99\n")
        self.binary.chmod(0o700)
        self.settings = self.directory / "claude" / "settings.json"
        self.command = installer.hook_command(self.root)
        self.legacy_command = installer.legacy_hook_command(self.root)

    def tearDown(self):
        self.temp.cleanup()

    def run_action(self, action):
        return installer.configure(action, self.settings, self.root)

    def write(self, value):
        self.settings.parent.mkdir(exist_ok=True)
        self.settings.write_text(json.dumps(value))
        return self.settings.read_bytes()

    def test_preserves_existing_async_hook_and_other_settings_and_backs_up_exact_bytes(self):
        observer = {"matcher": "", "hooks": [{"type": "command", "command": "/opt/example/observe-permissions", "async": True, "timeout": 2}]}
        value = {"permissions": {"deny": ["Bash(secret)"]}, "hooks": {
            "PermissionRequest": [observer], "Stop": [{"hooks": [{"type": "command", "command": "other"}]}]}}
        original = self.write(value)
        result = self.run_action("install")
        updated = json.loads(self.settings.read_text())
        self.assertEqual(updated["hooks"]["PermissionRequest"][0], observer)
        self.assertEqual(updated["hooks"]["Stop"], value["hooks"]["Stop"])
        self.assertEqual(updated["permissions"], value["permissions"])
        added = updated["hooks"]["PermissionRequest"][1]
        self.assertEqual(added, {"matcher": "", "hooks": [{"type": "command", "command": self.command, "timeout": 120}]})
        self.assertEqual(shlex.split(self.command), [str(self.binary), "approval-hook", "--root", str(self.root)])
        self.assertEqual(Path(result["backup"]).read_bytes(), original)
        self.assertEqual(stat.S_IMODE(Path(result["backup"]).stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(self.settings.stat().st_mode), 0o600)
        self.assertNotIn("secret", json.dumps(result))

    def test_repeated_install_and_remove_are_noops(self):
        self.run_action("install")
        original = self.settings.read_bytes()
        self.assertFalse(self.run_action("install")["changed"])
        self.assertEqual(self.settings.read_bytes(), original)
        self.assertEqual(self.run_action("check"), {"ok": True, "registered": True})
        self.run_action("remove")
        removed = self.settings.read_bytes()
        self.assertFalse(self.run_action("remove")["changed"])
        self.assertEqual(self.settings.read_bytes(), removed)
        self.assertEqual(self.run_action("check"), {"ok": True, "registered": False})

    def test_remove_only_own_exact_command_from_mixed_entries(self):
        other = {"type": "command", "command": self.command + " --different", "timeout": 9}
        own = {"type": "command", "command": self.command}
        self.write({"hooks": {"PermissionRequest": [
            {"matcher": "Bash", "custom": True, "hooks": [own, other]},
            {"matcher": "", "hooks": [own, own]}]}})
        self.binary.unlink()
        self.run_action("remove")
        self.assertEqual(json.loads(self.settings.read_text())["hooks"]["PermissionRequest"], [
            {"matcher": "Bash", "custom": True, "hooks": [other]}])

    def test_install_normalizes_duplicate_own_entries_without_touching_other_hook(self):
        own = {"type": "command", "command": self.command, "async": True}
        other = {"type": "prompt", "prompt": "existing policy"}
        self.write({"hooks": {"PermissionRequest": [
            {"matcher": "", "hooks": [own, other, own]}, {"matcher": "Bash", "hooks": [own]}]}})
        self.assertFalse(self.run_action("check")["registered"])
        self.run_action("install")
        entries = json.loads(self.settings.read_text())["hooks"]["PermissionRequest"]
        self.assertEqual(entries[0], {"matcher": "", "hooks": [other]})
        self.assertEqual(sum(h.get("command") == self.command for e in entries for h in e["hooks"]), 1)
        self.assertFalse(self.run_action("install")["changed"])

    def test_install_migrates_exact_legacy_command_and_preserves_similar_commands(self):
        old = {"type": "command", "command": self.legacy_command, "timeout": 120}
        current = {"type": "command", "command": self.command, "timeout": 120}
        other = {"type": "command", "command": self.legacy_command + " --different", "async": True}
        other_root = {"type": "command", "command": installer.legacy_hook_command(self.directory / "Other Root")}
        original = self.write({"hooks": {"PermissionRequest": [
            {"matcher": "", "hooks": [old, other, other_root]}, {"matcher": "Bash", "hooks": [old, current]}]}})
        self.assertFalse(self.run_action("check")["registered"])
        result = self.run_action("install")
        entries = json.loads(self.settings.read_text())["hooks"]["PermissionRequest"]
        self.assertEqual(entries, [
            {"matcher": "", "hooks": [other, other_root]}, {"matcher": "", "hooks": [current]}])
        self.assertEqual(Path(result["backup"]).read_bytes(), original)
        self.assertFalse(self.run_action("install")["changed"])

    def test_remove_cleans_exact_new_and_legacy_commands_without_either_binary(self):
        old = {"type": "command", "command": self.legacy_command, "timeout": 120}
        current = {"type": "command", "command": self.command, "timeout": 120}
        other = {"type": "command", "command": self.legacy_command + " --different"}
        self.write({"hooks": {"PermissionRequest": [{"matcher": "", "hooks": [old, current, other]}]}})
        self.binary.unlink()
        self.run_action("remove")
        self.assertEqual(json.loads(self.settings.read_text())["hooks"]["PermissionRequest"], [
            {"matcher": "", "hooks": [other]}])
        self.assertFalse(self.run_action("remove")["changed"])

    def test_check_and_remove_missing_settings_do_not_create_files(self):
        self.assertEqual(self.run_action("check"), {"ok": True, "registered": False})
        self.assertFalse(self.run_action("remove")["changed"])
        self.assertFalse(self.settings.parent.exists())

    def test_invalid_settings_or_missing_executable_are_not_overwritten(self):
        self.settings.parent.mkdir()
        for original in (b"invalid private text", b"[]", b'{"hooks":[]}', b'{"hooks":{"PermissionRequest":[{"hooks":null}]}}'):
            self.settings.write_bytes(original)
            with self.assertRaises(installer.ConfigurationError):
                self.run_action("install")
            self.assertEqual(self.settings.read_bytes(), original)
        self.settings.unlink()
        self.binary.unlink()
        with self.assertRaises(installer.ConfigurationError):
            self.run_action("install")
        self.assertFalse(self.settings.exists())

    def test_concurrent_edit_is_preserved(self):
        self.write({"existing": True})
        original_reader = installer.read_settings
        calls = 0
        def changed_settings(path):
            nonlocal calls
            calls += 1
            if calls == 2:
                self.settings.write_text('{"concurrent":true}')
            return original_reader(path)
        with patch.object(installer, "read_settings", side_effect=changed_settings):
            with self.assertRaises(installer.ConfigurationError):
                self.run_action("install")
        self.assertEqual(json.loads(self.settings.read_text()), {"concurrent": True})
        self.assertFalse(list(self.settings.parent.glob(".agent-screen-approval-*")))

    def test_symlinked_settings_are_not_followed(self):
        target = self.directory / "target.json"
        target.write_text("{}")
        self.settings.parent.mkdir()
        self.settings.symlink_to(target)
        with self.assertRaises(installer.ConfigurationError):
            self.run_action("install")
        self.assertEqual(target.read_text(), "{}")


if __name__ == "__main__":
    unittest.main()
