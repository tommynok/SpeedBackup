package com.xayah.dex;

import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;

/** One bounded lookup per snapshot, shared by relay and direct publication.
 * Only unique display keys leave this process. Raw records and SSAIDs stay here.
 */
final class AppStateLabelBridge {
    private AppStateLabelBridge() {}

    static String exchange(String mode, String input) throws Exception {
        if (input == null || input.isEmpty()) return "";
        String helper = NativeHelperLocator.nativeHelperPath();
        if (helper == null) throw new IOException("AppState helper unavailable");
        Process child = NativeHelperLocator.startPinned(
                new ProcessBuilder(helper, "speedscan", "appstate-labels", mode));
        try {
            FutureTask<String> io = new FutureTask<>(() -> {
                try (OutputStream pipe = child.getOutputStream()) {
                    pipe.write(input.getBytes(StandardCharsets.UTF_8));
                }
                try (InputStream pipe = child.getInputStream()) {
                    ByteArrayOutputStream reply = new ByteArrayOutputStream();
                    byte[] buffer = new byte[8192];
                    int n;
                    while ((n = pipe.read(buffer)) >= 0) {
                        if (reply.size() + n > 32 * 1024 * 1024) throw new IOException("label response too large");
                        reply.write(buffer, 0, n);
                    }
                    return reply.toString("UTF-8");
                }
            });
            Thread worker = new Thread(io, "appstate-labels");
            worker.setDaemon(true);
            worker.start();
            if (!child.waitFor(5, TimeUnit.SECONDS) || child.exitValue() != 0)
                throw new IOException("AppState lookup failed");
            return io.get(1, TimeUnit.SECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw e;
        } finally {
            if (child.isAlive()) child.destroyForcibly();
        }
    }

    private static final class Field {
        final String name, key;
        final List<JsonObject> targets = new ArrayList<>();
        Field(String name, String key) { this.name = name; this.key = key; }
    }

    private static void collect(Map<String, Field> fields, JsonElement element) {
        if (element == null || !element.isJsonObject()) return;
        JsonObject item = element.getAsJsonObject();
        for (Map.Entry<String,JsonElement> entry : item.entrySet()) {
            String name = entry.getKey();
            if (!name.endsWith("Cn") || !entry.getValue().isJsonPrimitive()) continue;
            String key = entry.getValue().getAsString();
            fields.computeIfAbsent(name + '\0' + key, ignored -> new Field(name, key)).targets.add(item);
        }
    }

    static void fill(List<JsonObject> records) throws InterruptedException {
        Map<String, Field> fields = new LinkedHashMap<>();
        for (JsonObject record : records) {
            for (String name : new String[]{"permissions", "otherAppOps", "specialAccess", "batterySettings"}) {
                JsonElement group = record.get(name);
                if (group == null) continue;
                if (group.isJsonArray()) {
                    for (JsonElement item : group.getAsJsonArray()) collect(fields, item);
                } else if (group.isJsonObject()) {
                    for (Map.Entry<String, JsonElement> item : group.getAsJsonObject().entrySet())
                        collect(fields, item.getValue());
                }
            }
        }
        if (fields.isEmpty()) return;
        List<String[]> keys = new ArrayList<>(fields.size());
        for (Field field : fields.values()) keys.add(new String[]{field.name, field.key});
        try {
            String response = exchange("fields", AppStateEngine.GSON.toJson(keys));
            String[] values = AppStateEngine.GSON.fromJson(response, String[].class);
            if (values == null || values.length != fields.size()) throw new IOException("incomplete label reply");
            for (String value : values) if (value == null) throw new IOException("invalid label");
            int index = 0;
            for (Field field : fields.values()) {
                String value = values[index++];
                for (JsonObject item : field.targets) item.addProperty(field.name, value);
            }
        } catch (InterruptedException e) {
            throw e;
        } catch (Exception unavailable) {
            // Display labels are best effort. Keep the original keys and field types.
            DiagnosticLog.write("daemon_health.log", "APPSTATE_LABELS fallback=raw");
        }
    }
}
