package io.github.yawasau.speedbackup.webview

import android.content.Context
import org.json.JSONObject

// Values are the literal configuration bits consumed by the backup and restore scripts.
private val binarySettingDefaults = mapOf(
    "Backup_Mode" to "1",
    "blacklist_mode" to "0",
    "Background_apps_ignore" to "0",
    "remote_keep_local" to "0",
    "recovery_mode" to "0",
    "pc_auto_shutdown" to "0",
    "notification_enable" to "1",
    "backup_media" to "0",
    "backup_messages" to "1",
    "backup_calllogs" to "1",
    "Zstd_size_hint" to "1",
    "remote_stream" to "0",
    "remote_upload_per_app" to "0",
    "media_recovery" to "0",
    "restore_messages" to "0",
    "restore_calllogs" to "0",
    "restore_allow_low_target_sdk" to "0",
)

internal fun binarySettingValue(key:String, value:String):String? {
    val fallback = binarySettingDefaults[key] ?: return null
    return when(value.lowercase()) {
        "" -> fallback
        "1", "true" -> "1"
        "0", "false" -> "0"
        else -> null
    }
}

internal class NativeSettingsForm(context:Context,private val catalog:NativeCatalog) {
    private val choices=context.assets.open("settings-options.json").bufferedReader().use{JSONObject(it.readText())}
    private val internalFields=setOf("Shell_LANG","remote_tracking_preference","remote_smb_identity","remote_webdav_identity")
    private val remoteFields=setOf("Output_path","remote_type","backup_location","remote_address_mode")
    private val remoteOnlyWhenEnabled=setOf("backup_location","remote_address_mode","remote_stream","remote_keep_local")
    private val fieldOrder=mapOf(
        // 1. 儲存與遠端連線
        "Output_path" to 5,
        "remote_type" to 10,
        "backup_location" to 11,
        "remote_address_mode" to 12,
        "webdav_url" to 20,
        "webdav_remote_user" to 21,
        "webdav_remote_pass" to 22,
        "smb_url" to 30,
        "smb_remote_user" to 31,
        "smb_remote_pass" to 32,
        "remote_stream" to 40,
        "remote_keep_local" to 41,
        "remote_upload_per_app" to 42,
        // 2. 備份範圍
        "Backup_Mode" to 100,
        "backup_media" to 101,
        "Custom_path" to 102,
        "backup_messages" to 103,
        "backup_calllogs" to 104,
        "Background_apps_ignore" to 105,
        "blacklist_mode" to 106,
        "blacklist" to 107,
        "whitelist" to 108,
        "system" to 109,
        // 3. 恢復設定
        "recovery_mode" to 200,
        "media_recovery" to 201,
        "restore_messages" to 202,
        "restore_calllogs" to 203,
        "restore_allow_low_target_sdk" to 204,
        // 4. 通知、螢幕與執行
        "display_control_mode" to 300,
        "notification_enable" to 301,
        "low_battery_mode" to 302,
        "user" to 303,
        // 5. 進階設定
        "Compression_method" to 400,
        "Zstd_level" to 401,
        "Zstd_threads" to 402,
        "Zstd_small_max_bytes" to 403,
        "Zstd_small_threads" to 404,
        "Zstd_size_hint" to 405,
        "Backup_suffix" to 406,
        "local_parallel_apps" to 410,
        "pc_auto_shutdown" to 412,
        "list_location" to 420,
        "mount_point" to 421,
        "rgb_a" to 430,
        "rgb_b" to 431,
        "rgb_c" to 432,
    )
    private val sectionOrder=mapOf(
        "儲存與遠端連線" to 10,
        "備份範圍" to 20,
        "恢復設定" to 30,
        "通知、螢幕與執行" to 40,
        "壓縮與封裝" to 50,
        "執行設定" to 60,
        "路徑與清單" to 70,
        "一般設定" to 80,
        "執行日誌配色（ANSI）" to 90,
    )
    private val executionFields=setOf("pc_auto_shutdown","local_parallel_apps")
    private val screenFields=setOf("notification_enable","display_control_mode","low_battery_mode","user")
    private val paletteFields=setOf("rgb_a","rgb_b","rgb_c")
    private val advancedFields=setOf(
        "Compression_method","Zstd_level","Zstd_threads","Zstd_small_max_bytes","Zstd_small_threads","Zstd_size_hint",
        "Backup_suffix","list_location","mount_point","restore_allow_low_target_sdk",
        "local_parallel_apps","remote_upload_per_app","pc_auto_shutdown",
        "rgb_a","rgb_b","rgb_c"
    )
    private val paths=setOf("Custom_path","Output_path","list_location")
    private val lists=setOf("blacklist","whitelist","system")
    private val ranges=mapOf("Zstd_level" to Triple(1,22,6),"Zstd_threads" to Triple(0,256,0),"Zstd_small_threads" to Triple(0,256,1))
    // null = pending, empty = unavailable (retain the editable fallback).
    var users:List<String>?=null
    var connectionSetup=false
    var authSetup=false
    private var searchQuery=""
    private var advancedExpanded=false
    private var davPreset="custom"
    private var davMessage=""
    private fun searchKey(text: String): String = catalog.text(text, "zh-Hans").lowercase(java.util.Locale.ROOT)
    private val davPresets=listOf("custom" to "一般 WebDAV", "nextcloud" to "Nextcloud", "owncloud" to "ownCloud", "synology" to "Synology NAS", "wd" to "WD My Cloud", "koofr" to "Koofr", "seafile" to "Seafile", "hidrive" to "HiDrive")
    private fun applyDavPreset(fields:List<JSONObject>,field:JSONObject) {
        val existing=field.optString("value").trim()
        val user=fields.firstOrNull{it.optString("key")=="webdav_remote_user"}?.optString("value").orEmpty()
        val encodedUser=java.net.URLEncoder.encode(user,"UTF-8").replace("+","%20")
        val url=runCatching{java.net.URI(existing)}.getOrNull()
        if(davPreset !in setOf("koofr","hidrive")&&(url?.host.isNullOrEmpty()||url?.scheme !in setOf("http","https")||url?.userInfo!=null)) {
            davMessage="請先在 WebDAV 網址填入伺服器位址（包含 https:// 與自訂連接埠）。";return
        }
        if(davPreset in setOf("nextcloud","owncloud")&&user.isEmpty()) {davMessage="請先填寫 WebDAV 帳號；若伺服器的使用者 ID 與登入帳號不同，套用後請依伺服器提供的 WebDAV 位址修正。";return}
        val origin=if(url?.host!=null)java.net.URI(url.scheme,null,url.host,url.port,null,null,null).toASCIIString() else ""
        val path=url?.rawPath.orEmpty().trimEnd('/')
        val installPath=path.substringBefore("/remote.php/").substringBefore("/seafdav")
        val value=when(davPreset){
            "nextcloud","owncloud"->"$origin$installPath/remote.php/dav/files/$encodedUser"
            "koofr"->"https://app.koofr.net/dav/Koofr"
            "hidrive"->"https://webdav.hidrive.strato.com"
            "seafile"->"$origin$installPath/seafdav"
            else->existing
        }
        field.put("value",value)
        davMessage="已套用範本，可測試連線。Synology／WD 的連接埠與共用資料夾請以 NAS 設定為準。"
    }
    fun rows(mode:String,fields:List<JSONObject>,c:NativeControls,change:()->Unit,browse:(JSONObject)->Unit,editList:(JSONObject)->Unit,discover:()->Unit,lanAvailable:Boolean,networkMessage:String,remoteChanged:(Boolean)->Unit):List<JSONObject> {
        val groups=linkedMapOf<String,MutableList<JSONObject>>()
        val advancedGroups=linkedMapOf<String,MutableList<JSONObject>>()
        val protocol=fields.firstOrNull{it.optString("key")=="remote_type"}?.optString("value").orEmpty()
        val compact=connectionSetup&&protocol in setOf("smb","webdav")
        val showSearch=!connectionSetup&&fields.size>10
        val rawQuery=if(showSearch)searchQuery.trim().lowercase(java.util.Locale.ROOT) else ""
        val query=if(rawQuery.isEmpty()) "" else searchKey(rawQuery)
        val allowed=if(!compact) emptySet() else if(authSetup)setOf("${protocol}_remote_user","${protocol}_remote_pass")else setOf("${protocol}_url","${protocol}_remote_user","${protocol}_remote_pass")
        val visible=(if(compact)fields.filter{it.optString("key") in allowed}else fields)
            .sortedBy{fieldOrder[it.optString("key")]?:1000}
        for(f in visible){
            val key=f.getString("key");if(key in internalFields)continue;val preference=if(key=="remote_address_mode")fields.firstOrNull{it.optString("key")=="remote_tracking_preference"} else null
            val value=(preference?:f).getString("value");val label=catalog.label(key)
            if(!compact&&query.isEmpty()){
                if(key.startsWith("smb_")&&protocol!="smb")continue
                if(key.startsWith("webdav_")&&protocol!="webdav")continue
                if(key in remoteOnlyWhenEnabled&&protocol.isEmpty())continue
            }
            val category=when{
                key.startsWith("smb_") || key.startsWith("webdav_") || key in remoteFields || key.startsWith("remote_")->"儲存與遠端連線"
                key in screenFields->"通知、螢幕與執行"
                key in executionFields->"執行設定"
                key in paletteFields->"執行日誌配色（ANSI）"
                key.startsWith("Zstd_") || key.startsWith("Compression_method") || key.startsWith("Backup_suffix")->"壓縮與封裝"
                key.startsWith("restore_") || key.startsWith("recovery_mode") || key.startsWith("media_recovery")->"恢復設定"
                key=="list_location"||key=="mount_point"->"路徑與清單"
                key=="Custom_path"||key in lists||key.startsWith("Backup_")||key.startsWith("backup_")||key.startsWith("Background_apps")||key.contains("blacklist_mode")->"備份範圍"
                else->"一般設定"
            }
            if(query.isNotEmpty()){
                val source=listOf(label,category,catalog.help(key))
                val lang=NativeLanguage.get()
                val searchable=if(lang=="en"||lang=="ru") source+key+source.map{catalog.text(it,lang)} else source+key
                if(searchable.none{it.lowercase(java.util.Locale.ROOT).contains(rawQuery)||searchKey(it).contains(query)})continue
            }
            val targetGroups=if(!compact&&query.isEmpty()&&key in advancedFields)advancedGroups else groups
            val rows=targetGroups.getOrPut(category){mutableListOf()}
            val id="settings:$mode:$key"
            val set:(String)->Unit={next->
                if(key in setOf("smb_url","webdav_url")) {
                    fun origin(text:String)=runCatching{java.net.URI(text).let{u->"${u.scheme}://${u.rawAuthority}"}}.getOrNull()
                    if(origin(value)!=origin(next))fields.firstOrNull{it.optString("key")=="remote_${key.substringBefore('_')}_identity"}?.put("value","")
                }
                // The existing protocol selector still means local when cleared.
                // An explicit protocol choice resumes its legacy inferred mode.
                if(key=="remote_type"&&next!=value)fields.firstOrNull{it.optString("key")=="backup_location"}?.put("value","")
                if(key=="remote_type"&&next!=value || key in setOf("smb_url","webdav_url")&&key=="${protocol}_url"&&next!=value){
                    fun current(name:String)=fields.firstOrNull{it.optString("key")==name}?.optString("value").orEmpty()
                    val tracked=key=="remote_type" && next in setOf("webdav","smb") &&
                        current("remote_tracking_preference")=="auto" && current("remote_${next}_identity").isNotBlank()
                    fields.firstOrNull{it.optString("key")=="remote_address_mode"}?.put("value",if(tracked)"auto" else "manual")
                }
                if(preference!=null&&next=="manual")f.put("value","manual")
                (preference?:f).put("value",next);change()
                if(next!=value&&key in remoteFields)remoteChanged(key=="remote_type")
            }
            val options=if(key=="backup_location")listOf("" to "依備份方式設定","local" to "本地備份","remote" to "遠端備份") else if(key=="user"&&users?.isNotEmpty()!=false)listOf("" to "留空（啟動時選擇）")+users.orEmpty().map{it to "使用者 $it"}
                else choices.optJSONArray(key)?.let{a->(0 until a.length()).map{a.getJSONArray(it).let{v->v.getString(0) to v.getString(1)}}}?.filter{!connectionSetup||key!="remote_type"||it.first.isNotEmpty()}
            val range=ranges[key]
            val bit=binarySettingValue(key,value)
            val child=when{
                bit!=null->c.group("$id:switch","toggle",listOf(c.node(id,"toggle",label){kind,_,_->
                    if(kind=="click")set(if(bit=="1")"0" else "1")
                }.put("checked",bit=="1")))
                key=="remote_address_mode"->c.group("$id:switch","toggle",listOf(c.node(id,"toggle",label){kind,_,_->if(kind=="click"&&(lanAvailable||value=="auto"))set(if(value=="auto")"manual" else "auto")}.put("checked",value=="auto").put("disabled",!lanAvailable&&value!="auto")))
                key in paths->c.button("$id:browse",if(key=="Custom_path")"瀏覽／多選資料夾" else "瀏覽選擇"){browse(f)}.put("standard",true).put("navigation",true)
                key in lists->c.button("$id:rows","選取應用"){editList(f)}.put("standard",true).put("navigation",true)
                options!=null->c.select(id,label,value,options,set).put("standard",true)
                range!=null->{
                    val number=value.toIntOrNull();val representable=number!=null&&number in range.first..range.second&&number.toString()==value
                    val slider=c.node(id,"range",label){kind,text,_->
                        val n=text.toIntOrNull();if(kind=="value"&&n!=null&&n in range.first..range.second&&n.toString()==text)set(text)
                    }.put("min",range.first).put("max",range.second).put("value",(if(representable)number else range.third).toString())
                        .put("preserved",if(representable)"" else value.ifEmpty{"留空（沿用原設定）"}).put("zeroLabel",if(key.contains("threads"))"自動使用可用核心" else "")
                    slider
                }
                else->c.input(id,label,value,{next->if(key !in paletteFields || next.toIntOrNull() in 0..255)set(next)}).put("terminalPalette",key in paletteFields).put("inGroup",true).put("standard",true).put("multi",key=="mount_point"||value.contains('\n')).put("password",key.endsWith("_pass"))
            }
            when(key) {
                "smb_remote_user","webdav_remote_user" -> child.put("credentialType","username")
                "smb_remote_pass","webdav_remote_pass" -> child.put("credentialType","password")
            }
            rows.add(c.group("$id:row","setting",listOf(child),label).put("iconKey",key).put("detail",(if(compact)if(key.endsWith("_url"))if(protocol=="smb")"填入伺服器地址與共用資料夾路徑。" else "確認伺服器地址與 WebDAV 路徑。" else "" else catalog.help(key)) + if(preference!=null&&value=="auto"&&protocol in setOf("smb","webdav")&&f.optString("value")!="auto"){
                if(fields.any{it.optString("key")=="${protocol}_url"&&it.optString("value").isNotBlank()})"\n目前使用固定地址。重新搜尋並驗證設備識別後即可追蹤。" else "\n尚未連線，請搜尋並驗證設備。"
            }else "").put("translateDetail",true).put("literalDetailSuffix",if(key in paths&&value.isNotEmpty())"\n$value" else "").put("first",true).put("last",true))
            if(key=="remote_type") rows.add(c.group("$id:discovery","setting",listOf(c.button("$id:discover","自動發現電腦／NAS",!lanAvailable,action=discover).put("standard",true).put("navigation",true)),"區域網路服務").put("iconKey","discovery").put("detail",if(lanAvailable)"搜尋 WebDAV／SMB 服務並選擇地址；也可繼續手動填寫下方欄位。" else networkMessage).put("translateDetail",true))
            if(key=="webdav_remote_pass"&&!compact) {
                val urlField=fields.firstOrNull{it.optString("key")=="webdav_url"}
                if(urlField!=null){
                    val preset=c.select("settings:$mode:webdav_url:preset","WebDAV／NAS 範本",davPreset,davPresets){davPreset=it;davMessage="";change()}.put("standard",true)
                    val apply=c.button("settings:$mode:webdav_url:apply","套用所選範本"){applyDavPreset(fields,urlField);change()}.put("standard",true).put("materialPrimary",true)
                    rows.add(c.group("settings:$mode:webdav_url:preset-row","setting",listOf(preset,apply),"WebDAV／NAS 範本").put("iconKey","preset").put("detail",davMessage.ifEmpty{"先填入伺服器位址與帳號，再套用範本；不會修改密碼。Nextcloud／ownCloud／Koofr 建議使用專用應用程式密碼。"}).put("translateDetail",true))
                }
            }
        }
        val out=mutableListOf<JSONObject>()
        if(showSearch){
            out+=c.input("settings:$mode:search","搜尋設定",searchQuery,{searchQuery=it;change()}).put("inGroup",true).put("search",true).put("placeholder","搜尋設定名稱或說明…")
            val quickTerms=listOf("遠端","壓縮","路徑","恢復")
            val quickChildren=mutableListOf<JSONObject>()
            for(term in quickTerms){
                val displayTerm=catalog.text(term,NativeLanguage.get())
                val active=query.isNotEmpty()&&query==searchKey(displayTerm)
                quickChildren+=c.button("settings:$mode:quick:$term",term){
                    searchQuery=if(active)"" else displayTerm
                    change()
                }.put("selected",active)
            }
            if(query.isNotEmpty()){
                quickChildren+=c.button("settings:$mode:quick:clear","✕ 清除"){searchQuery="";change()}
                val matchCount=groups.values.sumOf{it.size}
                quickChildren+=c.node("settings:$mode:quick:count","text","找到 $matchCount 項")
            }
            out+=c.group("settings:$mode:quick","quick-chips",quickChildren)
        }
        if(groups.isEmpty()&&query.isNotEmpty()){
            out+=c.group("settings:$mode:empty","card",listOf(
                c.node("settings:$mode:empty:text","text","找不到符合「$searchQuery」的設定項目。"),
                c.button("settings:$mode:empty:clear","清除搜尋"){searchQuery="";change()}.put("primary",true)
            ))
            return out
        }
        fun appendSections(target:Map<String,MutableList<JSONObject>>,suffix:String) {
            out+=target.entries.sortedBy{sectionOrder[it.key]?:1000}.flatMap{(category,rows)->
                rows.forEachIndexed{i,row->row.put("first",i==0).put("last",i==rows.lastIndex)}
                val section = "settings:$mode:section:$category$suffix"
                val group = c.group(section,"settings-section",rows)
                if (connectionSetup) listOf(group)
                else listOf(c.node("$section:heading","heading",category).put("settingCategory",true), group)
            }
        }
        appendSections(groups,"")
        if(advancedGroups.isNotEmpty()){
            val advCount=advancedGroups.values.sumOf{it.size}
            val toggleBtn=c.button("settings:$mode:advanced:toggle",if(advancedExpanded)"收合" else "展開"){
                advancedExpanded=!advancedExpanded
                change()
            }.put("standard",true).put("navigation",true)
            val advRow=c.group("settings:$mode:advanced:row","setting",listOf(toggleBtn),"進階設定")
                .put("iconKey","tools")
                .put("detail",if(advancedExpanded)"已展開（點擊收合）" else "已收合 · 共 $advCount 項設定")
                .put("translateDetail",true)
                .put("first",true).put("last",true)
            out+=c.group("settings:$mode:advanced:card","settings-section",listOf(advRow))
            if(advancedExpanded) appendSections(advancedGroups,":adv")
        }
        return out
    }
}
