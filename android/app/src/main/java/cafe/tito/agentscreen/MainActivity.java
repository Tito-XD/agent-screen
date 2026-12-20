package cafe.tito.agentscreen;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ActivityInfo;
import android.content.res.Configuration;
import android.content.res.ColorStateList;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.graphics.Canvas;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.StateListDrawable;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.text.InputType;
import android.text.SpannableString;
import android.text.Spanned;
import android.text.style.RelativeSizeSpan;
import android.util.AtomicFile;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.OrientationEventListener;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.CheckBox;
import android.widget.Toast;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URI;
import java.util.Calendar;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.LinkedHashMap;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.atomic.AtomicBoolean;
import org.json.JSONObject;
import org.json.JSONArray;

/** Local animation layer over authenticated Mac-rendered task and standby tiles. */
public final class MainActivity extends Activity {
    private static final String DEFAULT_ENDPOINT = "http://127.0.0.1:18404";
    private static final String[] THEMES = {"auto", "clock", "system", "sky", "pet"};
    private static final String[] THEME_LABELS = {"自动", "时钟", "系统", "天空", "宠物", "显示设置", "连接设置"};
    private static final int MAX_FRAME_BYTES = 12 * 1024 * 1024;
    private static final int RETRY_MS = 1500;

    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService network = Executors.newSingleThreadExecutor(r -> {
        Thread thread = new Thread(r, "agent-screen-display");
        thread.setDaemon(true);
        return thread;
    });
    private final ExecutorService diagnostics = Executors.newSingleThreadExecutor(r -> {
        Thread thread = new Thread(r, "agent-screen-diagnostics");
        thread.setDaemon(true);
        return thread;
    });
    private final AtomicBoolean diagnosticsWriting = new AtomicBoolean();
    private final Runnable diagnosticsTick = new Runnable() {
        @Override public void run() {
            if (!resumed) return;
            publishDiagnostics();
            main.postDelayed(this, 2000);
        }
    };
    private final Runnable poll = this::requestFrame;
    private final Runnable brightnessTick = new Runnable() {
        @Override public void run() {
            if (!resumed) return;
            updateBrightness();
            main.postDelayed(this, 60000);
        }
    };

    private SharedPreferences preferences;
    private TileDisplayView image;
    private FrameLayout viewport;
    private FrameLayout contentRoot;
    private final List<DialogSurface> dialogSurfaces = new ArrayList<>();
    private int uiRotation;
    private Button approvalsButton;
    private final Map<String, JSONObject> approvals = new LinkedHashMap<>();
    private long approvalsObservedAt;
    private double approvalsServerTime;
    private boolean approvalsAvailable;
    private boolean approvalWritePending;
    private ApprovalCard approvalCard;
    private AtomicBoolean pendingApprovalAttempt;
    private LinearLayout connectionState;
    private TextView stateText;
    private Button settingsButton;
    private AlertDialog dialog;
    private BridgeConnection server;
    private WirelessSetup wireless;
    private MacDiscovery rediscovery;
    private long nextDiscovery;
    private String etag;
    private int theme;
    private int targetFps;
    private int frameSize;
    private int renderRevision;
    private int unchangedFrames;
    private JSONObject sharedSettings;
    private long lastSettingsFetch;
    private boolean settingsSyncFailed;
    private boolean settingsConfirmed;
    private boolean settingsWritePending;
    private long settingsErrorUntil;
    private Runnable settingsReady;
    private java.util.function.Consumer<Boolean> pendingSaveFeedback;
    private boolean hasFrame;
    private boolean resumed;
    private boolean destroyed;
    private volatile int epoch;
    private volatile HttpURLConnection activeConnection;
    // Owned by the single network executor. Never persist a pet image to disk.
    private BridgeConnection assetHost;
    private PetLayers petCache;
    private long retryAnimationsAt;
    private volatile long petDownloads;
    private float touchX;
    private float touchY;
    private int hatDirection;
    private boolean backExitArmed;
    private long receivedFrames;
    private long networkPolls;
    private long drawnFrames;
    private long drawnSequence;
    private int frameWidth;
    private int frameHeight;
    private boolean frameConnected;
    private boolean sourceFresh;
    private OrientationEventListener orientationListener;
    private boolean orientationAvailable;
    private int sensorOrientation = OrientationEventListener.ORIENTATION_UNKNOWN;
    private int quantizedSensorOrientation = OrientationEventListener.ORIENTATION_UNKNOWN;
    private int lastFrameBytes;
    private double lastRequestMs;
    private double lastDecodeMs;
    private double serverRenderMs = -1;

