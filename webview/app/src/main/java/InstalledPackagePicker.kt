package io.github.yawasau.speedbackup.webview

import org.json.JSONArray
import org.json.JSONObject

private val entryToken = Regex("\\S+")
private fun activeTokens(line: String) = entryToken.findAll(line).takeWhile { it.value.first() !in "#＃!！" }

internal class InstalledPackagePicker(
    private val user: Int,
    private val listKey: String,
    private val original: List<String>
) {
    private val originalPackages = original.flatMap { line -> activeTokens(line).map { it.value }.toList() }.toSet()
    private val selected = originalPackages.toMutableSet()
    private var query = ""
    private var page = 0
    var entries: List<Pair<String,String>>? = null
    var failed = false

    fun load(api: NativeApi): List<Pair<String,String>> {
        val rows = JSONArray(api.post("installed-packages", "$user\tpicker"))
        val items = (0 until rows.length()).mapNotNull { index ->
            val row = rows.getJSONObject(index)
            val pkg = row.getString("package")
            val system = row.getBoolean("system")
            val include = when (listKey) {
                "system" -> system
                "whitelist", "blacklist" -> pkg in originalPackages ||
                    (!system && row.optBoolean("preload") == (listKey == "whitelist"))
                else -> true
            }
            if (include) pkg to row.getString("label") else null
        }
        return items.sortedWith(compareBy(String.CASE_INSENSITIVE_ORDER) { item: Pair<String,String> -> item.second }.thenBy { it.first })
    }

    fun apply(): List<String> {
        val removed = originalPackages - selected
        val added = selected - originalPackages
        if (added.isEmpty() && removed.isEmpty()) return original
        val rows = original.mapNotNull { line ->
            val matches = activeTokens(line).filter { it.value in removed }.toList()
            if (matches.isEmpty()) line else {
                val text = StringBuilder(line)
                matches.asReversed().forEach { text.delete(it.range.first,it.range.last+1) }
                text.toString().takeUnless { it.isBlank() }
            }
        }.toMutableList()
        if (rows == listOf("") && added.isNotEmpty()) rows.clear()
        rows.addAll(added.sorted())
        return rows
    }

    fun screen(c: NativeControls, title: String, emit: () -> Unit, cancel: () -> Unit, confirm: () -> Unit, manual: () -> Unit, retry: () -> Unit): JSONObject {
        val rows = mutableListOf(c.input("pkgpick:search","搜尋名稱或包名",query,{query=it;page=0;emit()}).put("search",true).put("inGroup",true))
        val manualBtn = c.button("pkgpick:manual","手動編輯包名與註釋",action=manual).put("standard",true).put("navigation",true)
        rows += c.group("pkgpick:manual:card","settings-section",listOf(
            c.group("pkgpick:manual:row","setting",listOf(manualBtn),"手動編輯包名與註釋").put("iconKey","Backup_suffix").put("first",true).put("last",true)
        ))
        val all = entries
        if (failed) rows += c.button("pkgpick:retry","無法讀取應用清單，重試",action=retry)
        else if (all == null) rows += c.node("pkgpick:load","text","正在讀取已安裝應用…")
        else {
            val found = all.filter { (pkg,name) -> name.contains(query.trim(),true) || pkg.contains(query.trim(),true) }
            val last = ((found.size-1).coerceAtLeast(0))/50
            page = page.coerceIn(0,last)
            if (found.isEmpty()) {
                val emptyMsg = if (query.isBlank() && listKey == "whitelist")
                    "目前沒有偵測到可卸載的預裝應用；如需手動加入請點上方「手動編輯包名與註釋」。"
                else "沒有符合的應用"
                rows += c.group("pkgpick:empty","card",listOf(c.node("pkgpick:none","text",emptyMsg)))
            } else {
                val pageItems = found.drop(page*50).take(50)
                val appRows = pageItems.mapIndexed { idx, (pkg,name) ->
                    val toggle=c.node("pkgpick:$pkg","toggle",name){kind,_,_->if(kind=="click"){if(!selected.add(pkg))selected.remove(pkg);emit()}}.put("checked",pkg in selected)
                    c.group("pkgpick:row:$pkg","setting",listOf(c.group("pkgpick:switch:$pkg","toggle",listOf(toggle))),name)
                        .put("detail",pkg)
                        .put("iconKey","package:$user:$pkg")
                        .put("first",idx==0)
                        .put("last",idx==pageItems.lastIndex)
                }
                rows += c.group("pkgpick:list","settings-section",appRows)
            }
            if (last > 0) rows += c.group("pkgpick:pages","row",listOf(
                c.button("pkgpick:prev","上一頁",page==0){page--;emit()},
                c.node("pkgpick:count","text","${page+1} / ${last+1}").put("centerLabel",true),
                c.button("pkgpick:next","下一頁",page==last){page++;emit()}))
        }
        return c.screen("editor:pkgpick",title,rows,listOf(c.button("pkgpick:cancel","取消",action=cancel),
            c.button("pkgpick:confirm","套用選取",all==null,confirm).put("materialPrimary",true)))
    }
}
