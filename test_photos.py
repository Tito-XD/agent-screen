import hashlib
import json
import re
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from urllib.parse import parse_qs, unquote, urlsplit

from device import FILENAME
from photos import PhotoArchive, _files


class FakeDevice:
    def __init__(self, root, images):
        self.base = "http://192.168.31.151"
        self.backup_path = root / "device-192.168.31.151.json"
        self.images = dict(images)
        self.deleted = []
        self.reads = []
        self.fail_delete = None
        self.delete_then_fail = None
        self.read_error_names = set()

    def listing(self):
        if not self.images:
            return "空"
        return "<table id='list'>" + "".join("<a href='/image//{}'>{}</a>".format(n, n) for n in self.images) + "</table>"

    def get(self, path):
        if path.startswith("/filelist?"):
            return self.listing().encode()
        if path.startswith("/delete?"):
            original = parse_qs(urlsplit(path).query)["file"][0]
            name = original.rsplit("/", 1)[-1]
            self.deleted.append(original)
            if name == self.fail_delete:
                raise RuntimeError("delete failed")
            self.images.pop(name, None)
            if name == self.delete_then_fail:
                raise RuntimeError("response lost")
            return b"OK"
        self.reads.append(path)
        name = unquote(path).rsplit("/", 1)[-1]
        if name in self.read_error_names:
            raise RuntimeError("read-back timed out")
        return self.images[name]


