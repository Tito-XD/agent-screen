package cafe.tito.agentscreen;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.util.Locale;
import org.json.JSONObject;

/** Unpaired discovery only supplies an address. The user verifies the short code on the Mac. */
final class WirelessPairing {
    static final int PORT = 18405;
    final BridgeConnection server;
    final String code;

    private WirelessPairing(BridgeConnection server, String code) {
        this.server = server;
        this.code = code;
    }

    static String endpoint(String address) {
        String ip = address.trim();
        String[] parts = ip.split("\\.", -1);
        if (parts.length != 4) throw new IllegalArgumentException();
        for (String part : parts) {
            if (!part.matches("0|[1-9][0-9]{0,2}") || Integer.parseInt(part) > 255)
                throw new IllegalArgumentException();
        }
        int a = Integer.parseInt(parts[0]), b = Integer.parseInt(parts[1]);
        if (!(a == 10 || a == 172 && b >= 16 && b <= 31 || a == 192 && b == 168 || a == 169 && b == 254))
            throw new IllegalArgumentException();
        return "https://" + ip + ":" + PORT;
    }

    static WirelessPairing begin(String ip, String service) throws Exception {
        String base = endpoint(ip);
        byte[] token = new byte[32];
        new SecureRandom().nextBytes(token);
        BridgeConnection.LeafTrust bootstrap = new BridgeConnection.LeafTrust(null);
        HttpURLConnection first = BridgeConnection.request(base + "/v1/pair", bootstrap);
        String salt;
        try {
            first.setRequestProperty("Authorization", "Pair " + BridgeConnection.hash(token));
            post(first, 200);
            try (InputStream input = first.getInputStream(); ByteArrayOutputStream body = new ByteArrayOutputStream()) {
                byte[] buffer = new byte[1024];
                int count;
                while ((count = input.read(buffer)) != -1) {
                    if (body.size() + count > 4096) throw new IOException();
                    body.write(buffer, 0, count);
                }
                salt = new JSONObject(new String(body.toByteArray(), StandardCharsets.UTF_8)).getString("salt");
            }
        } finally { first.disconnect(); }

        BridgeConnection server = new BridgeConnection(base, BridgeConnection.hex(token), bootstrap.fingerprint(), service);
        String code = verificationCode(salt, token, server.pin);
        HttpURLConnection confirm = server.confirm();
        try { post(confirm, 202); }
        finally { confirm.disconnect(); }
        return new WirelessPairing(server, code);
    }

    private static void post(HttpURLConnection connection, int expected) throws Exception {
        connection.setRequestMethod("POST");
        connection.setDoOutput(true);
        connection.setFixedLengthStreamingMode(0);
        connection.getOutputStream().close();
        int status = connection.getResponseCode();
        if (status != expected) throw new Failure(status);
    }

    boolean approved() throws Exception {
        HttpURLConnection poll = server.open("/v1/pair");
        try {
            int status = poll.getResponseCode();
            if (status == 200) return true;
            if (status == 202) return false;
            throw new Failure(status);
        } finally { poll.disconnect(); }
    }

    void cancel() {
        try {
            HttpURLConnection cancel = server.open("/v1/pair");
            try {
                cancel.setRequestMethod("DELETE");
                cancel.getResponseCode();
            } finally { cancel.disconnect(); }
        } catch (Exception ignored) { /* The Mac also expires pending requests. */ }
    }

    static String verificationCode(String salt, byte[] token, String pin) throws Exception {
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        digest.update(decode(salt));
        digest.update(token);
        digest.update(decode(pin));
        long number = ByteBuffer.wrap(digest.digest()).getInt() & 0xffffffffL;
        return String.format(Locale.ROOT, "%06d", number % 1000000);
    }

    private static byte[] decode(String hex) throws IOException {
        if (!hex.matches("[0-9a-f]{64}")) throw new IOException();
        byte[] data = new byte[32];
        for (int i = 0; i < 32; i++) data[i] = (byte) Integer.parseInt(hex.substring(i * 2, i * 2 + 2), 16);
        return data;
    }

    static final class Failure extends IOException {
        final int status;
        Failure(int status) { this.status = status; }
    }
}
