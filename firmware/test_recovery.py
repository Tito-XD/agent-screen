"""Run real LittleFS against a RAM flash fixture using production refusal callbacks."""
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent
LFS = Path("/private/tmp/agent-screen-recovery-platformio/packages/framework-arduinoespressif8266/libraries/LittleFS/lib/littlefs")
JSON = Path("/private/tmp/agent-screen-recovery-libdeps/ultra_recovery/ArduinoJson/src")

with tempfile.TemporaryDirectory(prefix="agent-screen-recovery-test-") as temp:
    work = Path(temp)
    objects = []
    for name in ("lfs.c", "lfs_util.c"):
        obj = work / (name + ".o")
        subprocess.run(["cc", "-std=c99", "-DLFS_NO_DEBUG", "-DLFS_NO_WARN", "-DLFS_NO_ERROR", "-I", str(LFS), "-c", str(LFS / name), "-o", str(obj)], check=True)
        objects.append(str(obj))
    binary = work / "test"
    subprocess.run(["c++", "-std=c++11", "-Wall", "-Wextra", "-I", str(ROOT), "-I", str(LFS), "-I", str(JSON), str(ROOT / "test_recovery.cpp"), *objects, "-o", str(binary)], check=True)
    subprocess.run([str(binary)], check=True)
