package com.xayah.dex;

import android.content.Context;
import android.net.Uri;
import android.net.wifi.WifiConfiguration;
import android.net.wifi.WifiManagerHidden;
import android.os.Build;

import com.google.gson.ExclusionStrategy;
import com.google.gson.FieldAttributes;
import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;

import java.io.File;
import java.io.InputStream;
import java.io.FileInputStream;
import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.Base64;
import java.util.BitSet;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

import dev.rikka.tools.refine.Refine;

public class NetworkUtil {
    private static final boolean DEBUG = "1".equals(System.getenv("HIDDENAPI_DEBUG"))
            || "1".equals(System.getenv("DEX_DEBUG"));
    private static void human(String msg) { if ("1".equals(System.getenv("DEX_HUMAN_LOG"))) System.err.println("HUMAN " + msg); }
    private static void commandError(String command, Exception e) {
        System.err.println("ERROR_CODE=NETWORK_COMMAND_FAILED COMMAND=" + command
                + " REASON=" + e.getClass().getSimpleName() + " DETAIL=" + safeFailureDetail(e));
        if (DEBUG) e.printStackTrace(System.err);
    }
    private static String safeFailureDetail(Exception e) {
        String message = e.getMessage();
        if ("ADD_NETWORK_FAILED".equals(message) || "ENABLE_NETWORK_FAILED".equals(message)
                || "SAVE_NETWORK_FAILED".equals(message) || "WIFI_INPUT_TOO_LARGE".equals(message)
                || "WIFI_DISABLED".equals(message) || "WIFI_NOT_READY".equals(message)
                || "NULL_WIFI_ARRAY".equals(message) || "INVALID_WIFI_RECORD".equals(message)
                || WifiUriAdapter.UNSUPPORTED.equals(message) || WifiUriAdapter.UNREPRESENTABLE.equals(message)) return message;
        return "UNSPECIFIED";
    }
    private static final String KEY_MGMT_NAMES = "speedBackupKeyManagementNames";
    private static final String[] SKIP_FIELDS = {"mNetworkSeclectionDisableCounter"};

    private static void onHelp() {
        System.out.println("NetworkUtil commands:");
        System.out.println("  help");
        System.out.println();
        System.out.println("  getNetworks");
        System.out.println("    Dump networks.");
        System.out.println();
        System.out.println("  saveNetworks");
        System.out.println("    Print all networks as JSON to standard output.");
        System.out.println();
        System.out.println("  restoreNetworks FILE");
        System.out.println("    Restore all networks from a JSON file.");
    }

    private static void onCommand(String cmd, String[] args) {
        switch (cmd) {
            case "getNetworks":
                getNetworks(args);
                break;
            case "saveValidatedNetworks":
                if (args.length != 2) throw new IllegalArgumentException("output file required");
                saveNetworks(new File(args[1]));
                break;
            case "saveNetworks":
                saveNetworks(null);
                break;
            case "restoreNetworks":
                restoreNetworks(args);
                break;
            case "validateNetworks":
                try {
                    System.out.println(validateNetworks(args[1]));
                }
                catch(Exception e) { commandError("validateNetworks",e); System.exit(1); }
                break;
            case "help":
                onHelp();
                break;
            default:
                System.out.println("UNKNOWN_COMMAND " + cmd.replaceAll("[\r\n\t ]+", "_"));
                System.exit(1);
        }
    }

    public static void main(String[] args) {
        HiddenApiBypassBridge.installExemptionsOnce();
        String cmd;
        if (args != null && args.length > 0) {
            cmd = args[0];
            onCommand(cmd, args);
        } else {
            onHelp();
        }
        System.exit(0);
    }

