package cafe.tito.agentscreen;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.time.DateTimeException;
import java.time.Instant;
import java.time.LocalDate;
import java.time.ZoneId;
import java.time.ZonedDateTime;
import java.time.format.DateTimeFormatter;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.Iterator;
import java.util.List;
import java.util.Locale;
import java.util.Objects;

/** Minute-resolution display values only. No response object or raw session payload survives parsing. */
final class InkSnapshot {
    private static final DateTimeFormatter CLOCK = DateTimeFormatter.ofPattern("HH:mm", Locale.ROOT);
    private static final DateTimeFormatter DATE = DateTimeFormatter.ofPattern("M 月 d 日", Locale.ROOT);

    final String mode, clock, date, weekday, weather, tempRange;
    final LocalDate day;
    final Load load;
    final boolean fresh, paused, statsLive, locked, hold;
    final int completed, minutes, needsYou, awayMinutes, awayDone;
    final List<Source> sources;
    final List<Task> tasks;

    static InkSnapshot parse(JSONObject response) throws JSONException {
        if (count(response, "version") != 1)
            throw new JSONException("Unsupported status version");
        return new InkSnapshot(response.getJSONObject("view"), response.optJSONObject("settings"));
    }

    private InkSnapshot(JSONObject view, JSONObject settings) {
        mode = displayMode(text(view, "mode", 16));
        JSONObject presence = view.optJSONObject("presence");
        locked = flag(presence, "locked");
        paused = flag(view, "paused") || flag(presence, "away");
        hold = flag(view, "display_hold");
        fresh = flag(view, "source_fresh") && !hold;
        statsLive = fresh && flag(view, "statistics_live") && !flag(view, "statistics_unavailable");
        boolean privateView = locked || paused || mode.equals("away") || mode.equals("unknown")
            || mode.equals("offline") || (presence != null && Boolean.FALSE.equals(presence.opt("available")));

        JSONObject conditions = view.optJSONObject("weather");
        JSONObject city = conditions == null ? null : conditions.optJSONObject("city");
        String zone = text(view, "timezone", 80);
        if (zone.isEmpty()) zone = text(city, "timezone", 80);
        ZonedDateTime time = localTime(number(view, "now"), zone);
        day = time == null ? null : time.toLocalDate();
        clock = time == null ? "" : CLOCK.format(time);
        date = time == null ? "" : DATE.format(time);
        weekday = time == null ? "" : "星期" + "一二三四五六日".charAt(time.getDayOfWeek().getValue() - 1);

        if (flag(conditions, "enabled") && flag(conditions, "usable")) {
            JSONObject current = conditions.optJSONObject("current"), day = conditions.optJSONObject("daily");
            String condition = text(current, "condition", 24);
            String temperature = degrees(number(current, "temperature_c"));
            String summary = (condition + " " + temperature).trim();
            boolean stale = flag(conditions, "stale") || "stale".equals(conditions.opt("status"))
                || Boolean.FALSE.equals(conditions.opt("fresh"));
            weather = summary.isEmpty() ? "" : ((stale ? "上次 " : "") + text(city, "name", 40) + " " + summary).trim();
            double low = number(day, "temp_min_c"), high = number(day, "temp_max_c");
            tempRange = low >= -100 && high <= 80 && low <= high ? degrees(low) + " — " + degrees(high) : "";
        } else {
            weather = tempRange = "";
        }

        JSONObject stats = statsLive ? view.optJSONObject("stats") : null;
        completed = count(stats, "completed_today");
        minutes = minutes(stats, "today_seconds");
        sources = privateView || stats == null ? Collections.emptyList() : sources(stats.optJSONObject("per_source"));
        boolean showTitle = settings == null || !Boolean.FALSE.equals(settings.opt("show_title"));
        tasks = mode.equals("work") && fresh && !privateView
            ? tasks(view.optJSONArray("pages"), showTitle) : Collections.emptyList();
        load = fresh && !privateView && tasks.size() <= 1
            ? Load.from(view.optJSONObject("metrics"), number(view, "now")) : null;

        boolean recap = mode.equals("away") || mode.equals("recap");
        JSONObject summary = recap && fresh ? view.optJSONObject("summary") : null;
        awayMinutes = minutes(summary, "away_seconds");
        awayDone = count(summary, "done");
        int pending = 0;
        for (Task task : tasks) if (task.priority() < 3) pending++;
        needsYou = recap ? count(summary, "needs_you") : pending;
    }

