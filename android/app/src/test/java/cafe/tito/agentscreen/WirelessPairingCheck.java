package cafe.tito.agentscreen;

import java.io.IOException;
import java.security.KeyStore;
import java.security.cert.CertificateException;
import java.security.cert.X509Certificate;
import java.util.Arrays;
import javax.net.ssl.TrustManagerFactory;
import javax.net.ssl.X509TrustManager;

/** JDK-only contract checks, no device, private state or network access. */
public final class WirelessPairingCheck {
    public static void main(String[] args) throws Exception {
        for (String ip : new String[]{"10.0.0.2", "172.16.1.2", "172.31.0.3", "192.168.0.7", "169.254.0.5"}) {
            if (!WirelessPairing.endpoint(ip).equals("https://" + ip + ":18405")) throw new AssertionError(ip);
        }
        for (String invalid : new String[]{"", "127.0.0.1", "0.0.0.0", "8.8.8.8", "172.15.1.2", "172.32.0.3",
                "10.1.1.300", "192.168.0.03", "10.1.2.3:80", "http://10.1.2.3", "10.1.2.3@host", "10.1.2.3/path"}) {
            try { WirelessPairing.endpoint(invalid); throw new AssertionError(invalid); }
            catch (IllegalArgumentException expected) { }
        }

        byte[] token = new byte[32], pin = new byte[32];
        Arrays.fill(token, (byte) 1);
        Arrays.fill(pin, (byte) 17);
        String commitment = "72cd6e8422c407fb6d098690f1130b7ded7ec2f7f5e1d30bd9d521f015363793";
        if (!BridgeConnection.hash(token).equals(commitment)) throw new AssertionError("commitment");
        String code = WirelessPairing.verificationCode(BridgeConnection.hex(new byte[32]), token, BridgeConnection.hex(pin));
        if (!code.equals("007217")) throw new AssertionError("unsigned big-endian, leading zeroes");
        try { WirelessPairing.verificationCode("00", token, BridgeConnection.hex(pin)); throw new AssertionError(); }
        catch (IOException expected) { }

        TrustManagerFactory factory = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
        factory.init((KeyStore) null);
        X509Certificate[] examples = ((X509TrustManager) factory.getTrustManagers()[0]).getAcceptedIssuers();
        BridgeConnection.LeafTrust first = new BridgeConnection.LeafTrust(null);
        first.checkServerTrusted(examples, "RSA");
        BridgeConnection.LeafTrust pinned = new BridgeConnection.LeafTrust(first.fingerprint());
        pinned.checkServerTrusted(examples, "RSA");
        for (BridgeConnection.LeafTrust trust : new BridgeConnection.LeafTrust[]{first, pinned}) {
            try { trust.checkServerTrusted(new X509Certificate[]{examples[1]}, "RSA"); throw new AssertionError("pin changed"); }
            catch (CertificateException expected) { }
        }
        BridgeConnection downgrade = new BridgeConnection("http://10.0.0.1", "fixture", first.fingerprint(), "");
        try { downgrade.open("/v1/settings"); throw new AssertionError("HTTP downgrade"); }
        catch (IOException expected) { }
        System.out.println("PASS: APK address validation, commitment, code, certificate pin and downgrade protection");
    }
}
