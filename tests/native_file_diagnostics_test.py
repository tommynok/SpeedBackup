"""Focused source contract for the file RPC diagnostic/protocol boundary.
Run: python3 -m unittest discover -s tests -p native_file_diagnostics_test.py
"""
from pathlib import Path
import unittest
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


class NativeFileDiagnostics(unittest.TestCase):
    def test_response_routing_and_failure_order(self):
        source = (ROOT / 'dex/app/src/main/java/com/xayah/dex/NativeFileClient.java').read_text(encoding='utf-8')
        run = source[source.index('static synchronized boolean run('):]
        decoded = run.index('String diagnostics=new String(r.body,StandardCharsets.UTF_8)')
        busy = run.index('if (r.state.equals("done") && r.rc==75 && args[0].equals("internal-tree-clear-if-gone")', decoded)
        receipt = run.index('contains("INTERNAL_CLEAR_LIVE_BEFORE_MUTATION")', busy)
        deferred = run.index('return false;', receipt)
        self.assertEqual(run.count('return false;'), 1)
        failure = run.index('if(r.rc!=0) {')
        write = run.index('System.err.write(r.body);System.err.flush();', failure)
        throw = run.index('throw new OperationFailure(r.rc);', write)
        diagnostic = run.index('DiagnosticLog.write("root_daemon_diagnostic.log"', throw)
        respawn = run.index('} catch(ClearedThenLive live)', diagnostic)
        catch = run.index('} catch(Exception e)', respawn)
        self.assertIn('throw live;', run[respawn:catch])
        self.assertNotIn('return true;', run[respawn:catch])
        self.assertLess(deferred, failure)
        self.assertLess(failure, write)
        self.assertLess(write, throw)
        self.assertLess(throw, diagnostic)
        self.assertIn('line.startsWith("RESTORE_PACKAGE_MAP_UPDATE_ERROR ")', run[throw:diagnostic])
        self.assertIn('line.startsWith("OOM_PROTECT ")', run[throw:diagnostic])
        self.assertIn('System.err.println(line)', run[throw:diagnostic])
        self.assertIn('diagnostics', run[diagnostic:catch])
        self.assertIn('FILE_RPC_OK command=', run[diagnostic:catch])
        self.assertNotIn('System.err', run[diagnostic:respawn])
        self.assertNotIn('System.out', run)
        # Transport failures and unsafe outcomes must still be visible and thrown.
        self.assertIn('((TransportFailure)e).written)uncertain=true', run[catch:])
        self.assertIn('((OperationFailure)e).code==125)uncertain=true', run[catch:])
        self.assertIn('System.err.println((uncertain?"FILE_RPC_UNSAFE":"FILE_RPC_FAILED")', run[catch:])
        self.assertIn('throw e;', run[catch:])

    @unittest.skipUnless(shutil.which('java'), 'JDK required for receipt predicate')
    def test_conditional_clear_receipt(self):
        # Evaluate the actual Java predicate with broker responses including truncated diagnostics.
        source = (ROOT / 'dex/app/src/main/java/com/xayah/dex/NativeFileClient.java').read_text(encoding='utf-8')
        start = source.index('if (r.state.equals("done")')
        predicate = source[start:source.index('return false;', start)]
        code = """import java.util.Arrays;
class ReceiptTest {
    record Reply(String state, int rc) {}
    static boolean needsGuard(Reply r, String command, String diagnostics) {
        String[] args = {command};
        """ + predicate + """return true; }
        return false;
    }
    public static void main(String[] ignored) {
        String cmd = "internal-tree-clear-if-gone", token = "INTERNAL_CLEAR_LIVE_BEFORE_MUTATION";
        Reply busy = new Reply("done", 75);
        if (!needsGuard(busy, cmd, token)
                || needsGuard(busy, cmd, "") || needsGuard(busy, cmd, token + "...")
                || needsGuard(busy, "internal-tree-clear-quiet", token)
                || needsGuard(new Reply("not-started", 75), cmd, token)
                || needsGuard(new Reply("done", 125), cmd, token)) throw new AssertionError();
    }
}"""
        with tempfile.TemporaryDirectory() as temp:
            java = Path(temp) / 'ReceiptTest.java'
            java.write_text(code, encoding='utf-8')
            subprocess.run(['java', str(java)], check=True, capture_output=True)

    @unittest.skipUnless(shutil.which('java'), 'JDK required for receipt predicate')
    def test_post_clear_is_a_separate_verified_event(self):
        source = (ROOT / 'dex/app/src/main/java/com/xayah/dex/NativeFileClient.java').read_text(encoding='utf-8')
        predicate = source[source.index('    static boolean confirmedRespawn'):source.index('    static final class OperationFailure')]
        code = "class PostClear {\n" + predicate + r"""
    public static void main(String[] ignored) {
        String[] args={"internal-tree-clear-if-gone","target","10001","user","test.app","watch-respawn"};
        String body="INTERNAL_TREE_CLEAR_OK checked=3\nINTERNAL_CLEAR_COMPLETE_THEN_LIVE\nINTERNAL_QUIET_DONE rc=76 beforeMs=122 clearMs=3 afterMs=40 stableMs=120\n";
        if (!confirmedRespawn("done",76,args,body)) throw new AssertionError();
        for(int rc:new int[]{0,1,75,124,125}) if(confirmedRespawn("done",rc,args,body)) throw new AssertionError();
        for(String bad:new String[]{"",body.substring(0,body.length()-1),body.replace("CLEAR_OK","FAILED"),
                body.replace("THEN_LIVE","THEN_LIVE_extra"),body.replace("rc=76","rc=0")})
            if(confirmedRespawn("done",76,args,bad)) throw new AssertionError();
        if(confirmedRespawn("unknown",76,args,body)) throw new AssertionError();
        args[3]="user_de";
        if(confirmedRespawn("done",76,args,body)) throw new AssertionError();
    }
}"""
        with tempfile.TemporaryDirectory() as temp:
            java = Path(temp) / 'PostClear.java'
            java.write_text(code, encoding='utf-8')
            subprocess.run(['java', str(java)], check=True, capture_output=True)

    def test_external_policy_info_routing_and_phase_boundaries(self):
        source = (ROOT / 'dex/app/src/main/java/com/xayah/dex/ExternalRestorePolicy.java').read_text(encoding='utf-8')
        sink = 'DiagnosticLog.write("root_daemon_diagnostic.log", '
        self.assertEqual(source.count(sink), 6)
        # Phase-begin receipts must remain before the work, not buffered until success.
        for stage, work in (
            ('precheck', 'StructStat old=stat(target);'),
            ('vold', 'if(vold!=null) setup.invoke(vold,storage,app.uid);'),
            ('postcheck', 'StructStat s=Os.lstat(target.getPath());'),
            ('clear', 'if(!nativeClear) clear(target,s.st_dev);'),
        ):
            receipt = source.index(sink + '"EXTERNAL_PREPARE_PHASE_BEGIN stage=' + stage)
            following = source.index('\n', receipt)
            self.assertTrue(source[following:].lstrip().startswith(work), stage)
        self.assertIn(sink + '"EXTERNAL_PREPARE_PHASES native=', source)
        self.assertIn(sink + '"EXTERNAL_REPAIR_TIMING nativePreflight=', source)
        self.assertNotIn('System.err.println("EXTERNAL_', source)
        # Command replies and the exceptional path remain separate from diagnostics.
        self.assertIn('DaemonOutput.current().println(p.target.getPath()', source)
        self.assertIn('DaemonOutput.current().println("EXTERNAL_POLICY_PATH_TOO_LONG");', source)
        self.assertIn('throw new IllegalStateException("External restore policy failed",e);', source)

    def test_native_capture_and_result_remain_authoritative(self):
        native = (ROOT / 'rust/src/storage/file_rpc.rs').read_text(encoding='utf-8')
        self.assertIn('dup2(writer.as_raw_fd(), 1)', native)
        self.assertIn('dup2(writer.as_raw_fd(), 2)', native)
        self.assertIn('waitpid(pid, &mut status, 1)', native)
        log = (ROOT / 'dex/app/src/main/java/com/xayah/dex/DiagnosticLog.java').read_text(encoding='utf-8')
        self.assertIn('if (!parent.isDirectory()) return;', log)
        self.assertIn('OsConstants.O_NOFOLLOW', log)
        self.assertIn('if (st.st_size >= 1048576) return;', log)
        self.assertNotIn('System.out', log)


if __name__ == '__main__':
    unittest.main()
