package io.github.yawasau.speedbackup.webview

import android.content.Context
import org.json.JSONObject

/** Static data only; callers load this once on the model worker. */
internal class NativeCatalog(context:Context) {
    companion object {
        @Volatile private var cached:NativeCatalog?=null
        fun get(context:Context):NativeCatalog=cached?:synchronized(this){cached?:NativeCatalog(context.applicationContext).also{cached=it}}
    }
    private val language=com.xayah.dex.CCHelper()
    private val russian by lazy { NativeRussianTranslator(context) }
    private fun hasCjk(value:String):Boolean=value.any{it in '\u3400'..'\u9fff'||it in '\uf900'..'\ufaff'}
    // Compatibility for backend-supplied labels. Local controls use stable IDs.
    private fun metadataAliases(labels:Map<String,String>):Map<String,String> = buildMap {
        for((label,key) in labels) {
            put(label,key);put(language.s2t(label),key);put(language.t2s(label),key)
        }
    }
    private val settingKeys by lazy { metadataAliases(nativeSettingIconLabels) }
    private val homeKeys by lazy { metadataAliases(nativeHomeIconLabels) }
    private val groupKeys by lazy { metadataAliases(mapOf("備份" to "backup","備份相關功能" to "backup","恢復" to "restore","恢復相關功能" to "restore")) }
    fun settingIconKey(label:String):String=settingKeys[label].orEmpty()
    fun homeIconKey(label:String):String=homeKeys[label]?:"unknown"
    fun groupOrder(label:String):Int=when(groupKeys[label]){"backup"->0;"restore"->1;else->2}
    private val translations=object:LinkedHashMap<String,String>(128,0.75f,true){
        override fun removeEldestEntry(eldest:MutableMap.MutableEntry<String,String>?):Boolean=size>512
    }
    fun text(value:String,locale:String):String {
        if(locale!="ru" && !hasCjk(value))return value
        val prefix=when(locale){"ru"->"R:";"zh-Hans"->"S:";else->"T:"}
        val key=prefix+value
        if(value.length<=2048)synchronized(translations){translations[key]?.let{return it}}
        val converted=when(locale){
            "ru"->russian.translate(value,language)
            "zh-Hans"->language.t2s(value)
            else->language.s2t(value)
        }
        if(value.length<=2048)synchronized(translations){translations[key]=converted}
        return converted
    }
    fun localize(model:JSONObject,locale:String){
        val isRu=locale=="ru"
        fun convert(value:String)=text(value,locale)
        fun convertLog(value:String):String {
            if(!hasCjk(value))return value
            val key="RL:"+value
            if(value.length<=2048)synchronized(translations){translations[key]?.let{return it}}
            val converted=russian.translate(value,language,true)
            if(value.length<=2048)synchronized(translations){translations[key]=converted}
            return converted
        }
        fun visit(value:Any?){when(value){
            is org.json.JSONArray->for(i in 0 until value.length())visit(value.opt(i))
            is JSONObject->{
                val kind=value.optString("kind")
                val literal=kind in setOf("app","log","license","contributor")&&!value.optBoolean("translateLabel")
                if(isRu && kind=="log") {
                    val lbl=value.opt("label")
                    if(lbl is String)value.put("label",convertLog(lbl))
                    val spans=value.optJSONArray("spans")
                    if(spans!=null)for(i in 0 until spans.length()){
                        val span=spans.optJSONObject(i)?:continue
                        val txt=span.opt("text")
                        if(txt is String)span.put("text",convertLog(txt))
                    }
                    return
                }
                if(isRu && value.has("from") && value.has("level") && value.opt("text") is String) {
                    value.put("text",convertLog(value.getString("text")))
                    return
                }
                for(key in value.keys().asSequence().toList()){
                    if(key=="picker")continue // File names and paths are exact user data.
                    val child=value.opt(key)
                    if(child is String && key=="badge" && kind=="app")value.put(key,convert(child))
                    else if(child is String && key=="value" && value.optBoolean("translateValue")) value.put(key,convert(child))
                    else if(child is String&&key=="detail"&&value.optBoolean("translateDetail"))value.put(key,if(child.startsWith("目前自訂值："))convert("目前自訂值：")+child.substringAfter("目前自訂值：") else convert(child))
                    else if(child is String&&key in setOf("label","title","subtitle","hint","cancel","caption","description","status","placeholder","zeroLabel","unset","outcomeTitle","outcomeDetail","jobTitle","stepText","etaText","grade","error","cleanupWarning","blockedHint","monitorStatus","notice","preserved","selectionHint")&&!((literal||value.optBoolean("literalLabel"))&&key=="label")&&!(key=="description"&&value.optBoolean("literalDescription")))value.put(key,if(child.startsWith("目前自訂值："))convert("目前自訂值：")+child.substringAfter("目前自訂值：") else convert(child))
                    else visit(child)
                }
                if(value.has("literalDetailSuffix")){value.put("detail",value.optString("detail")+value.optString("literalDetailSuffix"));value.remove("literalDetailSuffix")}
            }
        }}
        visit(model)
    }
    val communityUrl by lazy { context.assets.open("community.json").bufferedReader().use{JSONObject(it.readText()).getString("url")} }
    private val settings by lazy { context.assets.open("settings-labels.json").bufferedReader().use{JSONObject(it.readText())} }
    fun label(key:String)=text(if(key=="backup_location")"備份位置" else settings.getJSONObject("labels").optString(key,key),NativeLanguage.get())
    fun help(key:String)=text(when(key){
        "backup_location"->"切換本地或遠端備份；保留已設定的遠端協定、地址與帳密。"
        "setDisplayPowerMode"->"備份或恢復開始後啟用亮屏偽裝。"
        "Background_apps_ignore"->"選擇略過執行中的應用，或繼續處理這些應用。"
        else->settings.getJSONObject("help").optString(key,"沿用原設定值；留空不會自動套入其他值。")
    },NativeLanguage.get())
}
