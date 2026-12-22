"""Exercise the production prompt using an inert discovery transport."""
from pathlib import Path
import unittest

from kotlin_fixture import run_kotlin_fixture


class ReverifyTest(unittest.TestCase):
    def test_account_prompt(self):
        java = Path(__file__).resolve().parents[1] / "webview/app/src/main/java"
        prompt = (java / "NativeConnectionPrompt.kt").read_text("utf8")
        start = prompt[prompt.index("    fun start(){"):prompt.index("    fun back(")]
        menu = (java / "NativeMenuPage.kt").read_text("utf8")
        condition = next(line for line in menu.splitlines() if "fun needsDeviceVerification()" in line)
        run_kotlin_fixture("""
class NativeDiscovery(val session:Int,val type:String,val changed:()->Unit){
    var running=true; val failed=false; val message=""; var hasMatched=false
    var closed=false; var freshScan=false
    fun close(){ closed=true }
    fun start(fresh:Boolean){ freshScan=fresh }
}
class Prompt {
    var status="offline"; var reason="account_unverified"; var tracking=true
    val health get()=this
    fun optBoolean(key:String)=key=="trackingActive" && tracking
    fun optString(key:String)=when(key){"status"->status;"reason"->reason;else->""}
""" + condition + """
    var closed=false; var offered=false; var showing=false; val requested=false
    val session=1; var scan:NativeDiscovery?=null; var setupType:String?=null
    var completed=false; var scanError=""; var foundAny=false
    fun activeType()="test"
    fun canOffer()=true
    fun reverify()=needsDeviceVerification()
""" + start + """
}
fun main(){
    val p=Prompt()
    p.start()
    check(p.showing && p.offered && p.scan?.freshScan==true)
    p.showing=false
    p.start()
    check(!p.showing)
    for(s in listOf("ready","checking","local")){
        val q=Prompt();q.status=s;q.start();check(!q.showing)
    }
    val q=Prompt();q.tracking=false;q.start();check(!q.showing)
    val r=Prompt();r.reason="address_changed";r.start();check(!r.showing)
    val old=checkNotNull(r.scan)
    r.reason="account_unverified";r.start();check(r.showing)
    check(old.closed && r.scan!==old && r.scan?.freshScan==true)
}
""")
