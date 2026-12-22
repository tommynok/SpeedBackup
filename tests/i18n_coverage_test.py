"""Static localization regressions. No APK or Android SDK required."""
import importlib.util
import json
import re
from pathlib import Path
import unittest

if __package__:
    from .kotlin_fixture import run_kotlin_fixture
else:
    from kotlin_fixture import run_kotlin_fixture

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("sync_i18n", ROOT / "ci/sync_i18n.py")
sync = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(sync)


class LanguageCoverage(unittest.TestCase):
    def test_guard_anomalies(self):
        doc = (ROOT / "webview/app/src/main/java/NativeDocument.kt").read_text(encoding="utf8")
        body = doc[doc.index("private val logNormalSkipRegex"):doc.index("@Immutable data class NativeLogRow")]
        body += "fun main() {\n"
        for locale in ("zh-TW", "zh-CN", "en"):
            strings = sync.load_locale(locale)
            for source in ("網路阻斷啟動失敗，已復原", "網路阻斷啟動失敗，保留復原記錄",
                           " 資料清理或靜止/凍結確認失敗，已停止此應用剩餘資料恢復", "凍結守衛不可用，尚未確認資料靜止"):
                value = json.dumps("app.example · " + strings[source], ensure_ascii=False)
                level = 1 if source.startswith("凍結守衛") else 2
                body += f"check(classifyLogAnomaly({value}) == {level}) {{ {value} }}\n"
        body += 'check(classifyLogAnomaly("失敗=0") == 0)\n}'
        run_kotlin_fixture(body)

    def test_console_progress_and_fresh_install(self):
        base = ROOT / "webview/app/src/main/java"
        doc = (base / "NativeDocument.kt").read_text(encoding="utf8")
        guide = (base / "NativeOnboarding.kt").read_text(encoding="utf8")
        fixture = doc[doc.index("private const val logDividerPrefix"):doc.index("// Measure with the actual renderer")]
        fixture += doc[doc.index("private val progressSuffix"):doc.index("@Composable private fun NativeWorkerProgress")].split("@Composable")[0]
        fixture += guide[guide.index("internal object NativeOnboarding"):guide.index("@Composable")].replace(
            "android.content.pm.PackageManager.NameNotFoundException", "NoPackage")
        fixture += """
class NoPackage: Exception()
class Prefs {
    val all = mutableMapOf<String,Boolean>()
    fun contains(k:String)=all.containsKey(k)
    fun getBoolean(k:String,d:Boolean)=all[k] ?: d
    fun edit()=this
    fun putBoolean(k:String,v:Boolean):Prefs { all[k]=v; return this }
    fun apply() {}
}
class Context {
    companion object { const val MODE_PRIVATE=0 }
    val applicationContext=this
    val packageName="test"
    val packageManager=this
    val firstInstallTime=100L
    var lastUpdateTime=100L
    fun getPackageInfo(name:String,flags:Int)=this
    val stores=mutableMapOf<String,Prefs>()
    fun getSharedPreferences(name:String,mode:Int)=stores.getOrPut(name){Prefs()}
}
fun main() {
    for (label in listOf("AlreadyElapsed:6s","Elapsed: 1d 15h 51m 6s","已經用時:6秒","已经用时: 不到 1 秒","Elapsed: < 1s")) {
        check(logDividerRules("______ $label ______")?.ranges?.size==2)
    }
    check(logDividerRules("___ file 6s ___")==null)
    check(progressLabelText("封裝約 1.3%",true)=="封裝")
    check(progressLabelText("解压约99%",true)=="解压")
    check(progressLabelText("解壓約 50%",false)=="解壓約 50%")
    for (state in listOf("native_viewport_v1","apk-release-feed")) {
        val c=Context()
        c.getSharedPreferences(state,0).putBoolean("startup",true)
        check(NativeOnboarding.shouldShow(c))
        NativeOnboarding.markShown(c)
        c.lastUpdateTime++
        check(NativeOnboarding.shouldShow(c))
        NativeOnboarding.markDone(c)
        NativeOnboarding.markShown(c)
        check(!NativeOnboarding.shouldShow(c))
        val old=Context()
        old.lastUpdateTime++
        old.getSharedPreferences(state,0).putBoolean("old",true)
        check(!NativeOnboarding.shouldShow(old))
    }
}
"""
        run_kotlin_fixture(fixture)

    def test_file_and_call_log_labels(self):
        cn = sync.load_locale("zh-CN")
        self.assertEqual(cn["通話記錄"], "通话记录")
        self.assertEqual(cn["資料夾"], "文件夹")
        for text in cn.values():
            self.assertNotRegex(text, "联系历史|封存盘|暂存盘|文档夹")
        self.assertFalse(any("if(davPreset" in k for k in cn))

    def test_simplified_aliases_do_not_override_or_guess(self):
        en = {"甲": "A", "乙": "B", "丙": "C", "丁": "D"}
        cn = {"甲": "一", "乙": "一", "丙": "丁", "丁": "二"}
        self.assertEqual(sync.english_aliases(en, cn), {**en, "二": "D"})
        actual = sync.english_aliases(sync.load_locale("en"), sync.load_locale("zh-CN"))
        for cause in ("程序已结束", "程序已結束", "握手逾時", "握手失敗", "狀態監測已中斷",
                      "目前使用固定地址。重新搜尋並驗證設備識別後即可追蹤。"):
            self.assertNotRegex(actual[cause], r"[一-鿿]")

    def test_remote_health_reasons_have_english_text(self):
        menu = (ROOT / "webview/app/src/main/java/NativeMenuPage.kt").read_text("utf8")
        reasons = menu.split('val reason=when(health.optString("reason"))', 1)[1].split('val label=when(state)', 1)[0]
        labels = re.findall(r'->"([^"]+)"', reasons)
        self.assertGreaterEqual(len(labels), 23)
        english = sync.load_locale("en")
        for label in labels:
            self.assertNotRegex(english[label], r"[一-鿿]")

    def test_language_handoff_preserves_supervisor(self):
        rust = (ROOT / "rust/src/runtime/controller.rs").read_text("utf8")
        block = rust.split("fn settings(&mut self, initial: bool)", 1)[1].split("*self = next;", 1)[0]
        self.assertIn('if !initial && self.get("USER_ID") != user {', block)
        self.assertEqual(block.count("self.retire()?"), 1)
        self.assertIn("super::applist_web::set_dex_locale(", block)
        self.assertLess(block.index("self.retire()?"), block.index('self.get("APP_LABEL_LOCALE")'))
        self.assertIn("if self.root().is_err()", block)
        self.assertRegex(block, r"self\.retire\(\)\?;\s+if let Err\(error\) = next\.root\(\) \{")


    def test_network_card_uses_original_metrics(self):
        src = ROOT / "webview/app/src/main/java"
        catalog = (src / "NativeCatalog.kt").read_text("utf8")
        menu = (src / "NativeMainMenu.kt").read_text("utf8")
        for key in ("sourceLabel", "sourceCaption"):
            self.assertIn('row.put("' + key + '"', catalog)
            self.assertIn('optString("' + key + '"', menu)
        self.assertIn('l.equals("Frequency",ignoreCase=true)', menu)
        self.assertNotIn('cap.contains("非常好")', menu)

    def test_inventory_uses_captured_locale(self):
        src = ROOT / "dex/app/src/main/java/com/xayah/dex"
        inventory = (src / "AppInventoryUtil.java").read_text("utf8")
        self.assertIn("Locale locale = AppLocale.label()", inventory)
        self.assertIn("getPackageManager(ctx, locale)", inventory)
        self.assertIn("PackageManagerUtil.label(pm, app)", inventory)
        self.assertIn("PackageManagerUtil.label(pm, ai)", inventory)
        self.assertNotIn('System.getenv("APP_LABEL_LOCALE")', inventory)

    def test_settings_and_diagnostic_choices(self):
        assets = ROOT / "webview/app/src/main/assets"
        options = json.loads((assets / "settings-options.json").read_text("utf8"))
        english = json.loads((ROOT / "i18n/en.json").read_text("utf8"))
        labels = [label for rows in options.values() for _, label in rows]
        for label in labels + ["搜尋 WebDAV", "速度測試"]:
            if re.search(r"[一-鿿]", label):
                with self.subTest(label=label):
                    self.assertIn(label, english)
                    if label not in {"繁體中文", "简体中文"}:
                        self.assertNotRegex(english[label], r"[一-鿿]")

    def test_production_after_test_module(self):
        text = sync.rust_production("""
        #[cfg(test)]
        mod sample {
            fn nested() { tr("測試用"); let brace = "}"; }
        }
        #[test]
        fn other() { tr("測試二"); }
        fn live() { tr("正式訊息"); }
        """)
        self.assertNotIn("測試", text)
        self.assertIn("正式訊息", text)

    def test_url_and_comment(self):
        text = sync.strip_comments('"https://example.org"; t("每天"); // t("註解")')
        self.assertIn("https://example.org", text)
        self.assertIn("每天", text)
        self.assertNotIn("註解", text)

    def test_direct_literals_and_android_placeholders(self):
        required = sync.scan_required_source_strings()
        for key in ("每天", "監聽已停止", "確定刪除空資料夾", "排程備份",
                    "已找回原 %1$s 裝置，IP 已從 %2$s 更新為 %3$s"):
            self.assertIn(key, required)
        self.assertFalse(sync.check_placeholders("%1$s %2$s", "%1$s %1$s"))
        self.assertTrue(sync.check_placeholders("%1$s %2$s", "%2$s %1$s"))

    def test_replay_english(self):
        en = sync.load_locale("en")
        for key in ("作業已略過", "本輪排程未執行。", "排程備份", "估算中", "即時封裝", "監聽已停止"):
            self.assertFalse(sync.HAN.search(en[key]), key)

    def test_json_integrity_precedes_generic_archive_subtitle(self):
        menu = (ROOT / "webview/app/src/main/java/NativeMainMenu.kt").read_text(encoding="utf-8")
        rules = menu.split("fun resolveSubtitle(", 1)[1].split("fun rowSubtitle(", 1)[0]
        self.assertLess(rules.index('contains("JSON",true)'), rules.index('contains("Integrity",true)'))

    def test_auto_survives_queue_until_settings_commit(self):
        settings = (ROOT / "rust/src/ui/web_settings.rs").read_text(encoding="utf-8")
        self.assertIn('"auto" => ""', settings)
        web = (ROOT / "rust/src/ui/applist_web.rs").read_text(encoding="utf-8")
        self.assertIn('if language == "auto" { default_ui_language()', web)
        self.assertIn('web_settings::language(&state.original, value)', web)

    def test_native_english_interpolation(self):
        en = sync.load_locale("en")
        tw = sync.load_locale("zh-TW")
        cn = sync.load_locale("zh-CN")
        cases = """{0} 已連線|{0} connected
{0} 尚未啟動|{0} not running
{0}：掃描中|{0}: Scanning
{0}：驗證連線中|{0}: Verifying connection
發現 {0} 服務|Discover {0} services
{0} 連線設定|{0} Connection Settings
{0} 帳號與密碼|{0} Account & Password
此設定不包含 {0} 地址欄位，請返回手動設定。|This configuration does not include a {0} address field. Go back to configure manually.
搜尋結束，共 {0} 個地址。選擇後仍需儲存設定；不會自動登入或開始備份。|Scan finished: {0} address(es) found. Save settings after selecting; it will not sign in or start backup automatically.
共 {0} 項設定|{0} settings
找到 {0} 項|{0} found
找不到符合「{0}」的設定項目。|No settings matching "{0}".
沒有符合「{0}」的項目|No items matching "{0}"
已選 {0}|Selected {0}
未選 {0}|Unselected {0}
已選 {0} 項|{0} selected
{0} 項已改|{0} modified
{0} 項已修改|{0} modified
完整 {0} 個|Full {0}
僅 APK {0} 個|APK only {0}
第 {0} 項|Item {0}
刪除第 {0} 項|Delete item {0}
儲存失敗：{0}。編輯內容已保留，請確認檔案狀態後重試。|Save failed: {0}. Your edits are preserved; check file status and retry.
{0} 項原生|{0} native
{0} 項備援|{0} fallback
{0} 項不支援|{0} unsupported
{0} 個|{0}
共 {0} 份|Total {0}
正常 {0} 份|OK {0}
警告 {0} 份|Warn {0}
損壞 {0} 份|Corrupt {0}
已改名 {0} 個|Renamed {0}
略過 {0} 個|Skipped {0}
失敗 {0} 個|Failed {0}
已確認 {0} 個|Confirmed {0}
待確認 {0} 個|Pending {0}
備份總大小 {0}|Total backup size {0}
正在執行{0}…|Running {0}...
工作未完成（返回碼 {0}）|Job did not finish (exit code {0})
清單過長，另有 {0} 筆未顯示|List truncated; {0} more hidden
請在「{0}」允許 SpeedBackup 使用 Root。返回後會自動重新檢查。|Grant Root access to SpeedBackup in "{0}". Returning will re-check automatically.
後端啟動失敗 ({0})|Backend startup failed ({0})
清單過長，另有 {0} 項未顯示。|List truncated; {0} more hidden""".splitlines()
        checks = {
            "共 10 份 · 正常 8 份 · 警告 2 份 · 損壞 0 份": "Total 10 · OK 8 · Warn 2 · Corrupt 0",
            "沒有符合「a/{0}」的項目": 'No items matching "a/{0}"',
            "WebDAV 已連線": "WebDAV connected",
            "SELinux 嚴格": "SELinux Enforcing",
            "SELinux 寬容": "SELinux Permissive",
            "應用資料視圖已驗證": "App data view verified",
            "SELinux 嚴格 · User 0 · 應用資料視圖已驗證": "SELinux Enforcing · User 0 · App data view verified",
            "外置 · USB-1234": "External · USB-1234",
            "本地 · 2 份備份": "Local · 2 backups",
            "排程備份常駐監聽": "Scheduled backup listener",
            "排程備份常駐監聽 · 每天 03:15": "Scheduled backup listener · Daily 03:15",
            "顯示 Live Updates": "Show Live Updates",
            "AppState 共用 UID，已略過：com.test": "Skipped AppState for a shared UID: com.test",
            "備份與已安裝 App 的簽章不符，未還原 AppState：com.test": "The backup and installed app signatures do not match. AppState was not restored for com.test.",
            "SMB：驗證連線中": "SMB: Verifying connection",
        }
        console = (ROOT / "webview/app/src/main/java/NativeConsolePage.kt").read_text("utf-8")
        self.assertIn('正在執行${tr(name)}…', console)
        home = (ROOT / "webview/app/src/main/java/NativeHomeInfo.kt").read_text("utf-8")
        self.assertIn('NativeLanguage.text(context,"SELinux $it")', home)
        checks[f"正在執行{en['JSON 結構檢查']}…"] = "Running JSON Structure Check..."
        for case in cases:
            key, expected = case.split("|")
            self.assertEqual(en[key], expected)
            self.assertIn(key, tw)
            self.assertIn("{0}", cn[key])
            for value in ("0", "10", "123"):
                checks[key.format(value)] = expected.format(value)

        # Exercise actual priority and capture boundaries, including competing templates.
        src = (ROOT / "webview/app/src/main/java/NativeCatalog.kt").read_text("utf-8")
        matcher = src[src.index("    private val slot ="):src.index("    fun text(value:")]
        def literal(s):
            return json.dumps(s, ensure_ascii=False).replace("$", r"\$")
        entries = [f"{literal(k)} to {literal(v)}" for k, v in en.items()
                   if "{0}" in k or k in checks]
        fields = [f"{literal(k)} to {literal(cn[k])}" for k in en if "{0}" in k and
                  k.startswith(("找不到符合「", "沒有符合「", "此設定不包含 ", "清單過長，另有 "))]
        fixture = ("class Catalog(val enTable: Map<String,String>) {\n"
                   " val language = this\n fun t2s(key:String):String = error(key)\n"
                   " val zhCnOverrides = mapOf(" + ",".join(fields) + ")\n"
                   " fun field(s:String,l:String) = localizedField(s,l)\n" + matcher +
                   "\n fun render(s:String) = translateEnglishLine(s)\n}\n"
                   "fun main() {\n val catalog = Catalog(mapOf(\n" + ",\n".join(entries) + "))\n"
                   ' fun verify(s:String, expected:String) {\n'
                   '   val actual = catalog.render(s)\n'
                   '   check(actual == expected) { "$s => $actual, expected $expected" }\n }\n')
        for line, expected in checks.items():
            self.assertFalse(sync.HAN.search(expected), line)
            fixture += f" verify({literal(line)}, {literal(expected)})\n"
        for case in cases:
            key = case.split("|")[0]
            if not key.startswith(("找不到符合「", "沒有符合「", "此設定不包含 ", "清單過長，另有 ")):
                continue
            # The runtime also emits a different suffix for the legacy count.
            if key.endswith("項未顯示。"):
                continue
            value = "地址欄 · 項目/{0}"
            for locale, table in (("zh-Hant", tw), ("zh-Hans", cn), ("en", en)):
                line = literal(key.format(value))
                expected = literal(table[key].format(value))
                fixture += f' check(catalog.field({line}, "{locale}") == {expected})\n'
        run_kotlin_fixture(fixture + "}\n")

    def test_dynamic_display_templates(self):
        en = sync.load_locale("en")
        for key, args, expected in [
            ("已選 {0} 項", (3,), "3 selected"),
            ("備份第{0}/{1}個應用 剩下{2}個", (1, 3, 2), "Backing up app 1/3, 2 left"),
            ("完成{0}%{1}{2}", (45, "", ""), "45% complete"),
            ("執行：{0}", ("a/{0}",), "Run: a/{0}"),
        ]:
            self.assertEqual(en[key].format(*args), expected)
        for key, value in en.items():
            if "{0}" in key:
                self.assertTrue(sync.check_placeholders(key, value), key)
                self.assertFalse(sync.HAN.search(value), key)

    def test_template_generator_rejects_unreachable_or_mismatched_slots(self):
        for src, dst in [("run {0}", "Run {0}"), ("執行 {0}", "Run {1}"),
                         ("執行 {0}", "Run"), ("執行 {0}", "{0} {0}")]:
            with self.assertRaises(ValueError):
                sync.render_rust_table({src: dst}, {}, [])

    def test_home_system_and_android_have_distinct_dashboard_keys(self):
        base = ROOT / "webview/app/src/main/java"
        menu = (base / "NativeMenuPage.kt").read_text(encoding="utf-8")
        home = (base / "NativeHomeInfo.kt").read_text(encoding="utf-8")
        self.assertIn('if(id=="os") "system" else id', menu)
        self.assertNotIn('if(id=="os")"android"', menu)
        self.assertIn('val systemRow=byKey["system"]', home)
        self.assertIn('val androidRow=byKey["android"]', home)

    def test_listener_states_and_streaming_storage(self):
        en = sync.load_locale("en")
        self.assertNotEqual(en["監聽未啟動"], en["監聽已停止"])
        self.assertNotIn("no local space", en["從遠端串流恢復(不佔本機)"].lower())
        self.assertIn("permissions", en["存取權限不足；請確認本機 Root 授權或遠端帳號對目標目錄的讀寫權限。"].lower())
