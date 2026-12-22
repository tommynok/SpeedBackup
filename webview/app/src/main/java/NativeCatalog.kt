package io.github.yawasau.speedbackup.webview

import android.content.Context
import org.json.JSONObject

/** Static data only; callers load this once on the model worker. */
internal class NativeCatalog(context:Context) {
    companion object {
        @Volatile private var cached:NativeCatalog?=null
        fun get(context:Context):NativeCatalog=cached?:synchronized(this){cached?:NativeCatalog(context.applicationContext).also{cached=it}}
    }
    private val literalKinds=setOf("app","log","license","contributor")
    private val translatedKeys=setOf("label","title","subtitle","hint","cancel","caption","description","status","placeholder","zeroLabel","unset","outcomeTitle","outcomeDetail","jobTitle","stepText","etaText","grade","error","cleanupWarning","blockedHint","monitorStatus")
    private val appContext=context.applicationContext
    private val language=com.xayah.dex.CCHelper()
    private fun loadI18nMap(path:String):Map<String,String> = runCatching {
        val obj=JSONObject(appContext.assets.open(path).bufferedReader().use{it.readText()})
        buildMap(obj.length()) { for(k in obj.keys()) put(k, obj.optString(k)) }
    }.getOrDefault(emptyMap())
    private val enTable by lazy { loadI18nMap("i18n/en.json") }
    private val ruTable by lazy { loadI18nMap("i18n/ru.json") }
    private val zhCnOverrides by lazy { loadI18nMap("i18n/zh-CN.json") }
    // Compatibility for backend-supplied labels. Local controls use stable IDs.
    private fun metadataAliases(labels:Map<String,String>):Map<String,String> = buildMap {
        for((label,key) in labels) {
            put(label,key);put(language.s2t(label),key);put(language.t2s(label),key)
            enTable[label]?.let { put(it, key) }
            ruTable[label]?.let { put(it, key) }
        }
    }
    private val settingKeys by lazy { metadataAliases(nativeSettingIconLabels) }
    private val homeKeys by lazy { metadataAliases(nativeHomeIconLabels) }
    private val groupKeys by lazy { metadataAliases(mapOf("備份" to "backup","備份相關功能" to "backup","Backup" to "backup","恢復" to "restore","恢復相關功能" to "restore","Restore" to "restore")) }
    fun settingIconKey(label:String):String=settingKeys[label].orEmpty()
    fun homeIconKey(label:String):String=homeKeys[label]?:"unknown"
    fun groupOrder(label:String):Int=when(groupKeys[label]){"backup"->0;"restore"->1;else->2}
    private val translations=object:LinkedHashMap<String,String>(256,0.75f,true){
        override fun removeEldestEntry(eldest:MutableMap.MutableEntry<String,String>?):Boolean=size>1024
    }
    // Match literal separators once; captured values are never interpreted as
    // format strings. Exact labels bypass this path, as do app names and logs.
    private val slot = Regex("""\{([0-9]+)\}""")
    private fun buildFormats(table:Map<String,String>) =
        table.entries.filter { "{0}" in it.key }
            .sortedByDescending { it.key.length }
            .map { slot.split(it.key) to it.value }
            .groupBy { it.first.first().firstOrNull() }
    private val enFormats by lazy { buildFormats(enTable) }
    private val ruFormats by lazy { buildFormats(ruTable) }
    private fun formatted(line:String, formats:Map<Char?,List<Pair<List<String>,String>>>, segmented:Boolean=false):String? {
        if(line.isEmpty() || line.length>4096)return null
        fun match(list:List<Pair<List<String>,String>>?):String? {
            for((parts,output) in list.orEmpty()){
                if(segmented && parts.none { " · " in it })continue
                if(!line.startsWith(parts.first()) || !line.endsWith(parts.last()))continue
                var pos=parts.first().length
                val args=ArrayList<String>(parts.size-1)
                for(i in 1..parts.lastIndex){
                    val end=if(i==parts.lastIndex)line.length-parts[i].length else line.indexOf(parts[i],pos)
                    if(end<pos)break
                    args.add(line.substring(pos,end))
                    pos=end+parts[i].length
                }
                if(args.size==parts.size-1)return slot.replace(output){m->args.getOrNull(m.groupValues[1].toIntOrNull()?:-1)?:m.value}
            }
            return null
        }
        return match(formats[line.first()]) ?: match(formats[null])
    }
    private fun translateTableLine(line:String, table:Map<String,String>, formats:Map<Char?,List<Pair<List<String>,String>>>):String {
        table[line]?.let { return it }
        if(line.all{it.code<128})return line
        if(" · " in line) {
            // A storage label can contain a literal separator before a user-supplied name.
            // Only match templates that own the separator, not arbitrary catch-all slots.
            return formatted(line, formats, segmented=true) ?: translateTableSegments(line, table, formats)
        }
        formatted(line, formats)?.let{return it}
        // Common "<label>：<value>" / "<label>: <value>" pattern
        for(sep in listOf("：", ": ")) {
            val idx=line.indexOf(sep)
            if(idx>0) {
                val head=line.substring(0, idx)
                val tail=line.substring(idx + sep.length)
                val trHead=table[head] ?: table[head + sep]
                if(trHead!=null) {
                    val trTail=if(tail.all{it.code<128}) tail else (table[tail] ?: formatted(tail, formats) ?: translateTableSegments(tail, table, formats))
                    return if(trHead.endsWith(":") || trHead.endsWith(": ")) "$trHead $trTail".replace(":  ", ": ") else "$trHead: $trTail"
                }
            }
        }
        return translateTableSegments(line, table, formats)
    }
    private fun translateTableSegments(line:String, table:Map<String,String>, formats:Map<Char?,List<Pair<List<String>,String>>>):String {
        if(!line.contains(" · ")) return table[line] ?: line
        return line.split(" · ").joinToString(" · ") { part ->
            translateTableLine(part, table, formats)
        }
    }
    // These UI strings are already Traditional Chinese. Phrase conversion
    // across the slot can reinterpret 項目 or 地址欄 and alter the user's query.
    private fun localizedField(value:String, locale:String):String? {
        val key = when {
            value.startsWith("找不到符合「") -> "找不到符合「{0}」的設定項目。"
            value.startsWith("沒有符合「") -> "沒有符合「{0}」的項目"
            value.startsWith("此設定不包含 ") -> "此設定不包含 {0} 地址欄位，請返回手動設定。"
            value.startsWith("清單過長，另有 ") -> "清單過長，另有 {0} 筆未顯示"
            else -> return null
        }
        val suffix = key.substringAfter("{0}")
        val start = key.indexOf("{0}")
        val end = value.length - suffix.length
        if (end < start || !value.endsWith(suffix)) return null
        val template = when (locale) {
            "en" -> enTable[key] ?: return null
            "ru" -> ruTable[key] ?: return null
            "zh-Hans" -> zhCnOverrides[key] ?: language.t2s(key)
            else -> return value
        }
        return template.replace("{0}", value.substring(start, end))
    }
    fun text(value:String,locale:String):String {
        if(value.all{it.code<128})return value
        val prefix=when(locale){"en"->"E:";"ru"->"R:";"zh-Hans"->"S:";else->"T:"}
        val key=prefix+value
        if(value.length<=2048)synchronized(translations){translations[key]?.let{return it}}
        val converted=localizedField(value,locale) ?: when(locale) {
            "en" -> enTable[value] ?: if('\n' in value) value.split('\n').joinToString("\n"){translateTableLine(it, enTable, enFormats)} else translateTableLine(value, enTable, enFormats)
            "ru" -> ruTable[value] ?: if('\n' in value) value.split('\n').joinToString("\n"){translateTableLine(it, ruTable, ruFormats)} else translateTableLine(value, ruTable, ruFormats)
            "zh-Hans" -> zhCnOverrides[value] ?: language.t2s(value)
            else -> language.s2t(value)
        }
        if(value.length<=2048)synchronized(translations){translations[key]=converted}
        return converted
    }
    fun localize(model:JSONObject,locale:String){
        fun convert(value:String)=text(value,locale)
        fun visit(value:Any?){when(value){
            is org.json.JSONArray->for(i in 0 until value.length())visit(value.opt(i))
            is JSONObject->{
                // Keep machine inputs independent of translated display strings.
                if(value.optBoolean("consoleFixed")){
                    value.put("sourceJob",value.optString("jobTitle"))
                    value.put("sourceStep",value.optString("stepText"))
                    value.put("sourcePhase",value.optJSONArray("rows")?.optJSONObject(1)?.optString("label").orEmpty())
                }
                value.optJSONArray("choices")?.let { choices ->
                    for(i in 0 until choices.length()){
                        val row=choices.optJSONObject(i)?:continue
                        if(row.has("label")&&row.has("id"))row.put("sourceLabel",row.optString("label"))
                    }
                }
                if(value.has("actionGroup"))value.optJSONObject("actionGroup")?.let{it.put("sourceGroup",it.optString("label"))}
                val literal=value.optString("kind") in literalKinds&&!value.optBoolean("translateLabel")
                for(key in value.keys()){
                    if(key=="picker"){
                        // Never walk entries: filenames and paths are literal.
                        value.optJSONObject(key)?.let{picker->
                            if(picker.has("title"))picker.put("title",convert(picker.optString("title")))
                        }
                        continue
                    }
                    val child=value.opt(key)
                    if(child is String && key=="badge" && value.optString("kind")=="app")value.put(key,convert(child))
                    else if(child is String && key=="value" && value.optBoolean("translateValue")) value.put(key,convert(child))
                    else if(child is String&&key=="detail"&&value.optBoolean("translateDetail"))value.put(key,if(child.startsWith("目前自訂值："))convert("目前自訂值：")+child.substringAfter("目前自訂值：") else convert(child))
                    else if(child is String&&key in translatedKeys&&!((literal||value.optBoolean("literalLabel"))&&key=="label")&&!(key=="description"&&value.optBoolean("literalDescription")))value.put(key,if(child.startsWith("目前自訂值："))convert("目前自訂值：")+child.substringAfter("目前自訂值：") else convert(child))
                    else visit(child)
                }
                if(value.has("literalDetailSuffix")){value.put("detail",value.optString("detail")+value.optString("literalDetailSuffix"));value.remove("literalDetailSuffix")}
            }
        }}
        // Preserve network semantics before translating the presentation copy.
        model.optJSONObject("menu")?.optJSONObject("connection")?.optJSONArray("rows")?.let { rows ->
            for (i in 0 until rows.length()) {
                val row=rows.optJSONObject(i)?:continue
                row.put("sourceLabel",row.optString("label"))
                row.put("sourceCaption",row.optString("caption"))
            }
        }
        visit(model)
    }
    val communityUrl by lazy { context.assets.open("community.json").bufferedReader().use{JSONObject(it.readText()).getString("url")} }
    private val settings by lazy { context.assets.open("settings-labels.json").bufferedReader().use{JSONObject(it.readText())} }
    fun label(key:String)=if(key=="backup_location")"備份位置" else settings.getJSONObject("labels").optString(key,key)
    fun help(key:String)=when(key){
        "backup_location"->"切換本地或遠端備份；保留已設定的遠端協定、地址與帳密。"
        "Background_apps_ignore"->"選擇略過執行中的應用，或繼續處理這些應用。"
        else->settings.getJSONObject("help").optString(key,"沿用原設定值；留空不會自動套入其他值。")
    }
}
