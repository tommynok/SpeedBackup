package io.github.yawasau.speedbackup.notifications;

/** Per artwork source, driven by incoming frames only. Access on the owner's serialized path. */
public final class IconRetry {
    private long next;
    private int delayMs = 1000;
    private boolean resolved;

    public void reset() {
        next = 0;
        delayMs = 1000;
        resolved = false;
    }

    public boolean resolved() { return resolved; }

    public boolean begin(long now) {
        if (resolved || now < next) return false;
        // Reserve before decoding/IPC so exceptions and early returns back off too.
        next = now + delayMs;
        delayMs = Math.min(4000, delayMs * 2);
        return true;
    }

    public void success() { resolved = true; }
}
