package cafe.tito.agentscreen;

import android.graphics.Canvas;
import android.graphics.Paint;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Unmask the original MiSans pixels using the renderer's grapheme boundaries. */
final class TextAnimation {
    // Same timing as rust-backend/src/render/reveal.rs.
    private static final int GRAPHEME_MS = 65, BLINK_MS = 280;
    private static final int BACKGROUND = 0x0E100F;
    final String id;
    private final int[][] lines;
    private final int foreground, duration, cursorWidth, cursorInset, cursorLimit;
    private final Paint paint = new Paint(0);

    private TextAnimation(String id, int[][] lines, int count, int color, int size) {
        this.id = id;
        this.lines = lines;
        foreground = color;
        duration = count * GRAPHEME_MS;
        cursorWidth = Math.max(1, Math.round(size * 3f / 240));
        cursorInset = Math.round(size * 2f / 240);
        cursorLimit = Math.round(size * 224f / 240);
    }

    static TextAnimation parse(JSONObject spec, int size) throws JSONException {
        if (spec == null) return null;
        String id = spec.getString("id");
        if (size < 60 || size > 1440 || id.length() != 24 || !id.matches("[0-9a-f]+"))
            throw new JSONException("Invalid text region");
        JSONArray fg = spec.getJSONArray("fg");
        if (fg.length() != 3) throw new JSONException("Invalid cursor color");
        int color = 0;
        for (int i = 0; i < 3; i++) color = (color << 8) | integer(fg, i, 0, 255);
        JSONArray rows = spec.getJSONArray("lines");
        if (rows.length() < 1 || rows.length() > 4) throw new JSONException("Invalid line count");
        int[][] lines = new int[rows.length()][];
        int count = 0;
        for (int i = 0; i < lines.length; i++) {
            // [top, bottom, x0, x1, ... xn] in physical pixels relative to the tile.
            JSONArray values = rows.getJSONArray(i);
            int units = values.length() - 3;
            if (units < 1 || units > 200 - count) throw new JSONException("Invalid grapheme count");
            count += units;
            int[] row = lines[i] = new int[values.length()];
            row[0] = integer(values, 0, i == 0 ? 0 : lines[i - 1][0], size - 1);
            row[1] = integer(values, 1, row[0] + 1, size);
            for (int j = 2; j < row.length; j++)
                row[j] = integer(values, j, j == 2 ? 0 : row[j - 1], size);
        }
        return new TextAnimation(id, lines, count, color, size);
    }

    private static int integer(JSONArray values, int index, int min, int max) throws JSONException {
        Object value = values.get(index);
        if (value instanceof Number) {
            int n = ((Number) value).intValue();
            if (n >= min && n <= max && n == ((Number) value).doubleValue()) return n;
        }
        throw new JSONException("Invalid text geometry");
    }

    boolean active(long elapsedMs) {
        return elapsedMs < duration + 4L * BLINK_MS;
    }

    // Canvas is already translated and scaled into the current tile. No
    // allocations or Unicode layout work occur on the animation path.
    void draw(Canvas canvas, long elapsedMs, int alpha) {
        if (alpha <= 0 || !active(elapsedMs)) return;
        int opacity = Math.min(alpha, 255) << 24;
        int time = (int) Math.max(0L, elapsedMs);
        if (time >= duration && ((time - duration) / BLINK_MS) % 2 != 0) return;
        int remaining = Math.min(time, duration) / GRAPHEME_MS;
        int[] current = lines[lines.length - 1];
        int x = current[current.length - 1];
        paint.setColor(opacity | BACKGROUND);
        for (int[] row : lines) {
            int count = row.length - 3;
            if (remaining < count) {
                int left = row[2 + Math.max(0, remaining)];
                canvas.drawRect(left, row[0], row[row.length - 1], row[1], paint);
                if (remaining >= 0) {
                    current = row;
                    x = left;
                }
            }
            remaining -= count;
        }
        paint.setColor(opacity | foreground);
        x = Math.min(x, cursorLimit);
        canvas.drawRect(x, current[0] + cursorInset, x + cursorWidth, current[1], paint);
    }
}