    @Override public void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        // Device firmware may ignore Activity orientation requests. Rotate our entire UI instead.
        setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_NOSENSOR);
        preferences = getSharedPreferences("connection", MODE_PRIVATE);
        server = new BridgeConnection(preferences.getString("endpoint", DEFAULT_ENDPOINT),
                preferences.getString("token", ""), preferences.getString("pin", ""),
                preferences.getString("service", ""));
        theme = 0;
        targetFps = 30;
        try { sharedSettings = new JSONObject(preferences.getString("settings_cache", "{}")); }
        catch (Exception ignored) { sharedSettings = new JSONObject(); }
        createView();
        initializeOrientation();
        applySettings(sharedSettings);
        consumePairingFile();
        immersive();
    }

    private void createView() {
        viewport = new FrameLayout(this);
        viewport.setBackgroundColor(Color.BLACK);
        FrameLayout root = new FrameLayout(this);
        contentRoot = root;
        root.setBackgroundColor(Color.BLACK);
        viewport.addView(root, new FrameLayout.LayoutParams(-1, -1, Gravity.CENTER));
        viewport.addOnLayoutChangeListener((v, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> applyContentRotation());
        image = new MeasuredImageView();
        image.setScaleType(ImageView.ScaleType.FIT_CENTER);
        image.setContentDescription("Agent Screen");
        root.addView(image, new FrameLayout.LayoutParams(-1, -1));
        image.setOnTouchListener((v, event) -> {
            if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
                touchX = event.getRawX();
                touchY = event.getRawY();
                return true;
            }
            if (event.getActionMasked() == MotionEvent.ACTION_UP) {
                float dx = event.getRawX() - touchX;
                float dy = event.getRawY() - touchY;
                if (Math.abs(dx) > dp(48) && Math.abs(dx) > Math.abs(dy)) {
                    setThemeIndex(theme + (dx < 0 ? 1 : -1));
                } else if (Math.abs(dx) < dp(20) && Math.abs(dy) < dp(20)) {
                    v.performClick();
                }
                return true;
            }
            return true;
        });
        image.setOnClickListener(v -> showThemeMenu());

        connectionState = new LinearLayout(this);
        connectionState.setOrientation(LinearLayout.HORIZONTAL);
        connectionState.setGravity(Gravity.CENTER_VERTICAL);
        connectionState.setPadding(dp(16), dp(4), dp(8), dp(4));
        connectionState.setBackgroundColor(0xE6181C1B);
        stateText = new TextView(this);
        stateText.setTextColor(0xFFE6ECE9);
        stateText.setTextSize(16);
        stateText.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        connectionState.addView(stateText, new LinearLayout.LayoutParams(-2, -2));
        settingsButton = new Button(this);
        settingsButton.setText("设置");
        settingsButton.setOnClickListener(v -> showConnectionSettings());
        connectionState.addView(settingsButton, new LinearLayout.LayoutParams(-2, -2));
        FrameLayout.LayoutParams badge = new FrameLayout.LayoutParams(-2, -2, Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL);
        badge.bottomMargin = dp(16);
        root.addView(connectionState, badge);
        approvalsButton = new Button(this);
        approvalsButton.setVisibility(View.GONE);
        approvalsButton.setOnClickListener(v -> showApprovals());
        FrameLayout.LayoutParams approvalPlacement = new FrameLayout.LayoutParams(-2, -2, Gravity.TOP | Gravity.END);
        approvalPlacement.topMargin = dp(12);
        approvalPlacement.rightMargin = dp(12);
        root.addView(approvalsButton, approvalPlacement);
        setContentView(viewport);
        showState("连接中…");
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        consumePairingFile();
    }

    private void consumePairingFile() {
        File pairingFile = new File(getFilesDir(), "pairing.json");
        if (!pairingFile.isFile()) return;
        try {
            if (pairingFile.length() > 8192) throw new IllegalArgumentException();
            byte[] data;
            try (InputStream input = new FileInputStream(pairingFile); ByteArrayOutputStream output = new ByteArrayOutputStream()) {
                byte[] buffer = new byte[1024];
                int count;
                while ((count = input.read(buffer)) != -1) {
                    if (output.size() + count > 8192) throw new IllegalArgumentException();
                    output.write(buffer, 0, count);
                }
                data = output.toByteArray();
            }
            JSONObject pairing = new JSONObject(new String(data, java.nio.charset.StandardCharsets.UTF_8));
            saveConnection(new BridgeConnection(validateEndpoint(pairing.getString("endpoint")), validateToken(pairing.getString("token"))));
            dismissDialogs();
        } catch (Exception ignored) {
            showState("连接设置无效");
        } finally {
            // The private file is a one-time, adb run-as pairing handoff, never an exported Intent.
            pairingFile.delete();
        }
    }

    @Override protected void onResume() {
        super.onResume();
        resumed = true;
        backExitArmed = false;
        if (orientationAvailable) orientationListener.enable();
        applyContentRotation();
        consumePairingFile();
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        immersive();
        main.post(brightnessTick);
        main.post(diagnosticsTick);
        if (wireless != null) {
            wireless.resume();
        } else if (server.token.isEmpty()) {
            showState("等待连接");
            main.post(() -> { if (server.token.isEmpty()) showConnectionSettings(); });
        } else {
            restartPolling();
        }
    }

    @Override protected void onPause() {
        resumed = false;
        if (wireless != null) wireless.pause();
        frameConnected = false;
        sourceFresh = false;
        if (orientationListener != null) orientationListener.disable();
        image.setLive(false);
        image.finishTransitions();
        if (approvalCard != null) cancelApprovalRestore(approvalCard);
        hatDirection = 0;
        cancelPending();
        main.removeCallbacks(brightnessTick);
        main.removeCallbacks(diagnosticsTick);
        publishDiagnostics();
        getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        WindowManager.LayoutParams params = getWindow().getAttributes();
        params.screenBrightness = WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE;
        getWindow().setAttributes(params);
        super.onPause();
    }

    @Override protected void onDestroy() {
        destroyed = true;
        if (orientationListener != null) orientationListener.disable();
        cancelPending();
        main.removeCallbacksAndMessages(null);
        dismissDialogs();
        network.shutdownNow();
        diagnostics.shutdown();
        image.clearFrames();
        super.onDestroy();
    }

    @Override public void onConfigurationChanged(Configuration configuration) {
        super.onConfigurationChanged(configuration);
        immersive();
        image.post(() -> {
            updateFrameSize();
            applyContentRotation();
        });
    }

    @Override public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (focused) immersive();
    }

    private void immersive() {
        getWindow().getDecorView().setSystemUiVisibility(
            View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY | View.SYSTEM_UI_FLAG_FULLSCREEN |
            View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN |
            View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_LAYOUT_STABLE);
    }

    private void updateBrightness() {
        if (!resumed) return;
        int hour = Calendar.getInstance().get(Calendar.HOUR_OF_DAY);
        WindowManager.LayoutParams params = getWindow().getAttributes();
        int brightness = sharedSettings == null ? 0 : sharedSettings.optInt("android_brightness", 0);
        params.screenBrightness = brightness > 0 ? Math.max(0.01f, Math.min(1f, brightness / 100f)) : WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE;
        if (hour < 7 && (sharedSettings == null || sharedSettings.optBoolean("android_night_dim", true))) {
            params.screenBrightness = params.screenBrightness < 0 ? 0.25f : Math.min(0.25f, params.screenBrightness);
        }
        getWindow().setAttributes(params);
    }

    private void cancelPending() {
        stopRediscovery();
        epoch++;
        settingsWritePending = false;
        approvalWritePending = false;
        approvalsAvailable = false;
        if (pendingApprovalAttempt != null) pendingApprovalAttempt.set(false);
        pendingApprovalAttempt = null;
        settingsReady = null;
        if (pendingSaveFeedback != null) {
            java.util.function.Consumer<Boolean> feedback = pendingSaveFeedback;
            pendingSaveFeedback = null;
            feedback.accept(false);
        }
        main.removeCallbacks(poll);
        HttpURLConnection connection = activeConnection;
        if (connection != null) connection.disconnect();
    }

    private void restartPolling() {
        cancelPending();
        lastSettingsFetch = 0;
        if (!resumed || destroyed || server.token.isEmpty() || settingsWritePending || approvalWritePending) return;
        showState("连接中…");
        main.post(poll);
    }

    private void requestFrame() {
        if (!resumed || destroyed || server.token.isEmpty() || settingsWritePending || approvalWritePending) return;
        updateFrameSize();
        final long requestStarted = SystemClock.elapsedRealtime();
        final int generation = epoch;
        final int requestSize = frameSize;
        final int requestedRevision = renderRevision;
        final BridgeConnection target = server;
        final String requestEtag = etag;
        final boolean localDots = image.supportsLocalDots();
        final boolean shouldFetchSettings = lastSettingsFetch == 0 || SystemClock.elapsedRealtime() - lastSettingsFetch >= 2000;
        if (shouldFetchSettings) lastSettingsFetch = SystemClock.elapsedRealtime();
        try {
            network.execute(() -> {
                SettingsResult settings = shouldFetchSettings ? exchangeSettings(target, null, generation) : null;
                ApprovalTransport.Reply approvalReply = shouldFetchSettings
                    ? ApprovalTransport.exchange(target, "/v1/approvals", null, approvalLifecycle(generation, null)) : null;
                FrameResult result = fetchFrame(target, requestEtag, requestSize, generation, localDots);
                main.post(() -> {
                    if (destroyed || !resumed || generation != epoch) {
                        if (result.bitmap != null) result.bitmap.recycle();
                        return;
                    }
                    if (settings != null) {
                        settingsSyncFailed = !settings.ok;
                        if (settings.ok) {
                            settingsConfirmed = true;
                            applySettings(settings.settings);
                        }
                        if (settingsReady != null) {
                            Runnable ready = settingsReady;
                            settingsReady = null;
                            if (settings.ok) ready.run();
                            else Toast.makeText(this, "无法读取显示设置，请重试", Toast.LENGTH_SHORT).show();
                        }
                    }
                    if (approvalReply != null) applyApprovals(approvalReply);
                    networkPolls++;
                    image.setLive(result.ok && result.sourceFresh);
                    if (result.ok) {
                        stopRediscovery();
                        frameConnected = true;
                        sourceFresh = result.sourceFresh;
                        lastFrameBytes = result.bytes;
                        lastRequestMs = result.requestMs;
                        lastDecodeMs = result.decodeMs;
                        serverRenderMs = result.serverRenderMs;
                        if (result.bitmap != null) {
                            receivedFrames++;
                            frameWidth = result.bitmap.getWidth();
                            frameHeight = result.bitmap.getHeight();
                            image.submitFrame(result.bitmap, result.slots, result.pet, sharedSettings.optBoolean("animation", true));
                            hasFrame = true;
                            applyContentRotation();
                            unchangedFrames = 0;
                        } else {
                            image.submitFrame(null, result.slots, result.pet, sharedSettings.optBoolean("animation", true));
                            unchangedFrames = Math.min(unchangedFrames + 1, 1000);
                        }
                        etag = requestedRevision == renderRevision ? result.etag : null;
                        if (SystemClock.elapsedRealtime() < settingsErrorUntil) showState("设置未保存");
                        else if (settingsSyncFailed) showState("设置同步失败");
                        else if (result.sourceFresh) connectionState.setVisibility(View.GONE);
                        else showState("来源暂不可用");
                    } else {
                        frameConnected = false;
                        sourceFresh = false;
                        showState(result.authError ? "请重新配对" : "连接已断开");
                        if (!result.authError) rediscoverMac();
                    }
                    if (!settingsWritePending && !approvalWritePending) {
                        long interval = Math.max(1, 1000 / targetFps);
                        if (!image.needsStream() || !sharedSettings.optBoolean("animation", true) || unchangedFrames >= targetFps)
                            interval = 250;
                        long delay = result.ok ? Math.max(0, interval - (SystemClock.elapsedRealtime() - requestStarted)) : RETRY_MS;
                        if (result.ok) delay = Math.min(delay, Math.max(0, 2000 - (SystemClock.elapsedRealtime() - lastSettingsFetch)));
                        main.postDelayed(poll, delay);
                    }
                });
            });
        } catch (RejectedExecutionException ignored) {
            // Activity destruction can race a pending main-thread callback.
        }
    }

    private FrameResult fetchFrame(BridgeConnection target, String previousEtag, int size, int generation, boolean localDots) {
        if (target != assetHost) {
            assetHost = target;
            petCache = null;
            retryAnimationsAt = 0;
        }
        boolean local = localDots && SystemClock.elapsedRealtime() >= retryAnimationsAt;
        FrameResult result = fetchImage(target, previousEtag, size, generation, localDots, local, null);
        if (!result.ok || !local || generation != epoch) return result;
        try {
            result.pet = PetLayers.prepare(result.slots, result.bitmap, result.etag, petCache, id -> {
                FrameResult atlas = fetchImage(target, null, 0, generation, false, false, id);
                if (atlas.ok) petDownloads++;
                return atlas.bitmap;
            });
            if (result.pet != null) petCache = result.pet;
            return result;
        } catch (Exception unavailable) {
            // The selection can change between the frame and atlas requests.
            // Show a complete image for now and renegotiate after a short backoff.
            if (result.bitmap != null) result.bitmap.recycle();
            retryAnimationsAt = SystemClock.elapsedRealtime() + 5000;
            return fetchImage(target, null, size, generation, localDots, false, null);
        }
    }

    private FrameResult fetchImage(BridgeConnection target, String previousEtag, int size, int generation,
                                   boolean localDots, boolean localAnimations, String petId) {
        final long started = SystemClock.elapsedRealtimeNanos();
        int byteLimit = petId == null ? MAX_FRAME_BYTES : 8 * 1024 * 1024;
        HttpURLConnection connection = null;
        try {
            if (generation != epoch) return FrameResult.failure(false);
            connection = target.open(petId == null ? "/v1/frame?size=" + size : "/v1/pet/" + petId);
            activeConnection = connection;
            connection.setRequestProperty("Accept", "image/png");
            if (localDots) connection.setRequestProperty("X-Agent-Local-Dots", "1");
            if (localAnimations) connection.setRequestProperty("X-Agent-Local-Animations", "1");
            if (previousEtag != null) connection.setRequestProperty("If-None-Match", previousEtag);
            if (generation != epoch) return FrameResult.failure(false);
            int status = connection.getResponseCode();
            boolean sourceFresh = "true".equalsIgnoreCase(connection.getHeaderField("X-Agent-Source-Fresh"));
            String slots = connection.getHeaderField("X-Agent-Slots");
            if (slots != null && slots.length() > 16384) slots = "";
            double renderMs = -1;
            try {
                double value = Double.parseDouble(connection.getHeaderField("X-Render-Ms"));
                if (Double.isFinite(value) && value >= 0 && value <= 120000) renderMs = value;
            } catch (Exception ignored) { }
            if (status == 304 && previousEtag != null) return FrameResult.success(null, previousEtag, sourceFresh, slots, 0, elapsedMillis(started), 0, renderMs);
            if (status != 200) return FrameResult.failure(status == 401 || status == 403);
            if (connection.getContentLengthLong() > byteLimit) return FrameResult.failure(false);
            String contentType = connection.getContentType();
            if (contentType == null || !contentType.toLowerCase(java.util.Locale.ROOT).startsWith("image/png")) {
                return FrameResult.failure(false);
            }
            byte[] data;
            try (InputStream input = connection.getInputStream(); ByteArrayOutputStream output = new ByteArrayOutputStream()) {
                byte[] buffer = new byte[8192];
                int count;
                while ((count = input.read(buffer)) != -1) {
                    if (generation != epoch || output.size() + count > byteLimit) return FrameResult.failure(false);
                    output.write(buffer, 0, count);
                }
                data = output.toByteArray();
            }
            long decodeStarted = SystemClock.elapsedRealtimeNanos();
            if (petId != null && !petId.equals(BridgeConnection.hash(data))) return FrameResult.failure(false);
            BitmapFactory.Options bounds = new BitmapFactory.Options();
            bounds.inJustDecodeBounds = true;
            BitmapFactory.decodeByteArray(data, 0, data.length, bounds);
            if (bounds.outWidth < 1 || bounds.outHeight < 1 || bounds.outWidth > 2048 || bounds.outHeight > 2048
                || (petId != null && (4L * bounds.outWidth * bounds.outHeight > 6 * 1024 * 1024
                    || !"image/png".equals(bounds.outMimeType)))) {
                return FrameResult.failure(false);
            }
            Bitmap bitmap = BitmapFactory.decodeByteArray(data, 0, data.length);
            if (bitmap == null) return FrameResult.failure(false);
            bitmap.setDensity(Bitmap.DENSITY_NONE);
            double decodeMs = elapsedMillis(decodeStarted);
            String nextEtag = connection.getHeaderField("ETag");
            if (nextEtag != null && (nextEtag.length() > 256 || nextEtag.indexOf('\n') >= 0 || nextEtag.indexOf('\r') >= 0)) nextEtag = null;
            return FrameResult.success(bitmap, nextEtag, sourceFresh, slots, data.length, elapsedMillis(started), decodeMs, renderMs);
        } catch (Exception ignored) {
            // Endpoint and token must never enter logs or exception UI.
            return FrameResult.failure(false);
        } finally {
            if (connection != null) connection.disconnect();
            if (activeConnection == connection) activeConnection = null;
        }
    }

    private static double elapsedMillis(long startedNanos) {
        return (SystemClock.elapsedRealtimeNanos() - startedNanos) / 1000000.0;
    }

    private void showState(String text) {
        stateText.setText(text);
        connectionState.setVisibility(View.VISIBLE);
        FrameLayout.LayoutParams placement = (FrameLayout.LayoutParams) connectionState.getLayoutParams();
        placement.gravity = hasFrame ? Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL : Gravity.CENTER;
        placement.bottomMargin = hasFrame ? dp(16) : 0;
        connectionState.setLayoutParams(placement);
    }

    private SettingsResult exchangeSettings(BridgeConnection target, JSONObject patch, int generation) {
        HttpURLConnection connection = null;
        try {
            if (generation != epoch) return SettingsResult.failure();
            connection = target.open("/v1/settings");
            activeConnection = connection;
            connection.setRequestProperty("Accept", "application/json");
            if (patch != null) {
                byte[] body = patch.toString().getBytes(java.nio.charset.StandardCharsets.UTF_8);
                if (body.length > 4096) return SettingsResult.failure();
                connection.setRequestMethod("POST");
                connection.setDoOutput(true);
                connection.setRequestProperty("Content-Type", "application/json");
                connection.setFixedLengthStreamingMode(body.length);
                try (java.io.OutputStream output = connection.getOutputStream()) { output.write(body); }
            }
            if (generation != epoch || connection.getResponseCode() != 200) return SettingsResult.failure();
            byte[] data;
            try (InputStream input = connection.getInputStream(); ByteArrayOutputStream output = new ByteArrayOutputStream()) {
                byte[] buffer = new byte[4096];
                int count;
                while ((count = input.read(buffer)) != -1) {
                    if (generation != epoch || output.size() + count > 65536) return SettingsResult.failure();
                    output.write(buffer, 0, count);
                }
                data = output.toByteArray();
            }
            JSONObject result = new JSONObject(new String(data, java.nio.charset.StandardCharsets.UTF_8));
            JSONObject settings = result.optJSONObject("settings");
            return result.optBoolean("ok", false) && settings != null ? new SettingsResult(settings, true) : SettingsResult.failure();
        } catch (Exception ignored) {
            return SettingsResult.failure();
        } finally {
            if (connection != null) connection.disconnect();
            if (activeConnection == connection) activeConnection = null;
        }
    }

    private void applySettings(JSONObject settings) {
        if (sharedSettings == null
            || !settings.optString("android_theme", "auto").equals(sharedSettings.optString("android_theme", "auto"))
            || !settings.optString("android_layout", "single").equals(sharedSettings.optString("android_layout", "single"))) {
            renderRevision++;
            etag = null;
            unchangedFrames = 0;
        }
        sharedSettings = settings;
        image.setAnimationsEnabled(settings.optBoolean("animation", true));
        String encoded = settings.toString();
        if (!encoded.equals(preferences.getString("settings_cache", ""))) {
            preferences.edit().putString("settings_cache", encoded).apply();
        }
        String selectedTheme = settings.optString("android_theme", "auto");
        int previousTheme = theme;
        theme = 0;
        for (int i = 0; i < THEMES.length; i++) if (THEMES[i].equals(selectedTheme)) theme = i;
        if (theme == 0 || theme != previousTheme) backExitArmed = false;
        int fps = settings.optInt("android_fps", 30);
        targetFps = fps == 15 || fps == 60 ? fps : 30;
        image.setFrameRate(targetFps);
        applyContentRotation();
        updateBrightness();
    }

    private void initializeOrientation() {
        orientationListener = new OrientationEventListener(this) {
            @Override public void onOrientationChanged(int orientation) {
                if (!resumed) return;
                sensorOrientation = orientation;
                if (orientation == ORIENTATION_UNKNOWN) return;
                int nearest = ((orientation + 45) / 90 * 90) % 360;
                if (quantizedSensorOrientation == ORIENTATION_UNKNOWN
                    || angularDistance(orientation, quantizedSensorOrientation) > 57) {
                    quantizedSensorOrientation = nearest;
                }
                applyContentRotation();
            }
        };
        orientationAvailable = orientationListener.canDetectOrientation();
    }

    static int angularDistance(int first, int second) {
        return Math.abs((first - second + 540) % 360 - 180);
    }

    static int autoContentRotation(int sensorQuarter, int displayQuarter) {
        // Sensor angles describe physical clockwise movement; Display rotation already compensates
        // in the opposite direction. Subtract both to avoid rotating an already rotated window twice.
        return (720 - sensorQuarter - displayQuarter * 90) % 360;
    }

    private void applyContentRotation() {
        if (image == null) return;
        String mode = sharedSettings == null ? "auto" : sharedSettings.optString("android_orientation", "auto");
        int rotation;
        switch (mode) {
            case "portrait": rotation = 0; break;
            case "landscape": rotation = 90; break;
            case "reverse_portrait": rotation = 180; break;
            case "reverse_landscape": rotation = 270; break;
            default:
                if (!orientationAvailable || quantizedSensorOrientation == OrientationEventListener.ORIENTATION_UNKNOWN) rotation = 0;
                else rotation = autoContentRotation(quantizedSensorOrientation,
                    image.getDisplay() == null ? 0 : image.getDisplay().getRotation());
        }
        uiRotation = rotation;
        rotateSurface(viewport, contentRoot, rotation);
        for (DialogSurface surface : dialogSurfaces) layoutDialogSurface(surface);
    }

    private void rotateSurface(FrameLayout outer, FrameLayout content, int rotation) {
        int width = outer.getWidth();
        int height = outer.getHeight();
        if (width < 1 || height < 1) return;
        boolean sideways = rotation == 90 || rotation == 270;
        int logicalWidth = sideways ? height : width;
        int logicalHeight = sideways ? width : height;
        FrameLayout.LayoutParams placement = (FrameLayout.LayoutParams) content.getLayoutParams();
        if (placement.width != logicalWidth || placement.height != logicalHeight) {
            placement.width = logicalWidth;
            placement.height = logicalHeight;
            placement.gravity = Gravity.CENTER;
            content.setLayoutParams(placement);
        }
        content.setPivotX(logicalWidth / 2f);
        content.setPivotY(logicalHeight / 2f);
        if (content.getRotation() != rotation) content.setRotation(rotation);
    }

    private void layoutDialogSurface(DialogSurface surface) {
        rotateSurface(surface.viewport, surface.content, uiRotation);
        if (surface.approvalContent != null) {
            int height = surface.content.getLayoutParams().height
                - surface.content.getPaddingTop() - surface.content.getPaddingBottom();
            if (height > 0) {
                ViewGroup.LayoutParams placement = surface.approvalContent.getLayoutParams();
                if (placement != null && placement.height != height) {
                    placement.height = height;
                    surface.approvalContent.setLayoutParams(placement);
                }
            }
        }
    }

    private void updateFrameSize() {
        int width = image.getWidth();
        int height = image.getHeight();
        if (width < 1 || height < 1) {
            width = getResources().getDisplayMetrics().widthPixels;
            height = getResources().getDisplayMetrics().heightPixels;
        }
        int size = Math.max(240, Math.min(1440, Math.min(width, height)));
        if (size != frameSize) {
            frameSize = size;
            renderRevision++;
            etag = null;
            unchangedFrames = 0;
        }
    }

    /** Capture UI-owned counters here; keep private diagnostic disk I/O off the frame executor. */
    private void publishDiagnostics() {
        if (!diagnosticsWriting.compareAndSet(false, true)) return;
        final byte[] snapshot;
        final File destination = new File(getFilesDir(), "display-status.json");
        try {
            JSONObject status = new JSONObject();
            status.put("updated_at", System.currentTimeMillis());
            status.put("resumed", resumed);
            status.put("view_width", image.getWidth());
            status.put("view_height", image.getHeight());
            status.put("frame_width", frameWidth);
            status.put("frame_height", frameHeight);
            status.put("network_polls", networkPolls);
            status.put("transport", server.pin.isEmpty() ? "direct" : "wireless");
            status.put("local_dot_mode", image.localMode());
            status.put("local_dot_tiles", image.localDotTiles());
            status.put("local_dot_draws", image.localDotDraws());
            status.put("pet_downloads", petDownloads);
            image.animationDiagnostics(status);
            status.put("streaming_tiles", image.needsStream());
            status.put("received_frames", receivedFrames);
            status.put("drawn_frames", drawnFrames);
            status.put("transition_draws", image.getTransitionDraws());
            status.put("active_transitions", image.getActiveTransitions());
            status.put("target_fps", targetFps);
            status.put("requested_orientation", getRequestedOrientation());
            status.put("display_rotation", image.getDisplay() == null ? -1 : image.getDisplay().getRotation());
            status.put("image_rotation", uiRotation);
            status.put("ui_rotation", contentRoot.getRotation());
            status.put("menu_rotation", dialogSurfaces.isEmpty() ? JSONObject.NULL : dialogSurfaces.get(dialogSurfaces.size() - 1).content.getRotation());
            status.put("sensor_orientation", sensorOrientation);
            status.put("last_frame_bytes", lastFrameBytes);
            status.put("last_request_ms", lastRequestMs);
            status.put("last_decode_ms", lastDecodeMs);
            status.put("server_render_ms", serverRenderMs < 0 ? JSONObject.NULL : serverRenderMs);
            status.put("settings_orientation", sharedSettings.optString("android_orientation", "auto"));
            status.put("settings_layout", sharedSettings.optString("android_layout", "single"));
            status.put("connected", resumed && frameConnected);
            status.put("source_fresh", resumed && sourceFresh);
            snapshot = status.toString().getBytes(java.nio.charset.StandardCharsets.UTF_8);
        } catch (Exception ignored) {
            diagnosticsWriting.set(false);
            return;
        }
        try {
            diagnostics.execute(() -> {
                AtomicFile file = new AtomicFile(destination);
                FileOutputStream output = null;
                try {
                    output = file.startWrite();
                    output.write(snapshot);
                    file.finishWrite(output);
                } catch (Exception ignored) {
                    if (output != null) file.failWrite(output);
                } finally {
                    diagnosticsWriting.set(false);
                }
            });
        } catch (RejectedExecutionException ignored) {
            diagnosticsWriting.set(false);
        }
    }

    private void saveSettingsPatch(JSONObject patch, java.util.function.Consumer<Boolean> feedback) {
        if (settingsWritePending) {
            Toast.makeText(this, "正在保存", Toast.LENGTH_SHORT).show();
            if (feedback != null) feedback.accept(false);
            return;
        }
        if (!resumed || destroyed || server.token.isEmpty()) {
            if (feedback != null) feedback.accept(false);
            Toast.makeText(this, "未连接，设置未保存", Toast.LENGTH_SHORT).show();
            return;
        }
        if (patch.length() == 0) {
            if (feedback != null) feedback.accept(true);
            return;
        }
        settingsWritePending = true;
        pendingSaveFeedback = feedback;
        main.removeCallbacks(poll);
        final int generation = epoch;
        final BridgeConnection target = server;
        try {
            network.execute(() -> {
                SettingsResult result = exchangeSettings(target, patch, generation);
                main.post(() -> {
                    if (destroyed || !resumed || generation != epoch) return;
                    settingsWritePending = false;
                    java.util.function.Consumer<Boolean> callback = pendingSaveFeedback;
                    pendingSaveFeedback = null;
                    if (result.ok) {
                        settingsConfirmed = true;
                        settingsSyncFailed = false;
                        settingsErrorUntil = 0;
                        applySettings(result.settings);
                        lastSettingsFetch = SystemClock.elapsedRealtime();
                        etag = null;
                    } else {
                        settingsErrorUntil = SystemClock.elapsedRealtime() + 5000;
                        showState("设置未保存");
                        Toast.makeText(this, "设置未保存，请检查连接后重试", Toast.LENGTH_SHORT).show();
                    }
                    if (callback != null) callback.accept(result.ok);
                    main.removeCallbacks(poll);
                    main.post(poll);
                });
            });
        } catch (RejectedExecutionException ignored) {
            settingsWritePending = false;
            pendingSaveFeedback = null;
            if (feedback != null) feedback.accept(false);
        }
    }

    private void showDisplaySettings() {
        if (!resumed || destroyed || dialog != null) return;
        if (!settingsConfirmed || settingsSyncFailed) {
            if (server.token.isEmpty()) { showConnectionSettings(); return; }
            settingsReady = this::showDisplaySettings;
            lastSettingsFetch = 0;
            showState("读取显示设置…");
            return;
        }
        final JSONObject initial;
        try { initial = new JSONObject(sharedSettings.toString()); }
        catch (Exception ignored) { return; }
        LinearLayout fields = new LinearLayout(this);
        fields.setOrientation(LinearLayout.VERTICAL);
        fields.setPadding(dp(24), dp(4), dp(24), dp(8));
        List<SettingField> bindings = new ArrayList<>();
        addChoice(fields, bindings, initial, "android_theme", "掌机显示", THEMES,
            new String[] {"自动", "时钟", "系统", "天空", "宠物"}, "auto");
        addChoice(fields, bindings, initial, "android_layout", "屏幕布局",
            new String[] {"single", "dual", "triple", "strip", "quad"},
            new String[] {"单屏", "双屏并排", "三屏并排", "四屏并排", "四宫格"}, "single");
        addChoice(fields, bindings, initial, "android_orientation", "屏幕方向",
            new String[] {"auto", "portrait", "landscape", "reverse_portrait", "reverse_landscape"},
            new String[] {"跟随重力", "强制 0°", "强制 90°", "强制 180°", "强制 270°"}, "auto");
        addNumber(fields, bindings, initial, "android_brightness", "掌机亮度（0 跟随系统）", 0, 100, 0);
        addToggle(fields, bindings, initial, "android_night_dim", "夜间降亮度", true);
        addChoice(fields, bindings, initial, "android_fps", "目标帧率",
            new String[] {"15", "30", "60"}, new String[] {"15 FPS", "30 FPS", "60 FPS"}, "30");
        addChoice(fields, bindings, initial, "idle_theme", "待机主题",
            new String[] {"clock", "system", "sky", "pet"}, new String[] {"时钟", "系统", "天空", "宠物"}, "clock");
        addChoice(fields, bindings, initial, "dot_pattern", "工作点阵",
            new String[] {"agent_status", "thinking"}, new String[] {"Agent Status", "Thinking"}, "agent_status");
        addNumber(fields, bindings, initial, "font_size", "字号", 60, 82, 76);
        addNumber(fields, bindings, initial, "brightness", "小屏亮度", 1, 255, 255);
        addToggle(fields, bindings, initial, "show_title", "显示任务标题", true);
        addToggle(fields, bindings, initial, "animation", "动画", true);
        addChoice(fields, bindings, initial, "color_mode", "颜色",
            new String[] {"agent", "custom"}, new String[] {"跟随 Agent", "自定义"}, "agent");
        addColor(fields, bindings, initial);
        TextView error = new TextView(this);
        error.setTextColor(0xFFFFAAA4);
        error.setVisibility(View.GONE);
        fields.addView(error, new LinearLayout.LayoutParams(-1, -2));
        ScrollView scroll = new ScrollView(this);
        scroll.setFillViewport(false);
        scroll.addView(fields);
        AlertDialog next = new AlertDialog.Builder(this).setTitle("显示设置")
            .setView(scroll).setNegativeButton("取消", null).setPositiveButton("保存", null).create();
        next.setOnShowListener(d -> next.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            JSONObject patch = new JSONObject();
            try {
                for (SettingField field : bindings) {
                    Object value = field.read.read();
                    if (!java.util.Objects.equals(value, field.original)) patch.put(field.key, value);
                }
            } catch (Exception invalid) {
                error.setText(invalid.getMessage() == null ? "请检查设置值" : invalid.getMessage());
                error.setVisibility(View.VISIBLE);
                return;
            }
            next.getButton(AlertDialog.BUTTON_POSITIVE).setEnabled(false);
            error.setVisibility(View.GONE);
            saveSettingsPatch(patch, ok -> {
                if (dialog != next) return;
                next.getButton(AlertDialog.BUTTON_POSITIVE).setEnabled(true);
                if (ok) next.dismiss();
                else {
                    error.setText("设置未确认保存，请重试");
                    error.setVisibility(View.VISIBLE);
                }
            });
        }));
        presentDialog(next);
        next.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN | WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
    }

    private void addLabel(LinearLayout fields, String text) {
        TextView label = new TextView(this);
        label.setText(text);
        label.setTextSize(14);
        label.setPadding(0, dp(10), 0, 0);
        fields.addView(label, new LinearLayout.LayoutParams(-1, -2));
    }

    private void addChoice(LinearLayout fields, List<SettingField> bindings, JSONObject settings,
                           String key, String label, String[] values, String[] labels, String fallback) {
        addLabel(fields, label);
        Button choice = new Button(this);
        choice.setAllCaps(false);
        choice.setContentDescription(label);
        String current = settings.optString(key, fallback);
        int selected = 0;
        for (int i = 0; i < values.length; i++) if (values[i].equals(current)) selected = i;
        final int[] selection = {selected};
        choice.setText(labels[selected] + " ▾");
        choice.setOnClickListener(v -> {
            AlertDialog options = new AlertDialog.Builder(this).setTitle(label)
                .setSingleChoiceItems(labels, selection[0], (d, index) -> {
                    selection[0] = index;
                    choice.setText(labels[index] + " ▾");
                    d.dismiss();
                }).setNegativeButton("取消", null).create();
            presentDialog(options);
        });
        fields.addView(choice, new LinearLayout.LayoutParams(-1, dp(48)));
        boolean number = key.equals("android_fps");
        Object original = number ? Integer.valueOf(values[selected]) : values[selected];
        bindings.add(new SettingField(key, original, () -> number
            ? Integer.valueOf(values[selection[0]]) : values[selection[0]]));
    }

    private void addNumber(LinearLayout fields, List<SettingField> bindings, JSONObject settings,
                           String key, String label, int min, int max, int fallback) {
        addLabel(fields, label);
        EditText edit = new EditText(this);
        edit.setSingleLine(true);
        edit.setInputType(InputType.TYPE_CLASS_NUMBER);
        edit.setContentDescription(label);
        int original = settings.optInt(key, fallback);
        edit.setText(String.valueOf(original));
        fields.addView(edit, new LinearLayout.LayoutParams(-1, -2));
        bindings.add(new SettingField(key, original, () -> {
            int value;
            try { value = Integer.parseInt(edit.getText().toString().trim()); }
            catch (NumberFormatException invalid) { value = min - 1; }
            if (value < min || value > max) {
                edit.requestFocus();
                throw new IllegalArgumentException(label + "需在 " + min + "–" + max + " 之间");
            }
            return value;
        }));
    }

    private void addToggle(LinearLayout fields, List<SettingField> bindings, JSONObject settings,
                           String key, String label, boolean fallback) {
        CheckBox toggle = new CheckBox(this);
        toggle.setText(label);
        boolean original = settings.optBoolean(key, fallback);
        toggle.setChecked(original);
        fields.addView(toggle, new LinearLayout.LayoutParams(-1, dp(48)));
        bindings.add(new SettingField(key, original, toggle::isChecked));
    }

    private void addColor(LinearLayout fields, List<SettingField> bindings, JSONObject settings) {
        addLabel(fields, "自定义颜色");
        EditText color = new EditText(this);
        color.setSingleLine(true);
        color.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS);
        color.setContentDescription("自定义颜色");
        String original = settings.optString("custom_color", "#FFFFFF").toUpperCase(java.util.Locale.ROOT);
        color.setText(original);
        fields.addView(color, new LinearLayout.LayoutParams(-1, -2));
        bindings.add(new SettingField("custom_color", original, () -> {
            String value = color.getText().toString().trim().toUpperCase(java.util.Locale.ROOT);
            if (!value.matches("#[0-9A-F]{6}")) {
                color.requestFocus();
                throw new IllegalArgumentException("自定义颜色格式：#RRGGBB");
            }
            return value;
        }));
    }

    private void setThemeIndex(int index) {
        int next = (index % THEMES.length + THEMES.length) % THEMES.length;
        JSONObject patch = new JSONObject();
        try { patch.put("android_theme", THEMES[next]); }
        catch (Exception ignored) { return; }
        saveSettingsPatch(patch, null);
    }

    private void showThemeMenu() {
        if (!resumed || destroyed || dialog != null) return;
        String[] labels = THEME_LABELS;
        if (approvalsButton.getVisibility() == View.VISIBLE) {
            labels = java.util.Arrays.copyOf(THEME_LABELS, THEME_LABELS.length + 1);
            labels[THEME_LABELS.length] = "权限请求";
        }
        AlertDialog next = new AlertDialog.Builder(this)
            .setSingleChoiceItems(labels, theme, (d, which) -> {
                d.dismiss();
                if (which == THEMES.length) main.post(this::showDisplaySettings);
                else if (which == THEMES.length + 1) main.post(this::showConnectionSettings);
                else if (which == THEME_LABELS.length) main.post(this::showApprovals);
                else setThemeIndex(which);
            }).create();
        presentDialog(next);
    }

    private void showConnectionSettings() {
        if (!resumed || destroyed || dialog != null) return;
        presentDialog(new AlertDialog.Builder(this).setTitle("连接 Mac")
            .setItems(new String[]{"无线配对", "USB 连接", "手动配对"}, (d, which) -> {
                d.dismiss();
                main.post(() -> {
                    if (!resumed || destroyed || dialog != null) return;
                    if (which == 0) showWirelessSetup();
                    else if (which == 1) presentDialog(new AlertDialog.Builder(this)
                        .setTitle("USB 连接")
                        .setMessage("开启 USB 调试，用线连接 Mac 并允许调试。在 Mac 的「设备」点「安装并连接」。")
                        .setPositiveButton("完成", null).create());
                    else showManualSetup();
                });
            }).create());
    }

    private void showWirelessSetup() {
        cancelPending();
        wireless = new WirelessSetup(this, network, connection -> {
            WirelessSetup setup = wireless;
            if (setup == null) return;
            wireless = null;
            setup.pause();
            setup.dialog.dismiss();
            saveConnection(connection);
        });
        presentDialog(wireless.dialog);
        wireless.dialog.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN
                | WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        wireless.resume();
    }

    private void showManualSetup() {
        LinearLayout fields = new LinearLayout(this);
        fields.setOrientation(LinearLayout.VERTICAL);
        fields.setPadding(dp(24), dp(4), dp(24), dp(8));
        EditText address = new EditText(this);
        address.setSingleLine(true);
        address.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        address.setHint("地址");
        address.setContentDescription("服务器地址");
        address.setText(server.pin.isEmpty() ? server.endpoint : DEFAULT_ENDPOINT);
        fields.addView(address, new LinearLayout.LayoutParams(-1, -2));
        EditText pairing = new EditText(this);
        pairing.setSingleLine(true);
        pairing.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        pairing.setHint("配对码");
        pairing.setContentDescription("配对码");
        if (server.pin.isEmpty()) pairing.setText(server.token);
        fields.addView(pairing, new LinearLayout.LayoutParams(-1, -2));
        TextView error = new TextView(this);
        error.setTextColor(0xFFFFAAA4);
        error.setVisibility(View.GONE);
        fields.addView(error, new LinearLayout.LayoutParams(-1, -2));
        ScrollView scroll = new ScrollView(this);
        scroll.addView(fields);
        AlertDialog next = new AlertDialog.Builder(this).setTitle("手动配对")
            .setView(scroll).setNegativeButton("取消", null).setPositiveButton("连接", null).create();
        next.setOnShowListener(d -> next.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            String validatedAddress;
            String validatedToken;
            try {
                validatedAddress = validateEndpoint(address.getText().toString());
            } catch (IllegalArgumentException e) {
                error.setText("请输入有效的 HTTP 或 HTTPS 地址");
                error.setVisibility(View.VISIBLE);
                address.requestFocus();
                return;
            }
            try {
                validatedToken = validateToken(pairing.getText().toString());
            } catch (IllegalArgumentException e) {
                error.setText("请输入配对码");
                error.setVisibility(View.VISIBLE);
                pairing.requestFocus();
                return;
            }
            saveConnection(new BridgeConnection(validatedAddress, validatedToken));
            next.dismiss();
        }));
        presentDialog(next);
        next.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN | WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
    }

    private ApprovalTransport.Lifecycle approvalLifecycle(int generation, AtomicBoolean attempt) {
        return new ApprovalTransport.Lifecycle() {
            public boolean current() { return generation == epoch && (attempt == null || attempt.get()); }
            public void opened(HttpURLConnection connection) { activeConnection = connection; }
            public void closed(HttpURLConnection connection) {
                if (activeConnection == connection) activeConnection = null;
            }
        };
    }

    private void applyApprovals(ApprovalTransport.Reply reply) {
        JSONArray requests = reply.ok() ? reply.body.optJSONArray("requests") : null;
        double serverTime = reply.ok() ? reply.body.optDouble("server_time", 0) : 0;
        if (requests == null || requests.length() > 16 || !Double.isFinite(serverTime) || serverTime <= 0) {
            approvalsAvailable = false;
            refreshApprovalUi();
            return;
        }
        Map<String, JSONObject> replacement = new LinkedHashMap<>();
        for (int i = 0; i < requests.length(); i++) {
            JSONObject request = requests.optJSONObject(i);
            if (request == null || !"claude".equals(request.optString("source"))
                || !request.optString("id").matches("[0-9a-f]{32}")) continue;
            double expires = request.optDouble("expires_at", 0);
            if (!Double.isFinite(expires) || expires <= 0) continue;
            replacement.put(request.optString("id"), request);
        }
        approvals.clear();
        approvals.putAll(replacement);
        approvalsAvailable = true;
        approvalsServerTime = serverTime;
        approvalsObservedAt = SystemClock.elapsedRealtime();
        refreshApprovalUi();
    }

    private boolean approvalConnectionFresh() {
        return resumed && approvalsAvailable && SystemClock.elapsedRealtime() - approvalsObservedAt <= 4000;
    }

    private double estimatedApprovalTime() {
        return approvalsServerTime + (SystemClock.elapsedRealtime() - approvalsObservedAt) / 1000.0;
    }

    private static boolean canDecide(JSONObject request, String decision, double serverTime) {
        return request != null && Double.isFinite(serverTime) && serverTime > 0
            && Double.isFinite(request.optDouble("expires_at", 0)) && "claude".equals(request.optString("source"))
            && "pending".equals(request.optString("status")) && request.optBoolean("actionable", false)
            && request.optDouble("expires_at", 0) > serverTime
            && ("allow".equals(decision)
                ? !request.optBoolean("truncated", true) && !request.isNull("tool_input") && request.has("tool_input")
                    && request.optBoolean("can_allow", false)
                : request.optBoolean("can_deny", false));
    }

    private static String approvalSignature(JSONObject request) {
        return request.optString("tool_name") + "\u0000" + request.optString("summary") + "\u0000"
            + String.valueOf(request.opt("tool_input")) + "\u0000" + String.valueOf(request.opt("tool_input_preview"))
            + "\u0000" + request.optBoolean("truncated", true);
    }

    private void refreshApprovalUi() {
        int pending = 0;
        double now = estimatedApprovalTime();
        for (JSONObject request : approvals.values()) {
            if ("pending".equals(request.optString("status")) && request.optDouble("expires_at", 0) > now) pending++;
        }
        approvalsButton.setText("待确认 " + pending);
        approvalsButton.setVisibility(pending > 0 ? View.VISIBLE : View.GONE);
        ApprovalCard card = approvalCard;
        if (card == null || !card.dialog.isShowing()) return;
        JSONObject current = approvals.get(card.id);
        boolean fresh = approvalConnectionFresh();
        boolean same = current != null && card.signature.equals(approvalSignature(current));
        card.allow.setEnabled(!approvalWritePending && fresh && same && !card.completedAttempt && !card.submitted && canDecide(current, "allow", now));
        card.deny.setEnabled(!approvalWritePending && fresh && same && !card.completedAttempt && !card.submitted && canDecide(current, "deny", now));
        if (approvalWritePending) return;
        if (card.submitted || current != null && "submitted".equals(current.optString("status"))) showApprovalStatus(card, "已提交");
        else if (card.completedAttempt) return;
        else if (!fresh) showApprovalStatus(card, "连接已断开，无法确认");
        else if (current == null || current.optDouble("expires_at", 0) <= now) showApprovalStatus(card, "请求已结束或过期");
        else if (!same) showApprovalStatus(card, "内容已变化，请重新打开查看");
        else if (current.optBoolean("truncated", true)) showApprovalStatus(card, "内容未完整显示，不能允许");
        else if (!current.optBoolean("actionable", false)) showApprovalStatus(card, "请求暂不可操作");
        else if (!card.messageLocked) showApprovalStatus(card, "");
    }

    private void showApprovals() {
        if (!resumed || destroyed || dialog != null) return;
        List<JSONObject> pending = new ArrayList<>();
        for (JSONObject request : approvals.values()) {
            if ("pending".equals(request.optString("status")) && request.optDouble("expires_at", 0) > estimatedApprovalTime()) pending.add(request);
        }
        if (pending.isEmpty()) return;
        if (pending.size() == 1) { showApproval(pending.get(0)); return; }
        String[] labels = new String[pending.size()];
        for (int i = 0; i < pending.size(); i++) {
            String summary = pending.get(i).optString("summary").replace('\n', ' ');
            if (summary.length() > 80) summary = summary.substring(0, 80) + "…";
            labels[i] = pending.get(i).optString("tool_name", "Claude Code") + (summary.isEmpty() ? "" : "\n" + summary);
        }
        AlertDialog list = new AlertDialog.Builder(this).setTitle("权限请求")
            .setItems(labels, (d, index) -> {
                d.dismiss();
                main.post(() -> showApproval(pending.get(index)));
            }).setNegativeButton("关闭", null).create();
        presentDialog(list);
    }

    private void showApproval(JSONObject request) {
        if (!resumed || destroyed || dialog != null) return;
        LinearLayout body = new LinearLayout(this);
        body.setOrientation(LinearLayout.VERTICAL);
        body.setPadding(dp(16), dp(12), dp(16), dp(16));
        LinearLayout header = new LinearLayout(this);
        header.setGravity(Gravity.CENTER_VERTICAL);
        TextView title = new TextView(this);
        title.setText("Claude Code · " + request.optString("tool_name", "权限请求"));
        title.setTextSize(22);
        title.setTypeface(null, android.graphics.Typeface.BOLD);
        title.setMaxLines(2);
        header.addView(title, new LinearLayout.LayoutParams(0, -2, 1));
        Button close = new Button(this);
        close.setId(View.generateViewId());
        close.setText("×");
        close.setTextSize(32);
        close.setPadding(0, 0, 0, 0);
        close.setMinimumWidth(0);
        close.setMinimumHeight(0);
        close.setContentDescription("忽略并关闭");
        close.setBackground(approvalButtonBackground(0xFF64748B, 0xFF475569));
        close.setTextColor(Color.WHITE);
        close.setFocusableInTouchMode(true);
        header.addView(close, new LinearLayout.LayoutParams(dp(48), dp(48)));
        body.addView(header, new LinearLayout.LayoutParams(-1, dp(56)));
        LinearLayout operation = new LinearLayout(this);
        operation.setOrientation(LinearLayout.VERTICAL);
        TextView details = new TextView(this);
        details.setTextSize(17);
        details.setTypeface(android.graphics.Typeface.MONOSPACE);
        details.setPadding(0, dp(12), 0, dp(12));
        Object input = request.opt("tool_input");
        String text;
        String description = "";
        try {
            if (input instanceof JSONObject) {
                // Only the presentation copy changes: the original input and approval signature stay intact.
                JSONObject displayed = new JSONObject(input.toString());
                Object explanation = displayed.opt("description");
                if (explanation instanceof String && !((String) explanation).isEmpty()) {
                    description = (String) explanation;
                    displayed.remove("description");
                }
                text = displayed.length() == 0 && !description.isEmpty() ? "" : displayed.toString(2);
            }
            else if (input instanceof JSONArray) text = ((JSONArray) input).toString(2);
            else text = input == null || input == JSONObject.NULL ? request.optString("tool_input_preview", "") : String.valueOf(input);
        } catch (Exception ignored) { text = "无法显示完整操作内容"; }
        if (!description.isEmpty()) {
            TextView explanation = new TextView(this);
            explanation.setText(description);
            explanation.setTextSize(22);
            explanation.setTextColor(Color.WHITE);
            explanation.setPadding(0, dp(12), 0, dp(4));
            operation.addView(explanation, new LinearLayout.LayoutParams(-1, -2));
        }
        details.setText(text);
        if (!text.isEmpty()) operation.addView(details, new LinearLayout.LayoutParams(-1, -2));
        ScrollView scroll = new ScrollView(this);
        scroll.setFillViewport(false);
        scroll.addView(operation, new ViewGroup.LayoutParams(-1, -2));
        body.addView(scroll, new LinearLayout.LayoutParams(-1, 0, 1));
        TextView status = new TextView(this);
        status.setTextColor(0xFFFFD18C);
        status.setTextSize(18);
        status.setPadding(0, dp(8), 0, dp(8));
        status.setVisibility(View.GONE);
        body.addView(status, new LinearLayout.LayoutParams(-1, -2));
        LinearLayout actions = new LinearLayout(this);
        actions.setPadding(0, dp(8), 0, 0);
        Button allow = approvalActionButton("✓", "允许一次", Color.WHITE, 0xFF16A34A, 0xFF15803D);
        Button deny = approvalActionButton("✕", "拒绝", Color.WHITE, 0xFFDC2626, 0xFFB91C1C);
        LinearLayout.LayoutParams allowPlacement = new LinearLayout.LayoutParams(0, dp(96), 1);
        allowPlacement.rightMargin = dp(8);
        LinearLayout.LayoutParams denyPlacement = new LinearLayout.LayoutParams(0, dp(96), 1);
        denyPlacement.leftMargin = dp(8);
        actions.addView(allow, allowPlacement);
        actions.addView(deny, denyPlacement);
        body.addView(actions, new LinearLayout.LayoutParams(-1, -2));
        close.setNextFocusDownId(deny.getId());
        allow.setNextFocusRightId(deny.getId());
        deny.setNextFocusLeftId(allow.getId());
        allow.setNextFocusUpId(close.getId());
        deny.setNextFocusUpId(close.getId());
        AlertDialog next = new AlertDialog.Builder(this).create();
        next.setView(body, 0, 0, 0, 0);
        ApprovalCard card = new ApprovalCard(request.optString("id"), approvalSignature(request), next, status, body, allow, deny, close);
        approvalCard = card;
        allow.setOnClickListener(v -> submitApproval(card, "allow"));
        deny.setOnClickListener(v -> submitApproval(card, "deny"));
        close.setOnClickListener(v -> next.dismiss());
        next.setOnShowListener(d -> {
            refreshApprovalUi();
        });
        presentDialog(next);
        close.post(() -> { if (approvalCard == card && next.isShowing()) close.requestFocus(); });
    }

    private Button approvalActionButton(String symbol, String label, int foreground, int background, int pressed) {
        Button button = new Button(this);
        button.setId(View.generateViewId());
        button.setAllCaps(false);
        button.setGravity(Gravity.CENTER);
        button.setPadding(dp(8), dp(4), dp(8), dp(4));
        button.setTextSize(20);
        button.setMaxLines(2);
        button.setMinimumHeight(dp(72));
        SpannableString text = new SpannableString(symbol + "\n" + label);
        text.setSpan(new RelativeSizeSpan(1.7f), 0, symbol.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        button.setText(text);
        button.setContentDescription(label);
        button.setBackground(approvalButtonBackground(background, pressed));
        button.setTextColor(new ColorStateList(new int[][] {new int[] {-android.R.attr.state_enabled}, new int[] {}},
            new int[] {0xFF7F8A83, foreground}));
        return button;
    }

    private StateListDrawable approvalButtonBackground(int background, int pressed) {
        StateListDrawable states = new StateListDrawable();
        int[][] conditions = {new int[] {-android.R.attr.state_enabled}, new int[] {android.R.attr.state_pressed},
            new int[] {android.R.attr.state_focused}, new int[] {}};
        int[] colors = {0xFF2C332F, pressed, background, background};
        for (int i = 0; i < conditions.length; i++) {
            GradientDrawable shape = new GradientDrawable();
            shape.setColor(colors[i]);
            shape.setCornerRadius(dp(14));
            if (i == 2) shape.setStroke(dp(3), 0xFFE9F5EE);
            states.addState(conditions[i], shape);
        }
        return states;
    }

    private void showApprovalStatus(ApprovalCard card, String text) {
        card.status.setText(text);
        card.status.setVisibility(text.isEmpty() ? View.GONE : View.VISIBLE);
    }

    private void cancelApprovalRestore(ApprovalCard card) {
        if (card.restoreTask != null) main.removeCallbacks(card.restoreTask);
        card.restoreTask = null;
    }

    private void scheduleApprovalRestore(ApprovalCard card, int generation) {
        cancelApprovalRestore(card);
        card.restoreTask = () -> {
            if (resumed && !destroyed && epoch == generation && approvalCard == card && card.dialog.isShowing()) card.dialog.dismiss();
        };
        main.postDelayed(card.restoreTask, 5000);
    }

    private void submitApproval(ApprovalCard card, String decision) {
        JSONObject current = approvals.get(card.id);
        if (card.completedAttempt || approvalWritePending || settingsWritePending || !approvalConnectionFresh()
            || !canDecide(current, decision, estimatedApprovalTime()) || !card.signature.equals(approvalSignature(current))) {
            refreshApprovalUi();
            return;
        }
        approvalWritePending = true;
        cancelApprovalRestore(card);
        card.messageLocked = false;
        showApprovalStatus(card, "重新确认请求…");
        refreshApprovalUi();
        main.removeCallbacks(poll);
        final int generation = epoch;
        final BridgeConnection target = server;
        final AtomicBoolean attempt = new AtomicBoolean(true);
        pendingApprovalAttempt = attempt;
        network.execute(() -> {
            ApprovalTransport.Lifecycle lifecycle = approvalLifecycle(generation, attempt);
            ApprovalTransport.Reply refreshed = ApprovalTransport.exchange(target, "/v1/approvals", null, lifecycle);
            JSONObject fresh = null;
            JSONArray requests = refreshed.ok() ? refreshed.body.optJSONArray("requests") : null;
            if (requests != null && requests.length() <= 16) {
                for (int i = 0; i < requests.length(); i++) {
                    JSONObject item = requests.optJSONObject(i);
                    if (item != null && card.id.equals(item.optString("id"))) fresh = item;
                }
            }
            ApprovalTransport.Reply posted = null;
            String failure = "无法重新确认请求，未提交";
            if (refreshed.ok()) {
                failure = "请求已结束或不可操作";
                if (fresh != null && !card.signature.equals(approvalSignature(fresh))) failure = "内容已变化，请重新打开查看";
                else if (canDecide(fresh, decision, refreshed.body.optDouble("server_time", Double.POSITIVE_INFINITY)) && lifecycle.current()) {
                    JSONObject command = new JSONObject();
                    try { command.put("decision", decision); } catch (Exception ignored) { }
                    posted = ApprovalTransport.exchange(target, "/v1/approvals/" + card.id, command, lifecycle);
                    failure = approvalFailure(posted);
                }
            }
            final ApprovalTransport.Reply response = posted;
            final String error = failure;
            main.post(() -> {
                if (destroyed || !resumed || generation != epoch) return;
                approvalWritePending = false;
                if (pendingApprovalAttempt == attempt) pendingApprovalAttempt = null;
                applyApprovals(refreshed);
                if (approvalCard == card && card.dialog.isShowing()) {
                    boolean accepted = response != null && response.ok() && card.id.equals(response.body.optString("id"))
                        && decision.equals(response.body.optString("decision"))
                        && ("submitted".equals(response.body.optString("status")) || "delivered".equals(response.body.optString("status")));
                    card.submitted = accepted;
                    card.completedAttempt = true;
                    card.messageLocked = true;
                    showApprovalStatus(card, accepted ? "已提交" : error);
                    if (accepted) {
                        JSONObject record = approvals.get(card.id);
                        if (record != null) try { record.put("status", "submitted"); } catch (Exception ignored) { }
                    }
                    refreshApprovalUi();
                    scheduleApprovalRestore(card, generation);
                }
                lastSettingsFetch = 0;
                main.removeCallbacks(poll);
                main.post(poll);
            });
        });
    }

    private static String approvalFailure(ApprovalTransport.Reply response) {
        if (response.status == 0) return "提交结果未确认，请查看电脑";
        if (response.status == 410) return "请求已过期";
        if (response.status == 404) return "请求已结束";
        if (response.status == 403) return "此连接不允许审批";
        if (response.status == 503) return "审批通道暂不可用";
        if (response.status == 409) return "请求已处理或当前操作不允许";
        return "未能确认提交，请重试";
    }

    private void presentDialog(AlertDialog next) {
        final AlertDialog parent = dialog;
        dialog = next;
        next.setOnDismissListener(d -> {
            if (wireless != null && wireless.dialog == next) {
                wireless.pause();
                wireless = null;
                if (!server.token.isEmpty()) restartPolling();
            }
            if (approvalCard != null && approvalCard.dialog == next) {
                cancelApprovalRestore(approvalCard);
                if (pendingApprovalAttempt != null) pendingApprovalAttempt.set(false);
                approvalCard = null;
            }
            for (int i = dialogSurfaces.size() - 1; i >= 0; i--) {
                if (dialogSurfaces.get(i).dialog == next) dialogSurfaces.remove(i);
            }
            if (dialog == next) dialog = parent != null && parent.isShowing() ? parent : null;
            immersive();
        });
        next.setOnKeyListener((d, keyCode, event) -> {
            if (keyCode == KeyEvent.KEYCODE_BUTTON_B) {
                if (event.getAction() == KeyEvent.ACTION_UP) d.dismiss();
                return true;
            }
            if (keyCode == KeyEvent.KEYCODE_BUTTON_A) {
                next.dispatchKeyEvent(new KeyEvent(event.getAction(), KeyEvent.KEYCODE_DPAD_CENTER));
                return true;
            }
            return false;
        });
        next.show();
        boolean isApproval = approvalCard != null && approvalCard.dialog == next;
        Window window = next.getWindow();
        window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
        window.getDecorView().setPadding(0, 0, 0, 0);
        window.getDecorView().setSystemUiVisibility(getWindow().getDecorView().getSystemUiVisibility());
        window.setLayout(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
        window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        window.setDimAmount(isApproval ? 0.30f : 0.55f);

        // Keep AlertDialog's existing controls and listeners, but place its complete panel in a
        // full-window rotating surface. Unlike rotating the decor, this also reflows landscape forms.
        ViewGroup nativeContent = window.findViewById(android.R.id.content);
        FrameLayout modalViewport = new FrameLayout(this);
        FrameLayout rotating = new FrameLayout(this);
        int margin = dp(isApproval ? 32 : 16);
        rotating.setPadding(margin, margin, margin, margin);
        rotating.setOnClickListener(v -> next.cancel());
        modalViewport.setOnClickListener(v -> next.cancel());
        modalViewport.addView(rotating, new FrameLayout.LayoutParams(-1, -1, Gravity.CENTER));
        FrameLayout card = new FrameLayout(this);
        card.setClickable(true);
        GradientDrawable background = new GradientDrawable();
        background.setColor(0xFF202522);
        background.setCornerRadius(dp(16));
        card.setBackground(background);
        while (nativeContent.getChildCount() > 0) {
            View panel = nativeContent.getChildAt(0);
            nativeContent.removeViewAt(0);
            card.addView(panel, new FrameLayout.LayoutParams(-1, -2));
        }
        rotating.addView(card, new FrameLayout.LayoutParams(-1, -2, Gravity.CENTER));
        nativeContent.addView(modalViewport, new ViewGroup.LayoutParams(-1, -1));
        View approvalContent = isApproval ? approvalCard.content : null;
        DialogSurface surface = new DialogSurface(next, modalViewport, rotating, approvalContent);
        dialogSurfaces.add(surface);
        modalViewport.addOnLayoutChangeListener((v, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) ->
            layoutDialogSurface(surface));
        modalViewport.post(() -> layoutDialogSurface(surface));
    }

    private void dismissDialogs() {
        for (DialogSurface surface : new ArrayList<>(dialogSurfaces)) surface.dialog.dismiss();
        if (dialog != null) dialog.dismiss();
        dialog = null;
    }

    private void stopRediscovery() {
        if (rediscovery != null) rediscovery.stop();
        rediscovery = null;
    }

    private void rediscoverMac() {
        if (server.pin.isEmpty() || server.serviceName.isEmpty() || rediscovery != null
                || SystemClock.elapsedRealtime() < nextDiscovery) return;
        nextDiscovery = SystemClock.elapsedRealtime() + 30000;
        final int generation = epoch;
        rediscovery = new MacDiscovery(this, (name, ip) -> {
            if (ip == null || !server.serviceName.equals(name)) return;
            String base = WirelessPairing.endpoint(ip);
            if (server.endpoint.equals(base)) return;
            stopRediscovery();
            // A matching Bonjour name is only a hint. Authenticate before replacing the saved IP.
            BridgeConnection candidate = new BridgeConnection(base, server.token, server.pin, name);
            network.execute(() -> {
                SettingsResult result = exchangeSettings(candidate, null, generation);
                main.post(() -> {
                    if (result.ok && generation == epoch && !frameConnected && resumed && !destroyed)
                        saveConnection(candidate);
                });
            });
        });
        final MacDiscovery search = rediscovery;
        main.postDelayed(() -> { if (rediscovery == search) stopRediscovery(); }, 12000);
    }

    private void saveConnection(BridgeConnection connection) {
        boolean changed = !connection.endpoint.equals(server.endpoint) || !connection.token.equals(server.token)
                || !connection.pin.equals(server.pin);
        server = connection;
        nextDiscovery = 0;
        preferences.edit().putString("endpoint", server.endpoint).putString("token", server.token)
                .putString("pin", server.pin).putString("service", server.serviceName).apply();
        etag = null;
        if (changed) {
            // A frame from another host must not appear to belong to the new connection.
            image.clearFrames();
            hasFrame = false;
            frameWidth = 0;
            frameHeight = 0;
            frameConnected = false;
            sourceFresh = false;
            settingsConfirmed = false;
            settingsSyncFailed = false;
            approvals.clear();
            approvalsAvailable = false;
            refreshApprovalUi();
            preferences.edit().remove("settings_cache").apply();
            applySettings(new JSONObject());
        }
        restartPolling();
    }

    static String validateEndpoint(String value) {
        if (value == null || value.length() > 2048) throw new IllegalArgumentException();
        String result = value.trim();
        try {
            URI uri = new URI(result);
            if (!("http".equalsIgnoreCase(uri.getScheme()) || "https".equalsIgnoreCase(uri.getScheme()))
                || uri.getHost() == null || uri.getRawUserInfo() != null
                || uri.getRawQuery() != null || uri.getRawFragment() != null
                || uri.getPort() > 65535 || uri.getPort() == 0) throw new IllegalArgumentException();
            while (result.endsWith("/")) result = result.substring(0, result.length() - 1);
            return result;
        } catch (Exception e) {
            throw new IllegalArgumentException();
        }
    }

    static String validateToken(String value) {
        if (value == null) throw new IllegalArgumentException();
        String result = value.trim();
        if (result.isEmpty() || result.length() > 512) throw new IllegalArgumentException();
        for (int i = 0; i < result.length(); i++) {
            char c = result.charAt(i);
            if (c <= 32 || c >= 127) throw new IllegalArgumentException();
        }
        return result;
    }

    @Override public boolean onKeyDown(int keyCode, KeyEvent event) {
        if (dialog != null) return super.onKeyDown(keyCode, event);
        switch (keyCode) {
            case KeyEvent.KEYCODE_DPAD_LEFT:
            case KeyEvent.KEYCODE_BUTTON_L1:
                if (event.getRepeatCount() == 0) setThemeIndex(theme - 1);
                return true;
            case KeyEvent.KEYCODE_DPAD_RIGHT:
            case KeyEvent.KEYCODE_BUTTON_R1:
                if (event.getRepeatCount() == 0) setThemeIndex(theme + 1);
                return true;
            case KeyEvent.KEYCODE_BUTTON_A:
                if (event.getRepeatCount() == 0) setThemeIndex(0);
                return true;
            case KeyEvent.KEYCODE_BUTTON_X:
                if (event.getRepeatCount() == 0) showApprovals();
                return true;
            case KeyEvent.KEYCODE_BUTTON_START:
            case KeyEvent.KEYCODE_MENU:
            case KeyEvent.KEYCODE_DPAD_CENTER:
                if (event.getRepeatCount() == 0) showThemeMenu();
                return true;
            case KeyEvent.KEYCODE_BUTTON_B:
                if (event.getRepeatCount() == 0) onBackPressed();
                return true;
            default:
                return super.onKeyDown(keyCode, event);
        }
    }

    @Override public void onBackPressed() {
        if (dialog != null) dialog.dismiss();
        else if (theme != 0 && !backExitArmed) {
            backExitArmed = true;
            setThemeIndex(0);
        }
        else super.onBackPressed();
    }

    @Override public boolean onGenericMotionEvent(MotionEvent event) {
        if (dialog == null && (event.getSource() & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
            && event.getActionMasked() == MotionEvent.ACTION_MOVE) {
            float x = event.getAxisValue(MotionEvent.AXIS_HAT_X);
            if (Math.abs(x) < 0.5f) x = event.getAxisValue(MotionEvent.AXIS_X);
            int direction = x < -0.65f ? -1 : x > 0.65f ? 1 : Math.abs(x) < 0.35f ? 0 : hatDirection;
            if (direction != 0 && direction != hatDirection) setThemeIndex(theme + direction);
            hatDirection = direction;
            if (direction != 0) return true;
        }
        return super.onGenericMotionEvent(event);
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    private static final class FrameResult {
        PetLayers pet;
        final Bitmap bitmap;
        final String etag;
        final boolean ok;
        final boolean authError;
        final boolean sourceFresh;
        final String slots;
        final int bytes;
        final double requestMs;
        final double decodeMs;
        final double serverRenderMs;
        private FrameResult(Bitmap bitmap, String etag, boolean ok, boolean authError, boolean sourceFresh, String slots,
                            int bytes, double requestMs, double decodeMs, double serverRenderMs) {
            this.bitmap = bitmap;
            this.etag = etag;
            this.ok = ok;
            this.authError = authError;
            this.sourceFresh = sourceFresh;
            this.slots = slots;
            this.bytes = bytes;
            this.requestMs = requestMs;
            this.decodeMs = decodeMs;
            this.serverRenderMs = serverRenderMs;
        }
        static FrameResult success(Bitmap bitmap, String etag, boolean sourceFresh, String slots, int bytes, double requestMs, double decodeMs, double serverRenderMs) {
            return new FrameResult(bitmap, etag, true, false, sourceFresh, slots, bytes, requestMs, decodeMs, serverRenderMs);
        }
        static FrameResult failure(boolean authError) { return new FrameResult(null, null, false, authError, false, null, 0, 0, 0, -1); }
    }

    private final class MeasuredImageView extends TileDisplayView {
        MeasuredImageView() { super(MainActivity.this); }
        @Override protected void onDraw(Canvas canvas) {
            super.onDraw(canvas);
            if (hasFrame && getDrawable() != null && drawnSequence != receivedFrames) {
                drawnSequence = receivedFrames;
                drawnFrames++;
            }
        }
    }

    private static final class SettingsResult {
        final JSONObject settings;
        final boolean ok;
        SettingsResult(JSONObject settings, boolean ok) { this.settings = settings; this.ok = ok; }
        static SettingsResult failure() { return new SettingsResult(null, false); }
    }

    private static final class DialogSurface {
        final AlertDialog dialog;
        final FrameLayout viewport;
        final FrameLayout content;
        final View approvalContent;
        DialogSurface(AlertDialog dialog, FrameLayout viewport, FrameLayout content, View approvalContent) {
            this.dialog = dialog;
            this.viewport = viewport;
            this.content = content;
            this.approvalContent = approvalContent;
        }
    }

    private static final class ApprovalCard {
        final String id;
        final String signature;
        final AlertDialog dialog;
        final TextView status;
        final LinearLayout content;
        final Button allow;
        final Button deny;
        final Button close;
        boolean submitted;
        boolean messageLocked;
        boolean completedAttempt;
        Runnable restoreTask;
        ApprovalCard(String id, String signature, AlertDialog dialog, TextView status, LinearLayout content,
                     Button allow, Button deny, Button close) {
            this.id = id;
            this.signature = signature;
            this.dialog = dialog;
            this.status = status;
            this.content = content;
            this.allow = allow;
            this.deny = deny;
            this.close = close;
        }
    }

    private interface SettingReader { Object read(); }

    private static final class SettingField {
        final String key;
        final Object original;
        final SettingReader read;
        SettingField(String key, Object original, SettingReader read) {
            this.key = key;
            this.original = original;
            this.read = read;
        }
    }
}
