"""Validate the native menu protocol allowlist."""
from pathlib import Path
import re
import unittest


class WebMenuModeTest(unittest.TestCase):
    def test_only_supported_modes_reach_menu_setup(self):
        src = Path(__file__).resolve().parents[1] / "rust/src/ui/menu_session.rs"
        body = src.read_text(encoding="utf8")
        gate = body[body.index("if !matches!", body.index("fn manifest(")):]
        self.assertEqual(set(re.findall(r'"([a-z0-9-]+)"', gate.split("||", 1)[0])),
                         {"0", "1", "page", "local-sets", "multi", "input", "confirm"})
        self.assertLess(gate.index("invalid menu options"), gate.index("CHOICE"))

    def test_live_remote_buttons_never_queue_a_click(self):
        try:
            from .kotlin_fixture import run_kotlin_fixture
        except ImportError:
            from kotlin_fixture import run_kotlin_fixture
        root = Path(__file__).resolve().parents[1] / "webview/app/src/main/java"
        page = (root / "NativeMenuPage.kt").read_text(encoding="utf8")
        session = (root / "NativeSession.kt").read_text(encoding="utf8")
        controls = (root / "NativeModels.kt").read_text(encoding="utf8")
        for old in ("PendingBackupTap", "cancelBackupTap", "consumeBackupTap", "mayWait", "checkingRemote"):
            self.assertNotIn(old, page + session)
        self.assertIn('g.label,groupBlocked(g)', page)
        self.assertIn('if(!groupBlocked(g))', page)
        self.assertIn('groupBlocked(current)', page)
        self.assertIn('item.getString("label"),blocked(item)', page)
        self.assertIn('hidden(action) || blocked(action)', page)
        self.assertIn('hidden(it)||blocked(it)', page)
        policy = page[page.index("    private fun localMode()"):page.index("    private var locationChoice")]
        buttons = controls[controls.index("internal class NativeControls"):controls.index("    fun input(")]
        run_kotlin_fixture("""
class JSONObject {
    val data = mutableMapOf<String,Any>()
    fun put(k:String,v:Any) = apply { data[k]=v }
    fun optBoolean(k:String) = data[k] == true
    fun optString(k:String) = data[k] as? String ?: ""
}
fun obj(vararg pairs:Pair<String,Any>) = JSONObject().apply { data.putAll(pairs) }
class NativeMenuOptionGroup(val items:List<JSONObject>)
""" + buttons + """
}
class Menu {
    val session = this
    var finished = false
    val menu = obj("healthEnabled" to true)
    val health = JSONObject()
    fun localRestoreParent() = false
""" + policy + """
    fun verify() {
        val ui = NativeControls()
        val backup = obj("remote" to "backup")
        val upload = obj("remote" to "only")
        val local = obj("remote" to "local")
        val setup = obj("remote" to "setup")
        val group = NativeMenuOptionGroup(listOf(backup,upload))
        var clicks = 0
        for (protocol in listOf("smb","webdav")) {
            health.put("protocol",protocol)
            for (status in listOf("checking","offline","","checking")) {
                health.put("status",status)
                check(groupBlocked(group) && blocked(backup) && blocked(upload))
                check(!blocked(setup) && hidden(local))
                ui.begin()
                val id = ui.button("backup","Backup",blocked(backup)){clicks++}.optString("id")
                ui.action(id,"click","",0)
                health.put("status","ready")
                ui.begin()
                ui.button("backup","Backup",blocked(backup)){clicks++}
                check(clicks == 0 && !groupBlocked(group))
            }
        }
        ui.action(ui.id("backup"),"click","",0)
        check(clicks == 1)
        health.put("protocol","local").put("status","offline")
        check(!blocked(backup) && !blocked(local) && !groupBlocked(group) && hidden(upload))
        health.put("protocol","smb")
        menu.put("healthLocal",true)
        check(!blocked(backup) && !blocked(local))
    }
}
fun main() = Menu().verify()
""")
