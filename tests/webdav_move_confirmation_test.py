"""Compile the production ambiguous-MOVE decision against a fake stat transport."""
from pathlib import Path
import unittest

if __package__:
    from .kotlin_fixture import run_kotlin_fixture
else:
    from kotlin_fixture import run_kotlin_fixture


ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / 'dex/app/src/main/kotlin/com/xayah/dex/WebDavUtil.kt'


class MoveConfirmationTest(unittest.TestCase):
    def test_actual_decision(self):
        code = SOURCE.read_text(encoding='utf-8')
        start = code.index('    private fun mutationVerifiedAfterAmbiguous(')
        decision = code[start:code.index('    private fun move(', start)]
        fixture = '''
data class DavEntry(val length:Long, val etag:String, val isDirectory:Boolean=false)
var src:Pair<Int,DavEntry?>=404 to null
var dst:Pair<Int,DavEntry?>=200 to null
private fun isTransientWebDavCode(code:Int) = code in listOf(0, 503)
private fun infoLog(line:String) {}
private fun statDav(user:String, pass:String, url:String) = if(url=="part") src else dst
'''.replace('?>=', '?> = ') + decision + '''
fun main() {
    val known=DavEntry(4096, "\\\"staged-object\\\"")
    fun recovered(before:DavEntry=known) = mutationVerifiedAfterAmbiguous("", "", before, "part", "final", "MOVE", 503, null)
    dst=200 to known
    check(recovered())
    for (unknown in listOf(0, 401, 403, 500, 503)) { src=unknown to null; check(!recovered()) }
    src=200 to known; check(!recovered())
    src=404 to null
    for (validator in listOf("", "W/\\\"weak\\\"", "unquoted")) {
        val weak=DavEntry(4096,validator); dst=200 to weak; check(!recovered(weak))
    }
    dst=200 to known.copy(etag="\\\"old-object\\\""); check(!recovered())
    dst=200 to known.copy(length=4095); check(!recovered())
    dst=200 to known.copy(length=-1); check(!recovered(known.copy(length=-1)))
    dst=404 to null; check(!recovered())
}
'''
        run_kotlin_fixture(fixture)


if __name__ == '__main__':
    unittest.main()