    private static void getNetworks(String[] args) {
        try {
            Context ctx = HiddenApiHelper.getContext();
            WifiManagerHidden wifiManager = Refine.unsafeCast(ctx.getSystemService(Context.WIFI_SERVICE));
            List<WifiConfiguration> networks = wifiManager.getPrivilegedConfiguredNetworks();
            human("讀取WiFi設定成功: 共 " + networks.size() + " 筆");
            Set<Integer> networkIds = new HashSet<>();
            for (int i = 0; i < networks.size(); i++) {
                WifiConfiguration network = networks.get(i);
                int networkId = network.networkId;
                if (!networkIds.contains(networkId)) {
                    String ssid = network.SSID;
                    String preSharedKey = network.preSharedKey;
                    StringBuilder out = new StringBuilder();
                    out.append(networkId).append(" ").append(ssid);
                    if (preSharedKey != null) {
                        out.append(" ").append(preSharedKey);
                    }
                    System.out.println(out);
                    networkIds.add(networkId);
                }
            }
            System.exit(0);
        } catch (Exception e) {
            human("WiFi操作失敗: " + e.getMessage());
            commandError("getNetworks", e);
            System.exit(1);
        }
    }

    private static void saveNetworks(File output) {
        try {
            Context ctx = HiddenApiHelper.getContext();
            WifiManagerHidden wifiManager = Refine.unsafeCast(ctx.getSystemService(Context.WIFI_SERVICE));
            List<WifiConfiguration> networks = wifiManager.getPrivilegedConfiguredNetworks();
            Gson gson = wifiGson();
            human("WiFi JSON備份成功: 共 " + networks.size() + " 筆");
            String[] known = keyManagementNames();
            JsonArray records = new JsonArray();
            for (WifiConfiguration network : networks) {
                JsonObject record = gson.toJsonTree(network).getAsJsonObject();
                BitSet bits = network.allowedKeyManagement;
                if (bits != null && !bits.isEmpty() && bits.nextSetBit(known.length) < 0) {
                    JsonArray names = new JsonArray();
                    for (int bit = bits.nextSetBit(0); bit >= 0; bit = bits.nextSetBit(bit + 1)) {
                        names.add(known[bit]);
                    }
                    record.add(KEY_MGMT_NAMES, names);
                }
                records.add(record);
            }
            String json = gson.toJson(records);
            // Base64 is the legacy wire format, NOT encryption or access control.
            String encoded = Base64.getEncoder().encodeToString(json.getBytes(StandardCharsets.UTF_8));
            if (output == null) {
                System.out.println(encoded);
            } else {
                try (java.io.OutputStream out = Files.newOutputStream(output.toPath(),
                        java.nio.file.StandardOpenOption.WRITE, java.nio.file.StandardOpenOption.CREATE_NEW)) {
                    out.write(encoded.getBytes(StandardCharsets.US_ASCII));
                    out.write('\n');
                }
                validateNetworks(output.getPath());
            }
            System.exit(0);
        } catch (Exception e) {
            human("WiFi操作失敗: " + e.getMessage());
            commandError("saveNetworks", e);
            System.exit(1);
        }
    }

    public static class NetworkStrategy implements ExclusionStrategy {
        @Override
        public boolean shouldSkipField(FieldAttributes f) {
            return Arrays.asList(SKIP_FIELDS).contains(f.getName());
        }

        @Override
        public boolean shouldSkipClass(Class<?> clazz) {
            return false;
        }
    }

    static Gson wifiGson() {
        return new GsonBuilder()
                .registerTypeHierarchyAdapter(Uri.class, new WifiUriAdapter().nullSafe())
                .addDeserializationExclusionStrategy(new NetworkStrategy())
                .create();
    }

    private static final class WifiRecord {
        final WifiConfiguration network;
        final JsonArray keyManagementNames;

        WifiRecord(WifiConfiguration network, JsonArray keyManagementNames) {
            this.network = network;
            this.keyManagementNames = keyManagementNames;
        }
    }

