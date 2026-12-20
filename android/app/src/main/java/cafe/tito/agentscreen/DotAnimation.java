package cafe.tito.agentscreen;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;

/**
 * Local counterpart of Rust render/dots.rs, using the same Dots Engine data.
 * The adapted scenes use MIT + Commons Clause (assets/LICENSE-DotsEngine.txt).
 * UI-thread only. A single field and Paint serve all visible tiles.
 */
final class DotAnimation {
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Field field;

    DotAnimation(Context context) {
        Field loaded = null;
        try (InputStream input = context.getAssets().open("dot-matrix.json")) {
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] buffer = new byte[4096];
            int length;
            while ((length = input.read(buffer)) != -1) bytes.write(buffer, 0, length);
            loaded = read(new JSONObject(bytes.toString(StandardCharsets.UTF_8.name())));
        } catch (IOException | JSONException | IllegalArgumentException invalid) {
            // A missing or incompatible bundled definition keeps PNG rendering enabled.
        }
        field = loaded;
    }

    boolean available() { return field != null; }

    static boolean animated(String pattern, String state) {
        int kind = scene(pattern, state);
        return kind == WORK || kind == BREATHE;
    }

    // All positions are relative to the destination tile after its layout transition.
    void draw(Canvas canvas, float left, float top, float size, int foreground, int background,
              String pattern, String state, long nowMillis, boolean animate, float alpha) {
        if (field == null || size <= 0f || alpha <= 0f) return;
        field.sample(scene(pattern, state), nowMillis, animate);
        int opacity = Math.min(255, Math.round(alpha * 255f)) << 24;
        float pitch = size / GRID;
        float radius = pitch * field.dotFill * 0.5f;
        // Rust samples integer pixel centers. Android samples half-pixel centers.
        for (int i = 0; i < field.count; i++) {
            paint.setColor(opacity | rgb(foreground, background, field.light[i]));
            canvas.drawCircle(left + 0.5f + field.x[i] * pitch,
                top + 0.5f + field.y[i] * pitch, radius, paint);
        }
    }

    static int rgb(int foreground, int background, double level) {
        int r = (background >>> 16) & 255, g = (background >>> 8) & 255, b = background & 255;
        return ((int) (r + (((foreground >>> 16) & 255) - r) * level + 0.5) << 16)
            | ((int) (g + (((foreground >>> 8) & 255) - g) * level + 0.5) << 8)
            | (int) (b + ((foreground & 255) - b) * level + 0.5);
    }

    private static final int GRID = 13;
    private static final double UNIT = 2.0 / (GRID - 1);
    private static final int INACTIVE = 0, WORK = 1, BREATHE = 2, CHECK = 3, CROSS = 4;

    static int scene(String pattern, String state) {
        if ("working".equals(state)) return WORK;
        if ("thinking".equals(pattern)) return INACTIVE;
        if ("approval".equals(state) || "waiting".equals(state) || "question".equals(state)) return BREATHE;
        if ("done".equals(state)) return CHECK;
        if ("error".equals(state)) return CROSS;
        return INACTIVE;
    }

    private static Field read(JSONObject root) throws JSONException {
        JSONObject animation = root.getJSONObject("animation");
        JSONObject status = root.getJSONObject("agent_status");
        JSONObject states = status.getJSONObject("states");
        JSONObject thinking = root.getJSONObject("thinking");
        JSONObject work = root.getJSONObject("metaballs");
        JSONObject waiting = root.getJSONObject("waiting");
        JSONObject results = root.getJSONObject("results");
        if (status.getInt("grid") != GRID || thinking.getInt("grid") != GRID
            || !"metaballs".equals(thinking.getString("pattern"))
            || !"metaballs".equals(states.getString("working"))
            || !"breathe".equals(states.getString("approval"))
            || !"breathe".equals(states.getString("question"))
            || !"breathe".equals(states.getString("waiting"))
            || !"check".equals(states.getString("done"))
            || !"cross".equals(states.getString("error"))) throw new JSONException("Unsupported scenes");
        JSONArray balls = work.getJSONArray("balls");
        Ball[] sources = new Ball[balls.length()];
        for (int i = 0; i < sources.length; i++) {
            JSONObject b = balls.getJSONObject(i);
            sources[i] = new Ball(b.getDouble("radius"), b.getDouble("x_amplitude"),
                b.getDouble("x_frequency"), b.getBoolean("x_cos"), b.getDouble("y_amplitude"),
                b.getDouble("y_frequency"), b.getBoolean("y_cos"));
        }
        Field f = new Field(animation.getDouble("period_seconds"), animation.getDouble("static_phase"),
            animation.getDouble("dot_fill"), animation.getDouble("base_light"), sources,
            work.getDouble("blend"), work.getDouble("glow"), work.getDouble("bold"));
        f.minRadius = waiting.getDouble("min_radius");
        f.radiusRange = waiting.getDouble("radius_range");
        f.minLight = waiting.getDouble("min_light");
        f.lightRange = waiting.getDouble("light_range");
        f.waitGlow = waiting.getDouble("glow");
        f.waitBold = waiting.getDouble("bold");
        f.mark(results, true);
        f.mark(results, false);
        return f;
    }

    static final class Ball {
        final double radius, amplitudeX, frequencyX, amplitudeY, frequencyY;
        final boolean cosineX, cosineY;
        double x, y;

        Ball(double radius, double ax, double fx, boolean cx, double ay, double fy, boolean cy) {
            this.radius = radius;
            amplitudeX = ax;
            frequencyX = fx;
            cosineX = cx;
            amplitudeY = ay;
            frequencyY = fy;
            cosineY = cy;
        }

        void move(double angle) {
            double tx = angle * frequencyX, ty = angle * frequencyY;
            x = amplitudeX * (cosineX ? Math.cos(tx) : Math.sin(tx));
            y = amplitudeY * (cosineY ? Math.cos(ty) : Math.sin(ty));
        }
    }

    // Keep the field math independent of Canvas. All arrays live for the lifetime of the view.
    static final class Field {
        private static final int CAPACITY = GRID * GRID;
        final float[] x = new float[CAPACITY], y = new float[CAPACITY];
        final double[] u = new double[CAPACITY], v = new double[CAPACITY];
        final double[] distance = new double[CAPACITY], light = new double[CAPACITY];
        final double[] check = new double[CAPACITY], cross = new double[CAPACITY];
        final Ball[] balls;
        final int count;
        final long period;
        final float dotFill;
        final double staticPhase, base, blend, glow, bold;
        double minRadius, radiusRange, minLight, lightRange, waitGlow, waitBold;
        private long lastTick;
        private int lastScene = -1;

        Field(double seconds, double fixed, double fill, double baseLight, Ball[] sources,
              double blend, double glow, double bold) {
            period = Math.round(seconds * 1000.0);
            if (period <= 0 || sources.length == 0 || !(fill > 0 && fill <= 1)
                || !(baseLight >= 0 && baseLight <= 1)) throw new IllegalArgumentException();
            staticPhase = fixed;
            dotFill = (float) fill;
            base = baseLight;
            balls = sources;
            this.blend = blend;
            this.glow = glow;
            this.bold = bold;
            int n = 0;
            for (int row = 0; row < GRID; row++) {
                for (int col = 0; col < GRID; col++) {
                    double a = col * UNIT - 1, b = row * UNIT - 1;
                    double d = Math.sqrt(a * a + b * b);
                    if (d > 1 + UNIT / 2) continue;
                    x[n] = col + 0.5f;
                    y[n] = row + 0.5f;
                    u[n] = a;
                    v[n] = b;
                    distance[n++] = d;
                }
            }
            count = n;
        }

        // Only live states advance. Native rendering takes continuous subframes at 15/30/60 fps.
        void sample(int kind, long now, boolean animate) {
            long tick = animate && (kind == WORK || kind == BREATHE) ? Math.floorMod(now, period) : -1;
            if (lastScene == kind && lastTick == tick) return;
            lastTick = tick;
            lastScene = kind;
            double angle = 2 * Math.PI * (tick < 0 ? staticPhase : (double) tick / period);
            if (kind == WORK) {
                for (Ball ball : balls) ball.move(angle);
                for (int i = 0; i < count; i++) {
                    double d = Double.POSITIVE_INFINITY;
                    for (Ball ball : balls) {
                        double dx = u[i] - ball.x, dy = v[i] - ball.y;
                        double next = Math.sqrt(dx * dx + dy * dy) - ball.radius;
                        if (d == Double.POSITIVE_INFINITY) d = next;
                        else {
                            double h = clamp(0.5 + 0.5 * (next - d) / Math.max(1e-6, blend));
                            d = next + (d - next) * h - blend * h * (1 - h);
                        }
                    }
                    light[i] = level(d, glow, bold, 1);
                }
            } else if (kind == BREATHE) {
                double pulse = (1 - Math.cos(angle)) / 2;
                double radius = minRadius + radiusRange * pulse;
                double intensity = minLight + lightRange * pulse;
                for (int i = 0; i < count; i++)
                    light[i] = level(distance[i] - radius, waitGlow, waitBold, intensity);
            } else if (kind == CHECK || kind == CROSS) {
                System.arraycopy(kind == CHECK ? check : cross, 0, light, 0, count);
            } else java.util.Arrays.fill(light, base);
        }

        private static double clamp(double x) { return Math.max(0, Math.min(1, x)); }

        private double level(double sdf, double glow, double bold, double intensity) {
            double d = sdf / UNIT - bold;
            double halo = glow > 0 && d > 0 ? Math.exp(-d / glow) * 0.45 : 0;
            double field = Math.max(clamp(0.5 - d), halo) * intensity;
            return base + clamp(field) * (1 - base);
        }

        // Precompute the two stationary marks once. A refresh never restarts them.
        private void mark(JSONObject spec, boolean done) throws JSONException {
            JSONArray points = spec.getJSONArray(done ? "check" : "cross");
            double[] result = done ? check : cross;
            double intensity = done ? spec.getDouble("check_light") : 1;
            double half = spec.getDouble("width") / 2;
            double halo = spec.getDouble("glow"), weight = spec.getDouble("bold");
            int length = points.length() - (done ? 1 : 0);
            if (length < 1) throw new JSONException("Missing result mark");
            for (int j = 0; j < length; j++) {
                JSONArray pair = done ? points : points.getJSONArray(j);
                JSONArray a = pair.getJSONArray(done ? j : 0), b = pair.getJSONArray(done ? j + 1 : 1);
                addSegment(result, a.getDouble(0), a.getDouble(1), b.getDouble(0), b.getDouble(1),
                    half, halo, weight, intensity);
            }
        }

        void addSegment(double[] result, double x0, double y0, double x1, double y1,
                        double half, double halo, double weight, double intensity) {
            double dx = x1 - x0, dy = y1 - y0;
            double denominator = Math.max(1e-12, dx * dx + dy * dy);
            for (int i = 0; i < count; i++) {
                double x = u[i] - x0, y = v[i] - y0;
                double t = clamp((x * dx + y * dy) / denominator);
                double d = Math.hypot(x - dx * t, y - dy * t);
                result[i] = Math.max(result[i], level(d - half, halo, weight, intensity));
            }
        }
    }
}
