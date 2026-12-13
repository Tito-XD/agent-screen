package cafe.tito.agentscreen;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.drawable.BitmapDrawable;
import android.os.SystemClock;
import android.view.animation.Interpolator;
import android.view.animation.PathInterpolator;
import android.widget.ImageView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;

/** Stable session tiles animate at the Android display cadence, independently of PNG delivery. */
class TileDisplayView extends ImageView {
    private static final long MOVE_MS = 360;
    private static final long ENTER_MS = 260;
    private static final long EXIT_MS = 200;
    private static final long CONTENT_MS = 180;
    private static final Interpolator EASE = new PathInterpolator(0.2f, 0.8f, 0.2f, 1f);
    private final Map<String, Tile> active = new LinkedHashMap<>();
    private final List<Tile> leaving = new ArrayList<>();
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.FILTER_BITMAP_FLAG);
    private Bitmap latest;
    private int sourceSize;
    private boolean tiled;
    private boolean animations = true;
    private long transitionDraws;
    private String cachedHeader;
    private int cachedSize;
    private List<Slot> cachedSlots;

    TileDisplayView(Context context) { super(context); }

    void submitFrame(Bitmap bitmap, String header, boolean animate) {
        setAnimationsEnabled(animate);
        if (bitmap != null) {
            latest = bitmap;
            BitmapDrawable drawable = new BitmapDrawable(getResources(), bitmap);
            drawable.setFilterBitmap(true);
            setImageDrawable(drawable);
        }
        if (latest == null) return;
        List<Slot> slots;
        if (header != null && header.equals(cachedHeader) && cachedSize == latest.getWidth()
            && latest.getWidth() == latest.getHeight()) slots = cachedSlots;
        else {
            slots = parseSlots(header, latest);
            cachedHeader = header;
            cachedSize = latest.getWidth();
            cachedSlots = slots;
        }
        if (slots == null) {
            active.clear();
            leaving.clear();
            tiled = false;
            invalidate();
            return;
        }
        long now = SystemClock.uptimeMillis();
        if (sourceSize != latest.getWidth()) {
            active.clear();
            leaving.clear();
        }
        sourceSize = latest.getWidth();
        tiled = true;
        Set<String> ids = new HashSet<>();
        for (Slot slot : slots) ids.add(slot.id);
        Iterator<Map.Entry<String, Tile>> existing = active.entrySet().iterator();
        while (existing.hasNext()) {
            Tile tile = existing.next().getValue();
            if (!ids.contains(tile.slot.id)) {
                if (animations) {
                    tile.from.set(tile.position(now));
                    tile.destination.set(tile.from);
                    tile.exitAlpha = tile.alpha(now);
                    tile.exitedAt = now;
                    leaving.add(tile);
                }
                existing.remove();
            }
        }
        // Rapid source replacement must not retain an unbounded set of older full-frame textures.
        while (leaving.size() > 4) leaving.remove(0);
        for (Slot slot : slots) {
            Tile tile = active.get(slot.id);
            if (tile == null) {
                for (Iterator<Tile> exits = leaving.iterator(); exits.hasNext();) {
                    if (exits.next().slot.id.equals(slot.id)) exits.remove();
                }
                tile = new Tile(slot, latest, now, animations);
                active.put(slot.id, tile);
            } else {
                if (!tile.slot.rect.equals(slot.rect)) {
                    tile.from.set(tile.position(now));
                    tile.destination.set(slot.rect);
                    tile.movedAt = animations ? now : 0;
                }
                if (!tile.slot.semantic.equals(slot.semantic) && animations) {
                    tile.previous = tile.bitmap;
                    tile.previousSource = new Rect(tile.slot.rect);
                    tile.contentAt = now;
                }
                tile.slot = slot;
                tile.bitmap = latest;
            }
        }
        if (!animations) finishTransitions();
        invalidate();
    }

    void setAnimationsEnabled(boolean enabled) {
        if (animations == enabled) return;
        animations = enabled;
        if (!enabled) finishTransitions();
    }

    void finishTransitions() {
        leaving.clear();
        for (Tile tile : active.values()) {
            tile.from.set(tile.destination);
            tile.movedAt = 0;
            tile.enteredAt = 0;
            tile.contentAt = 0;
            tile.previous = null;
            tile.previousSource = null;
        }
        invalidate();
    }

    void clearFrames() {
        latest = null;
        active.clear();
        leaving.clear();
        tiled = false;
        sourceSize = 0;
        cachedHeader = null;
        cachedSlots = null;
        setImageDrawable(null);
    }

    long getTransitionDraws() { return transitionDraws; }

    int getActiveTransitions() {
        long now = SystemClock.uptimeMillis();
        int count = leaving.size();
        for (Tile tile : active.values()) if (tile.changing(now)) count++;
        return count;
    }

    @Override protected void onDraw(Canvas canvas) {
        if (!tiled || latest == null || sourceSize < 1) {
            super.onDraw(canvas);
            return;
        }
        long now = SystemClock.uptimeMillis();
        float scale = Math.min((float) getWidth() / sourceSize, (float) getHeight() / sourceSize);
        int saved = canvas.save();
        canvas.translate((getWidth() - sourceSize * scale) / 2f, (getHeight() - sourceSize * scale) / 2f);
        canvas.scale(scale, scale);
        boolean changing = false;
        for (Iterator<Tile> iterator = leaving.iterator(); iterator.hasNext();) {
            Tile tile = iterator.next();
            if (now - tile.exitedAt >= EXIT_MS) { iterator.remove(); continue; }
            drawTile(canvas, tile, now, true);
            changing = true;
        }
        for (Tile tile : active.values()) {
            drawTile(canvas, tile, now, false);
            changing |= tile.changing(now);
        }
        canvas.restoreToCount(saved);
        if (changing) {
            transitionDraws++;
            postInvalidateOnAnimation();
        }
    }

    private void drawTile(Canvas canvas, Tile tile, long now, boolean exiting) {
        RectF destination = tile.position(now);
        float alpha = tile.alpha(now);
        float appearance = tile.enteredAt == 0 ? 1f : EASE.getInterpolation(progress(now, tile.enteredAt, ENTER_MS));
        float tileScale = 0.97f + 0.03f * appearance;
        if (exiting) {
            float exit = progress(now, tile.exitedAt, EXIT_MS);
            float eased = exit * exit;
            alpha = tile.exitAlpha * (1f - eased);
            tileScale *= 1f - 0.025f * eased;
            destination.offset(0, -sourceSize * 0.012f * eased);
        }
        int saved = canvas.save();
        canvas.scale(tileScale, tileScale, destination.centerX(), destination.centerY());
        if (tile.previous != null && tile.contentAt != 0) {
            float cross = progress(now, tile.contentAt, CONTENT_MS);
            cross = cross * cross * (3f - 2f * cross);
            drawTexture(canvas, tile.previous, tile.previousSource, destination, alpha);
            drawTexture(canvas, tile.bitmap, tile.slot.rect, destination, alpha * cross);
            if (cross >= 1f) {
                tile.previous = null;
                tile.previousSource = null;
                tile.contentAt = 0;
            }
        } else {
            drawTexture(canvas, tile.bitmap, tile.slot.rect, destination, alpha);
        }
        canvas.restoreToCount(saved);
    }

    private void drawTexture(Canvas canvas, Bitmap bitmap, Rect source, RectF target, float alpha) {
        if (bitmap == null || source == null || alpha <= 0) return;
        paint.setAlpha(Math.max(0, Math.min(255, Math.round(alpha * 255))));
        canvas.drawBitmap(bitmap, source, target, paint);
    }

    private static float progress(long now, long start, long duration) {
        return Math.max(0f, Math.min(1f, (float) (now - start) / duration));
    }

    private static List<Slot> parseSlots(String header, Bitmap bitmap) {
        if (header == null || header.length() > 16384 || bitmap.getWidth() != bitmap.getHeight()) return null;
        try {
            JSONObject data = new JSONObject(header);
            if (data.optInt("v", 0) != 1 || data.getInt("size") != bitmap.getWidth()) return null;
            JSONArray entries = data.getJSONArray("slots");
            if (entries.length() < 1 || entries.length() > 4) return null;
            List<Slot> result = new ArrayList<>();
            Set<String> ids = new HashSet<>();
            for (int i = 0; i < entries.length(); i++) {
                JSONObject entry = entries.getJSONObject(i);
                String id = entry.getString("id");
                if (id.length() < 1 || id.length() > 256 || !ids.add(id)) return null;
                int x = entry.getInt("x"), y = entry.getInt("y"), w = entry.getInt("w"), h = entry.getInt("h");
                int size = bitmap.getWidth();
                if (x < 0 || y < 0 || w < 1 || h < 1 || x > size - w || y > size - h) return null;
                Rect rect = new Rect(x, y, x + w, y + h);
                for (Slot previous : result) if (Rect.intersects(previous.rect, rect)) return null;
                String semantic = entry.optString("state", "") + "\u0000"
                    + entry.optString("request_id", "") + "\u0000" + entry.optString("content_id", "");
                result.add(new Slot(id, semantic, rect));
            }
            return result;
        } catch (Exception ignored) {
            return null;
        }
    }

    private static final class Slot {
        final String id;
        final String semantic;
        final Rect rect;
        Slot(String id, String semantic, Rect rect) { this.id = id; this.semantic = semantic; this.rect = rect; }
    }

    private static final class Tile {
        Slot slot;
        Bitmap bitmap;
        Bitmap previous;
        Rect previousSource;
        final RectF from;
        final RectF destination;
        long movedAt;
        long enteredAt;
        long contentAt;
        long exitedAt;
        float exitAlpha = 1f;

        Tile(Slot slot, Bitmap bitmap, long now, boolean animate) {
            this.slot = slot;
            this.bitmap = bitmap;
            destination = new RectF(slot.rect);
            from = new RectF(destination);
            if (animate) {
                enteredAt = now;
                movedAt = now;
                from.offset(0, bitmap.getWidth() * 0.025f);
            }
        }

        RectF position(long now) {
            if (movedAt == 0) return new RectF(destination);
            float value = EASE.getInterpolation(progress(now, movedAt, MOVE_MS));
            return new RectF(from.left + (destination.left - from.left) * value,
                from.top + (destination.top - from.top) * value,
                from.right + (destination.right - from.right) * value,
                from.bottom + (destination.bottom - from.bottom) * value);
        }

        float alpha(long now) { return enteredAt == 0 ? 1f : EASE.getInterpolation(progress(now, enteredAt, ENTER_MS)); }

        boolean changing(long now) {
            return movedAt != 0 && now - movedAt < MOVE_MS || enteredAt != 0 && now - enteredAt < ENTER_MS
                || contentAt != 0 && now - contentAt < CONTENT_MS;
        }
    }
}
