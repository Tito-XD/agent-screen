"""Real macOS CPU/memory samples, at most every 5 s, with 180 s history.

CPU uses Mach HOST_CPU_LOAD_INFO tick deltas (SDK mach/host_info.h and
mach/machine.h: flavor 3; user/system/idle/nice = 0/1/2/3). The first sample
has no CPU percentage. Memory excludes free/inactive/speculative reclaimable
pages from physical RAM; it is an occupancy estimate, not memory pressure.
"""
import ctypes
import fcntl
import json
import math
from pathlib import Path
import re
import subprocess
import sys
import time

SAMPLE_SECONDS = 5
HISTORY_SECONDS = 180


def _read_raw():
    ticks, memory = None, None
    if sys.platform != "darwin":
        return ticks, memory
    library = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
    host = 0
    try:
        library.mach_host_self.restype = ctypes.c_uint32
        library.host_statistics.argtypes = [ctypes.c_uint32, ctypes.c_int, ctypes.POINTER(ctypes.c_uint32),
                                            ctypes.POINTER(ctypes.c_uint32)]
        library.host_statistics.restype = ctypes.c_int
        values, count = (ctypes.c_uint32 * 4)(), ctypes.c_uint32(4)
        host = library.mach_host_self()
        if library.host_statistics(host, 3, values, ctypes.byref(count)) == 0 and count.value == 4:
            ticks = list(values)
    except (OSError, AttributeError):
        pass
    finally:
        if host:
            try:
                task = ctypes.c_uint32.in_dll(library, "mach_task_self_").value
                library.mach_port_deallocate.argtypes = [ctypes.c_uint32, ctypes.c_uint32]
                library.mach_port_deallocate(task, host)
            except (ValueError, AttributeError):
                pass
    try:
        library.sysctlbyname.argtypes = [ctypes.c_char_p, ctypes.c_void_p, ctypes.POINTER(ctypes.c_size_t),
                                        ctypes.c_void_p, ctypes.c_size_t]
        library.sysctlbyname.restype = ctypes.c_int
        physical, size = ctypes.c_uint64(), ctypes.c_size_t(8)
        if library.sysctlbyname(b"hw.memsize", ctypes.byref(physical), ctypes.byref(size), None, 0) != 0:
            return ticks, None
        result = subprocess.run(["/usr/bin/vm_stat"], capture_output=True, text=True, timeout=1, check=True)
        page_match = re.search(r"page size of (\d+) bytes", result.stdout)
        values = dict((name, int(value)) for name, value in re.findall(r"^([^:\n]+):\s+(\d+)\.", result.stdout, re.M))
        fields = ("Pages free", "Pages inactive", "Pages speculative")
        if page_match and physical.value and all(name in values for name in fields):
            reclaimable = sum(values[name] for name in fields) * int(page_match.group(1))
            memory = round(max(0, min(100, 100 * (1 - reclaimable / physical.value))), 1)
    except (OSError, AttributeError, ValueError, subprocess.SubprocessError):
        pass
    return ticks, memory


def _number(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def _percent(value):
    return value if _number(value) and 0 <= value <= 100 else None


def sample_metrics(runtime, now=None):
    now = time.time() if now is None else now
    root = Path(runtime)
    try:
        root.mkdir(parents=True, exist_ok=True)
        with (root / "telemetry.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            path = root / "telemetry-state.json"
            try:
                state = json.loads(path.read_text())
                if not isinstance(state, dict) or state.get("version") != 1:
                    state = {}
            except (OSError, ValueError):
                state = {}
            history = state.get("history") if isinstance(state.get("history"), list) else []
            history = [{"at":row["at"],"cpu":_percent(row.get("cpu")),"memory":_percent(row.get("memory"))}
                       for row in history if isinstance(row, dict)
                       and _number(row.get("at")) and now-HISTORY_SECONDS <= row["at"] <= now]
            checked_at = state.get("checked_at")
            if _number(checked_at) and 0 <= now-checked_at < SAMPLE_SECONDS:
                return {"cpu":_percent(state.get("cpu")), "memory":_percent(state.get("memory")), "history":history}
            try:
                ticks, memory = _read_raw()
            except Exception:
                ticks, memory = None, None
            cpu = None
            previous = state.get("ticks")
            if (isinstance(ticks, list) and isinstance(previous, list) and len(ticks) == len(previous) == 4
                    and all(_number(value) for value in ticks+previous)):
                delta = [current-old for current,old in zip(ticks,previous)]
                if min(delta) >= 0 and sum(delta) > 0:
                    cpu = round(100 * (1 - delta[2]/sum(delta)), 1)
            if not _number(memory) or not 0 <= memory <= 100:
                memory = None
            history.append({"at":now,"cpu":cpu,"memory":memory})
            state = {"version":1,"checked_at":now,"ticks":ticks,"cpu":cpu,"memory":memory,"history":history}
            temporary = path.with_suffix(".tmp")
            temporary.write_text(json.dumps(state))
            temporary.replace(path)
            return {"cpu":cpu,"memory":memory,"history":history}
    except OSError:
        return {"cpu":None,"memory":None,"history":[]}
