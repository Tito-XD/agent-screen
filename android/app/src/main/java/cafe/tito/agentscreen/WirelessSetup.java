package cafe.tito.agentscreen;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.Settings;
import android.text.InputType;
import android.text.method.DigitsKeyListener;
import android.view.Gravity;
import android.view.View;
import android.view.inputmethod.InputMethodManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.function.Consumer;

/** A foreground-only pairing sheet. The active display connection is untouched until approval. */
final class WirelessSetup {
    final AlertDialog dialog;
    private final Activity activity;
    private final ExecutorService network;
    private final Consumer<BridgeConnection> connected;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final TextView message;
    private final TextView code;
    private final LinearLayout hosts;
    private final LinearLayout manual;
    private final EditText address;
    private final Map<String, Button> choices = new LinkedHashMap<>();
    private MacDiscovery discovery;
    private WirelessPairing pending;
    private long deadline;
    private int failedPolls;
    private int generation;
    private boolean active;

    WirelessSetup(Activity activity, ExecutorService network, Consumer<BridgeConnection> connected) {
        this.activity = activity;
        this.network = network;
        this.connected = connected;
        LinearLayout content = new LinearLayout(activity);
        content.setOrientation(LinearLayout.VERTICAL);
        int padding = Math.round(20 * activity.getResources().getDisplayMetrics().density);
        content.setPadding(padding, 0, padding, padding / 2);

        code = new TextView(activity);
        code.setTextSize(36);
        code.setGravity(Gravity.CENTER);
        code.setLetterSpacing(0.12f);
        code.setTextColor("cafe.tito.agentscreen.ink".equals(activity.getPackageName()) ? 0xFF000000 : 0xFF9DE8C3);
        content.addView(code, -1, -2);
        message = new TextView(activity);
        message.setTextSize(16);
        message.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        content.addView(message, -1, -2);
        hosts = new LinearLayout(activity);
        hosts.setOrientation(LinearLayout.VERTICAL);
        content.addView(hosts, -1, -2);
        manual = new LinearLayout(activity);
        manual.setGravity(Gravity.CENTER_VERTICAL);
        address = new EditText(activity);
        address.setSingleLine(true);
        address.setHint("Mac 的 IP 地址");
        address.setContentDescription("Mac 的 IP 地址");
        address.setKeyListener(DigitsKeyListener.getInstance("0123456789."));
        address.setRawInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL);
        manual.addView(address, new LinearLayout.LayoutParams(0, -2, 1));
        Button pair = new Button(activity);
        pair.setText("配对");
        pair.setOnClickListener(v -> begin(address.getText().toString(), ""));
        manual.addView(pair);
        content.addView(manual, -1, -2);

        ScrollView scroll = new ScrollView(activity);
        scroll.addView(content);
        dialog = new AlertDialog.Builder(activity).setTitle("无线配对").setView(scroll)
                .setNeutralButton("Wi-Fi 设置", null).setNegativeButton("取消", null)
                .setPositiveButton("完成配对", null).create();
        dialog.setOnShowListener(d -> {
            dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener(v -> {
                try { activity.startActivity(new Intent(Settings.ACTION_WIFI_SETTINGS)); }
                catch (ActivityNotFoundException | SecurityException unavailable) {
                    message.setText("请从系统设置打开 Wi-Fi");
                }
            });
        });
    }

    void resume() {
        if (active || !dialog.isShowing()) return;
        active = true;
        browse("在同一局域网的 Mac 上打开「设备」→「无线配对」");
    }

    void pause() {
        active = false;
        generation++;
        stopDiscovery();
        cancelPending();
    }

    private void cancelPending() {
        if (pending != null && !network.isShutdown()) network.execute(pending::cancel);
        pending = null;
    }

    private void stopDiscovery() {
        if (discovery != null) discovery.stop();
        discovery = null;
        choices.clear();
        hosts.removeAllViews();
    }

    private void browse(String text) {
        cancelPending();
        message.setText(text);
        code.setVisibility(View.GONE);
        manual.setVisibility(View.VISIBLE);
        dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setVisibility(View.VISIBLE);
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setVisibility(View.GONE);
        discovery = new MacDiscovery(activity, (name, ip) -> {
            Button previous = choices.remove(name);
            if (previous != null) hosts.removeView(previous);
            if (ip == null) return;
            Button host = new Button(activity);
            host.setAllCaps(false);
            host.setText(name + " · " + ip);
            host.setOnClickListener(v -> begin(ip, name));
            choices.put(name, host);
            hosts.addView(host, -1, -2);
            if (choices.size() == 1 && !address.hasFocus()) host.requestFocus();
        });
    }

    private void begin(String ip, String name) {
        try { WirelessPairing.endpoint(ip); }
        catch (IllegalArgumentException invalid) {
            message.setText("请输入 Mac 上显示的局域网 IPv4 地址");
            address.requestFocus();
            return;
        }
        stopDiscovery();
        InputMethodManager keyboard = activity.getSystemService(InputMethodManager.class);
        if (keyboard != null) keyboard.hideSoftInputFromWindow(address.getWindowToken(), 0);
        manual.setVisibility(View.GONE);
        dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setVisibility(View.GONE);
        message.setText("正在连接 Mac…");
        int attempt = ++generation;
        network.execute(() -> {
            try {
                WirelessPairing request = WirelessPairing.begin(ip, name);
                main.post(() -> {
                    if (!current(attempt)) {
                        if (!network.isShutdown()) network.execute(request::cancel);
                        return;
                    }
                    pending = request;
                    failedPolls = 0;
                    deadline = SystemClock.elapsedRealtime() + 120000;
                    code.setText(request.code);
                    code.setVisibility(View.VISIBLE);
                    message.setText("核对两端数字，一致后在 Mac 上确认");
                    poll(attempt, request);
                });
            } catch (Exception error) {
                main.post(() -> {
                    if (!current(attempt)) return;
                    int status = error instanceof WirelessPairing.Failure ? ((WirelessPairing.Failure) error).status : 0;
                    browse(status == 409 ? "Mac 正在配对，请稍后重试" :
                            status == 403 ? "请先在 Mac 上开启「无线配对」" : "连接失败，请检查局域网和 Mac 地址");
                });
            }
        });
    }

    private boolean current(int attempt) {
        return active && dialog.isShowing() && generation == attempt;
    }

    private void poll(int attempt, WirelessPairing request) {
        if (!current(attempt)) return;
        if (SystemClock.elapsedRealtime() > deadline) {
            browse("配对超时，请重试");
            return;
        }
        network.execute(() -> {
            try {
                boolean approved = request.approved();
                main.post(() -> {
                    if (!current(attempt)) return;
                    failedPolls = 0;
                    if (approved) {
                        // A bogus Bonjour service can claim approval. Keep the current connection
                        // until the user confirms that the same digits were seen on the Mac.
                        pending = null;
                        message.setText("已在 Mac 上核对号码并同意配对？");
                        Button complete = dialog.getButton(AlertDialog.BUTTON_POSITIVE);
                        complete.setOnClickListener(v -> {
                            if (current(attempt)) connected.accept(request.server);
                        });
                        complete.setVisibility(View.VISIBLE);
                    } else {
                        main.postDelayed(() -> poll(attempt, request), 750);
                    }
                });
            } catch (Exception error) {
                main.post(() -> {
                    if (!current(attempt)) return;
                    if (error instanceof WirelessPairing.Failure) browse("配对已取消或过期，请重试");
                    else if (++failedPolls >= 3) browse("连接已断开，请重试");
                    else main.postDelayed(() -> poll(attempt, request), 750);
                });
            }
        });
    }
}
