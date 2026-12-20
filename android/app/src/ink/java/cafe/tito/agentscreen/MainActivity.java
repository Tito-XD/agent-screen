package cafe.tito.agentscreen;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.util.AtomicFile;
import android.view.View;
import android.view.WindowManager;
import java.io.File;
import java.io.FileOutputStream;
import java.net.HttpURLConnection;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import org.json.JSONObject;

/** Read-only Ink client. No frame stream, settings writes or approval actions. */
public final class MainActivity extends Activity {
    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService worker = Executors.newSingleThreadExecutor();
    private final Runnable poll = this::request;
    private SharedPreferences prefs;
    private BridgeConnection server;
    private InkBoard board;
    private WirelessSetup pairing;
    private volatile int epoch;
    private volatile HttpURLConnection request;
    private boolean resumed;
    private int polls, failures;
    private long lastReport;
    private MacDiscovery search;
    private long nextSearch;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        prefs = getSharedPreferences("ink", MODE_PRIVATE);
        board = new InkBoard(this, this::menu);
        setContentView(board);
        String token = prefs.getString("token", "");
        if (!token.isEmpty()) server = new BridgeConnection(prefs.getString("endpoint", ""), token,
            prefs.getString("pin", ""), prefs.getString("service", ""));
        immersive();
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

