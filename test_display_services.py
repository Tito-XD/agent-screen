"""Lifecycle tests in a temporary home, with a simulated launchd and no LAN."""
import fcntl
import json
import os
from pathlib import Path
import plistlib
import signal
import subprocess
import tempfile
import time
import unittest
from unittest.mock import patch

import display_services as services


class DisplayServiceTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name) / "Agent Screen"
        self.root.mkdir()
        self.runtime = self.root / "runtime"
        self.runtime.mkdir()
        (self.runtime / "times-gate").mkdir()
        (self.runtime / "times-gate/config.json").write_text('{"ip":"192.0.2.9","local_token":123456}')
        for script in ("screen.py", "times_gate.py"):
            (self.root / script).touch()
        self.python = self.root / "python3"
        self.python.touch()
        for name, value in {"ROOT": self.root, "WORKER_ROOT": self.root, "RUNTIME": self.runtime,
                            "SERVICE_RUNTIME": self.runtime / "services",
                            "LAUNCH_AGENTS": Path(temporary.name) / "Library/LaunchAgents",
                            "LOG_DIRECTORY": Path(temporary.name) / "Library/Logs/Agent Screen",
                            "WORKING_DIRECTORY": Path(temporary.name),
                            "PYTHON": str(self.python)}.items():
            patched = patch.object(services, name, value)
            patched.start()
            self.addCleanup(patched.stop)
        self.jobs, self.processes, self.events = {}, {}, []
        self.sequence = 4000
        patched = patch.object(services.subprocess, "run", side_effect=self.run_command)
        self.run = patched.start()
        self.addCleanup(patched.stop)
        patched = patch.object(services.os, "kill", side_effect=self.kill)
        self.kill_mock = patched.start()
        self.addCleanup(patched.stop)

    def spawn(self, device_id, detached=False):
        self.sequence += 1
        pid = self.sequence
        command = services.definition(device_id)["ProgramArguments"]
        self.processes[pid] = " ".join(command)
        runtime = services._runtime(device_id)
        (runtime / "bridge.pid").write_text(str(pid))
        (runtime / "status.json").write_text(json.dumps({
            "pid": pid, "checked_at": time.time(), "running": True,
            "delivered": False, "acknowledged": False}))
        if not detached:
            self.jobs[services._target(device_id)] = {"pid": pid, "device_id": device_id}
        return pid

    def kill(self, pid, sig):
        self.events.append(("signal", pid, sig))
        self.processes.pop(pid, None)

    def run_command(self, command, **kwargs):
        if command[0] == "/bin/ps":
            pid = int(command[2])
            return subprocess.CompletedProcess(command, 0 if pid in self.processes else 1,
                                               self.processes.get(pid, ""), "")
        if command[0] == "/bin/launchctl":
            action, target = command[1:3]
            self.events.append((action, target))
            if action == "print":
                job = self.jobs.get(target)
                return subprocess.CompletedProcess(command, 0 if job else 113,
                    "state = running\n pid = {}\n path = {}\n".format(job["pid"], job.get("path", "")) if job else "",
                    "" if job else "Could not find service")
            if action == "bootstrap":
                payload = plistlib.loads(Path(command[3]).read_bytes())
                device_id = next(key for key, value in services.DEVICES.items() if value["label"] == payload["Label"])
                self.spawn(device_id)
                self.jobs[services._target(device_id)]["path"] = command[3]
            elif action == "bootout":
                job = self.jobs.pop(target, None)
                if job:
                    self.processes.pop(job["pid"], None)
            elif action not in ("enable", "kickstart"):
                raise AssertionError(command)
            return subprocess.CompletedProcess(command, 0, "", "")
        if command == [str(self.python), str(self.root / "screen.py"), "restore"]:
            self.events.append(("restore", "smalltv"))
            return subprocess.CompletedProcess(command, 0, "{}", "")
        raise AssertionError(command)

    def test_plists_run_foreground_workers_and_do_not_copy_secrets(self):
        for key in services.DEVICES:
            value = services.definition(key)
            self.assertEqual(value["ProgramArguments"][2], "run")
            self.assertTrue(value["KeepAlive"])
            self.assertTrue(value["RunAtLoad"])
            self.assertEqual(value["ThrottleInterval"], 10)
            self.assertEqual(value["ExitTimeOut"], 60)
            self.assertIn(services.APP_IDENTIFIER, value["AssociatedBundleIdentifiers"])
            self.assertEqual(value["WorkingDirectory"], str(services.WORKING_DIRECTORY))
            self.assertEqual(value["StandardOutPath"], str(services.LOG_DIRECTORY / (key + ".log")))
            self.assertNotIn("123456", plistlib.dumps(value).decode())
        self.assertIn("--exclusive-album", services.definition("smalltv")["ProgramArguments"])

    def test_autostart_toggle_does_not_start_or_stop_current_session(self):
        row = services.set_autostart("times-gate", True)
        self.assertTrue(row["autostart"])
        self.assertFalse(row["running"])
        self.assertFalse(any(event[0] == "bootstrap" for event in self.events))
        first = services.start("times-gate")
        self.assertTrue(first["running"])
        self.assertFalse(first["acknowledged"])
        later = services.set_autostart("times-gate", False)
        self.assertEqual(later["pid"], first["pid"])
        self.assertTrue(later["auto_restart"])
        self.assertFalse(later["autostart"])
        self.assertFalse(any(event[0] == "bootout" for event in self.events))

    def test_stop_unloads_keepalive_but_keeps_next_login_preference(self):
        services.set_autostart("times-gate", True)
        started = services.start("times-gate")
        stopped = services.stop("times-gate")
        self.assertFalse(stopped["loaded"])
        self.assertFalse(stopped["running"])
        self.assertFalse(stopped["auto_restart"])
        self.assertTrue(stopped["autostart"])
        self.assertNotIn(started["pid"], self.processes)
        self.assertFalse(services._preference("times-gate")["enabled"])
        self.assertTrue(plistlib.loads(services._login_path("times-gate").read_bytes())["RunAtLoad"])

    def test_repeated_start_never_duplicates_or_interrupts_worker(self):
        first = services.start("times-gate")
        second = services.start("times-gate")
        self.assertEqual(first["pid"], second["pid"])
        self.assertEqual(sum(event[0] == "bootstrap" for event in self.events), 1)
        self.assertFalse(any(event[0] in ("bootout", "signal") for event in self.events))

    def test_detached_smalltv_is_stopped_and_album_recovered_before_takeover(self):
        predecessor = self.spawn("smalltv", detached=True)
        row = services.start("smalltv")
        self.assertNotEqual(row["pid"], predecessor)
        self.kill_mock.assert_called_once_with(predecessor, signal.SIGTERM)
        events = [event[0] for event in self.events]
        self.assertLess(events.index("signal"), events.index("restore"))
        self.assertLess(events.index("restore"), events.index("bootstrap"))
        services.stop("smalltv")
        self.assertEqual(sum(event[0] == "restore" for event in self.events), 2)

    def test_stale_pid_of_another_program_is_never_signalled(self):
        self.processes[55] = "/usr/bin/python3 /tmp/unrelated.py run"
        (self.runtime / "times-gate/bridge.pid").write_text("55")
        row = services.start("times-gate")
        self.assertNotEqual(row["pid"], 55)
        self.assertIn(55, self.processes)
        self.kill_mock.assert_not_called()

    def test_acknowledgement_requires_current_pid_and_recent_timestamp(self):
        row = services.start("times-gate")
        path = self.runtime / "times-gate/status.json"
        for pid, stamp, expected in ((row["pid"] - 1, time.time(), False),
                                     (row["pid"], time.time() - 36, False),
                                     (row["pid"], time.time() + 60, False),
                                     (row["pid"], time.time(), True)):
            path.write_text(json.dumps({"pid": pid, "checked_at": stamp, "acknowledged": True}))
            self.assertEqual(services.status("times-gate")["acknowledged"], expected)
        self.processes.pop(row["pid"])
        crashed = services.status("times-gate")
        self.assertFalse(crashed["acknowledged"])
        self.assertEqual(crashed["status"], "restarting")
        self.assertTrue(crashed["auto_restart"])

    def test_status_is_readonly_and_hides_configuration_token(self):
        before = sorted(self.root.rglob("*"))
        value = services.status()
        self.assertEqual(before, sorted(self.root.rglob("*")))
        self.assertNotIn("123456", json.dumps(value))
        self.assertTrue(all(command.args[0][0] in ("/bin/launchctl", "/bin/ps")
                            for command in self.run.call_args_list))

    def test_preview_options_apply_after_restart_but_login_uses_automatic_mode(self):
        services.set_autostart("times-gate", True)
        first = services.start("times-gate")
        preview = services.start("times-gate", ["--clock", "--layout", "ribbon"])
        self.assertNotEqual(first["pid"], preview["pid"])
        runtime_args = plistlib.loads(services._definition_path("times-gate").read_bytes())["ProgramArguments"]
        login_args = plistlib.loads(services._login_path("times-gate").read_bytes())["ProgramArguments"]
        self.assertIn("--clock", runtime_args)
        self.assertNotIn("--clock", login_args)
        normal = services.start("times-gate")
        self.assertNotEqual(preview["pid"], normal["pid"])

    def test_invalid_device_and_options_fail_before_mutations(self):
        for action in (lambda: services.start("wrong"),
                       lambda: services.start("times-gate", ["--ip", "other-host"]),
                       lambda: services.start("smalltv", ["--clock"]),
                       lambda: services.set_autostart("times-gate", "true")):
            with self.assertRaises(ValueError):
                action()
        self.run.assert_not_called()
        self.assertFalse(services.SERVICE_RUNTIME.exists())

    def test_login_loaded_job_uses_normal_options_even_after_a_previous_preview(self):
        services.set_autostart("times-gate", True)
        preview = services.start("times-gate", ["--clock"])
        job = self.jobs[services._target("times-gate")]
        job["path"] = str(services._login_path("times-gate"))
        # Simulate the next login loading the ordinary, non-preview definition.
        normal = services.start("times-gate")
        self.assertEqual(normal["pid"], preview["pid"])
        next_preview = services.start("times-gate", ["--clock"])
        self.assertNotEqual(next_preview["pid"], normal["pid"])

    def test_all_devices_are_attempted_before_raising_combined_failure(self):
        for action_name, all_name in (("start", "start_all"), ("stop", "stop_all")):
            seen = []
            def action(device_id):
                seen.append(device_id)
                if device_id == "smalltv":
                    raise services.ServiceError("测试异常")
            with patch.object(services, action_name, side_effect=action):
                with self.assertRaisesRegex(services.ServiceError, "小方屏"):
                    getattr(services, all_name)()
            self.assertEqual(seen, ["smalltv", "times-gate"])

    def test_configuration_permissions_are_private_and_login_plist_not_writable_by_others(self):
        services.set_autostart("times-gate", True)
        self.assertEqual(services._login_path("times-gate").stat().st_mode & 0o777, 0o644)
        self.assertEqual(services._definition_path("times-gate").stat().st_mode & 0o777, 0o600)
        self.assertEqual((services.SERVICE_RUNTIME / "settings.json").stat().st_mode & 0o777, 0o600)

    def test_worker_lock_must_be_released_even_when_pid_is_missing(self):
        with (self.runtime / "times-gate/bridge.lock").open("a") as stream:
            fcntl.flock(stream, fcntl.LOCK_EX)
            with self.assertRaisesRegex(services.ServiceError, "仍被其他进程占用"):
                services._wait_stopped("times-gate", None, timeout=0)
        services._wait_stopped("times-gate", None, timeout=0)

    def test_failed_takeover_never_bootstraps_a_duplicate(self):
        with patch.object(services, "_wait_stopped", side_effect=services.ServiceError("仍被占用")):
            with self.assertRaisesRegex(services.ServiceError, "仍被占用"):
                services.start("times-gate")
        self.assertFalse(any(event[0] == "bootstrap" for event in self.events))

    def test_rewritten_plist_does_not_hide_old_loaded_definition(self):
        first = services.start("times-gate")
        old = services.LOG_DIRECTORY
        with patch.object(services, "LOG_DIRECTORY", old / "new"):
            # This writes the new definition before start inspects launchd.
            updated = services.set_autostart("times-gate", True)
            self.assertNotEqual(updated["pid"], first["pid"])
            payload = plistlib.loads(services._definition_path("times-gate").read_bytes())
            self.assertEqual(payload["StandardOutPath"], str(old / "new/times-gate.log"))
            self.assertTrue((old / "new").is_dir())

    def test_loaded_values_override_a_matching_saved_digest(self):
        services.start("times-gate")
        job = {"loaded": True, "WorkingDirectory": str(self.root)}
        self.assertFalse(services._job_matches("times-gate", job, [], services._preference("times-gate")))

    def test_installation_metadata_selects_absolute_worker_root_only(self):
        services.SERVICE_RUNTIME.mkdir()
        path = services.SERVICE_RUNTIME / "installation.json"
        destination = self.root.parent / "Library/Application Support/Agent Screen"
        path.write_text(json.dumps({"backend_root": str(destination)}))
        self.assertEqual(services._resolve_worker_root(), destination)
        for invalid in (None, "../relative", 42):
            path.write_text(json.dumps({"backend_root": invalid}))
            self.assertEqual(services._resolve_worker_root(), self.root)

    def test_installed_worker_paths_are_used_for_process_identity_and_previews(self):
        destination = self.root.parent / "Library/Application Support/Agent Screen"
        destination.mkdir(parents=True)
        (destination / "times_gate.py").touch()
        with patch.object(services, "WORKER_ROOT", destination):
            row = services.start("times-gate")
            self.assertTrue(row["running"])
            self.assertEqual(services.definition("times-gate")["ProgramArguments"][1], str(destination / "times_gate.py"))
            self.assertTrue(row["preview"].startswith(str(destination)))
            self.processes[row["pid"]] = str(self.python) + " " + str(self.root / "times_gate.py") + " run"
            self.assertFalse(services._process_matches("times-gate", row["pid"]))


if __name__ == "__main__":
    unittest.main()
