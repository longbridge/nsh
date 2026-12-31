package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.os.Bundle;
import java.io.InputStream;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.security.KeyStore;
import java.security.cert.CertificateException;
import java.security.cert.X509Certificate;
import java.util.Collections;

/**
 * The certificates a WebSocket trusts ({@code CertificateVerifier}) are those the app's network security config trusts
 * for the host, as {@code fetch}'s are. The config of {@code tests/websocket-trust} has {@code trusted.test} trust one
 * CA of its own and nothing else, and leaves the other hosts at the default, the system's roots.
 *
 * <pre>
 * python3 crates/nsh-platform-android/tests/websocket-trust/run.py
 * </pre>
 */
public final class WebSocketTrustRegression extends Instrumentation {
    private static final int OK = 0;
    private static final int UNKNOWN_CERT = 3;

    private final StringBuilder failures = new StringBuilder();
    private Method verify;

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        try {
            verify = Class.forName("org.rustls.platformverifier.CertificateVerifier").getDeclaredMethod(
                    "verifyCertificateChain", Context.class, String.class, String.class, String[].class, byte[].class,
                    long.class, byte[][].class);
            verify.setAccessible(true);
            byte[][] own = {asset("server.der"), asset("test_ca.der")};
            byte[][] system = {systemRoot()};
            expect("a CA the config adds for the host", "trusted.test", own, OK);
            expect("a CA the config adds for another host", "other.test", own, UNKNOWN_CERT);
            expect("a system root where the config leaves them out", "trusted.test", system, UNKNOWN_CERT);
            expect("a system root by default", "other.test", system, OK);
            if (failures.length() > 0) throw new AssertionError(failures.toString());
            result.putString("stream", "WebSocketTrustRegression: PASS\n");
        } catch (Throwable error) {
            result.putString("stream", "WebSocketTrustRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        }
        finish(status, result);
    }

    private void expect(String name, String host, byte[][] chain, int want) throws Exception {
        Object answer = verify.invoke(null, getTargetContext(), host, "RSA", new String[] {"1.3.6.1.5.5.7.3.1"}, null,
                System.currentTimeMillis(), chain);
        Field code = answer.getClass().getDeclaredField("code");
        code.setAccessible(true);
        int got = code.getInt(answer);
        if (got != want) failures.append('\n').append(name).append(": ").append(got).append(", expected ").append(want);
    }

    private byte[] asset(String name) throws Exception {
        try (InputStream in = getTargetContext().getAssets().open(name)) {
            byte[] bytes = new byte[in.available()];
            if (in.read(bytes) != bytes.length) throw new java.io.IOException("short read of " + name);
            return bytes;
        }
    }

    /** One of the system's roots that is valid now, which verifies as a chain of its own. */
    private static byte[] systemRoot() throws Exception {
        KeyStore store = KeyStore.getInstance("AndroidCAStore");
        store.load(null);
        for (String alias : Collections.list(store.aliases())) {
            X509Certificate root = (X509Certificate) store.getCertificate(alias);
            if (!alias.startsWith("system:") || !root.getPublicKey().getAlgorithm().equals("RSA")) continue;
            try {
                root.checkValidity();
            } catch (CertificateException e) {
                continue;
            }
            if (root.getExtendedKeyUsage() == null) return root.getEncoded();
        }
        throw new AssertionError("no valid system root");
    }
}
