"""Title pagination advances only after a complete displayed carousel cycle."""
from render import title_pages


class TitlePager:
    def __init__(self):
        self.state = {}

    def apply(self, pages, now, native=False):
        result = []
        interval = max((30.32 if native else 5.3) * len(pages), 5 if native else 15)
        for original in pages:
            page = dict(original)
            key = (page.get("source"), page.get("session_id"))
            title = page.get("title") or page.get("project") or ""
            parts = title_pages(title)
            record = self.state.get(key)
            if record is None or record["title"] != title:
                record = {"title": title, "page": 0, "shown": None, "count": len(parts)}
                self.state[key] = record
            if record["shown"] is not None and now - record["shown"] >= interval:
                record["page"] = (record["page"] + 1) % len(parts)
                record["shown"] = None
            page["title_page"] = record["page"]
            result.append(page)
        return result

    def displayed(self, pages, now):
        for page in pages:
            record = self.state.get((page.get("source"), page.get("session_id")))
            if record and record["shown"] is None:
                record["shown"] = now


def view_signature(view, settings_signature, now):
    pages = view["pages"]
    cards = tuple(tuple(page.get(k, "") for k in ("source", "session_id", "state", "title", "title_page"))
                  for page in pages)
    # Theme clocks/metrics refresh together; playback itself happens locally.
    minute = int(now) // 60
    if view["mode"] == "work" and view.get("work_theme", "classic") == "classic" and len(pages) == 1:
        minute = int(pages[0].get("elapsed_seconds", 0)) // 60
    summary = view.get("summary", {})
    # Weather updates should repaint the sky promptly, while a routine refresh
    # must not restart the working dot animation or its carousel.
    weather = view.get("weather") or {}
    weather_key = str(weather.get("render_key", "")) if view["mode"] == "idle" else ""
    return (view["mode"], cards, settings_signature, minute,
            summary.get("needs_you", 0), summary.get("done", 0), int(summary.get("away_seconds", 0)) // 60,
            weather_key)
