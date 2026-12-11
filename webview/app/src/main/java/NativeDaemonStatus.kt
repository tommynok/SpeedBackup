package io.github.yawasau.speedbackup.webview

import org.json.JSONObject

/** Read the existing event stream; opening this page never starts a daemon. */
internal fun nativeDaemonStatusNodes(controls:NativeControls,catalog:NativeCatalog,health:JSONObject,monitorAvailable:Boolean,schedule:JSONObject?=null,refresh:()->Unit):List<JSONObject>{
    val nodes=mutableListOf<JSONObject>()
    fun t(src:String):String=catalog.text(src,NativeLanguage.get())
    nodes+=controls.node("daemon:note","text","列出本次作業的 daemon 與常駐服務；按需服務未啟動屬正常。核心服務驗證握手，其餘依程序存活判斷。延遲為健康監測器到 daemon 的最近一次成功握手往返時間（Unix socket），不含連線建立；不是 App 到 Rust 的 HTTP 直連延遲，亦非頁面更新耗時。").put("muted",true)
    if(monitorAvailable)nodes+=controls.button("daemon:refresh","重新檢查"){refresh()}
    else nodes+=controls.node("daemon:unavailable","text","此入口未提供狀態監測；請從完整主選單查看。").put("muted",true)
    val groups=listOf(
        Triple("rust","Rust daemon",listOf("cgfreezer","File broker","TTY relay","netwatch","Console service","Schedule listener")),
        Triple("dex","Dex daemon",listOf("RootDaemon","WebDAV daemon","Root watchdog","WebDAV watchdog","Wi-Fi watcher")),
        Triple("services","其他常駐服務",listOf("Health monitor","Network event reader","SMB publisher")))
    val data=health.optJSONObject("daemons")?:JSONObject()
    for((key,title,expected) in groups){
        val group=data.optJSONObject(key)?:JSONObject()
        val components=group.optJSONArray("components")
        val rows=linkedMapOf<String,JSONObject>()
        if(components!=null)for(i in 0 until components.length().coerceAtMost(64)){
            val row=components.optJSONObject(i)?:continue
            val name=row.optString("name").take(100)
            if(name.isNotBlank())rows[name]=row
        }
        val unknown=group.optString("reason")=="monitor_stopped"
        val children=(expected+rows.keys).distinct().map { name ->
            if(name=="Schedule listener" && schedule!=null && schedule.length()>0){
                val running=schedule.optBoolean("daemonRunning")
                val enabled=schedule.optBoolean("enabled")
                val time=schedule.optString("time","03:00").ifBlank{"03:00"}
                val label=if(running)"執行中" else "未啟動"
                val pillState=when{
                    running->"running"
                    enabled->"offline"
                    else->"idle"
                }
                val detail=when{
                    running && enabled->"排程備份常駐監聽 · 每天 $time"
                    running->"排程監聽程序正在退出"
                    enabled->"已啟用排程（每天 $time），但監聽程序未運行"
                    else->"按需服務 · 尚未啟用排程備份"
                }
                return@map controls.group("daemon:$key:$name","setting",listOf(controls.node("daemon:value:$key:$name","text",label).put("statusPill",pillState)),name)
                    .put("detail",detail).put("translateDetail",true).put("iconKey","schedule")
            }
            val row=rows[name]
            val state=if(unknown)"unknown" else row?.optString("status","unknown")?:"unknown"
            val reason=if(unknown)"monitor_stopped" else row?.optString("reason").orEmpty()
            val label=when(state){
                "ready"->if(row?.optString("verification")=="handshake")"正常回應" else "執行中"
                "idle"->"未啟動"
                "checking"->"檢查中"
                "offline"->when(reason){"timeout"->"無回應";"process_exited"->"已結束";else->"異常"}
                else->"無法確認"
            }
            val details=mutableListOf<String>()
            if(name=="RootDaemon")details+=t("整合 Hidden API、AppState、通知與程序觀察")
            if(state=="ready")row?.optInt("pid",0)?.takeIf{it>1}?.let{details+="PID $it"}
            if(monitorAvailable&&state=="ready"&&row?.optString("verification")=="handshake"){
                val ms=row.optDouble("handshakeRttMs",Double.NaN)
                if(ms.isFinite()&&ms>=0.0)details+=t("最近握手往返：${String.format(java.util.Locale.ROOT,"%.3f",ms)} ms")
            }
            when(reason){
                "monitor_stopped"->details+=t("狀態監測已中斷，無法確認程序目前是否存活")
                "handshake_failed"->details+=t("服務握手未通過")
                "timeout"->details+=t("等待服務回應逾時")
                "process_exited"->details+=t("原程序已結束或身分已變更")
            }
            if(state=="unknown"&&reason!="monitor_stopped")details+=t("尚無本次作業的監測資料")
            val pillState=if(state=="ready"&&row?.optString("verification")!="handshake")"running" else state
            controls.group("daemon:$key:$name","setting",listOf(controls.node("daemon:value:$key:$name","text",label).put("statusPill",pillState)),name)
                .put("detail",details.joinToString(" · ")).put("translateDetail",true).put("iconKey","daemon")
        }
        nodes+=controls.node("daemon:heading:$key","heading",title)
        nodes+=controls.group("daemon:group:$key","settings-section",children)
    }
    return nodes
}
