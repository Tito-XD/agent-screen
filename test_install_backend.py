import errno
import fcntl
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import install_backend as installer


class BackendInstallTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.base = Path(temporary.name).resolve()
        self.source = self.base / "workspace"
        self.target = self.base / "Library/Application Support/Agent Screen"
        self.source.mkdir()
        for name in ("screen.py", "times_gate.py", "control.py", "test_demo.py"):
            (self.source / name).write_text(name)
        for name in ("runtime/times-gate", "previews", "fonts", "icons", "licenses", "visuals", "firmware", "control-app"):
            (self.source / name).mkdir(parents=True, exist_ok=True)
        (self.source / "runtime/times-gate/config.json").write_text('{"local_token":456789}')
        os.chmod(self.source / "runtime/times-gate/config.json", 0o600)
        os.chmod(self.source / "runtime/times-gate", 0o700)
        (self.source / "runtime/settings.json").write_text('{"brightness":25}')
        (self.source / "previews/current.png").write_bytes(b"preview")
        (self.source / "fonts/font.otf").write_bytes(b"font")
        (self.source / "visuals/dot-matrix.json").write_text('{"font":{"width":5,"height":7}}')
        (self.source / "firmware/credentials.local.json").write_text('{"key":"private-key"}')
        (self.source / "firmware/main.cpp").write_text("not installed")

    def test_dry_run_is_readonly_and_does_not_expose_secrets(self):
        before = sorted(self.base.rglob("*"))
        review = installer.plan(self.source, self.target)
        self.assertEqual(before, sorted(self.base.rglob("*")))
        self.assertFalse(self.target.exists())
        self.assertNotIn("test_demo.py", review["python_files"])
        self.assertNotIn("456789", json.dumps(review))
        self.assertNotIn("private-key", json.dumps(review))
        self.assertTrue(review["needs_native_credentials"])
        self.assertIn("visuals", review["asset_directories"])

    def test_first_install_preserves_private_data_and_retains_source_backups(self):
        result = installer.install(self.source, self.target)
        self.assertTrue(result["installed"])
        self.assertEqual(len(result["backups"]), 2)
        self.assertTrue(all(Path(path).stat().st_mode & 0o777 == 0o700 for path in result["backups"]))
        for name in ("runtime", "previews"):
            self.assertTrue((self.source / name).is_symlink())
            self.assertEqual((self.source / name).resolve(), self.target / name)
        self.assertEqual((self.target / "runtime/times-gate/config.json").stat().st_mode & 0o777, 0o600)
        self.assertEqual((self.target / "runtime").stat().st_mode & 0o777, 0o700)
        self.assertEqual((self.target / "runtime/times-gate").stat().st_mode & 0o777, 0o700)
        self.assertEqual((self.target / "runtime/native-credentials.json").stat().st_mode & 0o777, 0o600)
        self.assertEqual((self.source / "firmware/credentials.local.json").read_text(), '{"key":"private-key"}')
        self.assertFalse((self.target / "firmware").exists())
        self.assertFalse((self.target / "control-app").exists())
        self.assertEqual((self.target / "visuals/dot-matrix.json").read_bytes(),
                         (self.source / "visuals/dot-matrix.json").read_bytes())
        self.assertFalse((self.target / "test_demo.py").exists())
        meta = json.loads((self.target / "runtime/services/installation.json").read_text())
        self.assertEqual(meta["backend_root"], str(self.target))
        self.assertEqual(meta["source_root"], str(self.source))

    def test_repeat_updates_programs_but_never_replaces_installed_data(self):
        installer.install(self.source, self.target)
        backups = sorted(self.source.glob("*.before-install-*"))
        (self.target / "runtime/settings.json").write_text('{"brightness":40}')
        (self.target / "runtime/native-credentials.json").write_text('{"key":"installed"}')
        (self.source / "control.py").write_text("updated code")
        result = installer.install(self.source, self.target)
        self.assertEqual(result["backups"], [])
        self.assertEqual(backups, sorted(self.source.glob("*.before-install-*")))
        self.assertEqual((self.target / "control.py").read_text(), "updated code")
        self.assertEqual((self.target / "runtime/settings.json").read_text(), '{"brightness":40}')
        self.assertEqual((self.target / "runtime/native-credentials.json").read_text(), '{"key":"installed"}')

    def test_existing_target_runtime_is_kept_and_old_source_data_remains_in_backup(self):
        (self.target / "runtime").mkdir(parents=True)
        (self.target / "runtime/settings.json").write_text("installed settings")
        result = installer.install(self.source, self.target)
        self.assertEqual((self.target / "runtime/settings.json").read_text(), "installed settings")
        runtime_backup = next(Path(path) for path in result["backups"] if Path(path).name.startswith("runtime."))
        self.assertEqual((runtime_backup / "settings.json").read_text(), '{"brightness":25}')

    def test_active_lock_refuses_install_without_creating_destination(self):
        with (self.source / "runtime/bridge.lock").open("a") as stream:
            fcntl.flock(stream, fcntl.LOCK_EX)
            with self.assertRaisesRegex(installer.InstallError, "先停止"):
                installer.install(self.source, self.target)
        self.assertFalse(self.target.exists())
        self.assertFalse((self.source / "runtime").is_symlink())

    def test_live_owned_pid_refuses_install_even_if_lock_was_not_held(self):
        (self.source / "runtime/bridge.pid").write_text("4321")
        output = "/usr/bin/python3 {} run --exclusive-album".format(self.source / "screen.py")
        with patch.object(installer.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, output, "")):
            with self.assertRaisesRegex(installer.InstallError, "仍在运行"):
                installer.install(self.source, self.target)
        self.assertFalse(self.target.exists())

    def test_copy_failure_leaves_source_directories_intact(self):
        with patch.object(installer, "_copy_file", side_effect=OSError(errno.EDEADLK, "placeholder unavailable")):
            with self.assertRaises(OSError):
                installer.install(self.source, self.target)
        self.assertFalse((self.source / "runtime").is_symlink())
        self.assertTrue((self.source / "runtime/times-gate/config.json").is_file())
        self.assertEqual(list(self.source.glob("*.before-install-*")), [])

    def test_second_link_failure_rolls_back_first_link_and_installed_changes(self):
        original_mode = (self.source / "runtime").stat().st_mode & 0o777
        real_link = installer._link_source
        def fail_second(origin, target, undo):
            if origin.name == "previews":
                raise OSError("simulated rename failure")
            return real_link(origin, target, undo)
        with patch.object(installer, "_link_source", side_effect=fail_second):
            with self.assertRaisesRegex(OSError, "simulated"):
                installer.install(self.source, self.target)
        self.assertFalse((self.source / "runtime").is_symlink())
        self.assertFalse((self.source / "previews").is_symlink())
        self.assertTrue((self.source / "runtime/times-gate/config.json").is_file())
        self.assertEqual((self.source / "runtime").stat().st_mode & 0o777, original_mode)
        self.assertFalse((self.target / "runtime").exists())
        self.assertFalse((self.target / "screen.py").exists())

    def test_fileprovider_retry_is_bounded(self):
        error = OSError(errno.EDEADLK, "placeholder unavailable")
        source, target = self.source / "screen.py", self.base / "copied.py"
        real_copy = installer.shutil.copyfile
        attempts = [0]
        def retry_copy(*args):
            attempts[0] += 1
            if attempts[0] < 3:
                raise error
            return real_copy(*args)
        with patch.object(installer.shutil, "copyfile", side_effect=retry_copy) as copy, \
                patch.object(installer.time, "sleep"):
            self.assertEqual(installer._copy_file(source, target), target)
            self.assertEqual(copy.call_count, 3)
        with patch.object(installer.shutil, "copyfile", side_effect=error) as copy, \
                patch.object(installer.time, "sleep"):
            with self.assertRaises(OSError):
                installer._copy_file(source, target)
            self.assertEqual(copy.call_count, 3)

    def test_cloud_metadata_copy_helpers_are_never_used(self):
        source = self.source / "runtime/settings.json"
        attr_name = "com.agent-screen.test-cloud-metadata"
        if not hasattr(os, "setxattr") or not hasattr(os, "listxattr"):
            attr_name = None
        else:
            try:
                os.setxattr(source, attr_name, b"must-not-copy")
            except OSError:
                attr_name = None
        with patch.object(installer.shutil, "copystat", side_effect=AssertionError("metadata copied")), \
                patch.object(installer.shutil, "copy2", side_effect=AssertionError("copy2 used")), \
                patch.object(installer.shutil, "copytree", side_effect=AssertionError("copytree used")):
            installer.install(self.source, self.target)
        if attr_name:
            self.assertNotIn(attr_name, os.listxattr(self.target / "runtime/settings.json"))

    def test_nested_destination_is_rejected(self):
        with self.assertRaisesRegex(installer.InstallError, "独立"):
            installer.plan(self.source, self.source / "installed")


if __name__ == "__main__":
    unittest.main()
