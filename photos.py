"""Journaled, reversible removal of explicitly backed-up stock photos.

Calling takeover() is a device write and requires the user's authorization.
Construction, is_active(), and local validation do not change the device.
"""
import hashlib
import json
import mimetypes
import os
import re
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import quote, unquote

from device import FILENAME, curl


class _Links(HTMLParser):
    def __init__(self):
        super().__init__()
        self.paths = []

    def handle_starttag(self, tag, attrs):
        if tag == "a":
            href = dict(attrs).get("href")
            if href is not None:
                self.paths.append(unquote(href))


def _files(html):
    # Observed stock Chinese firmware response after the last image is removed.
    if html.strip() == "空":
        return {}
    parser = _Links()
    parser.feed(html)
    result = {}
    for path in parser.paths:
        name = path.rsplit("/", 1)[-1]
        if not name or path not in ("/image/" + name, "/image//" + name):
            raise RuntimeError("Unexpected photo path in device file list")
        if name in result:
            raise RuntimeError("Duplicate photo name in device file list")
        result[name] = path
    # A failed request returning a different HTML page must not mean 'empty'.
    if not re.search(r"<table\b[^>]*\bid\s*=\s*['\"]list['\"]", html, re.I):
        raise RuntimeError("Unrecognized device photo list")
    return result


def _matches(data, item):
    return len(data) == item["bytes"] and hashlib.sha256(data).hexdigest() == item["sha256"]


