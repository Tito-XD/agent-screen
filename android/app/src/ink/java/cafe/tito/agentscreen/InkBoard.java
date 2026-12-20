package cafe.tito.agentscreen;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Typeface;
import android.text.Layout;
import android.text.StaticLayout;
import android.text.TextPaint;
import android.text.TextUtils;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;

import java.util.List;
import java.util.Objects;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Three separate Android display lists. A minute tick, task change or counter
 * update invalidates only its band. The panel driver controls physical waveforms.
 */
final class InkBoard extends ViewGroup {
    private static final int BLACK = Color.BLACK, GRAY = 0xff414141, WHITE = Color.WHITE;
    private static final int WIDTH = 758, LEFT = 36, RIGHT = WIDTH - LEFT, SPACE = RIGHT - LEFT;
    private final Typeface regular, bold;
    private final DotAnimation mark;
    private final Band header, body, totals;
    private final Runnable menu;
    private InkSnapshot data;
    private InkSnapshot.Load load;
    private String notice = "连接中";
    private String selected;
    private int page, pageCount = 1;
    private float scale, inset;
    private int updates, unchanged;
    private float downX, downY;

    InkBoard(Context context, Runnable menu) {
        super(context);
        this.menu = menu;
        regular = Typeface.createFromAsset(context.getAssets(), "MiSans-Medium.ttf");
        bold = Typeface.createFromAsset(context.getAssets(), "MiSans-Bold.ttf");
        mark = new DotAnimation(context);
        setBackgroundColor(WHITE);
        addView(header = new Band(context, 0));
        addView(body = new Band(context, 1));
        addView(totals = new Band(context, 2));
        setClickable(true);
        setContentDescription("Agent Screen Ink");
    }

    void clear() {
        data = null;
        load = null;
        selected = null;
        page = 0;
        notice = "连接中";
        requestLayout();
        redraw();
    }

    void redraw() {
        header.invalidate();
        body.invalidate();
        totals.invalidate();
    }

    void message(String text) {
        if (text.equals(notice)) return;
        notice = text;
        // Keep the last snapshot and its clock when transport is unavailable.
        header.invalidate();
        if (data == null) body.invalidate();
    }

    private InkSnapshot.Task selectedTask() {
        if (data != null && selected != null)
            for (InkSnapshot.Task task : data.tasks) if (task.id.equals(selected)) return task;
        return null;
    }

    void show(InkSnapshot next) {
        InkSnapshot old = data;
        InkSnapshot.Task before = selectedTask();
        data = next;
        InkSnapshot.Task after = selectedTask();
        // A new pinned request always takes precedence over an open reading page.
        if (selected != null && (after == null || (next.needsYou > 0 && next.tasks.get(0) != after))) {
            selected = null;
            page = 0;
            requestLayout();
            redraw();
        } else if (before != null && (!before.detail.equals(after.detail) || !before.title.equals(after.title))) {
            page = 0;
        }
        boolean time = old == null || !notice.isEmpty() || !old.clock.equals(next.clock)
            || !old.date.equals(next.date) || !old.weekday.equals(next.weekday)
            || !old.weather.equals(next.weather) || !old.tempRange.equals(next.tempRange);
        boolean sampleLoad = old == null || !old.clock.equals(next.clock)
            || (old.load == null) != (next.load == null) || !notice.isEmpty();
        if (sampleLoad) load = next.load;
        boolean work = old == null || !Objects.equals(old.day, next.day)
            || (sampleLoad && (old.load != null || next.load != null))
            || old.fresh != next.fresh || old.locked != next.locked
            || old.paused != next.paused || !old.mode.equals(next.mode)
            || !old.tasks.equals(next.tasks) || old.awayDone != next.awayDone
            || old.needsYou != next.needsYou || old.awayMinutes != next.awayMinutes;
        boolean stats = old == null || old.statsLive != next.statsLive || old.minutes != next.minutes
            || old.completed != next.completed || !old.sources.equals(next.sources);
        notice = "";
        if (old == null || old.tasks.size() != next.tasks.size() || old.sources.size() != next.sources.size())
            requestLayout();
        if (time) header.invalidate();
        if (work) body.invalidate();
        if (stats) totals.invalidate();
        if (time || work || stats) updates++;
        else unchanged++;
    }

