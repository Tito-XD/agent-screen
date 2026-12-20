package cafe.tito.agentscreen;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.drawable.BitmapDrawable;
import android.os.SystemClock;
import android.view.Choreographer;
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
    private final Tile[] visible = new Tile[4];
    private final List<Tile> leaving = new ArrayList<>();
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.FILTER_BITMAP_FLAG);
    private Bitmap latest;
    private int sourceSize;
    private boolean tiled;
    private boolean animations = true;
    private long transitionDraws;
    private String cachedHeader;
    private int cachedSize;
    private Layout cachedLayout;
    private final DotAnimation dots;
    private final Choreographer frames = Choreographer.getInstance();
    private final Choreographer.FrameCallback tick = this::nextAnimationFrame;
    private boolean live, callbackPosted, legacyOnly;
    private final LinkedHashMap<String, Long> textStarts = new LinkedHashMap<>(128, .75f, true);
    private int dotTiles, skyTiles, petTiles, textTiles;
    private long skyDraws, petDraws, petChanges, textDraws, textMs;
    private long previousTextDrawMs = -1;
    private int previousPetFrame = -1;
    private PetAnimation pet;
    private boolean typing;
    private long dotDraws, animationTimeMs, lastDrawMs = -1, dueNanos;
    private long frameInterval = 1_000_000_000L / 30;

    TileDisplayView(Context context) {
        super(context);
        dots = new DotAnimation(context);
    }

    boolean supportsLocalDots() { return dots.available() && !legacyOnly; }
    boolean localMode() { return cachedLayout != null && cachedLayout.local; }
    boolean needsStream() { return !localMode() || cachedLayout.animated; }
    int localDotTiles() { return dotTiles; }
    long localDotDraws() { return dotDraws; }

    void animationDiagnostics(JSONObject out) throws org.json.JSONException {
        out.put("local_animation_mode", cachedLayout != null && cachedLayout.localAnimations);
        out.put("local_sky_tiles", skyTiles);
        out.put("local_sky_draws", skyDraws);
        out.put("local_pet_tiles", petTiles);
        out.put("local_pet_draws", petDraws);
        out.put("local_pet_changes", petChanges);
        out.put("local_text_tiles", textTiles);
        out.put("local_text_draws", textDraws);
        out.put("local_text_ms", textMs);
        out.put("local_text_active", typing && animations && live);
    }

    void setLive(boolean value) {
        if (live == value) return;
        live = value;
        previousTextDrawMs = -1;
        if (live) animationTimeMs = SystemClock.uptimeMillis();
        scheduleAnimation();
    }

    void setFrameRate(int fps) {
        long interval = 1_000_000_000L / (fps == 15 || fps == 60 ? fps : 30);
        if (frameInterval != interval) {
            frameInterval = interval;
            dueNanos = 0;
        }
    }

    private boolean shouldAnimate() {
        return live && animations && (dotTiles > 0 || skyTiles > 0 || typing
            || (pet != null && pet.frameCount() > 1)) && isAttachedToWindow()
            && getWindowVisibility() == VISIBLE && isShown();
    }

    private void scheduleAnimation() {
        boolean run = shouldAnimate();
        if (run == callbackPosted) return;
        callbackPosted = run;
        if (run) {
            frames.postFrameCallback(tick);
        } else {
            frames.removeFrameCallback(tick);
            dueNanos = 0;
        }
    }

    private void nextAnimationFrame(long frameNanos) {
        callbackPosted = false;
        if (!shouldAnimate()) return;
        // Pace against vsync timestamps, never against network arrivals. Skip
        // missed frames without resetting the 3.2-second animation phase.
        if (dueNanos == 0 || frameNanos + 1_000_000L >= dueNanos) {
            animationTimeMs = frameNanos / 1_000_000L;
            if (dueNanos == 0 || frameNanos - dueNanos >= frameInterval) dueNanos = frameNanos;
            dueNanos += frameInterval;
            // Keep the atlas at its authored speed. A pet-only scene doesn't
            // need to redraw identical pixels between two sprite changes.
            if (dotTiles > 0 || skyTiles > 0 || typing
                || (pet != null && pet.frameIndex(animationTimeMs) != previousPetFrame)) invalidate();
        }
        scheduleAnimation();
    }

    @Override protected void onWindowVisibilityChanged(int visibility) {
        super.onWindowVisibilityChanged(visibility);
        scheduleAnimation();
    }

    @Override protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        scheduleAnimation();
    }

    @Override protected void onDetachedFromWindow() {
        frames.removeFrameCallback(tick);
        callbackPosted = false;
        dueNanos = 0;
        super.onDetachedFromWindow();
    }

    void submitFrame(Bitmap bitmap, String header, PetLayers layers, boolean animate) {
        setAnimationsEnabled(animate);
        if (bitmap != null) {
            latest = bitmap;
            BitmapDrawable drawable = new BitmapDrawable(getResources(), bitmap);
            drawable.setFilterBitmap(true);
            setImageDrawable(drawable);
        }
        if (latest == null) return;
        boolean cached = header != null && header.equals(cachedHeader)
            && cachedSize == latest.getWidth() && latest.getWidth() == latest.getHeight();
        if (cached && cachedLayout != null) {
            // A 304 does not reset or redraw a tile. A clock tick or a new
            // background texture need not rebuild the session layout either.
            if (bitmap != null) {
                for (int i = 0; i < active.size(); i++) {
                    Tile tile = visible[i];
                    tile.bitmap = latest;
                    if (tile.slot.pet != null && layers != null) tile.slot.labels = layers.labels;
                }
                invalidate();
            }
            return;
        }
        if (!cached) {
            cachedLayout = parseSlots(header, latest, layers);
            cachedHeader = header;
            cachedSize = latest.getWidth();
            dotTiles = skyTiles = petTiles = textTiles = 0;
            pet = null;
            typing = false;
            if (cachedLayout != null) {
                long now = SystemClock.uptimeMillis();
                for (Slot slot : cachedLayout.slots) {
                    if (slot.dots != null) dotTiles++;
                    if (slot.sky != null && slot.sky.active()) skyTiles++;
                    if (slot.pet != null) {
                        pet = slot.pet;
                        petTiles++;
                    }
                    if (slot.text != null) {
                        textTiles++;
                        Long start = textStarts.get(slot.text.id);
                        if (start == null) {
                            start = now;
                            textStarts.put(slot.text.id, now);
                            if (textStarts.size() > 128) textStarts.remove(textStarts.keySet().iterator().next());
                        }
                        slot.textAt = start;
                        typing |= slot.text.active(now - start);
                    }
                }
            } else if (header != null) {
                // Invalid metadata: ask this host for complete PNGs on the next poll.
                legacyOnly = true;
            }
            scheduleAnimation();
        }
        if (cachedLayout == null) {
            active.clear();
            java.util.Arrays.fill(visible, null);
            leaving.clear();
            tiled = false;
            invalidate();
            return;
        }
        List<Slot> slots = cachedLayout.slots;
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
        java.util.Arrays.fill(visible, null);
        int next = 0;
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
                    tile.previousSlot = tile.slot;
                    tile.contentAt = now;
                }
                tile.slot = slot;
                tile.bitmap = latest;
            }
            visible[next++] = tile;
        }
        if (!animations) finishTransitions();
        invalidate();
    }

    void setAnimationsEnabled(boolean enabled) {
        if (animations == enabled) return;
        animations = enabled;
        if (!enabled) {
            typing = false;
            previousTextDrawMs = -1;
            finishTransitions();
        }
        scheduleAnimation();
    }

    void finishTransitions() {
        leaving.clear();
        for (Tile tile : active.values()) {
            tile.from.set(tile.destination);
            tile.movedAt = 0;
            tile.enteredAt = 0;
            tile.contentAt = 0;
            tile.previous = null;
            tile.previousSlot = null;
        }
        invalidate();
    }

    void clearFrames() {
        latest = null;
        active.clear();
        java.util.Arrays.fill(visible, null);
        leaving.clear();
        tiled = false;
        sourceSize = 0;
        cachedHeader = null;
        cachedLayout = null;
        live = false;
        legacyOnly = false;
        dotTiles = skyTiles = petTiles = textTiles = 0;
        typing = false;
        pet = null;
        previousPetFrame = -1;
        previousTextDrawMs = -1;
        textStarts.clear();
        scheduleAnimation();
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
        for (int i = 0; i < leaving.size();) {
            Tile tile = leaving.get(i);
            if (now - tile.exitedAt >= EXIT_MS) { leaving.remove(i); continue; }
            drawTile(canvas, tile, now, true);
            changing = true;
            i++;
        }
        for (int i = 0; i < active.size(); i++) {
            Tile tile = visible[i];
            drawTile(canvas, tile, now, false);
            changing |= tile.changing(now);
        }
        canvas.restoreToCount(saved);
        if (live && animations && animationTimeMs != lastDrawMs) {
            lastDrawMs = animationTimeMs;
            if (dotTiles > 0) dotDraws++;
            if (skyTiles > 0) skyDraws++;
            if (pet != null) {
                petDraws++;
                int frame = pet.frameIndex(animationTimeMs);
                if (previousPetFrame != frame) petChanges++;
                previousPetFrame = frame;
            }
            if (typing) {
                typing = false;
                for (int i = 0; i < active.size(); i++) {
                    Slot slot = visible[i].slot;
                    typing |= slot.text != null && slot.text.active(animationTimeMs - slot.textAt);
                }
                if (previousTextDrawMs >= 0) {
                    textDraws++;
                    textMs += animationTimeMs - previousTextDrawMs;
                }
                previousTextDrawMs = typing ? animationTimeMs : -1;
            } else previousTextDrawMs = -1;
        }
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
            drawTexture(canvas, tile.previous, tile.previousSlot, destination, alpha);
            drawTexture(canvas, tile.bitmap, tile.slot, destination, alpha * cross);
            if (cross >= 1f) {
                tile.previous = null;
                tile.previousSlot = null;
                tile.contentAt = 0;
            }
        } else {
            drawTexture(canvas, tile.bitmap, tile.slot, destination, alpha);
        }
        canvas.restoreToCount(saved);
    }

    private void drawTexture(Canvas canvas, Bitmap bitmap, Slot slot, RectF target, float alpha) {
        if (bitmap == null || slot == null || alpha <= 0) return;
        int saved = canvas.save();
        float scale = target.width() / slot.rect.width();
        canvas.translate(target.left, target.top);
        canvas.scale(scale, scale);
        int size = slot.rect.width();
        canvas.clipRect(0, 0, size, size);
        // Blend the completed tile as a unit. In particular, partially transparent
        // masks would leak unrevealed letters during the short crossfade.
        if (alpha < 1f) canvas.saveLayerAlpha(0, 0, size, size, Math.round(alpha * 255));
        if (slot.pet != null) {
            canvas.drawColor(PetLayers.BACKGROUND);
            slot.pet.draw(canvas, animations ? animationTimeMs : 0, 255);
            canvas.drawBitmap(slot.labels, 0f, 0f, paint);
        } else {
            canvas.drawBitmap(bitmap, slot.rect, slot.localRect, paint);
            if (slot.sky != null) slot.sky.draw(canvas, animations ? animationTimeMs : 0, 255);
            DotSpec spec = slot.dots;
            if (spec != null) dots.draw(canvas, spec.x, spec.y, spec.size,
                spec.fg, spec.bg, spec.pattern, "working", animationTimeMs, animations, 1f);
            if (animations && slot.text != null) slot.text.draw(canvas, animationTimeMs - slot.textAt, 255);
        }
        canvas.restoreToCount(saved);
    }

    private static float progress(long now, long start, long duration) {
        return Math.max(0f, Math.min(1f, (float) (now - start) / duration));
    }

    private static Layout parseSlots(String header, Bitmap bitmap, PetLayers layers) {
        if (header == null || header.length() > 16384 || bitmap.getWidth() != bitmap.getHeight()) return null;
        try {
            JSONObject data = new JSONObject(header);
            if (data.optInt("v", 0) != 1 || data.getInt("size") != bitmap.getWidth()) return null;
            boolean local = data.optBoolean("local_dots", false);
            boolean localAnimations = local && data.optBoolean("local_animations", false);
            boolean animated = false;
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
                DotSpec spec = null;
                if (local && entry.has("dots")) {
                    if (!"working".equals(entry.getString("state")) || w != h) return null;
                    spec = new DotSpec(entry.getJSONObject("dots"), w);
                }
                animated |= entry.optBoolean("animated", false);
                Slot tile = new Slot(id, semantic, rect, spec);
                if (localAnimations) {
                    if (w != h) return null;
                    if (entry.has("sky")) tile.sky = SkyAnimation.parse(entry.getJSONObject("sky"), w);
                    if (entry.has("text")) tile.text = TextAnimation.parse(entry.getJSONObject("text"), w);
                    if (entry.has("pet")) {
                        JSONObject pet = entry.getJSONObject("pet");
                        if (layers == null || !layers.region.equals(rect) || !layers.id.equals(pet.getString("id")))
                            return null;
                        tile.pet = PetAnimation.parse(pet, layers.sheet, w);
                        tile.labels = layers.labels;
                    }
                    if ((tile.sky != null || tile.pet != null) && (spec != null || tile.text != null
                        || (tile.sky != null && tile.pet != null))) return null;
                }
                result.add(tile);
            }
            return new Layout(result, local, localAnimations, animated);
        } catch (Exception ignored) {
            return null;
        }
    }

    private static final class Layout {
        final List<Slot> slots;
        final boolean local, localAnimations, animated;
        Layout(List<Slot> slots, boolean local, boolean localAnimations, boolean animated) {
            this.slots = slots;
            this.local = local;
            this.localAnimations = localAnimations;
            this.animated = animated;
        }
    }

    private static final class DotSpec {
        final int x, y, size, fg, bg;
        final String pattern;

        DotSpec(JSONObject data, int width) throws org.json.JSONException {
            x = data.getInt("x");
            y = data.getInt("y");
            size = data.getInt("size");
            pattern = data.getString("pattern");
            if (size < 1 || x < 0 || y < 0 || x > width - size || y > width - size
                || !("agent_status".equals(pattern) || "thinking".equals(pattern)))
                throw new IllegalArgumentException();
            fg = color(data.getJSONArray("fg"));
            bg = color(data.getJSONArray("bg"));
        }

        private static int color(JSONArray channels) throws org.json.JSONException {
            if (channels.length() != 3) throw new IllegalArgumentException();
            int color = 0xff;
            for (int i = 0; i < 3; i++) {
                int channel = channels.getInt(i);
                if (channel < 0 || channel > 255) throw new IllegalArgumentException();
                color = color << 8 | channel;
            }
            return color;
        }
    }

    private static final class Slot {
        final String id;
        final String semantic;
        final Rect rect, localRect;
        final DotSpec dots;
        SkyAnimation sky;
        PetAnimation pet;
        Bitmap labels;
        TextAnimation text;
        long textAt;
        Slot(String id, String semantic, Rect rect, DotSpec dots) {
            this.id = id; this.semantic = semantic; this.rect = rect; this.dots = dots;
            this.localRect = new Rect(0, 0, rect.width(), rect.height());
        }
    }

    private static final class Tile {
        Slot slot;
        Bitmap bitmap;
        Bitmap previous;
        Slot previousSlot;
        final RectF from;
        final RectF destination;
        final RectF current = new RectF();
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
            if (movedAt == 0 || now - movedAt >= MOVE_MS) {
                current.set(destination);
                return current;
            }
            float value = EASE.getInterpolation(progress(now, movedAt, MOVE_MS));
            current.set(from.left + (destination.left - from.left) * value,
                from.top + (destination.top - from.top) * value,
                from.right + (destination.right - from.right) * value,
                from.bottom + (destination.bottom - from.bottom) * value);
            return current;
        }

        float alpha(long now) { return enteredAt == 0 ? 1f : EASE.getInterpolation(progress(now, enteredAt, ENTER_MS)); }

        boolean changing(long now) {
            return movedAt != 0 && now - movedAt < MOVE_MS || enteredAt != 0 && now - enteredAt < ENTER_MS
                || contentAt != 0 && now - contentAt < CONTENT_MS;
        }
    }
}
