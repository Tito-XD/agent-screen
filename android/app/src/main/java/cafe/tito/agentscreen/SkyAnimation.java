package cafe.tito.agentscreen;

import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Moving layers of render/scenes.rs. The image underneath owns the sky, bodies, hills and type. */
final class SkyAnimation {
    private static final double TAU = 2 * Math.PI;
    private static final int[] STARS = {
        29, 34, 54, 65, 91, 52, 131, 28, 151, 70, 211, 94, 24, 119, 77, 103, 117, 87,
        194, 128, 157, 117, 49, 145, 104, 143, 218, 48, 69, 22, 202, 155, 139, 151, 17, 81
    };
    private static final int[] WIDTH = {75, 54, 88, 82, 100};
    private static final int[] HEIGHT = {76, 111, 139, 48, 91};
    private static final double[] SPEED = {1.1, .65, .86, .7, .9};
    private static final int[] OFFSET = {33, 171, 95, 136, 221};
    private static final int SKY = 0x172036;
    private static final int DRY = 0, RAIN = 1, STORM = 2, SNOW = 3, FOG = 4;

    // Winding fill merges the four lobes into one translucent cloud. Overlapping
    // ovals must not darken each other. Geometry never changes with a new forecast.
    private static final class Shapes {
        static final Path HORIZON = new Path();
        static final Path[] CLOUD = new Path[WIDTH.length];
        static {
            HORIZON.moveTo(0, 0);
            HORIZON.lineTo(240, 0);
            HORIZON.lineTo(240, 166);
            HORIZON.lineTo(202, 174);
            HORIZON.lineTo(145, 159);
            HORIZON.lineTo(94, 180);
            HORIZON.lineTo(48, 165);
            HORIZON.lineTo(0, 186);
            HORIZON.close();
            for (int i = 0; i < WIDTH.length; i++) {
                Path p = CLOUD[i] = new Path();
                float w = WIDTH[i];
                p.addOval(2, 12, w - 2, 23, Path.Direction.CW);
                p.addOval(w * .13f, 6, w * .48f, 23, Path.Direction.CW);
                p.addOval(w * .35f, 1, w * .70f, 23, Path.Direction.CW);
                p.addOval(w * .58f, 8, w * .89f, 23, Path.Direction.CW);
            }
        }
    }

    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final float scale;
    private final int clouds, kind, cloudColor;
    private final boolean dusk, meteor, header;
    private final double velocity, rainDx, stars;
    private final Path cutouts;

    static SkyAnimation parse(JSONObject spec, int size) throws JSONException {
        if (spec == null || size < 60 || size > 1440) throw new JSONException("Invalid sky slot");
        return new SkyAnimation(spec, size);
    }

    private SkyAnimation(JSONObject spec, int size) throws JSONException {
        scale = size / 240f;
        switch (spec.getString("kind")) {
            case "cloud": case "clear": kind = DRY; break;
            case "rain": kind = RAIN; break;
            case "storm": kind = STORM; break;
            case "snow": kind = SNOW; break;
            case "fog": kind = FOG; break;
            default: throw new JSONException("Unknown weather");
        }
        String palette = spec.getString("palette");
        dusk = "dusk".equals(palette);
        if (dusk) cloudColor = 0xd8beb6;
        else if ("day".equals(palette)) cloudColor = 0xd8e7e6;
        else if ("night".equals(palette)) cloudColor = 0x6f8097;
        else throw new JSONException("Unknown sky palette");
        clouds = integer(spec.get("clouds"), WIDTH.length);
        velocity = number(spec.get("velocity"), -1.85, 1.85);
        rainDx = number(spec.get("rain_dx"), -4, 4);
        stars = number(spec.get("stars"), 0, 1);
        if (!(spec.get("meteor") instanceof Boolean) || !(spec.get("header") instanceof Boolean))
            throw new JSONException("Invalid sky flags");
        meteor = spec.getBoolean("meteor");
        header = spec.getBoolean("header");
        JSONArray discs = spec.getJSONArray("cutouts");
        if (discs.length() > 2 || (stars == 0 && (meteor || discs.length() != 0))
            || (stars > 0 && !"night".equals(palette))) throw new JSONException("Invalid star layer");
        cutouts = discs.length() == 0 ? null : new Path();
        for (int i = 0; i < discs.length(); i++) {
            JSONArray p = discs.getJSONArray(i);
            if (p.length() != 2) throw new JSONException("Invalid body mask");
            cutouts.addCircle(integer(p.get(0), 240), integer(p.get(1), 240), 13, Path.Direction.CW);
        }
        paint.setStrokeCap(Paint.Cap.ROUND);
    }

    private static double number(Object raw, double low, double high) throws JSONException {
        if (raw instanceof Number) {
            double value = ((Number) raw).doubleValue();
            if (value >= low && value <= high) return value;
        }
        throw new JSONException("Invalid sky parameter");
    }

    private static int integer(Object raw, int maximum) throws JSONException {
        double n = number(raw, 0, maximum);
        if (n != (int) n) throw new JSONException("Expected a whole number");
        return (int) n;
    }

    boolean active() { return stars > 0 || clouds > 0 || kind != DRY; }

