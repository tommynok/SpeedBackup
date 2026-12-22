package io.github.yawasau.speedbackup.webview

import android.os.Build
import android.system.Os
import org.json.JSONObject
import java.io.File

/**
 * Read-only event-driven capability inspector for Settings -> About -> 事件驅動狀態.
 * Prefers Rust's live syscall probe (`health.eventDrivers`) when present, and falls back
 * to safe read-only kernel/framework inspection so the page never starts any daemon.
 */
internal fun nativeEventDriverStatusNodes(
    controls: NativeControls,
    health: JSONObject,
    monitorAvailable: Boolean,
    refresh: () -> Unit
): List<JSONObject> {
    val nodes = mutableListOf<JSONObject>()
    val probed = health.optJSONObject("eventDrivers")
    val kernelRelease = probed?.optString("kernelRelease").orEmpty().ifBlank {
        runCatching { Os.uname().release }.getOrDefault("unknown")
    }
    data class DriverRow(
        val id: String,
        val name: String,
        val detail: String,
        val statusText: String,
        val pillState: String, // "ready" (green), "warning" (amber fallback), "offline" (red)
        val iconKey: String,
        val isNative: Boolean,
        val unprobed: Boolean = false
    )

    fun fromProbe(
        key: String,
        name: String,
        iconKey: String,
        defaultNative: Boolean,
        nativeText: String,
        nativeDetail: String,
        fallbackText: String,
        fallbackDetail: String,
        unsupportedDetail: String = "此裝置不支援此內核機制"
    ): DriverRow {
        val obj = probed?.optJSONObject(key)
        if (obj != null) {
            val st = obj.optString("status", "unsupported")
            val pill = when (st) {
                "supported", "native", "ready" -> "ready"
                "fallback", "warning" -> "warning"
                else -> "offline"
            }
            val label = obj.optString("label").ifBlank {
                when (pill) {
                    "ready" -> nativeText
                    "warning" -> fallbackText
                    else -> "不支援"
                }
            }
            val detail = obj.optString("detail").ifBlank {
                when (pill) {
                    "ready" -> nativeDetail
                    "warning" -> fallbackDetail
                    else -> unsupportedDetail
                }
            }
            return DriverRow(key, name, detail, label, pill, iconKey, pill == "ready")
        }
        return if (defaultNative) {
            DriverRow(key, name, nativeDetail, nativeText, "ready", iconKey, true)
        } else {
            DriverRow(key, name, fallbackDetail, fallbackText, "warning", iconKey, false)
        }
    }

    // Older snapshots predate perf support and still describe waitpid polling.
    fun exitProbe(key: String, title: String): DriverRow {
        val status = probed?.optJSONObject(key)?.optString("status")
        if (status != "supported" && status != "fallback") {
            return DriverRow(key, title, "尚未取得此項探測結果", "未探測", "warning", "daemon", false, unprobed = true)
        }
        if (key == "pidfd" && status == "fallback" && probed?.optJSONObject("perfEvent") == null) {
            return DriverRow(key, title, "pidfd_open 不可用 · 依程序關係選擇退出監聽方式", "備援方案", "warning", "daemon", false)
        }
        return fromProbe(key, title, "daemon", false, "原生支援", "尚未取得此項探測結果",
            "備援方案", "尚未取得此項探測結果")
    }

    val cgroupV2 = runCatching { File("/sys/fs/cgroup/cgroup.controllers").exists() }.getOrDefault(false)
    val kernelRows = listOf(
        exitProbe("pidfd", "pidfd_open（行程結束事件）"),
        exitProbe("perfEvent", "perf_event_open（退出提示）"),
        fromProbe(
            key = "inotify",
            name = "inotify（檔案／目錄變更）",
            iconKey = "logs",
            defaultNative = true,
            nativeText = "原生支援",
            nativeDetail = "inotify_init1 可用 · 即時監聽設定、索引與狀態檔",
            fallbackText = "備援方案",
            fallbackDetail = "降級為狀態快照比對"
        ),
        fromProbe(
            key = "eventfd",
            name = "eventfd（執行緒即時喚醒）",
            iconKey = "schedule",
            defaultNative = true,
            nativeText = "原生支援",
            nativeDetail = "取消訊號、排程與工作協調零延遲喚醒",
            fallbackText = "備援方案",
            fallbackDetail = "降級為管線／條件等待"
        ),
        fromProbe(
            key = "epoll",
            name = "epoll / poll（多工 I/O 迴圈）",
            iconKey = "tools",
            defaultNative = true,
            nativeText = "原生支援",
            nativeDetail = "單執行緒高效監聽多條 Socket 與事件描述符",
            fallbackText = "備援方案",
            fallbackDetail = "降級為 poll 輪候"
        ),
        fromProbe(
            key = "cgroupFreezer",
            name = "cgroup Freezer（應用凍結）",
            iconKey = "selinux",
            defaultNative = cgroupV2,
            nativeText = "v2 原生",
            nativeDetail = "cgroup v2 cgroup.freeze 可用 · 備份期間零輪詢凍結",
            fallbackText = "v1 / SIGSTOP 備援",
            fallbackDetail = "無 cgroup v2 · 自動降級為 cgroup v1 Freezer 或 SIGSTOP 備援"
        ),
        fromProbe(
            key = "unixPeercred",
            name = "Unix Socket + SO_PEERCRED",
            iconKey = "remote_type",
            defaultNative = true,
            nativeText = "原生支援",
            nativeDetail = "抽象命名空間 Socket 搭配內核 UID/PID 身分驗證",
            fallbackText = "備援方案",
            fallbackDetail = "降級為本機 Socket 通道"
        )
    )

    val dexStatus = health.optJSONObject("daemons")?.optJSONObject("dex")?.optString("status").orEmpty()
    val dexPill = when (dexStatus) {
        "ready" -> "ready"
        else -> "warning"
    }
    val dexLabel = when (dexStatus) {
        "ready" -> "已連線"
        "offline" -> "未連線"
        "" -> "載入中"
        else -> "狀態未知"
    }
    val frameworkRows = listOf(
        DriverRow(
            "fileObserver",
            "Android FileObserver",
            "不仰賴特定內核版本 · App 端進程與狀態檔變更即時回呼",
            "框架支援",
            "ready",
            "logs",
            true
        ),
        DriverRow(
            "broadcast",
            "BroadcastReceiver / ContentObserver",
            "系統省電模式切換、系統廣播與 APK 下載狀態通知",
            "框架支援",
            "ready",
            "notification_enable",
            true
        ),
        DriverRow(
            "connectivity",
            "ConnectivityManager / netwatch",
            "網路切換、Wi-Fi 與路由變動即時事件推送",
            "框架支援",
            "ready",
            "discovery",
            true
        ),
        DriverRow(
            "dexRoot",
            "Dex RootDaemon 框架通道",
            "Hidden API、AppState、通知、Guard 保護與息屏事件",
            dexLabel,
            dexPill,
            "daemon",
            dexPill == "ready"
        ),
        DriverRow(
            "rustCondvar",
            "Rust Condvar / mpsc 條件喚醒",
            "純記憶體條件變數 · 全版本 Android 皆零輪詢喚醒",
            "內建支援",
            "ready",
            "tools",
            true
        )
    )

    val allRows = kernelRows + frameworkRows
    val nativeCount = allRows.count { it.isNative }
    val pending = allRows.any { it.unprobed }
    val fallbackCount = allRows.count { it.pillState == "warning" && !it.unprobed }
    val unsupportedCount = allRows.count { it.pillState == "offline" }

    val heroPill = when {
        unsupportedCount > 0 -> "offline"
        pending || fallbackCount > 0 -> "warning"
        else -> "ready"
    }
    val heroPillText = when {
        unsupportedCount > 0 -> "部分項目不支援"
        pending -> "尚未取得此項探測結果"
        fallbackCount > 0 -> "部分走備援方案"
        else -> "全面原生事件驅動"
    }
    val heroTitle = if (!pending && unsupportedCount == 0 && fallbackCount == 0) {
        "內核與系統框架全數就緒"
    } else {
        listOfNotNull(
            "$nativeCount 項原生",
            if (fallbackCount > 0) "$fallbackCount 項備援" else null,
            if (unsupportedCount > 0) "$unsupportedCount 項不支援" else null
        ).joinToString(" · ")
    }
    val probeSource = if (probed != null) "Rust 內核探測快照" else "系統版本唯讀推斷"
    val metaLine = "Linux $kernelRelease · Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT}) · $probeSource"

    nodes += controls.group(
        "evdrv:summary",
        "card",
        listOf(
            controls.node("evdrv:pill", "text", heroPillText).put("statusPill", heroPill),
            controls.node("evdrv:heading", "heading", heroTitle).put("trailingNumber", "$nativeCount / ${allRows.size}"),
            controls.node("evdrv:meta", "text", metaLine).put("muted", true)
        )
    )

    if (monitorAvailable) {
        nodes += controls.button("evdrv:refresh", "重新讀取狀態") { refresh() }
    }

    fun addSection(secKey: String, title: String, rows: List<DriverRow>) {
        nodes += controls.node("evdrv:cat:$secKey", "heading", title).put("settingCategory", true)
        val items = rows.mapIndexed { idx, r ->
            controls.group(
                "evdrv:row:$secKey:${r.id}",
                "setting",
                listOf(controls.node("evdrv:val:$secKey:${r.id}", "text", r.statusText).put("statusPill", r.pillState)),
                r.name
            )
                .put("detail", r.detail)
                .put("translateDetail", true)
                .put("iconKey", r.iconKey)
                .put("first", idx == 0)
                .put("last", idx == rows.lastIndex)
        }
        nodes += controls.group("evdrv:sec:$secKey", "settings-section", items)
    }

    addSection("kernel", "Linux 內核事件驅動", kernelRows)
    nodes += controls.group(
        "evdrv:policy", "card", listOf(
            controls.node("evdrv:strategy", "heading", "程序退出監聽策略"),
            controls.node("evdrv:child", "text", "直接子程序可用 waitid(WNOWAIT) 阻塞等待，保留退出碼供回收。"),
            controls.node("evdrv:parent", "text", "遠端健康監看用 PR_SET_PDEATHSIG 接收直接父程序退出訊號。"),
            controls.node("evdrv:peer", "text", "其他程序優先使用 pidfd，無法使用時嘗試 perf 事件。兩者都不可用時保留安全檢查。")
        )
    )
    addSection("framework", "Android 系統框架與應用層", frameworkRows)

    return nodes
}
