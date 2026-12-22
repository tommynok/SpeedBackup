"""Run the guardian's production artwork reducer without an Android window."""
from pathlib import Path
import unittest
import subprocess
import tempfile

from kotlin_fixture import run_kotlin_fixture


class PillIconTests(unittest.TestCase):
    def test_delta_scope(self):
        src = (Path(__file__).resolve().parents[1] /
               'webview/app/src/main/java/TaskOverlayService.kt').read_text('utf8')
        reducer = src[src.index('internal class PillArtwork'):src.index('// Runs in :guardian')]
        run_kotlin_fixture("""
class Bitmap(val width:Int=96,val height:Int=96)
class Frame(val fields:MutableMap<String,Any>){
    fun optString(k:String)=fields[k] as? String ?: ""
    fun optInt(k:String,d:Int)=fields[k] as? Int ?: d
    fun optLong(k:String,d:Long)=fields[k] as? Long ?: d
    fun has(k:String)=k in fields
}
""" + reducer.replace("org.json.JSONObject", "Frame") + """
fun main(){
    val a=PillArtwork()
    val tile=Bitmap()
    val d=Frame(mutableMapOf("kind" to "app","pkg" to "a.b","iconUser" to 0,"iconRevision" to 2L))
    a.update(d,tile)
    repeat(200){a.update(d,null);check(a.bitmap===tile)}
    d.fields["iconUser"]=10
    a.update(d,null);check(a.bitmap==null)
    a.update(d,Bitmap(512,512));check(a.bitmap==null)
    a.update(d,tile)
    d.fields["pkg"]="a.c"
    a.update(d,null);check(a.bitmap==null)
    d.fields["kind"]="restore_app"
    d.fields["icon"]="raw"
    a.update(d,tile);d.fields.remove("icon")
    a.update(d,null);check(a.bitmap===tile && a.icon=="raw")
    d.fields["iconRevision"]=3L
    a.update(d,null);check(a.revision==3L && a.bitmap==null && a.icon=="")
    a.update(d,tile);d.fields["kind"]="tail"
    a.update(d,null);check(a.bitmap==null)
}
""")

    def test_retry_schedule(self):
        root = Path(__file__).resolve().parents[1]
        retry = root / 'shared/notifications/io/github/yawasau/speedbackup/notifications/IconRetry.java'
        with tempfile.TemporaryDirectory() as tmp:
            probe = Path(tmp) / 'RetryProbe.java'
            probe.write_text("""
import io.github.yawasau.speedbackup.notifications.IconRetry;
class RetryProbe {
    public static void main(String[] args) {
        IconRetry retry = new IconRetry();
        for (long t : new long[] {0, 1000, 3000, 7000, 11000}) {
            if (retry.begin(t-1) || !retry.begin(t) || retry.begin(t)) throw new AssertionError(t);
        }
        retry.success();
        if (!retry.resolved() || retry.begin(60000)) throw new AssertionError();
        retry.reset();
        if (retry.resolved() || !retry.begin(11001) || !retry.begin(12001)) throw new AssertionError();
    }
}
""", encoding="utf8")
            subprocess.run(["javac", "-encoding", "UTF-8", "-d", tmp, retry, probe], check=True)
            subprocess.run(["java", "-cp", tmp, "RetryProbe"], check=True)

    def test_no_unused_glass_override(self):
        root = Path(__file__).resolve().parents[1]
        self.assertNotIn("top.yukonga.miuix.kmp.blur", (root / "webview/AndroidManifest.xml").read_text("utf8"))
        for path in ("webview/app/build.gradle.kts", "third_party/licenses/resolved.json"):
            self.assertNotRegex((root / path).read_text("utf8"), r"miuix-(glass|blur)")