class PhotoArchiveTests(unittest.TestCase):
    def test_stock_empty_album_response_is_not_a_malformed_page(self):
        self.assertEqual(_files("空"), {})
        for invalid in ("", "404", "<html>Error</html>"):
            with self.assertRaises(RuntimeError):
                _files(invalid)

    def test_takeover_without_prior_status_image_then_restore(self):
        self.archive.takeover()
        self.assertEqual(self.device.listing(), "空")
        self.assertTrue(self.archive.is_active())
        self.archive.restore()
        self.assertEqual(self.device.images, self.originals)

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.originals = {"a.jpg": b"original one", "van gogh.jpg": b"original two"}
        self.device = FakeDevice(self.root, self.originals)
        self.device.backup_path.write_text(json.dumps({"device": self.device.base, "original_filelist": self.device.listing()}))
        directory = self.root / "original-photos"
        directory.mkdir()
        manifest = []
        for name, data in self.originals.items():
            (directory / name).write_bytes(data)
            manifest.append({"name": name, "path": "/image//" + name, "bytes": len(data),
                             "sha256": hashlib.sha256(data).hexdigest()})
        (directory / "manifest.json").write_text(json.dumps(manifest))
        self.archive = PhotoArchive(self.device, self.root)
        self.uploads = []
        self.corrupt_upload = False
        self.uploader = patch("photos.curl", side_effect=self.upload).start()
        self.addCleanup(patch.stopall)

    def upload(self, url, *args):
        self.assertEqual(url, self.device.base + "/doUpload?dir=/image/")
        match = re.fullmatch(r'file=@"([^"]+)";filename="([^"]+)";type=[^;]+', args[1])
        self.assertIsNotNone(match)
        path, name = match.groups()
        self.uploads.append(name)
        data = Path(path).read_bytes()
        self.device.images[name] = data[:5] if self.corrupt_upload else data
        return b"OK"

    def test_takeover_and_verified_restore_are_idempotent(self):
        self.device.images[FILENAME] = b"status"
        self.archive.takeover()
        self.assertTrue(self.archive.is_active())
        self.assertEqual(set(self.device.images), {FILENAME})
        self.archive.takeover()
        self.assertEqual(len(self.device.deleted), 2)
        self.archive.restore()
        self.assertFalse(self.archive.is_active())
        self.assertEqual({k:v for k,v in self.device.images.items() if k != FILENAME}, self.originals)
        self.assertIn("/image//van%20gogh.jpg", self.device.reads)
        self.archive.restore()
        self.assertEqual(len(self.uploads), 2)
        self.assertTrue((self.root / "original-photos/a.jpg").exists())

    def test_sha_mismatch_prevents_any_deletion(self):
        self.device.images["van gogh.jpg"] = b"changed remotely"
        with self.assertRaises(RuntimeError):
            self.archive.takeover()
        self.assertEqual(self.device.deleted, [])

    def test_local_corruption_or_wrong_device_prevents_any_request(self):
        (self.root / "original-photos/a.jpg").write_bytes(b"wrong")
        with self.assertRaises(RuntimeError):
            self.archive.takeover()
        self.assertEqual(self.device.reads, [])
        self.assertEqual(self.device.deleted, [])
        (self.root / "original-photos/a.jpg").write_bytes(self.originals["a.jpg"])
        self.device.base = "http://192.168.31.152"
        with self.assertRaises(RuntimeError):
            self.archive.takeover()
        self.assertEqual(self.device.deleted, [])

    def test_unapproved_photo_refuses_takeover_without_reading_it(self):
        self.device.images["private.jpg"] = b"unapproved"
        with self.assertRaises(RuntimeError):
            self.archive.takeover()
        self.assertEqual(self.device.deleted, [])
        self.assertEqual(self.device.reads, [])

    def test_partial_delete_failure_rolls_back_only_attempted_photos(self):
        self.device.fail_delete = "van gogh.jpg"
        with self.assertRaisesRegex(RuntimeError, "were restored"):
            self.archive.takeover()
        self.assertEqual(self.device.images, self.originals)
        self.assertEqual(self.uploads, ["a.jpg"])
        self.assertFalse(self.archive.is_active())

    def test_lost_delete_response_is_recovered_from_pending_intent(self):
        self.device.delete_then_fail = "a.jpg"
        with self.assertRaisesRegex(RuntimeError, "were restored"):
            self.archive.takeover()
        self.assertEqual(self.device.images, self.originals)
        self.assertEqual(self.uploads, ["a.jpg"])

    def test_restore_readback_failure_keeps_recoverable_journal(self):
        self.archive.takeover()
        self.corrupt_upload = True
        with self.assertRaisesRegex(RuntimeError, "read-back failed"):
            self.archive.restore()
        journal = json.loads(self.archive.journal_path.read_text())
        self.assertEqual(journal["phase"], "restore_failed")
        self.assertTrue(all(v["state"] == "restore_pending" for v in journal["files"].values()))

    def test_truncated_upload_is_safely_retried_after_restart(self):
        self.archive.takeover()
        self.corrupt_upload = True
        with self.assertRaisesRegex(RuntimeError, "read-back failed"):
            self.archive.restore()
        journal = json.loads(self.archive.journal_path.read_text())
        for name, data in self.originals.items():
            self.assertEqual(journal["files"]["/image//" + name]["candidate"], {
                "bytes": 5, "sha256": hashlib.sha256(data[:5]).hexdigest(),
            })
        self.corrupt_upload = False
        resumed = PhotoArchive(self.device, self.root)
        resumed.restore()
        self.assertEqual(self.device.images, self.originals)
        self.assertEqual(len(self.uploads), 4)
        journal = json.loads(resumed.journal_path.read_text())
        self.assertEqual(journal["phase"], "restored")
        self.assertTrue(all(v == {"state": "restored"} for v in journal["files"].values()))

    def test_user_change_after_truncated_upload_is_not_overwritten(self):
        self.archive.takeover()
        self.corrupt_upload = True
        with self.assertRaises(RuntimeError):
            self.archive.restore()
        self.device.images["a.jpg"] = b"new user photo"
        self.corrupt_upload = False
        with self.assertRaisesRegex(RuntimeError, "will not overwrite"):
            self.archive.restore()
        self.assertEqual(self.device.images["a.jpg"], b"new user photo")
        self.assertEqual(self.uploads.count("a.jpg"), 1)
        self.assertEqual(self.device.images["van gogh.jpg"], self.originals["van gogh.jpg"])

    def test_unreadable_upload_never_gains_ownership_of_existing_bytes(self):
        self.archive.takeover()
        self.corrupt_upload = True
        self.device.read_error_names = set(self.originals)
        with self.assertRaisesRegex(RuntimeError, "manual verification required"):
            self.archive.restore()
        journal = json.loads(self.archive.journal_path.read_text())
        self.assertTrue(all("candidate" not in v for v in journal["files"].values()))
        self.device.read_error_names.clear()
        self.corrupt_upload = False
        with self.assertRaisesRegex(RuntimeError, "manual verification required; will not overwrite"):
            PhotoArchive(self.device, self.root).restore()
        self.assertEqual(len(self.uploads), 2)

    def test_new_unreadable_attempt_clears_previous_candidate(self):
        self.archive.takeover()
        self.corrupt_upload = True
        with self.assertRaises(RuntimeError):
            self.archive.restore()
        original_upload = self.upload

        def unreadable_upload(url, *args):
            result = original_upload(url, *args)
            self.device.read_error_names = set(self.originals)
            return result

        self.uploader.side_effect = unreadable_upload
        with self.assertRaises(RuntimeError):
            self.archive.restore()
        journal = json.loads(self.archive.journal_path.read_text())
        self.assertNotIn("candidate", journal["files"]["/image//a.jpg"])
        self.device.read_error_names.clear()
        with self.assertRaisesRegex(RuntimeError, "manual verification required"):
            self.archive.restore()
        self.assertEqual(self.uploads.count("a.jpg"), 2)

    def test_restore_conflict_does_not_overwrite_and_restores_other_photos(self):
        self.archive.takeover()
        self.device.images["a.jpg"] = b"new user photo"
        self.device.images["extra.jpg"] = b"unapproved"
        with self.assertRaisesRegex(RuntimeError, "will not overwrite"):
            self.archive.restore()
        self.assertEqual(self.device.images["a.jpg"], b"new user photo")
        self.assertEqual(self.device.images["extra.jpg"], b"unapproved")
        self.assertEqual(self.uploads, ["van gogh.jpg"])
        self.assertNotIn("/image//extra.jpg", self.device.reads)

    def test_restore_skips_an_already_matching_original(self):
        self.archive.takeover()
        self.device.images["a.jpg"] = self.originals["a.jpg"]
        self.archive.restore()
        self.assertEqual(self.uploads, ["van gogh.jpg"])

    def test_new_instance_recovers_interrupted_operation(self):
        self.archive.takeover()
        journal = json.loads(self.archive.journal_path.read_text())
        journal["phase"] = "taking_over"
        journal["files"]["/image//a.jpg"]["state"] = "delete_pending"
        self.archive.journal_path.write_text(json.dumps(journal))
        resumed = PhotoArchive(self.device, self.root)
        with self.assertRaisesRegex(RuntimeError, "restore it before retrying"):
            resumed.takeover()
        resumed.restore()
        self.assertEqual(self.device.images, self.originals)


if __name__ == "__main__":
    unittest.main()