    JSONObject diagnostics() throws JSONException {
        return new JSONObject().put("width", getWidth()).put("height", getHeight())
            .put("updates", updates).put("unchanged", unchanged).put("header_draws", header.draws)
            .put("task_draws", body.draws).put("stats_draws", totals.draws)
            .put("task_count", data == null ? 0 : data.tasks.size())
            .put("reading", selected != null).put("page_count", pageCount);
    }

    @Override protected void onMeasure(int widthSpec, int heightSpec) {
        int w = MeasureSpec.getSize(widthSpec), h = MeasureSpec.getSize(heightSpec);
        setMeasuredDimension(w, h);
        scale = Math.max(0.01f, Math.min(w / (float) WIDTH, h / 940f));
        inset = (w - WIDTH * scale) / 2f;
        int tasks = data == null ? 0 : data.tasks.size();
        int sources = data == null ? 0 : data.sources.size();
        int top = Math.round(155 * scale);
        int bottom = Math.round(Math.min(174 + 51 * Math.min(5, sources),
                Math.min(423, (int) (h / scale - 155 - 255 - 64 * Math.max(0, tasks - 1)))) * scale);
        if (data == null || selected != null) bottom = 0;
        int exactWidth = MeasureSpec.makeMeasureSpec(w, MeasureSpec.EXACTLY);
        header.measure(exactWidth, MeasureSpec.makeMeasureSpec(top, MeasureSpec.EXACTLY));
        body.measure(exactWidth, MeasureSpec.makeMeasureSpec(h - top - bottom, MeasureSpec.EXACTLY));
        totals.measure(exactWidth, MeasureSpec.makeMeasureSpec(bottom, MeasureSpec.EXACTLY));
    }

    @Override protected void onLayout(boolean changed, int l, int t, int r, int b) {
        int y = 0;
        for (int i = 0; i < getChildCount(); i++) {
            View band = getChildAt(i);
            band.layout(0, y, r - l, y + band.getMeasuredHeight());
            y += band.getMeasuredHeight();
        }
    }

    private static int rowHeight(int count) {
        return count >= 5 ? 64 : count == 4 ? 78 : 100;
    }

    private void select(String id) {
        selected = id;
        page = 0;
        pageCount = 1;
        requestLayout();
        body.invalidate();
        totals.invalidate();
    }

    boolean back() {
        if (selected == null) return false;
        select(null);
        return true;
    }

    @Override public boolean performClick() {
        super.performClick();
        menu.run();
        return true;
    }