    private static WifiRecord[] readNetworks(String path) throws Exception {
        // Consume the complete bounded input before making any system changes.
        ByteArrayOutputStream bytes=new ByteArrayOutputStream();
        try (InputStream input="-".equals(path)?System.in:new FileInputStream(path)) {
            byte[] buffer=new byte[8192]; int count;
            while((count=input.read(buffer))!=-1) {
                if(bytes.size()+count>16*1024*1024)throw new IllegalArgumentException("WIFI_INPUT_TOO_LARGE");
                bytes.write(buffer,0,count);
            }
        }
        String text=new String(bytes.toByteArray(),StandardCharsets.UTF_8).trim();
        // Keep existing Base64 backups and accept the author's original JSON arrays.
        String json=text.startsWith("[")?text:new String(Base64.getDecoder().decode(text),StandardCharsets.UTF_8);
        JsonElement payload = JsonParser.parseString(json);
        if (!payload.isJsonArray()) throw new IllegalArgumentException("NULL_WIFI_ARRAY");
        JsonArray array = payload.getAsJsonArray();
        WifiRecord[] records = new WifiRecord[array.size()];
        Gson gson = wifiGson();
        for (int i = 0; i < array.size(); i++) {
            JsonElement element = array.get(i);
            if (!element.isJsonObject()) throw new IllegalArgumentException("INVALID_WIFI_RECORD");
            JsonObject record = element.getAsJsonObject();
            WifiConfiguration config = gson.fromJson(record, WifiConfiguration.class);
            if (config == null || config.SSID == null || config.SSID.trim().isEmpty()
                    || config.allowedKeyManagement == null) {
                throw new IllegalArgumentException("INVALID_WIFI_RECORD");
            }
            JsonElement names = record.get(KEY_MGMT_NAMES);
            if (names != null && !names.isJsonArray()) throw new IllegalArgumentException("INVALID_WIFI_RECORD");
            records[i] = new WifiRecord(config, names == null ? null : names.getAsJsonArray());
        }
        return records;
    }

    private static String validateNetworks(String path) throws Exception {
        WifiRecord[] records = readNetworks(path);
        String[] known = keyManagementNames();
        int compatible = 0;
        for (WifiRecord record : records) {
            if (prepareSecurity(record, known, true) == null) compatible++;
        }
        return "WIFI_VALID records=" + records.length + " supported=" + compatible
                + " unsupported=" + (records.length - compatible);
    }

    private static String[] keyManagementNames() throws ReflectiveOperationException {
        return (String[]) WifiConfiguration.KeyMgmt.class.getField("strings").get(null);
    }

    private static String prepareSecurity(WifiRecord record, String[] known, boolean supportsSae) {
        WifiConfiguration network = record.network;
        BitSet bits = network.allowedKeyManagement;
        if (record.keyManagementNames != null) {
            bits = new BitSet();
            for (JsonElement item : record.keyManagementNames) {
                if (!item.isJsonPrimitive() || !item.getAsJsonPrimitive().isString()) {
                    return "UNSUPPORTED_SECURITY";
                }
                String name = item.getAsString();
                if ("SAE".equals(name) && !supportsSae) return "WPA3_SAE_UNSUPPORTED";
                int position = Arrays.asList(known).indexOf(name);
                if (position < 0) return "UNSUPPORTED_SECURITY";
                bits.set(position);
            }
        } else if (known.length > 8 && !"SAE".equals(known[8])
                && bits.cardinality() == 1 && bits.get(8) && network.preSharedKey != null) {
            // Vendor tables can use 8 for FILS where other frameworks use 8 for SAE.
            // A legacy record with only that bit and a password has no reliable identity.
            return "LEGACY_KEY_MANAGEMENT_AMBIGUOUS";
        }
        if (bits.isEmpty() || bits.nextSetBit(known.length) >= 0) return "UNSUPPORTED_SECURITY";
        int sae = Arrays.asList(known).indexOf("SAE");
        if (!supportsSae && sae >= 0 && bits.get(sae)) return "WPA3_SAE_UNSUPPORTED";
        network.allowedKeyManagement = bits;
        return null;
    }

    private static boolean saeSupported(android.net.wifi.WifiManager manager) {
        try {
            return Boolean.TRUE.equals(manager.getClass().getMethod("isWpa3SaeSupported").invoke(manager));
        } catch (NoSuchMethodException unavailable) {
            // A known key name alone does not establish hardware WPA3 support.
            return false;
        } catch (ReflectiveOperationException | RuntimeException unknown) {
            // Let WifiManager decide when the feature query itself is unavailable.
            return true;
        }
    }

