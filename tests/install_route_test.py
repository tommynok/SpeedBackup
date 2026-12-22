from pathlib import Path
import unittest


class InstallRouteTest(unittest.TestCase):
    def test_native_transaction_with_binder_verification(self):
        root = Path(__file__).resolve().parents[1]
        dex = root / "dex/app/src/main/java/com/xayah/dex"
        hidden = (dex / "HiddenApiUtil.java").read_text("utf8")
        caps = (root / "ci/capabilities.json").read_text("utf8")
        for obsolete in ("createSession(", "openSession(", "PackageInstaller.SessionParams",
                         "installSessionCreate", "installSessionCommit",
                         "hiddenapi.install_session.hybrid_write.v1",
                         "hiddenapi.install_session.batch", "hiddenapi.install_precheck_apks"):
            self.assertNotIn(obsolete, hidden)
            self.assertNotIn(obsolete, caps)
        verify = (dex / "InstallVerification.java").read_text("utf8")
        self.assertIn('"installVerification".equals(command)', verify)
        native = (root / "rust/src/android/pm_install.rs").read_text("utf8")
        for required in ("guard.ready()", "guard.begin(false)", "pm_session::run_request",
                         "guard.begin(true)", "guard.finish()", "result.cleanup |= guard.pending"):
            self.assertIn(required, native)
