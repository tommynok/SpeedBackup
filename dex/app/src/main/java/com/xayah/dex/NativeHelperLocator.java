package com.xayah.dex;

import java.io.File;

/** Verified executable discovery, independent of any freezer lifetime. */
final class NativeHelperLocator {
    private NativeHelperLocator() {}
    static final String[] HELPER_CANDIDATES = new String[] {
            GuardLifecycle.hostFiles("/.speedbackup/tools/speednative"),
            "/data/adb/modules/SpeedBackup/tools/speednative"
    };

    static Process startPinned(ProcessBuilder builder) throws java.io.IOException {
        String path=builder.command().get(0);
        try {
            java.io.FileDescriptor fd=android.system.Os.open(path,android.system.OsConstants.O_RDONLY
                    | android.system.OsConstants.O_NOFOLLOW | android.system.OsConstants.O_NONBLOCK,0);
            try (android.os.ParcelFileDescriptor pin=android.os.ParcelFileDescriptor.dup(fd)) {
                android.system.StructStat exe=android.system.Os.fstat(pin.getFileDescriptor());
                if (!android.system.OsConstants.S_ISREG(exe.st_mode) || exe.st_uid!=0 || exe.st_nlink!=1
                        || (exe.st_mode&0022)!=0 || (exe.st_mode&0100)==0)
                    throw new java.io.IOException("unsafe native helper");
                builder.command().set(0,"/proc/"+android.os.Process.myPid()+"/fd/"+pin.getFd());
                return builder.start();
            } finally { android.system.Os.close(fd); }
        } catch (android.system.ErrnoException e) { throw new java.io.IOException("native helper unavailable",e); }
    }

    static String nativeHelperPath() {
        return findNativeHelper();
    }

    static String findNativeHelper() {
        for (String path : HELPER_CANDIDATES) {
            try {
                File f = new File(path);
                android.system.StructStat base = android.system.Os.lstat(f.getParentFile().getParent());
                if (!android.system.OsConstants.S_ISDIR(base.st_mode) || base.st_uid != 0 || (base.st_mode & 0022) != 0) continue;
                android.system.StructStat dir = android.system.Os.lstat(f.getParent());
                android.system.StructStat exe = android.system.Os.lstat(path);
                if (android.system.OsConstants.S_ISDIR(dir.st_mode) && dir.st_uid == 0
                        && (dir.st_mode & 0022) == 0 && android.system.OsConstants.S_ISREG(exe.st_mode)
                        && exe.st_uid == 0 && exe.st_nlink == 1 && (exe.st_mode & 0022) == 0
                        && f.canExecute()) return path;
            } catch (android.system.ErrnoException | SecurityException ignored) {}
        }
        return null;
    }

}
