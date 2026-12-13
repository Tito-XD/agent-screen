package cafe.tito.agentscreen;

import org.json.JSONObject;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;

/** Only transports real broker requests; it never derives permissions from the rendered screen. */
final class ApprovalTransport {
    interface Lifecycle {
        boolean current();
        void opened(HttpURLConnection connection);
        void closed(HttpURLConnection connection);
    }

    static final class Reply {
        final int status;
        final JSONObject body;
        Reply(int status, JSONObject body) { this.status = status; this.body = body; }
        boolean ok() { return status == 200 && body != null && body.optBoolean("ok", false); }
    }

    static Reply exchange(String base, String token, String path, JSONObject patch, Lifecycle lifecycle) {
        HttpURLConnection connection = null;
        try {
            if (!lifecycle.current()) return new Reply(0, null);
            connection = (HttpURLConnection) new URL(base + path).openConnection();
            lifecycle.opened(connection);
            connection.setConnectTimeout(2000);
            connection.setReadTimeout(2000);
            connection.setInstanceFollowRedirects(false);
            connection.setUseCaches(false);
            connection.setRequestProperty("Authorization", "Bearer " + token);
            connection.setRequestProperty("Accept", "application/json");
            if (patch != null) {
                byte[] bytes = patch.toString().getBytes(java.nio.charset.StandardCharsets.UTF_8);
                if (bytes.length > 4096 || !lifecycle.current()) return new Reply(0, null);
                connection.setRequestMethod("POST");
                connection.setDoOutput(true);
                connection.setRequestProperty("Content-Type", "application/json");
                connection.setFixedLengthStreamingMode(bytes.length);
                try (java.io.OutputStream output = connection.getOutputStream()) { output.write(bytes); }
            }
            if (!lifecycle.current()) return new Reply(0, null);
            int status = connection.getResponseCode();
            InputStream stream = status == 200 ? connection.getInputStream() : connection.getErrorStream();
            if (stream == null) return new Reply(status, null);
            try (InputStream input = stream; ByteArrayOutputStream output = new ByteArrayOutputStream()) {
                byte[] buffer = new byte[8192];
                int count;
                while ((count = input.read(buffer)) != -1) {
                    if (!lifecycle.current() || output.size() + count > 2 * 1024 * 1024) return new Reply(0, null);
                    output.write(buffer, 0, count);
                }
                return new Reply(status, new JSONObject(new String(output.toByteArray(), java.nio.charset.StandardCharsets.UTF_8)));
            }
        } catch (Exception ignored) {
            return new Reply(0, null);
        } finally {
            if (connection != null) connection.disconnect();
            lifecycle.closed(connection);
        }
    }
}