    // Emit only structural facts and fixed reason codes: never SSIDs, keys or raw logcat.
    private static void restoreFailureFacts(android.net.wifi.WifiManager manager, WifiConfiguration config) {
        try {
            System.err.println("WIFI_RESTORE_FACTS sdk=" + Build.VERSION.SDK_INT
                    + " uid=" + android.os.Process.myUid() + " wifiState=" + manager.getWifiState()
                    + " keyMgmt=" + config.allowedKeyManagement
                    + " protocols=" + config.allowedProtocols
                    + " authAlgorithms=" + config.allowedAuthAlgorithms
                    + " pairwiseCiphers=" + config.allowedPairwiseCiphers
                    + " groupCiphers=" + config.allowedGroupCiphers
                    + " pskPresent=" + (config.preSharedKey != null)
                    + " pskMasked=" + "*".equals(config.preSharedKey));
        } catch (Exception ignored) { System.err.println("WIFI_RESTORE_FACTS unavailable"); }
    }

    private static void restoreNetworks(String[] args) {
        try {
            int status = 0;
            String jsonPath = args[1];
            boolean streamSummary = "-".equals(jsonPath);
            Context ctx = HiddenApiHelper.getContext();
            WifiManagerHidden wifiManager = Refine.unsafeCast(ctx.getSystemService(Context.WIFI_SERVICE));
            Set<Integer> networkIds = new HashSet<>();
            try {
                WifiRecord[] records = readNetworks(jsonPath);
                String[] known = keyManagementNames();
                android.net.wifi.WifiManager manager=Refine.unsafeCast(wifiManager);
                int wifiState=manager.getWifiState();
                DiagnosticInfo.write("WIFI_RESTORE_STATE sdk="+Build.VERSION.SDK_INT+" uid="+android.os.Process.myUid()+" wifiState="+wifiState+" records="+records.length);
                boolean supportsSae = saeSupported(manager);
                int recordIndex=0, restored=0, unsupported=0, failed=0;
                for (WifiRecord record : records) {
                    recordIndex++;
                    WifiConfiguration network = record.network;
                    try {
                        String reason = prepareSecurity(record, known, supportsSae);
                        if (reason != null) {
                            System.err.println("WIFI_SKIPPED index="+recordIndex+" reason="+reason);
                            unsupported++;
                            status=1;
                            continue;
                        }
                        int networkId = network.networkId;
                        network.networkId = -1;
                        int restoredId=wifiManager.addNetwork(network);
                        if(restoredId<0){restoreFailureFacts(manager,network);int failedState=manager.getWifiState();throw new IllegalStateException(failedState==android.net.wifi.WifiManager.WIFI_STATE_DISABLED?"WIFI_DISABLED":failedState!=android.net.wifi.WifiManager.WIFI_STATE_ENABLED?"WIFI_NOT_READY":"ADD_NETWORK_FAILED");}
                        if(!manager.enableNetwork(restoredId,false))throw new IllegalStateException("ENABLE_NETWORK_FAILED");
                        if(Build.VERSION.SDK_INT>=30) {
                            boolean autojoin=WifiConfiguration.class.getField("allowAutojoin").getBoolean(network);
                            manager.getClass().getMethod("allowAutojoin",int.class,boolean.class).invoke(manager,restoredId,autojoin);
                        }
                        if(Build.VERSION.SDK_INT<26 && !manager.saveConfiguration())throw new IllegalStateException("SAVE_NETWORK_FAILED");
                        restored++;
                        if (!networkIds.contains(networkId)) {
                            networkIds.add(networkId);
                            if (!streamSummary) System.out.println(network.SSID + " restored");
                            human("WiFi項目已還原: " + network.SSID);
                        }
                    } catch (Exception e) {
                        human("WiFi操作失敗: " + e.getMessage());
                        System.err.println("WIFI_RESTORE_RECORD index="+recordIndex);
                        commandError("restoreNetworks.item", e);
                        failed++;
                        status = 1;
                    }

                }
                System.out.println("WIFI_RESTORE_SUMMARY "+restored+" "+unsupported+" "+failed);
                // The caller handles item results from the summary and the transfer via pipefail.
                if (streamSummary) status = 0;
            } catch (Exception e) {
                human("WiFi操作失敗: " + e.getMessage());
                commandError("restoreNetworks.payload", e);
                status = 1;
            }
            System.exit(status);
        } catch (Exception e) {
            human("WiFi操作失敗: " + e.getMessage());
            commandError("restoreNetworks", e);
            System.exit(1);
        }
    }
}
