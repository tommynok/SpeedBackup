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
        if ("WIFI_READBACK_MISMATCH".equals(message) || "WIFI_AMBIGUOUS".equals(message)
                || "ADD_NETWORK_FAILED".equals(message) || "ENABLE_NETWORK_FAILED".equals(message)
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

    static String saveValidatedNetworksSnapshot(String path) throws Exception {
        if (path == null || path.isEmpty()) throw new IllegalArgumentException("output file required");
        saveNetworksCore(new File(path));
        return "OK\n";
    }

    private static void saveNetworksCore(File output) throws Exception {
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
    }

    private static void saveNetworks(File output) {
        try {
            saveNetworksCore(output);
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

        final boolean defaultIp;
        WifiRecord(WifiConfiguration network, JsonArray keyManagementNames, boolean defaultIp) {
            this.defaultIp = defaultIp;
            this.network = network;
            this.keyManagementNames = keyManagementNames;
        }
    }

    // Treat legacy null like an omitted field only for Android 9 plain PSK.
    // Rebuild via the platform constructor. Never guess static IP/proxy fields.
    private static boolean useLegacyDefault(JsonObject record) {
        return Build.VERSION.SDK_INT == 28
                && (!record.has("mIpConfiguration") || record.get("mIpConfiguration").isJsonNull());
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
            boolean defaultIp = useLegacyDefault(record);
            WifiConfiguration config = gson.fromJson(record, WifiConfiguration.class);
            if (defaultIp && record.has("mIpConfiguration") && plainPsk(config)) {
                record.remove("mIpConfiguration");
                config = gson.fromJson(record, WifiConfiguration.class);
            }
            if (config == null || config.SSID == null || config.SSID.trim().isEmpty()
                    || config.allowedKeyManagement == null) {
                throw new IllegalArgumentException("INVALID_WIFI_RECORD");
            }
            JsonElement names = record.get(KEY_MGMT_NAMES);
            if (names != null && !names.isJsonArray()) throw new IllegalArgumentException("INVALID_WIFI_RECORD");
            records[i] = new WifiRecord(config, names == null ? null : names.getAsJsonArray(), defaultIp);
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
        // Gson keeps constructor defaults when an older backup omits the field,
        // but an explicit null clears it. Check the actual object used for both
        // addNetwork and readback before admitting a legacy PSK write.
        if (Build.VERSION.SDK_INT == 28 && plainPsk(network) && !verifiableIp(network))
            return "IP_CONFIGURATION_UNVERIFIED";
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

    // Android 9 defaults WPA-PSK to OPEN authentication (not an open network).
    // A masked key or incomplete configuration is never proof of equivalence.
    private static boolean plainPsk(WifiConfiguration c) {
        return c != null && c.SSID != null && c.allowedKeyManagement != null
                && c.allowedKeyManagement.cardinality() == 1
                && c.allowedKeyManagement.get(WifiConfiguration.KeyMgmt.WPA_PSK)
                && c.FQDN == null && c.preSharedKey != null && c.preSharedKey.length() >= 10
                && c.preSharedKey.length() <= 65 && !c.preSharedKey.equals("\"*\"");
    }

    private static boolean defaultAuth(BitSet b) {
        return b != null && (b.isEmpty() || (b.cardinality() == 1 && b.get(WifiConfiguration.AuthAlgorithm.OPEN)));
    }

    private static boolean verifiableIp(WifiConfiguration network) {
        try {
            JsonElement ip = wifiGson().toJsonTree(network).getAsJsonObject().get("mIpConfiguration");
            return ip != null && ip.isJsonObject() && ip.getAsJsonObject().size() > 0;
        } catch (RuntimeException unavailable) {
            return false;
        }
    }

    // API 28 may materialize constructor defaults when persisting plain WPA-PSK.
    // Only known representations are equivalent. No static/proxy/vendor data
    // may disappear in this comparison, including on the existing-network path.
    private static void legacyPskDefaults(JsonObject left, JsonObject right) {
        JsonObject ip = left.getAsJsonObject("mIpConfiguration");
        if (ip != null && right.has("mIpConfiguration") && right.get("mIpConfiguration").isJsonObject()) {
            JsonObject after = right.getAsJsonObject("mIpConfiguration");
            if (new com.google.gson.JsonPrimitive("UNASSIGNED").equals(ip.get("ipAssignment"))
                    && new com.google.gson.JsonPrimitive("DHCP").equals(after.get("ipAssignment")))
                ip.addProperty("ipAssignment", "DHCP");
            if (new com.google.gson.JsonPrimitive("UNASSIGNED").equals(ip.get("proxySettings"))
                    && new com.google.gson.JsonPrimitive("NONE").equals(after.get("proxySettings")))
                ip.addProperty("proxySettings", "NONE");
        }
        for (String field : new String[]{"allowedGroupMgmtCiphers", "allowedSuiteBCiphers"}) {
            // Android 9 fills bit zero for an unspecified BitSet on addNetwork.
            if (left.has(field) && left.get(field).isJsonArray() && left.getAsJsonArray(field).size() == 0
                    && right.has(field) && "[1]".equals(right.get(field).toString()))
                left.add(field, right.get(field));
        }
    }

    private static boolean samePsk(WifiConfiguration a, WifiConfiguration b) {
        if (!plainPsk(a) || !plainPsk(b) || !a.SSID.equals(b.SSID)
                || !a.preSharedKey.equals(b.preSharedKey) || a.hiddenSSID != b.hiddenSSID
                || !java.util.Objects.equals(a.BSSID, b.BSSID)
                || !a.allowedProtocols.equals(b.allowedProtocols)
                || !a.allowedGroupCiphers.equals(b.allowedGroupCiphers)
                || !a.allowedPairwiseCiphers.equals(b.allowedPairwiseCiphers)
                || !(a.allowedAuthAlgorithms.equals(b.allowedAuthAlgorithms)
                    || (defaultAuth(a.allowedAuthAlgorithms) && defaultAuth(b.allowedAuthAlgorithms)))
                || b.status == WifiConfiguration.Status.DISABLED) return false;
        Gson gson = wifiGson();
        JsonObject left = gson.toJsonTree(a).getAsJsonObject();
        JsonObject right = gson.toJsonTree(b).getAsJsonObject();
        if (!left.has("mIpConfiguration") || !left.get("mIpConfiguration").isJsonObject()) return false;
        if (Build.VERSION.SDK_INT == 28) legacyPskDefaults(left, right);
        // Discard only local bookkeeping, runtime selection and the already
        // checked OPEN/default representation. Unknown vendor fields must match.
        for (String key : new String[]{"allowedAuthAlgorithms","networkId","status",
                "creatorName","creatorUid","lastUpdateName","lastUpdateUid","lastConnectUid",
                "lastConnected","lastDisconnected","numAssociation","numNoInternetAccessReports",
                "numScorerOverride","numScorerOverrideAndSwitchedNetwork","mNetworkSelectionStatus",
                "recentFailure","mRandomizedMacAddress","validatedInternetAccess","userApproved",
                "didSelfAdd","selfAdded","dtimInterval","enterpriseConfig"}) {
            left.remove(key);
            right.remove(key);
        }
        return left.equals(right);
    }

    private static WifiConfiguration existingPsk(List<WifiConfiguration> configs, WifiConfiguration target) {
        WifiConfiguration found = null;
        if (configs == null) throw new IllegalStateException("WIFI_READBACK_MISMATCH");
        for (WifiConfiguration c : configs) {
            if (c != null && target.SSID.equals(c.SSID) && target.allowedKeyManagement.equals(c.allowedKeyManagement)) {
                if (found != null) throw new IllegalStateException("WIFI_AMBIGUOUS");
                found = c;
            }
        }
        return found;
    }

    static final class InvalidRestoreInput extends Exception {
        private static final long serialVersionUID = 1L;
    }

    static String restoreNetworksSnapshot(String jsonPath) throws Exception {
        if (jsonPath == null || jsonPath.isEmpty() || "-".equals(jsonPath)) {
            throw new IllegalArgumentException("input file required");
        }
        return restoreCore(jsonPath, true);
    }

    private static String restoreCore(String jsonPath, boolean streamSummary) throws Exception {
        Context ctx = HiddenApiHelper.getContext();
        WifiManagerHidden wifiManager = Refine.unsafeCast(ctx.getSystemService(Context.WIFI_SERVICE));
        WifiRecord[] records;
        try {
            records = readNetworks(jsonPath);
        } catch (Exception invalid) {
            // The input must be fully decoded before any network is applied.
            throw new InvalidRestoreInput();
        }
            String[] known = keyManagementNames();
            android.net.wifi.WifiManager manager=Refine.unsafeCast(wifiManager);
            int wifiState=manager.getWifiState();
            DiagnosticInfo.write("WIFI_RESTORE_STATE sdk="+Build.VERSION.SDK_INT+" uid="+android.os.Process.myUid()+" wifiState="+wifiState+" records="+records.length);
            boolean supportsSae = saeSupported(manager);
            int recordIndex=0, restored=0, unsupported=0, failed=0;
            // Only legacy PSK records need this compatibility check. For other
            // schemes and newer frameworks keep the original restore pipeline.
            boolean legacy = Build.VERSION.SDK_INT == 28;
            for (WifiRecord record : records) {
                recordIndex++;
                WifiConfiguration network = record.network;
                try {
                    String reason = prepareSecurity(record, known, supportsSae);
                    if (reason != null) {
                        System.err.println("WIFI_SKIPPED index="+recordIndex+" reason="+reason);
                        unsupported++;

                        continue;
                    }
                    boolean check = legacy && plainPsk(network);
                    if (check) {
                        WifiConfiguration prior = existingPsk(wifiManager.getPrivilegedConfiguredNetworks(), network);
                        if (prior != null && !plainPsk(prior)) {
                            System.err.println("WIFI_SKIPPED index=" + recordIndex + " reason=EXISTING_KEY_UNVERIFIED");
                            unsupported++;
                            continue;
                        }
                        if (prior != null && samePsk(network, prior)) {
                            System.err.println("WIFI_EQUIVALENT index=" + recordIndex);
                            restored++;
                            continue;
                        }
                        // Missing IP information must never silently replace
                        // an existing network's static address or proxy.
                        if (prior != null && (record.defaultIp || !verifiableIp(prior))) {
                            System.err.println("WIFI_SKIPPED index=" + recordIndex + " reason=IP_CONFIGURATION_UNVERIFIED");
                            unsupported++;
                            continue;
                        }
                        if (prior != null && WifiConfiguration.class.getField("creatorUid").getInt(prior) != android.os.Process.myUid()
                                && android.content.pm.PackageManager.PERMISSION_GRANTED != (Integer)
                                android.app.ActivityManager.class.getMethod("checkUidPermission", String.class, int.class)
                                        .invoke(null, "android.permission.NETWORK_SETTINGS", android.os.Process.myUid())) {
                            System.err.println("WIFI_SKIPPED index=" + recordIndex + " reason=UPDATE_PERMISSION_DENIED");
                            unsupported++;
                            continue;
                        }
                    }
                    network.networkId = -1;
                    int restoredId=wifiManager.addNetwork(network);
                    if(restoredId<0){restoreFailureFacts(manager,network);int failedState=manager.getWifiState();throw new IllegalStateException(failedState==android.net.wifi.WifiManager.WIFI_STATE_DISABLED?"WIFI_DISABLED":failedState!=android.net.wifi.WifiManager.WIFI_STATE_ENABLED?"WIFI_NOT_READY":"ADD_NETWORK_FAILED");}
                    if(!manager.enableNetwork(restoredId,false))throw new IllegalStateException("ENABLE_NETWORK_FAILED");
                    if(Build.VERSION.SDK_INT>=30) {
                        boolean autojoin=WifiConfiguration.class.getField("allowAutojoin").getBoolean(network);
                        manager.getClass().getMethod("allowAutojoin",int.class,boolean.class).invoke(manager,restoredId,autojoin);
                    }
                    if (check) {
                        WifiConfiguration after = existingPsk(wifiManager.getPrivilegedConfiguredNetworks(), network);
                        if (after == null || after.networkId != restoredId || !samePsk(network, after))
                            throw new IllegalStateException("WIFI_READBACK_MISMATCH");
                    }
                    if(Build.VERSION.SDK_INT<26 && !manager.saveConfiguration())throw new IllegalStateException("SAVE_NETWORK_FAILED");
                    restored++;
                    if (!streamSummary) System.out.println(network.SSID + " restored");
                    human("WiFi項目已還原: " + network.SSID);
                } catch (Exception e) {
                    human("WiFi操作失敗: " + e.getMessage());
                    System.err.println("WIFI_RESTORE_RECORD index="+recordIndex);
                    commandError("restoreNetworks.item", e);
                    failed++;

                }

            }
        return "WIFI_RESTORE_SUMMARY " + restored + " " + unsupported + " " + failed + "\n";
    }

    private static void restoreNetworks(String[] args) {
        int status = 1;
        try {
            boolean streamSummary = "-".equals(args[1]);
            String result = restoreCore(args[1], streamSummary);
            System.out.print(result);
            status = streamSummary || result.endsWith(" 0 0\n") ? 0 : 1;
        } catch (Exception e) {
            human("WiFi操作失敗: " + e.getMessage());
            commandError("restoreNetworks.payload", e);
        }
        System.exit(status);
    }
}
