package com.xayah.dex;

import android.os.Build;
import com.google.gson.JsonObject;

final class DeviceFactsUtil {
    static final String SCHEMA = "speedbackup.device_facts.v1";

    private DeviceFactsUtil() {}

    static String json() { return query("resolve"); }
    static String rawJson() {
        try { return query("raw"); }
        catch (IllegalStateException unavailable) {
            // Older controllers may query before the new helper is published.
            if (Thread.currentThread().isInterrupted()) throw unavailable;
            return buildJson();
        }
    }

    // Compatibility only. Startup expands buildJson() in its existing Rust process.
    private static String query(String operation) {
        String helper = NativeHelperLocator.nativeHelperPath();
        if (helper == null) throw new IllegalStateException("device facts helper missing");
        Process child = null;
        try {
            child = NativeHelperLocator.startPinned(new ProcessBuilder(helper, "speedscan", "device-startup", operation));
            try (java.io.OutputStream out = child.getOutputStream()) {
                out.write(buildJson().getBytes(java.nio.charset.StandardCharsets.UTF_8));
            }
            try (java.io.BufferedReader in = new java.io.BufferedReader(new java.io.InputStreamReader(
                    child.getInputStream(), java.nio.charset.StandardCharsets.UTF_8))) {
                String line = in.readLine();
                if (line == null || !child.waitFor(3, java.util.concurrent.TimeUnit.SECONDS) || child.exitValue() != 0)
                    throw new java.io.IOException("device lookup failed");
                return line + "\n";
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new IllegalStateException("device lookup interrupted", e);
        } catch (java.io.IOException e) {
            throw new IllegalStateException("device lookup unavailable", e);
        } finally {
            if (child != null && child.isAlive()) child.destroyForcibly();
        }
    }

    private static String join(String[] values) {
        if (values == null || values.length == 0) return "";
        StringBuilder b = new StringBuilder();
        for (String v : values) {
            if (v == null || v.isEmpty()) continue;
            if (b.length() > 0) b.append(',');
            b.append(v);
        }
        return b.toString();
    }

    static String buildJson() {
        JsonObject facts = new JsonObject();
        facts.addProperty("schema", SCHEMA);
        facts.addProperty("dexDisplay", DexBuildInfo.VERSION_DISPLAY);
        facts.addProperty("dexVersion", HiddenApiUtil.VERSION);
        facts.addProperty("sdk", Build.VERSION.SDK_INT);
        facts.addProperty("release", Build.VERSION.RELEASE);
        facts.addProperty("incremental", Build.VERSION.INCREMENTAL);
        facts.addProperty("securityPatch", Build.VERSION.SECURITY_PATCH);
        facts.addProperty("manufacturer", Build.MANUFACTURER);
        facts.addProperty("brand", Build.BRAND);
        facts.addProperty("model", Build.MODEL);
        facts.addProperty("device", Build.DEVICE);
        facts.addProperty("product", Build.PRODUCT);
        facts.addProperty("board", Build.BOARD);
        facts.addProperty("hardware", Build.HARDWARE);
        facts.addProperty("bootloader", Build.BOOTLOADER);
        facts.addProperty("display", Build.DISPLAY);
        facts.addProperty("fingerprint", Build.FINGERPRINT);
        facts.addProperty("abi", join(Build.SUPPORTED_ABIS));
        return facts.toString() + "\n";
    }
}