    /** Ten-second buckets of real host measurements. Missing samples stay blank. */
    static final class Load {
        final int cpu, memory;
        final int[] cpuTrend = new int[18], memoryTrend = new int[18];

        private Load(int cpu, int memory) {
            this.cpu = cpu;
            this.memory = memory;
            java.util.Arrays.fill(cpuTrend, -1);
            java.util.Arrays.fill(memoryTrend, -1);
        }

        private static int percent(JSONObject value, String key) {
            double n = number(value, key);
            return n >= 0 && n <= 100 ? (int) Math.round(n) : -1;
        }

        static Load from(JSONObject value, double now) {
            if (value == null || !Double.isFinite(now)) return null;
            Load result = new Load(percent(value, "cpu"), percent(value, "memory"));
            if (result.cpu < 0 && result.memory < 0) return null;
            JSONArray rows = value.optJSONArray("history");
            for (int i = 0; rows != null && i < Math.min(180, rows.length()); i++) {
                JSONObject row = rows.optJSONObject(i);
                double age = now - number(row, "at");
                if (!(age >= 0 && age < 180)) continue;
                int index = 17 - (int) (age / 10);
                result.cpuTrend[index] = percent(row, "cpu");
                result.memoryTrend[index] = percent(row, "memory");
            }
            return result;
        }
    }

    static final class Source {
        final String name;
        final int completed, minutes;

        private Source(String source, JSONObject stats) {
            name = agentName(source);
            completed = count(stats, "completed");
            minutes = minutes(stats, "seconds");
        }

        @Override public boolean equals(Object value) {
            if (!(value instanceof Source)) return false;
            Source other = (Source) value;
            return completed == other.completed && minutes == other.minutes && name.equals(other.name);
        }

        @Override public int hashCode() { return Objects.hash(name, completed, minutes); }
    }

    private static List<Source> sources(JSONObject stats) {
        if (stats == null) return Collections.emptyList();
        ArrayList<Source> result = new ArrayList<>();
        Iterator<String> keys = stats.keys();
        while (keys.hasNext() && result.size() < 32) {
            String key = keys.next();
            String label = clean(key, 32);
            if (label.isEmpty()) continue;
            Source source = new Source(label, stats.optJSONObject(key));
            if (source.completed >= 0 || source.minutes >= 0) result.add(source);
        }
        result.sort(Comparator.comparingInt((Source s) -> s.minutes).reversed()
            .thenComparingInt(s -> -s.completed).thenComparing(s -> s.name));
        return Collections.unmodifiableList(result);
    }

    static final class Task {
        final String id, name, project, state, title, detail, progress;
        final int minutes, completed, total;

        private Task(JSONObject page, String source, String title) {
            name = agentName(source);
            state = taskState(text(page, "state", 24));
            project = text(page, "project", 96);
            this.title = title;
            minutes = minutes(page, "elapsed_seconds");
            String kind = text(page, "detail_kind", 24);
            boolean request = priority() < 3;
            boolean matches = request && kind.equals(state) || state.equals("working") && kind.equals("step");
            detail = matches ? text(page, "detail", 512) : "";
            JSONObject plan = page.optJSONObject("progress");
            progress = state.equals("working") || state.equals("done") ? progress(plan) : "";
            completed = count(plan, "completed");
            total = !progress.isEmpty() && "plan".equals(text(plan, "kind", 16)) ? count(plan, "total") : -1;
            String session = text(page, "session_id", 128);
            // A second approval in one session must not inherit the old reading position.
            id = source + ":" + session.length() + ":" + session + (request ? ":" + text(page, "detail_id", 160) : "");
        }

        @Override public boolean equals(Object value) {
            if (!(value instanceof Task)) return false;
            Task other = (Task) value;
            return minutes == other.minutes && id.equals(other.id) && name.equals(other.name)
                && state.equals(other.state) && project.equals(other.project) && title.equals(other.title)
                && detail.equals(other.detail) && progress.equals(other.progress);
        }

        @Override public int hashCode() {
            return Objects.hash(id, name, project, state, title, detail, progress, minutes);
        }

        private int priority() {
            switch (state) {
                case "approval": return 0;
                case "question": return 1;
                case "error": return 2;
                default: return 3;
            }
        }
    }

