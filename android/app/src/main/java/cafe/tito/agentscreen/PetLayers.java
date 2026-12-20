package cafe.tito.agentscreen;

import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Rect;

import org.json.JSONArray;
import org.json.JSONObject;
import java.io.IOException;

/** One authenticated atlas per connection. Prepare the clock/weather overlay off the UI thread. */
final class PetLayers {
    static final int BACKGROUND = 0xff0e100f;
    final String id;
    final Bitmap sheet, labels;
    final Rect region;
    final String etag;

    interface Download { Bitmap sheet(String id) throws Exception; }

    private PetLayers(String id, Bitmap sheet, Bitmap labels, Rect region, String etag) {
        this.id = id;
        this.sheet = sheet;
        this.labels = labels;
        this.region = region;
        this.etag = etag;
    }

    static PetLayers prepare(String header, Bitmap base, String etag, PetLayers cached,
                             Download download) throws Exception {
        if (header == null || !header.contains("\"pet\"")) return null;
        JSONObject data = new JSONObject(header);
        if (!data.optBoolean("local_animations") || !data.optBoolean("local_dots")) return null;
        JSONArray slots = data.getJSONArray("slots");
        for (int i = 0; i < slots.length(); i++) {
            JSONObject slot = slots.getJSONObject(i);
            if (!slot.has("pet")) continue;
            String id = slot.getJSONObject("pet").getString("id");
            if (!id.matches("[0-9a-f]{64}")) throw new IOException();
            int x = slot.getInt("x"), y = slot.getInt("y"), size = slot.getInt("w");
            int edge = data.getInt("size");
            if (edge < 240 || edge > 1440 || size < 60 || size > edge || size != slot.getInt("h")
                || x < 0 || y < 0 || x > edge - size || y > edge - size) throw new IOException();
            Rect region = new Rect(x, y, x + size, y + size);
            boolean reuse = cached != null && region.equals(cached.region)
                && etag != null && etag.equals(cached.etag);
            if (reuse && id.equals(cached.id)) return cached;
            if (!reuse && base == null) throw new IOException();
            Bitmap sheet = cached != null && id.equals(cached.id) ? cached.sheet : download.sheet(id);
            if (sheet == null) throw new IOException();
            Bitmap labels = reuse ? cached.labels : labels(base, x, y, size);
            return new PetLayers(id, sheet, labels, region, etag);
        }
        return null;
    }

    // Reverse the two MiSans ink blends in scenes::pet_labels so that even
    // anti-aliased edges can be drawn over the sprite without a dark halo.
    private static Bitmap labels(Bitmap base, int x, int y, int size) {
        int[] pixels = new int[size * size];
        base.getPixels(pixels, 0, size, x, y, size, size);
        int clockEnd = Math.round(size * 40f / 240) * size;
        for (int i = 0; i < pixels.length; i++) {
            if (pixels[i] == BACKGROUND) { pixels[i] = 0; continue; }
            int ink = i < clockEnd ? Color.WHITE : 0xff8c918a;
            int range = Color.green(ink) - Color.green(BACKGROUND);
            int alpha = ((Color.green(pixels[i]) - Color.green(BACKGROUND)) * 255 + range / 2) / range;
            pixels[i] = (Math.max(0, Math.min(255, alpha)) << 24) | (ink & 0xffffff);
        }
        Bitmap result = Bitmap.createBitmap(pixels, size, size, Bitmap.Config.ARGB_8888);
        result.setDensity(Bitmap.DENSITY_NONE);
        return result;
    }
}
