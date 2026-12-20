package cafe.tito.agentscreen;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.view.View;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.time.OffsetDateTime;

/** Offline screenshots only. Accepts a scene name, never a payload or endpoint. */
public final class MainActivity extends Activity {
    private InkBoard board;

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        try { InkSnapshotCheck.main(new String[0]); }
        catch (JSONException badFixture) { throw new AssertionError(badFixture); }
        board = new InkBoard(this, () -> {});
        setContentView(board);
        immersive();
        show(getIntent());
    }

    private void immersive() {
        getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
            | View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
            | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
            | View.SYSTEM_UI_FLAG_LAYOUT_STABLE);
    }

    @Override public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (focused) immersive();
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        show(intent);
    }

    private void show(Intent intent) {
        try {
            board.show(InkSnapshot.parse(snapshot(intent.getStringExtra("scene"))));
        } catch (JSONException invalid) {
            throw new IllegalStateException("Invalid Ink preview fixture", invalid);
        }
    }

    private static JSONObject task(String source, String project, String state, String title,
                                   String detail, int minutes) throws JSONException {
        return new JSONObject().put("source", source).put("session_id", "sample-" + source)
            .put("project", project).put("state", state).put("title", title)
            .put("detail_kind", "working".equals(state) ? "step" : state)
            .put("detail_id", "sample-detail-" + source).put("detail", detail)
            .put("elapsed_seconds", minutes * 60);
    }

    private static JSONObject usage(int completed, int minutes) throws JSONException {
        return new JSONObject().put("completed", completed).put("seconds", minutes * 60);
    }

    private static JSONObject snapshot(String scene) throws JSONException {
        boolean idle = "idle".equals(scene), offline = "offline".equals(scene);
        boolean hidden = "hidden".equals(scene), dense = "dense".equals(scene);
        JSONArray pages = new JSONArray();
        if (!idle && !offline) {
            pages.put(task("codex", "纸间", "working", "墨水屏版适配",
                "校对竖屏任务卡的中文换行和页边距", 18)
                .put("progress", new JSONObject().put("kind", "plan").put("completed", 3).put("total", 5)));
        }
        if ("multi".equals(scene) || dense) {
            pages.put(task("claude", "步道地图", "approval", "更新离线地图和路线索引",
                "需要将新版地图写入离线目录，并替换上周生成的路线索引。已收藏的地点和手写笔记都会保留。是否继续？", 12));
            pages.put(task("workbuddy", "读书会", "working", "整理四月书单",
                "合并同一本书的不同译本", 7));
            pages.put(task("opencode", "慢行日历", "done", "修复跨日行程排序", "", 6));
        }
        if (dense) {
            pages.put(task("antigravity", "声景", "question", "导出海岸录音集",
                "音轨按录制日期还是地点分组？", 3));
            pages.put(task("kimi", "植物图鉴", "error", "校对春季花期表",
                "缺少三月的观测记录", 2));
        }
        JSONObject sources = new JSONObject().put("codex", usage(7, 51)).put("claude", usage(4, 33))
            .put("opencode", usage(3, 19)).put("workbuddy", usage(2, 13));
        JSONObject stats = new JSONObject().put("completed_today", 16)
            .put("today_seconds", 83 * 60).put("per_source", sources);
        JSONObject weather = new JSONObject().put("enabled", true).put("usable", true).put("fresh", true)
            .put("city", new JSONObject().put("name", "鹭川"))
            .put("current", new JSONObject().put("condition", "晴").put("temperature_c", 22))
            .put("daily", new JSONObject().put("temp_min_c", 16).put("temp_max_c", 25));
        long now = OffsetDateTime.parse("2026-05-20T09:41:00+08:00").toEpochSecond();
        JSONArray history = new JSONArray();
        for (int i = 0; i < 18; i++) history.put(new JSONObject().put("at", now - 170 + i * 10)
            .put("cpu", 9 + i * 13 % 36).put("memory", 54 + i % 7));
        JSONObject view = new JSONObject().put("mode", offline ? "offline" : idle ? "idle" : "work")
            .put("metrics", new JSONObject().put("cpu", 14).put("memory", 57).put("history", history))
            .put("now", now)
            .put("timezone", "Asia/Shanghai").put("source_fresh", !offline).put("statistics_live", !offline)
            .put("presence", new JSONObject().put("available", true).put("locked", hidden))
            .put("weather", weather).put("stats", stats).put("pages", pages);
        return new JSONObject().put("version", 1).put("view", view)
            .put("settings", new JSONObject().put("show_title", true));
    }
}