    private static List<Task> tasks(JSONArray pages, boolean showTitle) {
        if (pages == null) return Collections.emptyList();
        ArrayList<Task> result = new ArrayList<>();
        for (int i = 0; i < Math.min(6, pages.length()); i++) {
            JSONObject page = pages.optJSONObject(i);
            if (page == null) continue;
            String source = text(page, "source", 32);
            String title = text(page, "title", 2048);
            if ("Codex".equals(agentName(source)) && ("guardian".equals(page.opt("agent_kind"))
                || "guardian_review".equals(page.opt("thread_source"))
                || title.matches("(?i)Guardian review [a-f0-9-]{4,}( [a-f0-9-]{4,})?"))) continue;
            result.add(new Task(page, source, showTitle ? title : ""));
        }
        // Preserve the bridge's ordering within each group, including unknown states.
        result.sort(Comparator.comparingInt(Task::priority));
        return Collections.unmodifiableList(result);
    }

    private static String progress(JSONObject value) {
        int completed = count(value, "completed"), total = count(value, "total");
        if (completed < 0) return "";
        switch (text(value, "kind", 16)) {
            case "tools": return completed > 0 ? "操作 " + completed + " 次" : "";
            case "plan":
                if (total < 0) return "完成 " + completed + " 步";
                return total > 0 && total >= completed ? "完成 " + completed + "/" + total + " 步" : "";
            default: return "";
        }
    }

    private static String displayMode(String value) {
        switch (value) {
            case "work": case "idle": case "away": case "quiet": case "recap": case "offline": return value;
            default: return "unknown";
        }
    }

    private static String taskState(String value) {
        switch (value) {
            case "working": case "approval": case "question": case "error":
            case "done": case "idle": case "offline": return value;
            case "waiting": return "approval";
            default: return "unknown";
        }
    }

    private static String agentName(String source) {
        switch (source.toLowerCase(Locale.ROOT)) {
            case "codex": return "Codex";
            case "claude": case "claudecode": return "Claude Code";
            case "antigravity": return "Antigravity";
            case "opencode": return "OpenCode";
            case "workbuddy": return "WorkBuddy";
            case "cursor": return "Cursor";
            case "kimi": return "Kimi Code";
            case "zcode": return "ZCode";
            case "gemini": return "Gemini CLI";
            case "copilot": return "GitHub Copilot";
            case "grok": return "Grok";
            case "mimo": return "MiMo";
            case "zed": return "Zed";
            case "nowledge": return "Nowledge Mem";
            default: return source;
        }
    }

    private static ZonedDateTime localTime(double seconds, String zone) {
        if (!(seconds > 0 && seconds < 253402300800L)) return null;
        ZoneId id;
        try { id = ZoneId.of(zone); }
        catch (DateTimeException ignored) { id = ZoneId.of("Asia/Shanghai"); }
        return Instant.ofEpochSecond((long) seconds).atZone(id);
    }

    private static String degrees(double value) {
        return value >= -100 && value <= 80 ? Math.round(value) + "°" : "";
    }

    private static int minutes(JSONObject obj, String field) {
        double value = number(obj, field) / 60;
        return value >= 0 && value <= Integer.MAX_VALUE ? (int) value : -1;
    }

    private static int count(JSONObject obj, String field) {
        double value = number(obj, field);
        return value >= 0 && value <= Integer.MAX_VALUE && value == (int) value ? (int) value : -1;
    }

    private static double number(JSONObject obj, String field) {
        Object value = obj == null ? null : obj.opt(field);
        return value instanceof Number ? ((Number) value).doubleValue() : Double.NaN;
    }

    private static boolean flag(JSONObject obj, String field) {
        return obj != null && Boolean.TRUE.equals(obj.opt(field));
    }

    private static String text(JSONObject obj, String field, int limit) {
        Object value = obj == null ? null : obj.opt(field);
        return value instanceof String ? clean((String) value, limit) : "";
    }

    private static String clean(String input, int limit) {
        StringBuilder out = new StringBuilder(Math.min(limit, input.length()));
        boolean space = false;
        for (int i = 0; i < input.length() && out.length() < limit;) {
            int cp = input.codePointAt(i);
            i += Character.charCount(cp);
            if (Character.isWhitespace(cp) || Character.isSpaceChar(cp)) {
                space = out.length() > 0;
                continue;
            }
            if (Character.isISOControl(cp) || Character.getType(cp) == Character.SURROGATE
                || Character.getType(cp) == Character.FORMAT && cp != 0x200D) continue;
            if (out.length() + (space ? 1 : 0) + Character.charCount(cp) > limit) break;
            if (space) out.append(' ');
            space = false;
            out.appendCodePoint(cp);
        }
        return out.toString();
    }
}
