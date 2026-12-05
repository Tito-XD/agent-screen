"""GeekMagic stock photo API. Upload our one image; preserve firmware/photos."""
import hashlib
import fcntl
import json
import subprocess
import time
from pathlib import Path
from urllib.parse import urlencode

FILENAME = "tito_glance.gif"


def curl(url, *args):
    # This old single-threaded HTTP server struggles with concurrent transfers.
    runtime = Path(__file__).resolve().parent / "runtime"
    runtime.mkdir(exist_ok=True)
    with (runtime / "device-http.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        result = subprocess.run(
            ["/usr/bin/curl", "--silent", "--show-error", "--fail", "--noproxy", "*",
             "--compressed", "--connect-timeout", "3", "--max-time", "12", *args, url],
            capture_output=True, check=True,
        )
    return result.stdout


class Device:
    def __init__(self, ip, runtime):
        import ipaddress
        address = ipaddress.ip_address(ip)
        if address.version != 4 or not address.is_private:
            raise ValueError("Use the display's private IPv4 address")
        self.base = "http://" + str(address)
        self.backup_path = Path(runtime) / ("device-" + str(address) + ".json")

    def get(self, path):
        for attempt in range(3):
            try:
                return curl(self.base + path)
            except subprocess.CalledProcessError as exc:
                # Stock firmware can close a photo download early (curl 18).
                # Retry only reads, never configuration changes or deletions.
                if (not path.startswith("/image/") or exc.returncode not in (18, 28, 52, 56)
                        or attempt == 2):
                    raise
                time.sleep(1)

    def state(self):
        state = json.loads(self.get("/app.json"))
        if not isinstance(state.get("theme"), (int, str)):
            raise RuntimeError("Unrecognized stock firmware: no theme in app.json")
        return state

    def backup(self):
        if self.backup_path.exists():
            return json.loads(self.backup_path.read_text())
        state = self.state()
        files = self.get("/filelist?dir=/image/").decode("utf-8")
        if FILENAME in files:
            raise RuntimeError("Status filename already exists without a backup; refusing to replace it")
        backup = {"device": self.base, "original_theme": int(state["theme"]),
                  "original_filelist": files, "owned_image": "/image/" + FILENAME}
        self.backup_path.parent.mkdir(parents=True, exist_ok=True)
        with self.backup_path.open("x") as f:
            json.dump(backup, f, ensure_ascii=False, indent=2)
        return backup

    def set(self, **params):
        result = self.get("/set?" + urlencode(params)).strip()
        if result != b"OK":
            raise RuntimeError("Device did not acknowledge setting: " + repr(result[:80]))

    def set_brightness(self, value):
        if type(value) is not int or not 1 <= value <= 255:
            raise ValueError("Brightness must be 1–255")
        night = json.loads(self.get("/timebrt.json"))
        if str(night.get("en", 0)) not in ("0", "False", "false", ""):
            # The explicit manual brightness should also hold after 22:00.
            self.set(t1=night.get("t1", 22), t2=night.get("t2", 7),
                     b1=value, b2=value, en=0)
            confirmed = json.loads(self.get("/timebrt.json"))
            if str(confirmed.get("en", 0)) not in ("0", "False", "false", ""):
                raise RuntimeError("Device did not disable scheduled dimming")
        self.set(brt=value)
        if int(json.loads(self.get("/brt.json"))["brt"]) != value:
            raise RuntimeError("Device did not confirm brightness")

    def push(self, path, pin=True):
        self.backup()
        path = Path(path).resolve()
        if path.stat().st_size > 50000:
            raise ValueError("Status image exceeds 50 KB limit")
        curl(self.base + "/doUpload?dir=/image/", "--form",
             "file=@" + str(path) + ";filename=" + FILENAME + ";type=image/gif")
        # Read back actual bytes before switching the screen.
        uploaded = self.get("/image/" + FILENAME)
        if hashlib.sha256(uploaded).digest() != hashlib.sha256(path.read_bytes()).digest():
            raise RuntimeError("Image read-back did not match; display was not switched")
        prior_theme = int(self.state()["theme"])
        try:
            self.set(theme=3)
            if pin:
                self.set(img="/image/" + FILENAME)
        except Exception:
            self.set(theme=prior_theme)
            raise
        if int(self.state()["theme"]) != 3:
            raise RuntimeError("Photo mode was not accepted")

    def remove_status_image(self):
        backup = json.loads(self.backup_path.read_text())
        if FILENAME in backup["original_filelist"]:
            raise RuntimeError("Status image was part of the original album")
        self.get("/delete?" + urlencode({"file": "/image/" + FILENAME}))
        if FILENAME in self.get("/filelist?dir=/image/").decode("utf-8"):
            raise RuntimeError("Status image was not removed")

    def restore(self):
        backup = json.loads(self.backup_path.read_text())
        if backup["device"] != self.base:
            raise RuntimeError("Backup belongs to a different device")
        self.set(theme=int(backup["original_theme"]))
        state = self.state()
        if int(state["theme"]) != int(backup["original_theme"]):
            raise RuntimeError("Device did not confirm the restored theme")
        return state
