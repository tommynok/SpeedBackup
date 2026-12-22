"""Run production respawn guards with deterministic Android command fixtures."""
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

class RespawnTest(unittest.TestCase):
    @unittest.skipUnless(shutil.which("javac") and shutil.which("java"), "JDK required")
    def test_promotion_rechecks_identity_before_freeze_and_clear(self):
        root = Path(__file__).resolve().parents[1]
        hidden = (root / "dex/app/src/main/java/com/xayah/dex/HiddenApiUtil.java").read_text(encoding="utf8")
        gate = hidden[hidden.index("private static void requireSameRestoreTarget("):hidden.index("private static String clearReceipt(")]
        branch = hidden.split('} else if ("restoreInternalClearFrozen".equals(args[0])) {', 1)[1].split(
            '} else if ("restoreInternalClear".equals(args[0])', 1)[0]
        code = """import java.util.*;
class Admission {
    static String[] policy={"10123","test","7","8","/data/app/install/base.apk"};
    static int clears, verified;
    static boolean audioIdle=true, active=true;
    static String[] appRestorePolicy(String[] args) { return policy.clone(); }
    static class android {
        static class system {
            static class StructStat { long st_dev=5, st_ino=6; int st_mode=1, st_uid=10123; }
            static class Os { static StructStat st=new StructStat(); static StructStat lstat(String p){return st;} }
            static class OsConstants { static boolean S_ISDIR(int m){return m==1;} }
        }
    }
    static class ProcessObserverUtil { static boolean canStopRestoreRespawn(int u,String p,int uid){return audioIdle;} }
    static class GuardEvents { static boolean matchesRespawnUid(int u,String p,int t,int uid){return t==17 && active;} }
    static class DaemonOutput {
        static DaemonOutput current(){return new DaemonOutput();}
        void println(String s){assert s.equals("RESTORE_PROMOTION_VERIFIED"); ++verified;}
    }
    static class NativeFileClient { static void run(String... args){++clears;} }
""" + gate + """
    static void apply(String[] args) throws Exception {
""" + branch + """
    }
    static void reject(String[] args) throws Exception {
        try { apply(args); throw new AssertionError(); }
        catch (IllegalArgumentException | IllegalStateException ok) {}
    }
    public static void main(String[] unused) throws Exception {
        String[] check={"restoreInternalClearFrozen","0","example.app","user","/data/user/0/example.app",
                        "10123","17","5","6","7","8",sourceFingerprint(policy[4]),"verify-promotion"};
        apply(check);
        assert verified==1 && clears==0;
        for(int i=5;i<=12;i++) {String[] bad=check.clone(); bad[i]="19"; reject(bad);}
        for(String[] args:new String[][]{check,Arrays.copyOf(check,12)}) {
            audioIdle=false; reject(args); audioIdle=true;
            active=false; reject(args); active=true;
            android.system.Os.st.st_uid++; reject(args); android.system.Os.st.st_uid--;
            android.system.Os.st.st_ino++; reject(args); android.system.Os.st.st_ino--;
            android.system.Os.st.st_dev++; reject(args); android.system.Os.st.st_dev--;
            android.system.Os.st.st_mode=0; reject(args); android.system.Os.st.st_mode=1;
            for(int field:new int[]{0,2,3,4}) {
                String prior=policy[field]; policy[field]+="2"; reject(args); policy[field]=prior;
            }
        }
        assert verified==1 && clears==0;
        apply(Arrays.copyOf(check,12));
        assert verified==1 && clears==1;
    }
}"""
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / "Admission.java"
            src.write_text(code, encoding="utf8")
            subprocess.run(["javac", "-proc:none", str(src)], check=True)
            subprocess.run(["java", "-ea", "-cp", tmp, "Admission"], check=True)

        native = (root / "rust/src/tasks/extract.rs").read_text(encoding="utf8")
        preflight = native.index('args.push("verify-promotion".into())')
        arm = native.index('lease.signal("BEGIN", &format!(" promote-write')
        self.assertLess(preflight, arm)
        self.assertIn('reply.body != b"RESTORE_PROMOTION_VERIFIED\\n"', native[preflight:arm])

    @unittest.skipUnless(shutil.which("java") and shutil.which("javac"), "JDK required")
    def test_menu_diagnostic_frames(self):
        src = Path(__file__).resolve().parents[1] / "webview/app/src/main/java/NativeApi.java"
        raw = src.read_text(encoding="utf8")
        match = re.search(r"static\s+String\s+diagnosticFrame\s*\([^)]*\)\s*\{[^{}]*\}", raw)
        self.assertIsNotNone(match, "Check NativeApi.diagnosticFrame signature or nested blocks")
        method = match.group()
        fixture = "class Frames {\n" + method + """
    public static void main(String[] args) {
        for (String s : new String[]{"backup-stats:retry-once", "discovery-verify:auth_failed",
                "discovery-save:ok", "health-refresh:IOException", "native-health:retry:1:250:IOException"}) {
            String frame = diagnosticFrame(s);
            assert frame.startsWith("native-health:") && frame.length() <= 128;
            assert frame.matches("native-[a-zA-Z0-9:-]+");
        }
        assert "native-open".equals(diagnosticFrame("native-open"));
        for (String s : new String[]{"native-transport:x", "untrusted", "native-a/b",
                "native-x\\n", "native-" + "a".repeat(122)})
            assert diagnosticFrame(s) == null;
    }
}"""
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "Frames.java"
            source.write_text(fixture, encoding="utf8")
            subprocess.run(["javac", "-proc:none", str(source)], check=True)
            subprocess.run(["java", "-ea", "-cp", tmp, "Frames"], check=True)

    @unittest.skipUnless(shutil.which("java") and shutil.which("javac"), "JDK required")
    def test_respawn_stop_requires_role_exclusion(self):
        dex = Path(__file__).resolve().parents[1] / "dex/app/src/main/java/com/xayah/dex"
        hidden = (dex / "HiddenApiUtil.java").read_text(encoding="utf8")
        observer = (dex / "ProcessObserverUtil.java").read_text(encoding="utf8")
        gate = hidden.split("private static void requireSameRestoreTarget(")[1].split("\n    }")[0]
        self.assertIn("!ProcessObserverUtil.canStopRestoreRespawn(user, pkg, st.st_uid)", gate)
        clear = hidden.split("private static String conditionalClear(")[1].split("\n    }")[0]
        self.assertLess(clear.index("requireSameRestoreTarget("), clear.index("forceStopPackageNoThrow("))
        start = observer.index("static boolean canStopRestoreRespawn(")
        method = observer[start:observer.index("private static String resolveDefaultHomePackage", start)]
        method = method.replace("android.view.inputmethod.InputMethod.SERVICE_INTERFACE", '"ime"')
        fixture = """import java.util.List;
class Roles {
    static String home = "test.home", ime = "test.ime", target = "test.app";
    static int uid = 1010123, calls, mode;
    static boolean audio;
    static String resolveDefaultHomePackage(int user) { return home; }
    static String resolveDefaultImePackage(int user) { return ime; }
    static class AudioPlaybackGuard {
        static boolean blocks(int user, String pkg) { return audio; }
    }
    static class HiddenApiHelper { static Object getContext() { return null; } }
    static class NotificationUtil {
        static NotificationUtil notificationUser(Object c, int user) {
            assert user == 10;
            calls++;
            return new NotificationUtil();
        }
        PackageManager getPackageManager() { return new PackageManager(); }
    }
    static class Intent {
        static String ACTION_MAIN = "main", CATEGORY_HOME = "home";
        static int FLAG_INCLUDE_STOPPED_PACKAGES = 16;
        String action, category, pkg;
        int flags;
        Intent(String a) { action = a; }
        Intent addCategory(String c) { category = c; return this; }
        void addFlags(int f) { flags |= f; }
        void setPackage(String p) { pkg = p; }
    }
    static class ApplicationInfo {
        int uid;
        String packageName;
        ApplicationInfo(String p, int u) { packageName = p; uid = u; }
    }
    static class ComponentInfo {
        String packageName;
        ApplicationInfo applicationInfo;
        ComponentInfo(String p, int u) { packageName = p; applicationInfo = new ApplicationInfo(p, u); }
    }
    static class ResolveInfo { ComponentInfo activityInfo, serviceInfo; }
    static class PackageManager {
        static int MATCH_DIRECT_BOOT_AWARE=1, MATCH_DIRECT_BOOT_UNAWARE=2,
                MATCH_DISABLED_COMPONENTS=4, MATCH_DISABLED_UNTIL_USED_COMPONENTS=8;
        ApplicationInfo getApplicationInfo(String p, int flags) {
            return new ApplicationInfo(p, mode == 1 ? uid+1 : uid);
        }
        String[] getPackagesForUid(int id) {
            return mode == 2 ? new String[]{target, "other"} : new String[]{target};
        }
        List<ResolveInfo> queryIntentActivities(Intent i, int f) {
            assert "main".equals(i.action) && "home".equals(i.category);
            return query(i, f, true);
        }
        List<ResolveInfo> queryIntentServices(Intent i, int f) {
            assert "ime".equals(i.action);
            return query(i, f, false);
        }
        List<ResolveInfo> query(Intent i, int f, boolean launcher) {
            assert f == 15 && i.flags == 16;
            if (mode == 3) throw new SecurityException();
            if (mode == 4) return null;
            if (mode == 5) return List.of();
            if (i.pkg != null) {
                assert i.pkg.equals(target);
                if (mode == 6) return null;
                if (mode != 7) return List.of();
            }
            ResolveInfo r = new ResolveInfo();
            ComponentInfo c = new ComponentInfo(mode == 8 ? target : "test.other",
                    mode == 9 ? uid : mode == 10 ? 10124 : uid+1);
            if (mode != 11) {
                if (launcher) r.activityInfo = c; else r.serviceInfo = c;
            }
            return List.of(r);
        }
    }
""" + method + """
    public static void main(String[] args) {
        for (String pkg : new String[]{home, ime})
            assert !canStopRestoreRespawn(10, pkg, uid);
        assert canStopRestoreRespawn(10, target, uid);
        assert calls == 0;
        for (int missing = 1; missing <= 3; ++missing) {
            home = (missing & 1) != 0 ? "" : "test.home";
            ime = (missing & 2) != 0 ? "" : "test.ime";
            mode = 0;
            assert canStopRestoreRespawn(10, target, uid);
            audio = true;
            assert !canStopRestoreRespawn(10, target, uid);
            audio = false;
            assert !canStopRestoreRespawn(10, target, 10123);
            for (mode = 1; mode <= 11; ++mode)
                assert !canStopRestoreRespawn(10, target, uid) : mode;
        }
    }
}"""
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "Roles.java"
            source.write_text(fixture, encoding="utf8")
            subprocess.run(["javac", "-proc:none", str(source)], check=True)
            subprocess.run(["java", "-ea", "-cp", tmp, "Roles"], check=True)

    @unittest.skipUnless(shutil.which("rustc"), "rustc required")
    def test_protected_clear_routes(self):
        """W1: an observer token alone does not select conditional clear."""
        root = Path(__file__).resolve().parents[1]
        src = root / "rust/src"
        guard = (src / "guard/guard_orchestrator.rs").read_text(encoding="utf8")
        extract = (src / "tasks/extract.rs").read_text(encoding="utf8")
        dex = (root / "dex/app/src/main/java/com/xayah/dex/HiddenApiUtil.java").read_text(encoding="utf8")
        self.assertRegex(guard, r"if legacy_ime\(pkg, &roles.home, &roles.ime\) \{[^}]+return Ok\(WriterPolicy::QuietIme")
        self.assertRegex(extract, r"guard::WriterPolicy::QuietIme\(socket, token\) =>[\s\S]*?quiet = Some\(q\);")
        self.assertRegex(extract, r'if quiet.is_some\(\) \{\s*"quiet"\s*\} else \{\s*guard::clear_policy')
        self.assertIn('clear_sequence(frozen, mode == "probe",', extract)
        internal = extract.split('clear_sequence(frozen, mode == "probe",')[1].split('fn clear_admission')[0]
        self.assertEqual(internal.count('"if-gone"'), 1)
        self.assertRegex(internal, r'if step == Probe \{\s*args.push\("if-gone"')
        self.assertIn('args.length==6 && "if-gone".equals(args[5])', dex)

        # Run the actual clear state machine and its error injection tests on host.
        body = """type Result<T=()> = std::io::Result<T>;
fn invalid() -> std::io::Error { std::io::ErrorKind::InvalidData.into() }
"""
        def section(symbol, prefix, end):
            self.assertIn(symbol, extract, "missing Rust clear symbol " + symbol)
            pos = extract.index(symbol)
            start = extract.rfind(prefix, 0, pos)
            stop = extract.find(end, pos)
            self.assertGreaterEqual(start, 0, "missing " + prefix + " before " + symbol)
            self.assertGreater(stop, pos, "missing boundary " + end + " after " + symbol)
            return extract[start:stop]

        body += section("enum ClearStep", "#[derive", "fn verify_external")
        body += section("fn clear_admission_is_not_replayed", "#[test]", "struct QuietIme")
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "clear_test.exe"
            subprocess.run(["rustc", "--test", "--edition=2021", "-", "-o", exe],
                           input=body.encode(), check=True)
            subprocess.run([exe], check=True)

    @unittest.skipUnless(shutil.which("rustc"), "rustc required")
    def test_guard_policy(self):
        source = Path(__file__).resolve().parents[1] / "rust/src/guard/guard_policy.rs"
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "policy_test.exe"
            body = "mod policy {\n" + source.read_text(encoding="utf8") + "\n}"
            subprocess.run(["rustc", "--test", "--edition=2021", "-", "-o", exe],
                           input=body.encode(), check=True)
            subprocess.run([exe], check=True)

    @unittest.skipUnless(shutil.which("rustc"), "rustc required")
    def test_receipts(self):
        source = Path(__file__).resolve().parents[1] / "rust/src"
        guard = (source / "guard/guard_orchestrator.rs").read_text(encoding="utf8")
        lease = (source / "storage/restore_block.rs").read_text(encoding="utf8")
        body = """use std::io;
type Result<T=()> = io::Result<T>;
fn check(ok:bool)->Result { ok.then_some(()).ok_or(io::ErrorKind::InvalidData.into()) }
"""
        body += guard[guard.index("#[derive", guard.index("enum Quiesce")-45):guard.index("fn restore_token(")]
        body += lease[lease.index("#[derive"):lease.index("fn output(")]
        body += lease[lease.index("fn uid_for"):lease.index("fn release(")]
        body += lease[lease.index("#[test]"):]
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "guard_test.exe"
            subprocess.run(["rustc", "--test", "--edition=2021", "-", "-o", exe],
                           input=body.encode(), check=True)
            subprocess.run([exe], check=True)


if __name__ == "__main__":
    unittest.main()