    @Override public void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        if (resumed) connect();
    }

    @Override protected void onResume() {
        super.onResume();
        resumed = true;
        board.setKeepScreenOn(prefs.getBoolean("awake", true));
        if (pairing != null) pairing.resume();
        else connect();
    }

    @Override protected void onPause() {
        resumed = false;
        cancel();
        if (pairing != null) pairing.pause();
        super.onPause();
    }

    @Override protected void onDestroy() {
        cancel();
        if (pairing != null) pairing.dialog.dismiss();
        worker.shutdownNow();
        super.onDestroy();
    }

    private void cancel() {
        epoch++;
        main.removeCallbacks(poll);
        HttpURLConnection current = request;
        if (current != null) current.disconnect();
        stopSearch();
    }

    private void remember(BridgeConnection target) {
        if (server == null || !server.token.equals(target.token) || !server.pin.equals(target.pin))
            board.clear();
        server = target;
        prefs.edit().putString("endpoint", target.endpoint).putString("token", target.token)
            .putString("pin", target.pin).putString("service", target.serviceName).apply();
    }

    private void connect() {
        cancel();
        File handoff = new File(getFilesDir(), "pairing.json");
        if (handoff.isFile()) {
            try {
                if (handoff.length() > 8192) throw new IllegalArgumentException();
                JSONObject data = new JSONObject(new String(Files.readAllBytes(handoff.toPath()), StandardCharsets.UTF_8));
                URI uri = new URI(data.getString("endpoint"));
                String token = data.getString("token");
                if (uri.getPort() < 1024 || uri.getPort() > 65535
                    || !("http://127.0.0.1:" + uri.getPort()).equals(uri.toString())
                    || !token.matches("[a-fA-F0-9]{32,128}")) throw new IllegalArgumentException();
                remember(new BridgeConnection(uri.toString(), token));
            } catch (Exception invalid) {
                if (server == null) board.message("连接设置无效");
            } finally {
                handoff.delete();
            }
        }
        failures = 0;
        if (server == null) board.message("等待连接 Mac");
        else if (resumed && pairing == null) main.post(poll);
    }

    private void request() {
        if (!resumed || pairing != null || server == null) return;
        final int generation = epoch;
        final BridgeConnection target = server;
        worker.execute(() -> {
            ApprovalTransport.Reply response = read(target, generation);
            InkSnapshot snapshot = null;
            if (response.status == 200 && response.body != null) {
                try { snapshot = InkSnapshot.parse(response.body); }
                catch (Exception unsupported) { /* Never log task or pairing data. */ }
            }
            final InkSnapshot result = snapshot;
            main.post(() -> {
                if (generation != epoch || !resumed) return;
                polls++;
                long delay;
                if (result != null) {
                    stopSearch();
                    failures = 0;
                    board.show(result);
                    delay = "work".equals(result.mode) ? 2000 : 5000;
                } else {
                    boolean revoked = response.status == 401 || response.status == 403;
                    failures = Math.min(failures + 1, 5);
                    if (revoked) board.clear();
                    board.message(revoked ? "需要重新配对" : response.status == 200 ? "状态不可用" : "连接中断");
                    if (!revoked) discover();
                    delay = Math.min(15000, failures * 3000L);
                }
                report(result);
                main.postDelayed(poll, delay);
            });
        });
    }

    private ApprovalTransport.Reply read(BridgeConnection target, int generation) {
        return ApprovalTransport.exchange(target, "/v1/status", null, new ApprovalTransport.Lifecycle() {
            public boolean current() { return epoch == generation; }
            public void opened(HttpURLConnection connection) { request = connection; }
            public void closed(HttpURLConnection connection) { if (request == connection) request = null; }
        });
    }

    // Only numeric counters, never titles, identifiers, addresses or credentials.
    private void report(InkSnapshot snapshot) {
        long now = SystemClock.elapsedRealtime();
        if (lastReport != 0 && now - lastReport < 9000 && failures != 1) return;
        lastReport = now;
        try {
            JSONObject data = board.diagnostics();
            data.put("updated_at", System.currentTimeMillis());
            data.put("polls", polls);
            data.put("connected", snapshot != null);
            data.put("source_fresh", snapshot != null && snapshot.fresh);
            data.put("transport", server.pin.isEmpty() ? "usb" : "wireless");
            byte[] bytes = data.toString().getBytes(StandardCharsets.UTF_8);
            File output = new File(getFilesDir(), "display-status.json");
            worker.execute(() -> {
                AtomicFile file = new AtomicFile(output);
                FileOutputStream stream = null;
                try {
                    stream = file.startWrite();
                    stream.write(bytes);
                    file.finishWrite(stream);
                } catch (Exception ignored) {
                    if (stream != null) file.failWrite(stream);
                }
            });
        } catch (Exception ignored) { }
    }

    private void stopSearch() {
        if (search != null) search.stop();
        search = null;
    }

    private void discover() {
        if (server.pin.isEmpty() || server.serviceName.isEmpty() || search != null
            || SystemClock.elapsedRealtime() < nextSearch) return;
        nextSearch = SystemClock.elapsedRealtime() + 30000;
        int generation = epoch;
        search = new MacDiscovery(this, (name, ip) -> {
            if (ip == null || generation != epoch || !server.serviceName.equals(name)) return;
            String address = WirelessPairing.endpoint(ip);
            if (address.equals(server.endpoint)) return;
            stopSearch();
            BridgeConnection next = new BridgeConnection(address, server.token, server.pin, name);
            worker.execute(() -> {
                ApprovalTransport.Reply reply = read(next, generation);
                main.post(() -> {
                    if (generation == epoch && failures > 0 && reply.status == 200 && reply.body != null) {
                        remember(next);
                        connect();
                    }
                });
            });
        });
        MacDiscovery pending = search;
        main.postDelayed(() -> { if (search == pending) stopSearch(); }, 12000);
    }

    private void menu() {
        boolean awake = prefs.getBoolean("awake", true);
        AlertDialog dialog = new AlertDialog.Builder(this)
            .setItems(new String[]{"刷新", awake ? "允许自动休眠" : "保持唤醒", "无线配对", "退出"},
                (d, index) -> {
                    if (index == 0) { board.redraw(); connect(); }
                    if (index == 1) {
                        prefs.edit().putBoolean("awake", !awake).apply();
                        board.setKeepScreenOn(!awake);
                    }
                    if (index == 2) wireless();
                    if (index == 3) finish();
                }).create();
        present(dialog);
    }

    private void present(AlertDialog dialog) {
        dialog.getWindow().setWindowAnimations(0);
        dialog.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND);
        dialog.show();
    }

    private void wireless() {
        cancel();
        pairing = new WirelessSetup(this, worker, connection -> {
            remember(connection);
            pairing.dialog.dismiss();
        });
        pairing.dialog.setOnDismissListener(dialog -> {
            pairing.pause();
            pairing = null;
            if (resumed) connect();
        });
        present(pairing.dialog);
        pairing.resume();
    }

    @Override public void onBackPressed() {
        if (!board.back()) super.onBackPressed();
    }
}
