"""Host-side display scheduling and observed daily activity, without device I/O.

Keep one Experience instance in the bridge. The UI may read its returned view;
it must not create a second statistics writer. Work time is observed wall time
with at least one working session, not a sum of parallel sessions. Poll gaps
over 30 seconds are excluded, so sleeping/offline time is never invented.
"""
import datetime
import hashlib
import json
import math
from pathlib import Path
import time

from sessions import select_screens

QUIET_SECONDS = 12
RECAP_SECONDS = 20
COMPLETION_SECONDS = 8
MAX_POLL_GAP = 30
REQUEST_STATES = frozenset(("approval", "question"))


def _key(row):
    return str(row.get("source", "")) + ":" + str(row.get("id", row.get("session_id", "")))


def _number(value, default=0):
    return value if isinstance(value, (float, int)) and not isinstance(value, bool) and math.isfinite(value) else default


def _day(now):
    return datetime.datetime.fromtimestamp(now).strftime("%Y-%m-%d")


def _completion_id(row):
    """Legacy timestamp token, used only when migrating version-one state."""
    mark = next((_number(row.get(field)) for field in ("started_at", "activity_at", "updated_at")
                 if _number(row.get(field)) > 0), 0)
    return hashlib.sha256((_key(row) + ":" + str(mark)).encode()).hexdigest()


def _empty(state="idle"):
    return {"state":state, "source":"", "project":"", "title":"", "session_id":""}


