package cafe.tito.agentscreen;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Run on Android or a JVM with an org.json implementation, never the SDK stub jar alone. */
public final class InkSnapshotCheck {
    private static JSONObject object(Object... pairs) throws JSONException {
        JSONObject out = new JSONObject();
        for (int i = 0; i < pairs.length; i += 2) out.put((String) pairs[i], pairs[i + 1]);
        return out;
    }

    private static void check(boolean condition) {
        if (!condition) throw new AssertionError();
    }

    public static void main(String[] args) throws JSONException {
        JSONObject work = object("source", "opencode", "session_id", "a", "state", "working",
            "title", "中文\n任务\u202e", "project", "demo", "elapsed_seconds", 61,
            "progress", object("kind", "plan", "completed", 2, "total", 5));
        JSONObject request = object("source", "claude", "session_id", "b", "state", "approval",
            "detail", "确认操作", "detail_kind", "approval", "detail_id", "q1");
        JSONObject stats = object("completed_today", 4, "today_seconds", 119.9,
            "per_source", object("opencode", object("completed", 4, "seconds", 60)));
        JSONObject weather = object("enabled", true, "usable", true, "city", object("name", "武汉"),
            "current", object("condition", "晴", "temperature_c", 17.9),
            "daily", object("temp_min_c", 8, "temp_max_c", 20));
        JSONObject presence = object("locked", false, "available", true);
        JSONArray pages = new JSONArray().put(work).put(request)
            .put(object("source", "codex", "state", "working", "title", "Guardian review a1b2 c3d4"))
            .put(object("source", "antigravity", "state", "unverified"));
        JSONObject settings = object("show_title", true);
        JSONObject view = object("mode", "work", "now", 1797573600, "timezone", "Asia/Shanghai",
            "source_fresh", true, "statistics_live", true, "presence", presence, "pages", pages,
            "stats", stats, "weather", weather);
        JSONObject response = object("version", 1, "view", view, "settings", settings);
        InkSnapshot a = InkSnapshot.parse(response);
        check(a.load == null && a.tasks.get(1).total == 5 && a.tasks.get(1).completed == 2);
        JSONObject metrics = object("cpu", 24, "memory", 36, "history", new JSONArray()
            .put(object("at", 1797573595, "cpu", 13, "memory", 41))
            .put(object("at", 1797573400, "cpu", 29, "memory", 53)));
        InkSnapshot.Load sample = InkSnapshot.Load.from(metrics, 1797573600);
        check(sample.cpu == 24 && sample.memory == 36 && sample.cpuTrend[17] == 13
            && sample.memoryTrend[17] == 41 && sample.cpuTrend[0] == -1);
        check(a.clock.equals("14:00") && a.date.equals("12 月 18 日") && a.weekday.equals("星期五"));
        check(a.weather.equals("武汉 晴 18°") && a.tempRange.equals("8° — 20°"));
        check(a.completed == 4 && a.minutes == 1 && a.sources.get(0).minutes == 1);
        check(a.tasks.size() == 3 && a.needsYou == 1);
        check(a.tasks.get(0).name.equals("Claude Code") && a.tasks.get(0).detail.equals("确认操作"));
        check(a.tasks.get(0).minutes == -1 && a.tasks.get(1).title.equals("中文 任务"));
        check(a.tasks.get(1).progress.equals("完成 2/5 步") && a.tasks.get(2).state.equals("unknown"));
        work.put("elapsed_seconds", 119);
        view.put("now", 1797573659);
        InkSnapshot b = InkSnapshot.parse(response);
        check(a.clock.equals(b.clock) && a.tasks.equals(b.tasks) && a.sources.equals(b.sources));
        check(a.tasks.hashCode() == b.tasks.hashCode() && a.sources.hashCode() == b.sources.hashCode());
        work.put("elapsed_seconds", 120);
        request.put("detail_id", "q2");
        weather.put("stale", true);
        InkSnapshot c = InkSnapshot.parse(response);
        check(c.weather.contains("上次") && !a.tasks.get(0).equals(c.tasks.get(0)));
        check(a.tasks.get(1).minutes == 1 && c.tasks.get(1).minutes == 2);
        settings.put("show_title", false);
        check(InkSnapshot.parse(response).tasks.get(1).title.isEmpty());
        presence.put("locked", true);
        check(InkSnapshot.parse(response).tasks.isEmpty());
        presence.put("locked", false);
        for (String flag : new String[]{"paused", "display_hold"}) {
            view.put(flag, true);
            check(InkSnapshot.parse(response).tasks.isEmpty());
            view.put(flag, false);
        }
        view.put("source_fresh", false);
        check(InkSnapshot.parse(response).tasks.isEmpty());
        view.put("source_fresh", true);
        view.put("summary", object("away_seconds", 905, "needs_you", 2, "done", 1));
        for (String mode : new String[]{"idle", "quiet", "away", "recap", "offline", "unknown"}) {
            view.put("mode", mode);
            InkSnapshot inactive = InkSnapshot.parse(response);
            check(inactive.tasks.isEmpty());
            if (mode.equals("recap") || mode.equals("away"))
                check(inactive.awayMinutes == 15 && inactive.awayDone == 1 && inactive.needsYou == 2);
        }
        InkSnapshot missing = InkSnapshot.parse(object("version", 1, "view", object()));
        check(missing.completed == -1 && missing.minutes == -1 && missing.sources.isEmpty());
        check(missing.clock.isEmpty() && missing.weather.isEmpty() && missing.mode.equals("unknown"));
        System.out.println("PASS: Ink status privacy, priorities, totals and minute-resolution equality");
    }
}
