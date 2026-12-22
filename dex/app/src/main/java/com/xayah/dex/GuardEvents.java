package com.xayah.dex;

import android.content.pm.ApplicationInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.PackageManagerHidden;
import android.net.LocalSocket;
import android.net.LocalSocketAddress;
import android.os.PowerManager;
import dev.rikka.tools.refine.Refine;
import java.io.*;
import java.nio.charset.StandardCharsets;
import org.json.JSONArray;

/** Android events and Binder calls. Native guard owns all freeze state and recovery. */
final class GuardEvents {
    private GuardEvents() {}
    static volatile String rootSocket = "-";
    private static final int LIMIT = 4 * 1024 * 1024;

    private static LocalSocket connect(File dir) throws IOException {
        LocalSocket s = new LocalSocket();
        try {
            s.connect(new LocalSocketAddress(new File(dir,"g").getPath(), LocalSocketAddress.Namespace.FILESYSTEM));
            if (s.getPeerCredentials().getUid() != 0) throw new SecurityException("guard peer");
            s.setSoTimeout(30000);
            return s;
        } catch (IOException | RuntimeException e) {
            s.close();
            throw e;
        }
    }

    private static void write(DataOutputStream out, String text) throws IOException {
        byte[] bytes = text.getBytes(StandardCharsets.UTF_8);
        if (bytes.length > LIMIT) throw new IOException("oversize guard message");
        byte[] frame = new byte[bytes.length + 4];
        java.nio.ByteBuffer.wrap(frame).putInt(bytes.length + 1).put(bytes);
        out.write(frame);
    }

    static void ensureForCurrentOwner() throws Exception {
        File dir = new File(RunStateCleanup.scopedTmpDir());
        String helper = NativeHelperLocator.nativeHelperPath();
        if (helper == null) throw new IOException("native helper unavailable");
        ProcessBuilder b = new ProcessBuilder(helper, "speedscan",
                "guard-init", Integer.toString(android.os.Process.myPid()), rootSocket);
        b.environment().put("SPEEDBACKUP_RUN_TMPDIR", dir.getAbsolutePath());
        b.redirectOutput(new File("/dev/null")).redirectError(new File("/dev/null"));
        Process init = NativeHelperLocator.startPinned(b);
        if (!init.waitFor(10, java.util.concurrent.TimeUnit.SECONDS)) {
            init.destroyForcibly();
            throw new IOException("guard bootstrap timeout");
        }
        if (init.exitValue() != 0) throw new IOException("guard unavailable");
    }

    static LocalSocket open(String op, Object... args) throws Exception {
        File dir = new File(RunStateCleanup.scopedTmpDir());
        JSONArray req = new JSONArray().put("dex").put(op);
        for (Object arg : args) req.put(String.valueOf(arg));
        LocalSocket s;
        try { s = connect(dir); }
        catch (IOException absent) {
            ensureForCurrentOwner();
            s = connect(dir);
        }
        try {
            write(new DataOutputStream(s.getOutputStream()), req.toString());
            return s;
        } catch (Exception e) {
            s.close();
            throw e;
        }
    }

    static String call(String op, Object... args) { return request(null, op, args); }

    private static String request(Runnable prepare, String op, Object... args) {
        try (LocalSocket s = open(op,args)) {
            DataInputStream in = new DataInputStream(s.getInputStream());
            DataOutputStream out = new DataOutputStream(s.getOutputStream());
            while (true) {
                int n = in.readInt();
                if (n == 0 || n < -LIMIT-1 || n > LIMIT+1) throw new IOException("guard reply");
                byte[] b = new byte[Math.abs(n)-1];
                in.readFully(b);
                String data = new String(b, StandardCharsets.UTF_8);
                if (n > 0) {
                    if (("hasActivePrimaryAppScopeSession".equals(op) || "primaryIntegrityFailed".equals(op))
                            && !"true".equals(data) && !"false".equals(data))
                        throw new IOException("invalid guard boolean");
                    return data;
                }
                JSONArray a = new JSONArray(data);
                String[] callback = new String[a.length()];
                for (int i=0; i<a.length(); i++) callback[i] = a.getString(i);
                String result;
                try { result = facts(callback, prepare); }
                catch (Exception | LinkageError failed) { out.writeInt(0); continue; }
                write(out, result);
            }
        } catch (Exception e) {
            // A lost reply is not permission to replay the event. Taint the run
            // even if the coordinator is unreachable, and deny coverage/identity.
            try {
                File taint = new File(RunStateCleanup.scopedTmpDir(), ".cgroup_freezer_tainted");
                taint.createNewFile();
            } catch (Exception ignored) {}
            android.util.Log.e("SpeedBackupGuard","unconfirmed " + op, e);
            switch (op) {
                case "observerAction": return "-1\ttrue\tfalse\nFINAL result=still-alive-or-unverified reason=guard_unavailable\n";
                case "observerProbe": return "none\t0";
                case "observerPreferred":
                case "hasActivePrimaryAppScopeSession":
                case "primaryIntegrityFailed": return "true";
                case "nativeBackupObserverToken": return "-1";
                case "observeBackupProcessFast":
                case "observePrimaryUid":
                case "observePrimaryUidBound":
                case "reconcileBackupObserverRefresh": return "HARD";
                default: return "GUARD_UNAVAILABLE\n";
            }
        }
    }