    @Override public boolean onTouchEvent(MotionEvent event) {
        float x = (event.getX() - inset) / scale, y = (event.getY() - body.getTop()) / scale;
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN: downX = x; downY = y; return true;
            case MotionEvent.ACTION_UP:
                if (Math.abs(downY - y) > 70) return true;
                if (data == null || y < 0) return performClick();
                if (selected != null) {
                    if (y >= body.getHeight() / scale - 90 && x < 206) return back();
                    float split = y >= body.getHeight() / scale - 90 ? RIGHT - 157 : WIDTH / 2;
                    int direction = Math.abs(downX - x) > 60 ? (downX > x ? 1 : -1) : x < split ? -1 : 1;
                    int next = Math.max(0, Math.min(pageCount - 1, page + direction));
                    if (page != next) { page = next; body.invalidate(); }
                    else if (pageCount <= 1) back();
                } else if (!data.tasks.isEmpty() && y < body.getHeight() / scale && Math.abs(downX - x) < 45) {
                    int count = data.tasks.size(), row = rowHeight(count);
                    float first = body.getHeight() / scale - row * (count - 1);
                    int i = y < first ? 0 : Math.min(count - 1, 1 + (int) ((y - first) / row));
                    select(data.tasks.get(i).id);
                }
                return true;
            default: return true;
        }
    }

    private final class Band extends View {
        final int kind;
        final TextPaint paint = new TextPaint(Paint.ANTI_ALIAS_FLAG | Paint.SUBPIXEL_TEXT_FLAG);
        int draws;

        Band(Context context, int kind) { super(context); this.kind = kind; }

        @Override protected void onDraw(Canvas c) {
            draws++;
            int save = c.save();
            c.translate(inset, 0);
            c.scale(scale, scale);
            float height = getHeight() / scale;
            if (kind == 0) heading(c);
            if (kind == 1) {
                InkSnapshot.Task task = selectedTask();
                if (task != null) reading(c, task, height);
                else if (data != null && !data.tasks.isEmpty()) work(c, height);
                else idle(c, height);
            }
            if (kind == 2 && height > 1 && data != null) stats(c, height);
            c.restoreToCount(save);
        }

        private void font(float size, boolean strong, int color) {
            paint.setColor(color);
            paint.setTypeface(strong ? bold : regular);
            paint.setTextSize(size);
            paint.setStyle(Paint.Style.FILL);
        }

        private float text(Canvas c, String value, float x, float y, float width, float size,
                           boolean strong, int color, boolean right) {
            if (width <= 0 || value.isEmpty()) return 0;
            font(size, strong, color);
            String fit = TextUtils.ellipsize(value, paint, width, TextUtils.TruncateAt.END).toString();
            float length = paint.measureText(fit);
            c.drawText(fit, right ? x - length : x, y - (paint.ascent() + paint.descent()) / 2, paint);
            return length;
        }

        private void line(Canvas c, float y, float thickness) {
            paint.setColor(BLACK);
            c.drawRect(LEFT, y, RIGHT, y + thickness, paint);
        }

        private StaticLayout lines(String value, int width, int count, int size, boolean strong) {
            font(size, strong, BLACK);
            StaticLayout.Builder builder = StaticLayout.Builder.obtain(value, 0, value.length(), paint, width)
                .setAlignment(Layout.Alignment.ALIGN_NORMAL).setIncludePad(false).setLineSpacing(4, 1f)
                .setBreakStrategy(Layout.BREAK_STRATEGY_SIMPLE).setMaxLines(count);
            if (count != Integer.MAX_VALUE) builder.setEllipsize(TextUtils.TruncateAt.END);
            return builder.build();
        }

        private void heading(Canvas c) {
            String clock = data == null || data.clock.isEmpty() ? "–:–" : data.clock;
            font(94, true, BLACK);
            float size = Math.min(94, 94 * 277 / Math.max(1, paint.measureText(clock)));
            text(c, clock, LEFT - 3, 74, 281, size, true, BLACK, false);
            if (data != null) {
                String date = data.date + "    " + data.weekday;
                String weather = data.weather + (data.tempRange.isEmpty() ? "" : "    " + data.tempRange);
                String info = !notice.isEmpty() ? notice : weather;
                text(c, date, 339, info.isEmpty() ? 74 : 50, 300, 27, true, BLACK, false);
                text(c, info, 339, 103, 386, 23, false, BLACK, false);
            }
            paint.setColor(BLACK);
            for (int i = 0; i < 3; i++) c.drawCircle(RIGHT - i * 16 - 5, 50, 4.5f, paint);
            line(c, 150, 4);
        }

        private String state(String value) {
            switch (value) {
                case "approval": return "待审批";
                case "question": return "待回答";
                case "error": return "出错";
                case "working": return "进行中";
                case "done": return "已完成";
                case "idle": return "空闲";
                default: return "状态未知";
            }
        }

        private void identity(Canvas c, InkSnapshot.Task task) {
            String label = state(task.state);
            font(23, true, BLACK);
            float w = paint.measureText(label) + 32;
            c.drawRoundRect(LEFT, 31, LEFT + w, 78, 5, 5, paint);
            text(c, label, LEFT + 16, 54, w, 23, true, WHITE, false);
            float agent = LEFT + w + 20;
            float project = agent + text(c, task.name, agent, 54, 208, 27, true, BLACK, false) + 16;
            String duration = duration(task.minutes);
            float time = text(c, duration, RIGHT, 54, 152, 23, false, BLACK, true);
            text(c, task.project, project, 54, RIGHT - project - time - 16, 22, false, GRAY, false);
        }

        private void work(Canvas c, float height) {
            int count = data.tasks.size(), row = rowHeight(count);
            boolean monitor = count == 1 && load != null && height >= 444;
            float first = height - row * (count - 1) - (monitor ? 96 : 0);
            InkSnapshot.Task task = data.tasks.get(0);
            identity(c, task);
            boolean hero = first >= 340;
            int titleWidth = hero ? 526 : SPACE;
            if (hero && mark.available())
                mark.draw(c, RIGHT - 132, 110, 132, BLACK, WHITE, "agent_status", task.state, 0, false, 1f);
            String title = !task.title.isEmpty() ? task.title : !task.detail.isEmpty() ? task.detail : state(task.state);
            int size = hero ? 44 : 33;
            StaticLayout titleLines = lines(title, titleWidth, hero ? 2 : 1, size, true);
            float y = hero ? 109 : 95;
            int saved = c.save();
            c.translate(LEFT, y);
            titleLines.draw(c);
            c.restoreToCount(saved);
            y += titleLines.getHeight() + (hero ? 26 : 12);
            float bottom = first - (task.progress.isEmpty() ? 24 : 78);
            if (!task.detail.isEmpty() && !task.detail.equals(title) && bottom - y > 27) {
                int detailWidth = hero && y < 240 ? titleWidth : SPACE - 40;
                int fontSize = hero ? 28 : 24;
                int rows = Math.max(1, Math.min(8, (int) ((bottom - y) / (fontSize * 1.45f))));
                StaticLayout detail = lines(task.detail, detailWidth, rows, fontSize, false);
                saved = c.save();
                c.translate(LEFT, y);
                detail.draw(c);
                c.restoreToCount(saved);
            }
            if (!task.progress.isEmpty()) {
                float end = LEFT + text(c, task.progress, LEFT, first - 45, SPACE - 80, 24, true, GRAY, false);
                if (task.total > 0) {
                    float start = end + 26, width = RIGHT - 60 - start;
                    paint.setColor(BLACK);
                    c.drawRect(start, first - 46, start + width, first - 44, paint);
                    c.drawRect(start, first - 51, start + width * task.completed / task.total, first - 39, paint);
                }
            }
            chevron(c, RIGHT - 13, first - 45, 1);
            if (monitor) monitor(c, height - 96);
            for (int i = 1; i < count; i++) {
                InkSnapshot.Task item = data.tasks.get(i);
                float top = first + (i - 1) * row;
                line(c, top, 1.4f);
                float center = top + row / 2f;
                if (row >= 76) {
                    float across = LEFT + text(c, item.name, LEFT, center - 17, 242, 22, true, BLACK, false) + 15;
                    text(c, item.project, across, center - 17, RIGHT - across - 175, 20, false, GRAY, false);
                    text(c, item.title.isEmpty() ? item.detail : item.title, LEFT, center + 15, 510, 25, true, BLACK, false);
                    text(c, state(item.state), RIGHT, center - 17, 155, 22, true, BLACK, true);
                    text(c, duration(item.minutes), RIGHT, center + 15, 166, 21, false, GRAY, true);
                } else {
                    text(c, item.name, LEFT, center, 159, 22, true, BLACK, false);
                    text(c, item.title.isEmpty() ? item.detail : item.title, 215, center, 375, 23, false, BLACK, false);
                    text(c, state(item.state), RIGHT, center, 124, 22, true, BLACK, true);
                }
            }
        }

        private void monitor(Canvas c, float top) {
            line(c, top, 1.5f);
            gauge(c, LEFT, top + 46, "Mac CPU", load.cpu, load.cpuTrend);
            gauge(c, 398, top + 46, "内存", load.memory, load.memoryTrend);
        }

        private void gauge(Canvas c, float x, float y, String label, int percent, int[] trend) {
            text(c, label, x, y, 110, 22, true, BLACK, false);
            text(c, percent < 0 ? "—" : percent + "%", x + 170, y, 72, 22, false, BLACK, true);
            for (int i = 0; i < trend.length; i++) {
                if (trend[i] < 0) continue;
                float left = x + 183 + i * 8;
                c.drawRect(left, y + 20 - Math.max(2, trend[i] * .48f), left + 5, y + 20, paint);
            }
        }

        private void chevron(Canvas c, float x, float y, int direction) {
            paint.setColor(BLACK);
            paint.setStrokeWidth(3.5f);
            c.drawLine(x, y - 11, x + 10 * direction, y, paint);
            c.drawLine(x, y + 11, x + 10 * direction, y, paint);
        }

        private void reading(Canvas c, InkSnapshot.Task task, float height) {
            identity(c, task);
            String heading = task.title.isEmpty() ? task.project : task.title;
            String message = heading;
            if (!task.detail.isEmpty() && !task.detail.equals(heading))
                message += (message.isEmpty() ? "" : "\n\n") + task.detail;
            if (!task.progress.isEmpty()) message += "\n\n" + task.progress;
            StaticLayout layout = lines(message, SPACE, Integer.MAX_VALUE, 32, false);
            int perPage = Math.max(1, (int) ((height - 224) / layout.getLineBottom(0)));
            pageCount = (layout.getLineCount() + perPage - 1) / perPage;
            page = Math.min(page, pageCount - 1);
            int top = layout.getLineTop(page * perPage);
            int end = layout.getLineTop(Math.min((page + 1) * perPage, layout.getLineCount()));
            int saved = c.save();
            c.clipRect(LEFT, 112, RIGHT, Math.min(112 + end - top, height - 96));
            c.translate(LEFT, 112 - top);
            layout.draw(c);
            c.restoreToCount(saved);
            line(c, height - 88, 2);
            chevron(c, LEFT + 12, height - 45, -1);
            text(c, "返回", LEFT + 30, height - 45, 110, 25, true, BLACK, false);
            if (pageCount > 1) {
                if (page > 0) chevron(c, RIGHT - 200, height - 45, -1);
                text(c, (page + 1) + " / " + pageCount, RIGHT - 57, height - 45, 128, 25, true, BLACK, true);
                if (page + 1 < pageCount) chevron(c, RIGHT - 13, height - 45, 1);
            }
        }

        private void idle(Canvas c, float height) {
            String line = notice, sub = "";
            if (data != null) {
                if (data.locked) line = "已锁屏";
                else if (!data.fresh || "offline".equals(data.mode) || "unknown".equals(data.mode))
                    line = "来源暂不可用";
                else if ("recap".equals(data.mode) || "away".equals(data.mode)) {
                    line = "away".equals(data.mode) ? "已离开" : "离开期间";
                    if (data.awayMinutes >= 0) sub = duration(data.awayMinutes) + "    ";
                    if (data.awayDone >= 0) sub += "完成 " + data.awayDone + " 项    ";
                    if (data.needsYou >= 0) sub += "待处理 " + data.needsYou + " 项";
                } else if (data.paused) line = "已暂停";
                else if ("quiet".equals(data.mode)) line = "静默";
                else if ("idle".equals(data.mode)) line = "空闲";
                else line = "暂无可显示的任务";
            }
            if (data != null && data.day != null && data.fresh && height > 400
                && !data.mode.equals("unknown") && !data.mode.equals("offline")) {
                float h = height - (load == null ? 0 : 96);
                float mid = h / 2;
                text(c, line, LEFT, mid - (sub.isEmpty() ? 0 : 32), 266, line.length() > 4 ? 29 : 48, true, BLACK, false);
                if (!sub.isEmpty()) {
                    StaticLayout summary = lines(sub.trim(), 252, 4, 22, false);
                    int saved = c.save();
                    c.translate(LEFT, mid + 16);
                    summary.draw(c);
                    c.restoreToCount(saved);
                }
                calendar(c, h);
                if (load != null) monitor(c, height - 96);
                return;
            }
            float mid = height / 2;
            if (mark.available()) mark.draw(c, RIGHT - 198, mid - 100, 190, BLACK, WHITE,
                "agent_status", "idle", 0, false, 1f);
            text(c, line, LEFT, mid - (sub.isEmpty() ? 0 : 37), 466, line.length() > 6 ? 42 : 62, true, BLACK, false);
            text(c, sub, LEFT, mid + 39, 471, 22, false, GRAY, false);
        }

        private void calendar(Canvas c, float height) {
            int offset = data.day.withDayOfMonth(1).getDayOfWeek().getValue() - 1;
            int days = data.day.lengthOfMonth(), rows = (offset + days + 6) / 7;
            float step = Math.min(54, (height - 45) / (rows + 1));
            float top = (height - rows * step) / 2;
            for (int col = 0; col < 7; col++)
                centered(c, "一二三四五六日".substring(col, col + 1), 343 + 59 * col, top, 22, true, BLACK);
            for (int d = 1; d <= days; d++) {
                int index = offset + d - 1;
                float x = 343 + 59 * (index % 7), y = top + step * (1 + index / 7);
                boolean today = d == data.day.getDayOfMonth();
                if (today) {
                    paint.setColor(BLACK);
                    c.drawCircle(x, y, Math.min(23, step / 2), paint);
                }
                centered(c, Integer.toString(d), x, y, 23, today, today ? WHITE : BLACK);
            }
        }

        private void centered(Canvas c, String label, float x, float y, float size, boolean strong, int color) {
            font(size, strong, color);
            c.drawText(label, x - paint.measureText(label) / 2, y - (paint.ascent() + paint.descent()) / 2, paint);
        }

        private float metric(Canvas c, String part, float x, float y, String unit, int size) {
            float number = text(c, part, x, y, 313, size, true, BLACK, false);
            float end = x + number + 9;
            return end + text(c, unit, end, y + 9, 68, 23, false, BLACK, false) + 15;
        }

        private void stats(Canvas c, float height) {
            line(c, 0, 4);
            if (!data.statsLive || data.completed < 0 && data.minutes < 0) {
                text(c, "今日统计暂不可用", LEFT, 74, SPACE, 25, false, GRAY, false);
                return;
            }
            int split = 343, x = split + 42;
            paint.setColor(BLACK);
            c.drawRect(split, 32, split + 2, 131, paint);
            text(c, "今日完成", LEFT, 46, 260, 24, false, BLACK, false);
            text(c, "工作时长", x, 46, 260, 24, false, BLACK, false);
            String completed = value(data.completed);
            metric(c, completed, LEFT, 105, data.completed >= 0 ? "项" : "", completed.length() > 6 ? 32 : 59);
            int m = data.minutes;
            if (m < 60) metric(c, value(m), x, 105, m < 0 ? "" : "分钟", 59);
            else {
                int size = m >= 6000 ? 44 : 56;
                float next = metric(c, String.valueOf(m / 60), x, 105, "小时", size);
                if (m % 60 > 0) metric(c, String.valueOf(m % 60), next, 105, "分钟", size);
            }
            List<InkSnapshot.Source> sources = data.sources;
            if (sources.isEmpty()) return;
            line(c, 157, 1.5f);
            int n = Math.min(sources.size(), Math.max(1, (int) ((height - 163) / 31)));
            int longest = Math.max(sources.get(0).minutes, 1);
            float row = (height - 175) / n;
            for (int i = 0; i < n; i++) {
                InkSnapshot.Source source = sources.get(i);
                float center = 161 + row * (i + .5f);
                text(c, source.name, LEFT, center, 196, 23, true, BLACK, false);
                if (source.minutes > 0) {
                    paint.setColor(BLACK);
                    c.drawRect(245, center - 6, 245 + Math.max(4, 174f * source.minutes / longest), center + 6, paint);
                }
                String count = source.completed < 0 ? "—" : source.completed + " 项";
                text(c, count, 532, center, 107, 22, false, BLACK, true);
                text(c, duration(source.minutes), RIGHT, center, 184, 22, false, BLACK, true);
            }
        }

        private String value(int n) { return n < 0 ? "—" : Integer.toString(n); }

        private String duration(int minutes) {
            if (minutes < 0) return "";
            if (minutes == 0) return "不足 1 分钟";
            if (minutes < 60) return minutes + " 分钟";
            return (minutes / 60) + " 小时" + (minutes % 60 == 0 ? "" : " " + minutes % 60 + " 分");
        }
    }
}