class PhotoArchive:
    def __init__(self, device, runtime):
        self.device = device
        self.runtime = Path(runtime)
        self.directory = self.runtime / "original-photos"
        self.journal_path = self.runtime / "photo-archive-state.json"

    def _validated(self):
        backup = json.loads(Path(self.device.backup_path).read_text())
        if backup.get("device") != self.device.base:
            raise RuntimeError("Photo backup belongs to a different device")
        manifest = json.loads((self.directory / "manifest.json").read_text())
        if not isinstance(manifest, list) or not manifest:
            raise RuntimeError("Photo manifest is missing or empty")
        approved = _files(backup["original_filelist"])
        entries = []
        for item in manifest:
            if not isinstance(item, dict) or set(item) != {"path", "name", "bytes", "sha256"}:
                raise RuntimeError("Invalid photo manifest entry")
            name = item["name"]
            if (not isinstance(name, str) or not name or name in (".", "..", FILENAME)
                    or any(c in name for c in '/\\\r\n\x00')
                    or item["path"] != approved.get(name)):
                raise RuntimeError("Manifest photo is not in this device's original backup")
            if (not isinstance(item["bytes"], int) or isinstance(item["bytes"], bool)
                    or item["bytes"] <= 0 or not isinstance(item["sha256"], str)
                    or not re.fullmatch(r"[0-9a-f]{64}", item["sha256"])):
                raise RuntimeError("Invalid photo checksum metadata")
            local = self.directory / name
            if local.is_symlink() or not local.is_file() or not _matches(local.read_bytes(), item):
                raise RuntimeError("Local photo backup checksum failed: " + name)
            entries.append(dict(item))
        if len({x["name"] for x in entries}) != len(entries) or {x["name"] for x in entries} != set(approved):
            raise RuntimeError("Manifest does not cover exactly the original device photos")
        signature = hashlib.sha256(json.dumps(entries, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
        return entries, signature

    def _load_journal(self, entries, signature):
        if not self.journal_path.exists():
            return None
        journal = json.loads(self.journal_path.read_text())
        states = {"present", "delete_pending", "deleted", "restore_pending", "restored"}
        if (journal.get("version") != 1 or journal.get("device") != self.device.base
                or journal.get("manifest_sha256") != signature
                or set(journal.get("files", {})) != {x["path"] for x in entries}
                or any(not isinstance(v, dict) or v.get("state") not in states
                       for v in journal.get("files", {}).values())):
            raise RuntimeError("Photo operation journal does not match this backup")
        return journal

    def _save(self, journal):
        self.runtime.mkdir(parents=True, exist_ok=True)
        temporary = self.journal_path.with_suffix(".json.tmp")
        with temporary.open("w") as stream:
            json.dump(journal, stream, ensure_ascii=False, indent=2)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(str(temporary), str(self.journal_path))
        descriptor = os.open(str(self.runtime), os.O_RDONLY)
        try:
            os.fsync(descriptor)
        finally:
            os.close(descriptor)

    def _remote_files(self):
        return _files(self.device.get("/filelist?dir=/image/").decode("utf-8"))

    def _read(self, item):
        # Keep the stock firmware's original double slash, encoding spaces.
        return self.device.get(quote(item["path"], safe="/"))

    def is_active(self):
        """Report a completed takeover from local validated state only."""
        if not self.journal_path.exists():
            return False
        entries, signature = self._validated()
        journal = self._load_journal(entries, signature)
        return journal["phase"] == "active" and all(
            value["state"] == "deleted" for value in journal["files"].values())

    def ensure_exclusive(self):
        """Read file-list metadata; reject any image other than our status image."""
        if set(self._remote_files()) - {FILENAME}:
            raise RuntimeError("Photo album is not exclusive to the status image")
        return True

    def takeover(self):
        entries, signature = self._validated()
        previous = self._load_journal(entries, signature)
        if previous is not None:
            if previous["phase"] == "active":
                if not all(v["state"] == "deleted" for v in previous["files"].values()):
                    raise RuntimeError("Inconsistent active photo journal")
                return
            if any(v["state"] in {"delete_pending", "deleted", "restore_pending"}
                   for v in previous["files"].values()):
                raise RuntimeError("Previous photo operation is incomplete; restore it before retrying")
        remote = self._remote_files()
        approved = {item["name"] for item in entries}
        if set(remote) - approved - {FILENAME}:
            raise RuntimeError("Unapproved photos are present; refusing exclusive takeover")
        # Every original is verified before the first delete request.
        for item in entries:
            if item["name"] not in remote or not _matches(self._read(item), item):
                raise RuntimeError("Remote original photo changed or is missing: " + item["name"])
        journal = {"version": 1, "device": self.device.base, "manifest_sha256": signature,
                   "phase": "taking_over", "files": {x["path"]: {"state": "present"} for x in entries}}
        self._save(journal)
        try:
            for item in entries:
                record = journal["files"][item["path"]]
                record["state"] = "delete_pending"
                self._save(journal)
                self.device.get("/delete?file=" + quote(item["path"], safe=""))
                remaining = self._remote_files()
                if item["name"] in remaining:
                    raise RuntimeError("Device did not delete photo: " + item["name"])
                if set(remaining) - approved - {FILENAME}:
                    raise RuntimeError("An unapproved photo appeared during takeover")
                record["state"] = "deleted"
                self._save(journal)
            self.ensure_exclusive()
            journal["phase"] = "active"
            self._save(journal)
        except BaseException as exc:
            try:
                self._restore(entries, journal)
            except BaseException as recovery:
                raise RuntimeError("Photo takeover failed; recovery is incomplete: " + str(recovery)) from exc
            raise RuntimeError("Photo takeover failed; removed originals were restored") from exc

    def _restore(self, entries, journal):
        journal["phase"] = "restoring"
        self._save(journal)
        failures = []
        for item in entries:
            record = journal["files"][item["path"]]
            if record["state"] not in {"delete_pending", "deleted", "restore_pending"}:
                continue
            try:
                remote = self._remote_files()
                needs_upload = item["name"] not in remote
                if item["name"] in remote:
                    existing = self._read(item)
                    if not _matches(existing, item):
                        candidate = record.get("candidate")
                        if (record["state"] == "restore_pending"
                                and isinstance(candidate, dict)
                                and set(candidate) == {"bytes", "sha256"}
                                and _matches(existing, candidate)):
                            # A previous upload's observed bad bytes are still
                            # present. This is our own candidate, not a new photo.
                            needs_upload = True
                        elif record["state"] == "restore_pending" and candidate is None:
                            raise RuntimeError("Unverified photo exists; manual verification required; "
                                               "will not overwrite: " + item["name"])
                        else:
                            raise RuntimeError("Conflicting photo exists; will not overwrite: " + item["name"])
                if needs_upload:
                    record["state"] = "restore_pending"
                    # An interrupted new write must never inherit ownership of
                    # the previous attempt's bytes.
                    record.pop("candidate", None)
                    self._save(journal)
                    path = str((self.directory / item["name"]).resolve())
                    escape = lambda s: s.replace("\\", "\\\\").replace('"', '\\"')
                    kind = mimetypes.guess_type(item["name"])[0] or "application/octet-stream"
                    try:
                        curl(self.device.base + "/doUpload?dir=/image/", "--form",
                             'file=@"' + escape(path) + '";filename="' + escape(item["name"]) + '";type=' + kind)
                        uploaded = self._read(item)
                    except Exception as exc:
                        raise RuntimeError("Restore upload/read-back was not verified; manual verification "
                                           "required before overwriting existing bytes: " + item["name"]) from exc
                    record["candidate"] = {"bytes": len(uploaded), "sha256": hashlib.sha256(uploaded).hexdigest()}
                    self._save(journal)
                    if not _matches(uploaded, item):
                        raise RuntimeError("Restored photo read-back failed: " + item["name"])
                record.clear()
                record["state"] = "restored"
            except Exception as exc:
                record["error"] = str(exc)
                failures.append(str(exc))
            self._save(journal)
        journal["phase"] = "restore_failed" if failures else "restored"
        self._save(journal)
        if failures:
            raise RuntimeError("; ".join(failures))

    def restore(self):
        """Restore only photos this journal says we may have removed."""
        entries, signature = self._validated()
        journal = self._load_journal(entries, signature)
        if journal is None or journal["phase"] == "restored":
            return
        self._restore(entries, journal)
