"""Read macOS console idle/lock metadata; never lock or wake the computer."""
import ctypes
import math
import plistlib
import subprocess
import sys
import time

AWAY_SECONDS = 300


def _mac_probe():
    if sys.platform != "darwin":
        return {"idle_seconds": None, "locked": None}
    idle, locked = None, None
    try:
        cg = ctypes.CDLL("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics")
        cf = ctypes.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")
        cg.CGSessionCopyCurrentDictionary.restype = ctypes.c_void_p
        cg.CGEventSourceSecondsSinceLastEventType.argtypes = [ctypes.c_int32, ctypes.c_uint32]
        cg.CGEventSourceSecondsSinceLastEventType.restype = ctypes.c_double
        cf.CFRelease.argtypes = [ctypes.c_void_p]
        session = cg.CGSessionCopyCurrentDictionary()
        if session:
            idle = cg.CGEventSourceSecondsSinceLastEventType(0, 0xffffffff)
            cf.CFRelease(session)
        # A headless/sandboxed process can return zero without a console session.
        # Keep that unavailable rather than claiming the user just interacted.
    except (OSError, AttributeError):
        pass
    try:
        result = subprocess.run(["/usr/sbin/ioreg", "-a", "-n", "Root", "-d", "1"],
                                capture_output=True, timeout=2, check=True)
        tree = plistlib.loads(result.stdout)
        root = tree if isinstance(tree, dict) else tree[0]
        value = root.get("IOConsoleLocked")
        if type(value) is bool:
            locked = value
    except (OSError, ValueError, TypeError, IndexError, subprocess.SubprocessError):
        pass
    return {"idle_seconds": idle, "locked": locked}


def read_presence(now=None, probe=None):
    """Return genuine signals, or explicit unavailable values; injectable in tests."""
    now = time.time() if now is None else now
    try:
        sample = (probe or _mac_probe)()
    except Exception:
        sample = {}
    if not isinstance(sample, dict):
        sample = {}
    idle, locked = sample.get("idle_seconds"), sample.get("locked")
    if isinstance(idle, bool) or not isinstance(idle, (int, float)) or not math.isfinite(idle) or idle < 0:
        idle = None
    if type(locked) is not bool:
        locked = None
    available = idle is not None and locked is not None
    result = {"idle_seconds": idle, "locked": locked,
              "away": locked is True or (idle is not None and idle >= AWAY_SECONDS),
              "available": available, "checked_at": now}
    if not available:
        result["error"] = "系统未提供完整的锁屏或闲置状态"
    return result


sample = read_presence