class Experience:
    def __init__(self, runtime):
        self.runtime = Path(runtime)
        self.path = self.runtime / "experience-state.json"
        self.day = ""
        self.stats = {"completed_today":0, "today_seconds":0.0, "per_source":{}}
        self.seen = set()
        # A completed episode stays closed until working is explicitly seen
        # again. Neither retitling nor a refreshed metadata timestamp reopens it.
        self.episodes = {}
        self.require_observed_work = False
        self.observed_done = set()
        self.last_tick = None
        self.last_working = set()
        self.last_saved = 0
        self.away_since = None
        self.away_done = set()
        self.pending_summary = None
        self.recap_until = None
        self.quiet_since = None
        self.request_key = None
        self.notice_queue = []
        self.notice = None
        self.notice_until = 0
        self.persistence_error = False
        try:
            data = json.loads(self.path.read_text())
            stats = data.get("stats", {})
            if (data.get("version") in (1, 2) and isinstance(data.get("day"), str)
                    and isinstance(stats.get("per_source"), dict)):
                self.day = data["day"]
                self.stats = {"completed_today":max(0, int(_number(stats.get("completed_today")))),
                              "today_seconds":max(0, _number(stats.get("today_seconds"))),
                              "per_source":{source:{"completed":max(0,int(_number(values.get("completed")))),
                                                    "seconds":max(0,_number(values.get("seconds")))}
                                            for source,values in stats["per_source"].items() if isinstance(values,dict)}}
                self.seen = {item for item in data.get("seen_completions", []) if isinstance(item, str)}
                if data.get("version") == 2 and isinstance(data.get("episodes"), dict):
                    for key, value in data["episodes"].items():
                        if (isinstance(key, str) and isinstance(value, dict)
                                and isinstance(value.get("done"), bool)):
                            self.episodes[key] = {"generation":max(0, int(_number(value.get("generation")))),
                                                  "done":value["done"]}
                    self.require_observed_work = data.get("require_observed_work") is True
                else:
                    # V1 hashes cannot identify which session was already
                    # counted after its timestamps change. Do not guess.
                    self.require_observed_work = bool(self.seen) or self.stats["completed_today"] > 0
        except (OSError, ValueError, TypeError):
            pass

    def _save(self, now, force=False):
        if not force and now - self.last_saved < 30:
            return
        try:
            self.runtime.mkdir(parents=True, exist_ok=True)
            data = {"version":2, "day":self.day, "stats":self.stats,
                    "seen_completions":sorted(self.seen)[-2048:],
                    "episodes":self.episodes, "require_observed_work":self.require_observed_work}
            temporary = self.path.with_suffix(".tmp")
            temporary.write_text(json.dumps(data, ensure_ascii=False))
            temporary.replace(self.path)
            self.last_saved, self.persistence_error = now, False
        except OSError:
            self.persistence_error = True

    def _observe(self, rows, now):
        changed = self.day != _day(now)
        if changed:
            self.day = _day(now)
            self.stats = {"completed_today":0, "today_seconds":0.0, "per_source":{}}
            self.last_tick, self.last_working = None, set()
        working = {str(row.get("source", "")) for row in rows if row.get("state") == "working"}
        if self.last_tick is not None:
            elapsed = now - self.last_tick
            if 0 < elapsed <= MAX_POLL_GAP and self.last_working:
                self.stats["today_seconds"] += elapsed
                for source in self.last_working:
                    entry = self.stats["per_source"].setdefault(source, {"completed":0,"seconds":0.0})
                    entry["seconds"] = _number(entry.get("seconds")) + elapsed
        self.last_tick, self.last_working = now, working
        new_done = []
        self.observed_done = set()
        episodes_changed = False
        for row in rows:
            state = row.get("state")
            if state not in ("working", "done"):
                continue
            session = hashlib.sha256(_key(row).encode()).hexdigest()
            episode = self.episodes.get(session)
            if state == "working":
                if episode is None or episode["done"]:
                    self.episodes[session] = {"generation":1 if episode is None else episode["generation"] + 1,
                                              "done":False}
                    episodes_changed = True
                continue
            if episode is not None and episode["done"]:
                continue
            observed_working = episode is not None
            if episode is None:
                episode = {"generation":0, "done":True}
                self.episodes[session] = episode
            else:
                episode["done"] = True
            # Close even an old/undated completion, so a later metadata edit
            # cannot promote it into today's activity or an away summary.
            episodes_changed = True
            stamp = _number(row.get("updated_at"))
            token = hashlib.sha256((session + ":" + str(episode["generation"])).encode()).hexdigest()
            if not observed_working and (self.require_observed_work or _completion_id(row) in self.seen):
                continue
            if token in self.seen or not stamp or _day(stamp) != self.day or stamp > now + 30:
                continue
            self.seen.add(token)
            if observed_working:
                self.observed_done.add(token)
            self.stats["completed_today"] += 1
            source = str(row.get("source", ""))
            entry = self.stats["per_source"].setdefault(source, {"completed":0,"seconds":0.0})
            entry["completed"] = int(_number(entry.get("completed"))) + 1
            new_done.append((token, row))
        # Persist re-arming immediately too: a restart between working and
        # done must neither lose that episode nor count the previous one again.
        self._save(now, force=changed or episodes_changed or bool(new_done))
        return new_done

    def update(self, payload, presence=None, now=None):
        now = time.time() if now is None else now
        presence = presence if isinstance(presence, dict) else {}
        valid = isinstance(payload, dict) and isinstance(payload.get("sessions"), list)
        rows = [row for row in payload["sessions"] if isinstance(row, dict) and not row.get("metadata_only")] if valid else []
        new_done = self._observe(rows, now)
        pages = select_screens(payload) if valid else [_empty("offline")]
        by_key = {}
        for row in rows:
            selected = select_screens({"sessions":[row]})
            if selected:
                by_key[_key(row)] = selected[0]
        known_away = presence.get("locked") is True or (
            _number(presence.get("idle_seconds"), -1) >= 300)
        # Unknown presence must not manufacture an unlock/return transition.
        known_present = presence.get("locked") is False and 0 <= _number(presence.get("idle_seconds"), -1) < 300
        away = known_away or (self.away_since is not None and not known_present)
        summary = {"needs_you":0,"done":0,"away_seconds":0}
        mode, held = "work", False
        if away:
            if self.away_since is None:
                self.away_since, self.away_done = now, set()
                self.notice_queue, self.notice = [], None
            for token, row in new_done:
                if token in self.observed_done and _number(row.get("updated_at")) >= self.away_since:
                    self.away_done.add(token)
            summary = {"needs_you":sum(page["state"] in REQUEST_STATES or page["state"] == "error" for page in by_key.values()),
                       "done":len(self.away_done),"away_seconds":max(0,int(now-self.away_since))}
            mode, pages = "away", pages[:1]
        else:
            if self.away_since is not None:
                self.pending_summary = {"needs_you":sum(page["state"] in REQUEST_STATES or page["state"] == "error" for page in by_key.values()),
                                        "done":len(self.away_done),"away_seconds":max(0,int(now-self.away_since))}
                self.away_since, self.away_done, self.recap_until = None, set(), None
            for _, row in new_done:
                if 0 <= now - _number(row.get("updated_at")) <= 60:
                    self.notice_queue.append(by_key[_key(row)])
            self.notice_queue = self.notice_queue[-6:]
            errors = [page for page in pages if page["state"] == "error"]
            pinned = by_key.get(self.request_key)
            if pinned is None or pinned["state"] not in REQUEST_STATES:
                self.request_key = None
                pinned = None
            if not pinned:
                pinned = next((page for page in pages if page["state"] in REQUEST_STATES), None)
                if pinned:
                    self.request_key = _key(pinned)
            if pinned:
                pages, held = [pinned], True
            elif errors:
                pages, held = errors[:1], True
            elif self.pending_summary is not None:
                self.pending_summary["needs_you"] = sum(
                    page["state"] in REQUEST_STATES or page["state"] == "error" for page in by_key.values())
                if self.recap_until is None:
                    self.recap_until = now + RECAP_SECONDS
                if now < self.recap_until:
                    mode, summary, pages = "recap", dict(self.pending_summary), [_empty()]
                else:
                    self.pending_summary, self.recap_until = None, None
            if mode == "work" and not held:
                if self.notice is not None and now >= self.notice_until:
                    self.notice = None
                if self.notice is None and self.notice_queue:
                    self.notice = self.notice_queue.pop(0)
                    self.notice_until = now + COMPLETION_SECONDS
                if self.notice is not None:
                    pages = [dict(self.notice)]
                elif not valid or pages[0]["state"] == "offline":
                    mode = "offline"
                elif all(page["state"] == "idle" for page in pages):
                    if self.quiet_since is None:
                        self.quiet_since = now
                    mode = "quiet" if now - self.quiet_since < QUIET_SECONDS else "idle"
                else:
                    self.quiet_since = None
        if mode not in ("quiet", "idle"):
            self.quiet_since = None
        view = {"mode":mode,"pages":pages[:6],"stats":json.loads(json.dumps(self.stats)),
                "summary":summary,"presence":dict(presence),"paused":away,"holding_request":held}
        if self.persistence_error:
            view["statistics_unavailable"] = True
        return view