    // Android PowerManager handles only. No PID, scope or lease ownership here.
    private static final java.util.Map<String,PowerManager.WakeLock> locks = new java.util.HashMap<>();
    private static synchronized String wakeLock(String key, boolean hold) throws Exception {
        PowerManager.WakeLock lock = locks.get(key);
        if (hold && lock == null) {
            PowerManager power = HiddenApiHelper.getContext().getSystemService(PowerManager.class);
            lock = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "SpeedBackup:FreezeGuard");
            lock.setReferenceCounted(false);
            lock.acquire();
            locks.put(key,lock);
        } else if (!hold && lock != null) {
            if (lock.isHeld()) lock.release();
            locks.remove(key);
        }
        return "true";
    }

    static synchronized void shutdown() {
        for (String key : new java.util.ArrayList<>(locks.keySet())) {
            try { wakeLock(key,false); } catch (Exception ignored) {}
        }
    }

    // The peer was authenticated by handleClient. Idle gaps between independent
    // requests may be long. Bound partial frames, including a partial length.
    static void stream(LocalSocket socket, PushbackInputStream in, OutputStream out) throws IOException {
        DataInputStream data = new DataInputStream(in);
        out.write("OK\n".getBytes(StandardCharsets.US_ASCII));
        while (true) {
            socket.setSoTimeout(0);
            int first = in.read();
            if (first < 0) return;
            in.unread(first);
            socket.setSoTimeout(12000);
            int size = data.readInt();
            if (size <= 0 || size > 131072) throw new IOException("invalid facts length");
            String[] args = new String(DaemonBootstrap.readExactly(data, size),
                    StandardCharsets.UTF_8).split("\n", -1);
            byte[] body;
            byte status = 0;
            try { body = facts(args, null).getBytes(StandardCharsets.UTF_8); }
            catch (Exception | LinkageError failed) {
                status = 1;
                body = "GUARD_FACT_UNAVAILABLE\n".getBytes(StandardCharsets.UTF_8);
            }
            if (body.length > LIMIT) throw new IOException("oversize facts response");
            byte[] frame = new byte[body.length + 5];
            java.nio.ByteBuffer.wrap(frame).putInt(body.length + 1).put(status).put(body);
            try {
                out.write(frame);
            } catch (IOException lost) {
                // A timed-out caller may have cleaned up before Binder returned.
                if (status == 0 && args.length >= 4 && "startPreflight".equals(args[0])
                        && !"0".equals(args[3])) {
                    try { wakeLock(args[3],false); }
                    catch (Exception | LinkageError failure) {
                        System.err.println("GUARD_PREFLIGHT_LOCK_RELEASE_UNCONFIRMED");
                    }
                } else if ("stopPostflight".equals(args[0])) {
                    System.err.println("GUARD_POSTFLIGHT_REPLY_LOST status=" + status);
                }
                throw lost;
            }
        }
    }

    private static String restoreWake(int user, String pkg, String owner) {
        return AppWakeBlockUtil.hasPersistedPackage(user,pkg)
                ? AppWakeBlockUtil.restorePersistedPackage(user,pkg,"cgroup-primary-final-release-"+owner) : "SKIP";
    }

    private static String stopPostflight(int user, String pkg, String owner, String token) throws Exception {
        try {
            return restoreWake(user,pkg,owner);
        } finally {
            wakeLock(token,false);
        }
    }

    static String facts(String[] a, Runnable prepare) throws Exception {
        switch (a[0]) {
            case "observerFacts": return ProcessObserverUtil.guardActionFacts(a);
            case "prepareLeaf": prepare.run(); return "OK";
            case "wakeLock": return wakeLock(a[1], Boolean.parseBoolean(a[2]));
            case "batchStop": return ProcessObserverUtil.stopBatchAsync(a[1], Integer.parseInt(a[2]));
            case "observerStop": return ProcessObserverUtil.stopAsync(Integer.parseInt(a[1]),Integer.parseInt(a[2]),a[3]);
            case "netStop": return UidNetworkBlockUtil.stop(Integer.parseInt(a[1]),Integer.parseInt(a[2]),a[3]);
        }
        int user = Integer.parseInt(a[1]);
        String pkg = a[2];
        switch (a[0]) {
            case "identity": return identity(user,pkg);
            case "audio": return Boolean.toString(AudioPlaybackGuard.blocks(user,pkg));
            case "startPreflight": {
                if (AudioPlaybackGuard.blocks(user,pkg)) return "BLOCK";
                String id = identity(user,pkg);
                if (id.startsWith("-1 ")) return "UNKNOWN";
                if (!"0".equals(a[3])) wakeLock(a[3],true);
                return id;
            }
            case "stopPostflight": return stopPostflight(user,pkg,a[3],a[4]);
            case "wake": return restoreWake(user,pkg,a[3]);
            case "netRestore": return UidNetworkBlockUtil.restorePersistedPackage(user,pkg,"local-read-release");
            case "wchan": return ProcessObserverUtil.guardPids(user,pkg);
            case "verify": return ProcessObserverUtil.topStatus(user)
                    + ProcessObserverUtil.foregroundStatus(user,new String[]{pkg},0);
            default: throw new IllegalArgumentException("unknown guard callback");
        }
    }

    private static boolean isPackageProcess(String cmdline, String pkg) {
        return cmdline != null && pkg != null && !pkg.isEmpty() && (cmdline.equals(pkg) || cmdline.startsWith(pkg + ":"));
    }

    private static boolean hasUnattributableProcess(android.content.pm.ComponentInfo[] components, String pkg) {
        if (components == null) return false;
        for (android.content.pm.ComponentInfo component : components) {
            if (component == null || !isPackageProcess(component.processName, pkg)) return true;
        }
        return false;
    }

    private static String identity(int user, String pkg) {
        int uid = -1;
        boolean exclusive = false;
        boolean opaque = true;
        try {
            PackageManager pm = PackageManagerUtil.getPackageManager(HiddenApiHelper.getContext()).packageManager();
            PackageManagerHidden hidden = Refine.unsafeCast(pm);
            int flags = PackageManager.GET_ACTIVITIES | PackageManager.GET_RECEIVERS
                    | PackageManager.GET_PROVIDERS | PackageManager.GET_SERVICES;
            PackageInfo info = hidden.getPackageInfoAsUser(pkg, flags, user);
            if (info != null && info.applicationInfo != null && pkg.equals(info.packageName)) {
                ApplicationInfo app = info.applicationInfo;
                uid = app.uid;
                if (uid < 0 || uid / 100000 != user) throw new IllegalStateException("package_uid_mismatch");
                // A declared shared UID can acquire a peer during a running backup.
                // SDK sandboxes, isolated UIDs and persistent system services use the leaf policy.
                if (uid % 100000 >= 10000 && uid % 100000 <= 19999 && info.sharedUserId == null
                        && (app.flags & ApplicationInfo.FLAG_PERSISTENT) == 0) {
                    String[] owners = pm.getPackagesForUid(uid);
                    if (owners == null || !java.util.Arrays.asList(owners).contains(pkg))
                        throw new IllegalStateException("package_uid_owner_unavailable");
                    exclusive = owners.length == 1;
                }
                // A shared UID cannot attribute custom process names to one of its packages.
                // For an exclusive UID the native scan also checks every live process with that UID.
                opaque = !exclusive && (!isPackageProcess(app.processName, pkg)
                        || hasUnattributableProcess(info.activities, pkg)
                        || hasUnattributableProcess(info.receivers, pkg)
                        || hasUnattributableProcess(info.providers, pkg)
                        || hasUnattributableProcess(info.services, pkg));
                if (info.services != null) {
                    for (android.content.pm.ServiceInfo service : info.services) {
                        if ((service.flags & android.content.pm.ServiceInfo.FLAG_EXTERNAL_SERVICE) != 0
                                || ((service.flags & android.content.pm.ServiceInfo.FLAG_ISOLATED_PROCESS) != 0
                                        && !isPackageProcess(service.processName, pkg))) {
                            // A custom isolated or externally hosted service can have neither
                            // the package UID nor a name attributable by the native process scan.
                            opaque = true;
                            break;
                        }
                    }
                }
            }
        } catch (Exception | LinkageError unavailable) {
            exclusive = false;
            opaque = true;
            uid = -1;
        }
        return uid+" "+(opaque?"opaque":exclusive?"exclusive":"leaf");
    }
    static boolean isStartOk(String result) { return OperationResult.isOk(result, "cgroup-start"); }
    static int parseToken(String result) { return OperationResult.token(result, "cgroup-start"); }
    static boolean observerRestored(String summary) { return Boolean.parseBoolean(call("observerRestored",summary)); }
    static android.net.LocalSocket subscribe(String pkg, int user, long remaining) throws java.io.IOException {
        try {
            android.net.LocalSocket socket = open("subscribe", pkg, user, remaining);
            try {
                // Subsequent bytes are a continuous logd stream, not RPC frames.
                socket.setSoTimeout(0);
                socket.shutdownOutput();
                return socket;
            } catch (java.io.IOException | RuntimeException e) {
                try { socket.close(); } catch (java.io.IOException ignored) {}
                throw e;
            }
        } catch (java.io.IOException e) {
            throw e;
        } catch (Exception e) {
            throw new java.io.IOException("Guard subscription failed", e);
        }
    }
    static boolean primaryIntegrityFailed() {
        return Boolean.parseBoolean(call("primaryIntegrityFailed"));
    }
    static void markPrimaryIntegrityFailure(int userId, String packageName, String reason) {
        call("markPrimaryIntegrityFailure", userId, packageName, reason);
    }
    static String observeBackupProcessFast(int user, String pkg, int uid, int pid, String event) {
        String result = call("observeBackupProcessFast", user, pkg, uid, pid, event);
        return "null".equals(result) ? null : result;
    }
    static int nativeBackupObserverToken(int user, String pkg) {
        return Integer.parseInt(call("nativeBackupObserverToken", user, pkg));
    }
    static boolean matchesRespawnUid(int user, String pkg, int token, int uid) {
        return Boolean.parseBoolean(call("matchesRespawnUid", user, pkg, token, uid));
    }
    static boolean hasNativeLeafObserver(int user, String pkg) {
        return Boolean.parseBoolean(call("hasNativeLeafObserver", user, pkg));
    }
    static boolean reconcileBoundRename(int user, String pkg, int uid, int pid) {
        return Boolean.parseBoolean(call("reconcileBoundRename", user, pkg, uid, pid));
    }
    static boolean reconcileBoundRename(int user, String pkg, int uid, int pid, boolean mainStart) {
        return Boolean.parseBoolean(call("reconcileBoundRename", user, pkg, uid, pid, mainStart));
    }
    static void hintMainBirth(int user, String pkg, int uid, int pid) {
        call("hintMainBirth", user, pkg, uid, pid);
    }
    static boolean observeLeafProcessHint(int user, String pkg, int pid) {
        return Boolean.parseBoolean(call("observeLeafProcessHint", user, pkg, pid));
    }
    static boolean observeLeafProcessHint(int user, String pkg, int pid, Runnable prepareLeaf) {
        return Boolean.parseBoolean(request(prepareLeaf, "observeLeafProcessHint", user, pkg, pid, prepareLeaf != null));
    }
    static String observePrimaryUid(int user, String pkg, int uid, int pid, boolean died) {
        return call("observePrimaryUid", user, pkg, uid, pid, died);
    }
    static boolean observeDepartedBackupPid(int user, String pkg, int uid, int pid) {
        return Boolean.parseBoolean(call("observeDepartedBackupPid", user, pkg, uid, pid));
    }
    static String reconcileBackupObserverRefresh(int user, String pkg, int uid, int pid) {
        return call("reconcileBackupObserverRefresh", user, pkg, uid, pid);
    }
    static String observePrimaryUidBound(int user, String pkg, int uid, int pid) {
        return call("observePrimaryUidBound", user, pkg, uid, pid);
    }
    static boolean recordPrimaryProcessDeath(int user, String pkg, int uid, int pid) {
        return Boolean.parseBoolean(call("recordPrimaryProcessDeath", user, pkg, uid, pid));
    }
    static String refreshPrimaryAppScopePackageFreeze(int userId, String packageName, String reason, int timeoutMs) {
        return call("refreshPrimaryAppScopePackageFreeze", userId, packageName, reason, timeoutMs);
    }
    static String refreshPrimaryAppScopePackageFreeze(int userId, String packageName, String reason, int timeoutMs, int eventPid) {
        return call("refreshPrimaryAppScopePackageFreeze", userId, packageName, reason, timeoutMs, eventPid);
    }
    static boolean hasV1BackupScope(int user, String pkg) {
        return Boolean.parseBoolean(call("hasV1BackupScope", user, pkg));
    }
    static String restoreObserverPackage(int userId, String pkg, String reason) {
        return call("restoreObserverPackage", userId, pkg, reason);
    }
    static boolean hasActivePrimaryAppScopeSession(int userId, String packageName, int skipToken) {
        return Boolean.parseBoolean(call("hasActivePrimaryAppScopeSession", userId, packageName, skipToken));
    }
    static boolean isOwnedPidFrozen(int user, String pkg, int pid) {
        return Boolean.parseBoolean(call("isOwnedPidFrozen", user, pkg, pid));
    }
    static String wchanPidList(int userId, String pids, String expect) {
        return call("wchanPidList", userId, pids, expect);
    }
}
