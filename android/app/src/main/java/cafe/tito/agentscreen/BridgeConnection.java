package cafe.tito.agentscreen;

import java.io.IOException;
import java.net.HttpURLConnection;
import java.net.Proxy;
import java.net.URL;
import java.security.MessageDigest;
import java.security.cert.CertificateException;
import java.security.cert.X509Certificate;
import javax.net.ssl.HttpsURLConnection;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLSocketFactory;
import javax.net.ssl.TrustManager;
import javax.net.ssl.X509TrustManager;

/** Capture the endpoint, credential and certificate together before queuing any request. */
final class BridgeConnection {
    final String endpoint;
    final String token;
    final String pin;
    final String serviceName;
    private final LeafTrust trust;

    BridgeConnection(String endpoint, String token) {
        this(endpoint, token, "", "");
    }

    BridgeConnection(String endpoint, String token, String pin, String serviceName) {
        this.endpoint = endpoint;
        this.token = token;
        this.pin = pin;
        this.serviceName = serviceName;
        trust = pin.isEmpty() ? null : new LeafTrust(pin);
    }

    HttpURLConnection open(String path) throws Exception {
        HttpURLConnection connection = request(endpoint + path, trust);
        connection.setRequestProperty("Authorization", "Bearer " + token);
        return connection;
    }

    HttpURLConnection confirm() throws Exception {
        if (trust == null) throw new IOException();
        HttpURLConnection connection = request(endpoint + "/v1/pair/confirm", trust);
        connection.setRequestProperty("Authorization", "Pair " + token);
        return connection;
    }

    static HttpURLConnection request(String address, LeafTrust trust) throws Exception {
        URL url = new URL(address);
        HttpURLConnection connection;
        if (trust == null) {
            // Existing USB and advanced manual connections retain platform TLS verification.
            connection = (HttpURLConnection) url.openConnection();
        } else {
            if (!"https".equals(url.getProtocol())) throw new IOException();
            HttpsURLConnection https = (HttpsURLConnection) url.openConnection(Proxy.NO_PROXY);
            trust.configure(https);
            connection = https;
        }
        connection.setConnectTimeout(2500);
        connection.setReadTimeout(2500);
        connection.setInstanceFollowRedirects(false);
        connection.setUseCaches(false);
        return connection;
    }

    /** Per-host TLS context. Only the first commitment can learn an unknown certificate. */
    static final class LeafTrust implements X509TrustManager {
        private volatile String fingerprint;
        private SSLSocketFactory factory;

        LeafTrust(String fingerprint) { this.fingerprint = fingerprint; }

        String fingerprint() throws IOException {
            if (fingerprint == null) throw new IOException();
            return fingerprint;
        }

        synchronized void configure(HttpsURLConnection connection) throws Exception {
            if (factory == null) {
                SSLContext context = SSLContext.getInstance("TLS");
                context.init(null, new TrustManager[]{this}, null);
                factory = context.getSocketFactory();
            }
            connection.setSSLSocketFactory(factory);
            // The certificate, not the DHCP-assigned IP address, identifies this Mac.
            connection.setHostnameVerifier((host, session) -> {
                try { return fingerprint().equals(hash(session.getPeerCertificates()[0].getEncoded())); }
                catch (Exception ignored) { return false; }
            });
        }

        @Override public synchronized void checkServerTrusted(X509Certificate[] chain, String authType)
                throws CertificateException {
            if (chain == null || chain.length == 0) throw new CertificateException();
            try {
                String actual = hash(chain[0].getEncoded());
                if (fingerprint == null) fingerprint = actual;
                if (!fingerprint.equals(actual)) throw new CertificateException();
            } catch (Exception ignored) { throw new CertificateException(); }
        }

        @Override public void checkClientTrusted(X509Certificate[] chain, String authType)
                throws CertificateException { throw new CertificateException(); }
        @Override public X509Certificate[] getAcceptedIssuers() { return new X509Certificate[0]; }
    }

    static String hash(byte[] data) throws Exception {
        return hex(MessageDigest.getInstance("SHA-256").digest(data));
    }

    static String hex(byte[] data) {
        String alphabet = "0123456789abcdef";
        StringBuilder text = new StringBuilder(data.length * 2);
        for (byte b : data) text.append(alphabet.charAt((b & 255) >>> 4)).append(alphabet.charAt(b & 15));
        return text.toString();
    }
}
