package cafe.tito.agentscreen;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;

import org.json.JSONException;
import org.json.JSONObject;

/** A single decoded sheet shared by every animation tick. Coordinates are tile-local. */
final class PetAnimation {
    private final Bitmap sheet;
    private final int width, height, columns, frames, frameMs;
    private final Rect source = new Rect();
    private final Rect target;
    private final Paint paint = new Paint();

    private PetAnimation(Bitmap sheet, int size, int width, int height, int columns,
                         int frames, int frameMs) {
        this.sheet = sheet;
        this.width = width;
        this.height = height;
        this.columns = columns;
        this.frames = frames;
        this.frameMs = frameMs;
        paint.setFilterBitmap(false);
        // Match the 240-unit layout of render/scenes.rs without an intermediate bitmap.
        double scale = 228.0 / Math.max(width, height);
        int w = (int) Math.round(width * scale), h = (int) Math.round(height * scale);
        double density = size / 240.0;
        int x = (int) Math.round(((240 - w) / 2) * density);
        int y = (int) Math.round(((240 - h) / 2) * density);
        target = new Rect(x, y, x + Math.max(1, (int) Math.round(w * density)),
            y + Math.max(1, (int) Math.round(h * density)));
    }

    private static int bounded(JSONObject spec, String key, int min, int max) throws JSONException {
        Object value = spec.get(key);
        if (value instanceof Integer || value instanceof Long) {
            long number = ((Number) value).longValue();
            if (number >= min && number <= max) return (int) number;
        }
        throw new JSONException("Invalid pet " + key);
    }

    static PetAnimation parse(JSONObject spec, Bitmap sheet, int size) throws JSONException {
        if (spec == null || sheet == null || sheet.isRecycled() || size < 1 || size > 1440
            || !(spec.opt("id") instanceof String) || !spec.getString("id").matches("[0-9a-f]{64}"))
            throw new JSONException("Invalid pet sheet");
        int width = bounded(spec, "frame_width", 1, 240);
        int height = bounded(spec, "frame_height", 1, 240);
        int frames = bounded(spec, "frames", 1, 120);
        int columns = bounded(spec, "columns", 1, Math.min(16, frames));
        int frameMs = bounded(spec, "frame_ms", 20, 10000);
        int atlasWidth = columns * width;
        int atlasHeight = ((frames + columns - 1) / columns) * height;
        if (atlasWidth > 2048 || atlasHeight > 2048 || 4L * atlasWidth * atlasHeight > 6 * 1024 * 1024
            || sheet.getWidth() != atlasWidth || sheet.getHeight() != atlasHeight)
            throw new JSONException("Invalid pet dimensions");
        return new PetAnimation(sheet, size, width, height, columns, frames, frameMs);
    }

    int frameCount() { return frames; }

    int frameIndex(long timeMs) {
        return (int) ((Math.max(0L, timeMs) / frameMs) % frames);
    }

    void draw(Canvas canvas, long timeMs, int alpha) {
        if (alpha <= 0 || sheet.isRecycled()) return;
        int frame = frameIndex(timeMs);
        int x = frame % columns * width, y = frame / columns * height;
        source.set(x, y, x + width, y + height);
        paint.setAlpha(Math.min(alpha, 255));
        canvas.drawBitmap(sheet, source, target, paint);
    }
}
