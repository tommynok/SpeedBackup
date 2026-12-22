package com.xayah.dex;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

/** Run-scoped guard release and confirmed token retirement. The caller owns phase selection. */
public final class GuardLifecycle {
    static int hostUser() {
        String value = System.getenv("SPEEDBACKUP_HOST_USER");
        if (value == null) return 0;
        if (!value.matches("[0-9]+")) throw new IllegalArgumentException("invalid SpeedBackup host user");
        return Integer.parseInt(value);
    }
    static String hostFiles(String suffix) {
        return "/data/user/" + hostUser() + "/io.github.yawasau.speedbackup.webview/files" + suffix;
    }

    // No aliasing below the Android-managed prefix. Keep logical paths in run tokens.
    private static final String OWNER = "/data/user/0/io.github.yawasau.speedbackup.webview/files/";
    private static final String REAL = "/data/data/io.github.yawasau.speedbackup.webview/files/";
    static boolean hostIdentity(File f) throws IOException {
        String path=f.getAbsolutePath(), actual=f.getCanonicalPath();
        return path.equals(actual) || (path.startsWith(OWNER) && actual.startsWith(REAL)
                && actual.substring(REAL.length()).equals(path.substring(OWNER.length()))
                && hostUser()==0 && "/data/data".equals(new File("/data/user/0").getCanonicalPath()));
    }
    static boolean hostDirectory(String path,String suffix) throws IOException {
        String expected=hostFiles(suffix);
        return path.equals(expected) || (expected.startsWith(OWNER) && path.equals(REAL+expected.substring(OWNER.length()))
                && hostIdentity(new File(expected)) && new File(path).getCanonicalPath().equals(path));
    }
    private static File fallbackRun;
    static synchronized String fallbackRunDirectory() {
        try {
            if (android.os.Process.myUid() != 0) throw new IOException("root required");
            File parent = new File(GuardLifecycle.hostFiles("/.r/t"));
            try { Files.createDirectory(parent.toPath(), java.nio.file.attribute.PosixFilePermissions.asFileAttribute(
                    java.nio.file.attribute.PosixFilePermissions.fromString("rwx------"))); }
            catch (FileAlreadyExistsException ignored) { }
            android.system.StructStat stat = android.system.Os.lstat(parent.getPath());
            if (!hostIdentity(parent) || !android.system.OsConstants.S_ISDIR(stat.st_mode)
                    || stat.st_uid != 0 || (stat.st_mode & 0077) != 0) throw new IOException("unsafe fallback parent");
            if (fallbackRun == null) {
                File pending = Files.createTempDirectory(parent.toPath(), ".dex_pending_",
                        java.nio.file.attribute.PosixFilePermissions.asFileAttribute(
                                java.nio.file.attribute.PosixFilePermissions.fromString("rwx------"))).toFile();
                try {
                    String proc = new String(Files.readAllBytes(Paths.get("/proc/self/stat")), StandardCharsets.UTF_8);
                    String[] fields = ProcStat.fields(proc);
                    String boot = new String(Files.readAllBytes(Paths.get("/proc/sys/kernel/random/boot_id")), StandardCharsets.UTF_8).trim();
                    if (fields.length <= 19 || !fields[19].matches("[0-9]+") || boot.isEmpty()) throw new IOException("process identity");
                    Files.write(new File(pending,"owner.pid").toPath(), (android.os.Process.myPid()+"\n").getBytes(StandardCharsets.UTF_8));
                    Files.write(new File(pending,"owner.identity").toPath(), (boot+":"+fields[19]+"\n").getBytes(StandardCharsets.UTF_8));
                    File target = new File(parent,".run_dex_"+android.os.Process.myPid()+"_"+UUID.randomUUID());
                    Files.move(pending.toPath(),target.toPath(),StandardCopyOption.ATOMIC_MOVE);
                    fallbackRun = target;
                } finally {
                    if (pending.isDirectory()) {
                        Files.deleteIfExists(new File(pending,"owner.pid").toPath());
                        Files.deleteIfExists(new File(pending,"owner.identity").toPath());
                        Files.deleteIfExists(pending.toPath());
                    }
                }
            }
            return runDirectory(fallbackRun).getPath();
        } catch (Exception e) { throw new IllegalStateException("unsafe fallback run directory", e); }
    }
    /** Standalone dead-owner path. Rust owns selection and retirement. */
    public static void main(String[] args) {
        try {
            if (android.os.Process.myUid()!=0 || args.length!=1) throw new IOException("guard request");
            HiddenApiBypassBridge.installExemptionsOnce();
            File request=new File(args[0]);
            android.system.StructStat stat=android.system.Os.lstat(request.getAbsolutePath());
            if (!request.isAbsolute() || !request.getName().startsWith(".guard_request_")
                    || !hostIdentity(request) || !android.system.OsConstants.S_ISREG(stat.st_mode)
                    || stat.st_uid!=0 || stat.st_nlink!=1 || (stat.st_mode&0077)!=0
                    || stat.st_size<=0 || stat.st_size>65536) throw new IOException("guard request");
            String body=new String(Files.readAllBytes(request.toPath()),StandardCharsets.UTF_8);
            GuardEvents.ensureForCurrentOwner();
            String result=GuardEvents.call("lifecycle", request.getParent(), body);
            System.out.print(result);
            System.exit(OperationResult.exitCode(result,"guard-lifecycle"));
        } catch(Exception e) {
            System.err.println("GUARD_LIFECYCLE_FAILED stateRetained=true");
            System.exit(1);
        }
    }
    static File runDirectory(File dir) throws Exception {
        File canonical=dir.getAbsoluteFile();
        if(!hostIdentity(canonical) || !canonical.isDirectory()
                || !canonical.getName().startsWith(".run_")
                || !(canonical.getParent().equals(GuardLifecycle.hostFiles("/.r/t")) || canonical.getParent().equals(GuardLifecycle.hostFiles("/.speedbackup_tmp")) || canonical.getParent().equals("/data/local/tmp"))) throw new IOException("run directory");
        android.system.StructStat stat=android.system.Os.lstat(canonical.getPath());
        if(stat.st_uid!=android.os.Process.myUid() || (stat.st_mode & 0077)!=0)
            throw new IOException("run directory ownership or permissions");
        return canonical;
    }
    static File child(File run,String raw) throws Exception {
        File f=new File(raw).getAbsoluteFile();
        if(!f.getParentFile().equals(run) || !hostIdentity(f))throw new IOException("outside run");
        return f;
    }
    private static List<String> lines(File f)throws Exception {
        if(!f.exists())return new ArrayList<>();
        if(!f.isFile() || f.length()>8*1024*1024)throw new IOException("state file");
        return Files.readAllLines(f.toPath(),StandardCharsets.UTF_8);
    }
    private static String field(String line,int index){String[] f=line.split("\t",-1);return f.length>index?f[index]:"";}
    static String publishMaps(String[] args) {
        try {
            if(args.length!=4)throw new IOException("arguments");
            File run=runDirectory(new File(args[1]));File states=child(run,args[2]),errors=child(run,args[3]);
            List<String> rows=lines(states);if(rows.isEmpty()||!errors.isFile()||states.equals(errors))throw new IOException("maps");
            for(String row:rows)if(row.indexOf('\t')<=0 || !field(row,0).matches("[A-Za-z0-9_.]+"))throw new IOException("state row");
            File targetState=new File(run,".pkg_appstate"),targetErrors=new File(run,".appstate_snapshot_errors");
            if(states.equals(targetState)||errors.equals(targetErrors))throw new IOException("staging required");
            Files.move(errors.toPath(),targetErrors.toPath(),StandardCopyOption.ATOMIC_MOVE,StandardCopyOption.REPLACE_EXISTING);
            try { Files.move(states.toPath(),targetState.toPath(),StandardCopyOption.ATOMIC_MOVE,StandardCopyOption.REPLACE_EXISTING); }
            catch(Throwable e){Files.deleteIfExists(targetErrors.toPath());throw e;}
            return new OperationResult("snapshot-map-publish",true).counts(rows.size(),rows.size(),0,0,0).appendTo("");
        }catch(Throwable e){return new OperationResult("snapshot-map-publish",false).appendTo("SNAPSHOT_MAP_PUBLISH_FAILED\n");}
    }
}
