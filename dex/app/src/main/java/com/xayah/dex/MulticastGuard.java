package com.xayah.dex;

import android.content.Context;
import android.net.wifi.WifiManager;
import java.util.HashMap;
import java.util.UUID;
import java.util.concurrent.ScheduledThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/** Platform-only lease. Independent leases can overlap across discovery jobs. */
final class MulticastGuard {
    private static final HashMap<String, WifiManager.MulticastLock> held = new HashMap<>();
    private static final ScheduledThreadPoolExecutor timer = new ScheduledThreadPoolExecutor(1, task -> {
        Thread thread = new Thread(task, "multicast-expiry");
        thread.setDaemon(true);
        return thread;
    });
    static {
        timer.setKeepAliveTime(1, TimeUnit.SECONDS);
        timer.allowCoreThreadTimeOut(true);
    }
    static synchronized String acquire() {
        if (held.size() >= 32) return "";
        String id = UUID.randomUUID().toString();
        try {
            WifiManager wifi = (WifiManager) HiddenApiHelper.getContext().getSystemService(Context.WIFI_SERVICE);
            WifiManager.MulticastLock lock = wifi.createMulticastLock("SpeedBackup-" + id);
            lock.setReferenceCounted(false);
            lock.acquire();
            held.put(id, lock);
            timer.schedule(() -> release(id), 25, TimeUnit.SECONDS);
            return id;
        } catch (Exception | LinkageError error) {
            release(id);
            return "";
        }
    }
    static synchronized void release(String id) {
        WifiManager.MulticastLock lock = held.get(id);
        if (lock == null) return;
        try {
            if (lock.isHeld()) lock.release();
            held.remove(id);
        } catch (RuntimeException ignored) {
            // The expiry callback retries an unsuccessful early release.
        }
    }
}