    void draw(Canvas canvas, long timeMs, int alpha) {
        if (alpha <= 0 || !active()) return;
        // Use the caller's monotonic time directly. Reloads and crossfades share a phase.
        double seconds = timeMs / 1000.0;
        alpha = Math.min(255, alpha);
        int saved = canvas.save();
        canvas.scale(scale, scale);
        canvas.clipPath(Shapes.HORIZON);
        if (stars > 0) drawStars(canvas, seconds, alpha);
        for (int i = 0; i < clouds; i++) {
            int opacity = ((dusk ? 155 : 150 + i * 15) * alpha + 127) / 255;
            paint.setColor((opacity << 24) | cloudColor);
            int layer = canvas.save();
            canvas.translate((float) cloudX(i, seconds, velocity), HEIGHT[i]);
            canvas.drawPath(Shapes.CLOUD[i], paint);
            canvas.restoreToCount(layer);
        }
        if (kind != DRY) precipitation(canvas, seconds, alpha);
        canvas.restoreToCount(saved);
    }

    private static double wrap(double value, double period) {
        double remainder = value % period;
        return remainder < 0 ? remainder + period : remainder;
    }

    static double cloudX(int layer, double t, double velocity) {
        return wrap(t * velocity * SPEED[layer] + OFFSET[layer], 240 + WIDTH[layer]) - WIDTH[layer];
    }

    static double shimmer(int index, double t) {
        double light = .5 + .5 * Math.sin(t * TAU / (6 + index % 7) + index * 2.3);
        return light * light * light;
    }

    static double meteorPhase(double t) {
        double flight = wrap(t - 43, 120);
        return flight < 1.8 ? flight / 1.8 : -1;
    }

    private void drawStars(Canvas canvas, double t, int alpha) {
        int saved = canvas.save();
        // Stars are behind the sun/moon and the weather label; clouds pass in front of the bodies.
        if (cutouts != null) canvas.clipOutPath(cutouts);
        if (header) canvas.clipRect(0, 35, 240, 240);
        int opacity = alpha << 24;
        for (int i = 0; i < STARS.length / 2; i++) {
            int x = STARS[2 * i], y = STARS[2 * i + 1];
            if (header && y < 35) continue;
            boolean large = i % 3 == 0;
            double shine = shimmer(i, t);
            double level = large ? .5 + .5 * shine : .33 + .18 * shine;
            int color = DotAnimation.rgb(0xe1e6f6, SKY, level * stars);
            paint.setColor(opacity | color);
            if (!large) {
                canvas.drawRect(x, y, x + 1, y + 1, paint);
                continue;
            }
            float offset = .5f / scale;
            canvas.drawCircle(x + offset, y + offset, 1.5f, paint);
            if (shine > .75) {
                paint.setColor(opacity | DotAnimation.rgb(color, SKY, .3));
                canvas.drawRect(x - 2, y, x - 1, y + 1, paint);
                canvas.drawRect(x + 2, y, x + 3, y + 1, paint);
                canvas.drawRect(x, y - 2, x + 1, y - 1, paint);
                canvas.drawRect(x, y + 2, x + 1, y + 3, paint);
            }
        }
        double phase = meteor ? meteorPhase(t) : -1;
        if (phase >= 0) {
            double intensity = Math.sin(phase * Math.PI);
            for (int i = 13; i >= 0; i--) {
                int x = (int) Math.round(190 - phase * 94 + i * 1.5);
                int y = (int) Math.round(29 + phase * 58 - i * .92);
                paint.setColor(opacity | DotAnimation.rgb(0xd6e2ff, SKY, intensity * (1 - i / 15.0)));
                canvas.drawRect(x, y, x + 1, y + 1, paint);
            }
        }
        canvas.restoreToCount(saved);
    }

    private void precipitation(Canvas canvas, double t, int alpha) {
        int opacity = alpha << 24;
        paint.setStrokeWidth(1);
        if (kind == RAIN || kind == STORM) {
            paint.setColor(opacity | 0xa7bbd2);
            for (int i = 0; i < (kind == STORM ? 7 : 5); i++) {
                float y = (float) (47 + wrap(t * (20 + i % 3 * 10) + i * 23, 119));
                float x = (float) (30 + i * 29 + rainDx * Math.sin(t / 12 + i));
                canvas.drawLine(x, y, x - (float) rainDx, y - 5, paint);
            }
            if (kind == STORM && wrap(t, 45) < .35) {
                paint.setColor(opacity | 0xd8d1a4);
                paint.setStrokeWidth(2);
                canvas.drawLine(158, 89, 150, 104, paint);
                canvas.drawLine(150, 104, 160, 103, paint);
                canvas.drawLine(160, 103, 150, 121, paint);
            }
        } else if (kind == SNOW) {
            paint.setColor(opacity | 0xccd9df);
            for (int i = 0; i < 7; i++) {
                float x = (float) (25 + i * 30 + Math.sin(t / 5 + i) * 4);
                float y = (float) (44 + wrap(t * (6 + i % 3 * 2) + i * 19, 120));
                canvas.drawLine(x - 1, y, x + 1, y, paint);
                canvas.drawLine(x, y - 1, x, y + 1, paint);
            }
        } else if (kind == FOG) {
            paint.setColor(opacity | 0x657381);
            for (int i = 0; i < 3; i++) {
                float x = (float) (10 + Math.sin(t / 60 * TAU + i) * 10);
                int y = 96 + i * 22;
                canvas.drawRect(x, y, x + 205, y + 4, paint);
            }
        }
    }
}
