package cafe.tito.agentscreen;

import android.content.Context;
import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.util.ArrayDeque;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

/** One foreground Bonjour search. Older Android releases allow only one resolve at a time. */
final class MacDiscovery implements NsdManager.DiscoveryListener {
    interface Listener { void changed(String name, String ip); }

    private final Handler main = new Handler(Looper.getMainLooper());
    private final NsdManager manager;
    private final Listener listener;
    private final ArrayDeque<NsdServiceInfo> pending = new ArrayDeque<>();
    private final Set<String> visible = new HashSet<>();
    private boolean active;
    private boolean resolving;

    MacDiscovery(Context context, Listener listener) {
        this.listener = listener;
        manager = context.getSystemService(NsdManager.class);
        if (manager == null) return;
        active = true;
        try { manager.discoverServices("_agent-screen._tcp.", NsdManager.PROTOCOL_DNS_SD, this); }
        catch (RuntimeException unavailable) { active = false; }
    }

    void stop() {
        if (!active) return;
        active = false;
        try { manager.stopServiceDiscovery(this); }
        catch (RuntimeException ignored) { }
    }

    @Override public void onDiscoveryStarted(String type) { }
    @Override public void onDiscoveryStopped(String type) { }
    @Override public void onStartDiscoveryFailed(String type, int error) { main.post(this::stop); }
    @Override public void onStopDiscoveryFailed(String type, int error) { }
    @Override public void onServiceFound(NsdServiceInfo service) {
        main.post(() -> {
            if (!active || visible.size() >= 16 || !visible.add(service.getServiceName())) return;
            pending.add(service);
            resolveNext();
        });
    }
    @Override public void onServiceLost(NsdServiceInfo service) {
        main.post(() -> {
            String name = service.getServiceName();
            if (!active || !visible.remove(name)) return;
            pending.removeIf(next -> next.getServiceName().equals(name));
            listener.changed(name, null);
        });
    }

    @SuppressWarnings("deprecation")
    private void resolveNext() {
        if (!active || resolving || pending.isEmpty()) return;
        NsdServiceInfo service = pending.remove();
        resolving = true;
        try {
            manager.resolveService(service, new NsdManager.ResolveListener() {
                @Override public void onResolveFailed(NsdServiceInfo info, int error) {
                    main.post(() -> finish(service.getServiceName(), null));
                }
                @Override public void onServiceResolved(NsdServiceInfo info) {
                    main.post(() -> finish(service.getServiceName(), info));
                }
            });
        } catch (RuntimeException unavailable) { finish(service.getServiceName(), null); }
    }

    @SuppressWarnings("deprecation")
    private void finish(String name, NsdServiceInfo info) {
        if (!active) return;
        resolving = false;
        if (info != null && visible.contains(name) && info.getPort() == WirelessPairing.PORT) {
            List<InetAddress> addresses = Build.VERSION.SDK_INT >= 34
                    ? info.getHostAddresses() : Collections.singletonList(info.getHost());
            for (InetAddress address : addresses) {
                if (!(address instanceof Inet4Address)) continue;
                String ip = address.getHostAddress();
                try { WirelessPairing.endpoint(ip); }
                catch (IllegalArgumentException invalid) { continue; }
                listener.changed(name, ip);
                break;
            }
        }
        resolveNext();
    }
}
