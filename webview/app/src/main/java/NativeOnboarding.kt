package io.github.yawasau.speedbackup.webview

import android.content.Context
import androidx.compose.animation.*
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Cloud
import androidx.compose.material.icons.filled.ScreenLockPortrait
import androidx.compose.material.icons.filled.Smartphone
import androidx.compose.material.icons.filled.Storage
import androidx.compose.material.icons.filled.Translate
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import org.json.JSONObject

internal object NativeOnboarding {
    private const val PREFS = "native_onboarding_v1"
    private const val KEY_DONE = "done"

    fun shouldShow(context: Context): Boolean {
        val prefs = context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        if (prefs.getBoolean(KEY_DONE, false)) return false
        // Startup itself may populate viewport and release-feed preferences.
        if (prefs.contains(KEY_DONE)) return true // unfinished guide, even across upgrades
        val upgraded = try {
            val info = context.packageManager.getPackageInfo(context.packageName, 0)
            info.firstInstallTime > 0 && info.lastUpdateTime > info.firstInstallTime
        } catch (_: android.content.pm.PackageManager.NameNotFoundException) { false }
        val legacy = upgraded && listOf("native_viewport_v1", "apk-release-feed").any {
            context.applicationContext.getSharedPreferences(it, Context.MODE_PRIVATE).all.isNotEmpty()
        }
        if (legacy) {
            markDone(context)
            return false
        }
        return true
    }

    fun markShown(context: Context) {
        val prefs = context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        if (!prefs.contains(KEY_DONE)) prefs.edit().putBoolean(KEY_DONE, false).apply()
    }

    fun markDone(context: Context) {
        context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit().putBoolean(KEY_DONE, true).apply()
    }
}

@Composable
internal fun NativeOnboardingDialog(
    data: JSONObject,
    reply: JSONObject,
    request: (JSONObject) -> Unit,
    onFinish: (changeLocation: Boolean) -> Unit,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val language = data.optString("uiLanguage", NativeLanguage.get())
    val scale = data.optDouble("scale", 1.0).toFloat().coerceIn(.7f, 1.5f)
    val isDark = data.optBoolean("controlDark", true)
    val accent = Color(data.optLong("accent", 0xFF2563EBL).toInt())
    val cardBg = if (isDark) Color(0xFF1A1D24) else Color(0xFFFFFFFF)
    val surfaceBg = if (isDark) Color.White.copy(alpha = 0.06f) else Color.Black.copy(alpha = 0.04f)
    val ink = Color(data.optLong("controlForeground", if (isDark) 0xFFF8FAFC else 0xFF111827).toInt())
    val muted = Color(data.optLong("controlMuted", if (isDark) 0xFF94A3B8 else 0xFF64748B).toInt())
    val okColor = if (isDark) Color(0xFF4ADE80) else Color(0xFF16A34A)
    val warnColor = if (isDark) Color(0xFFFBBF24) else Color(0xFFD97706)

    fun tr(text: String) = NativeCatalog.get(context).text(text, language)

    val languages = listOf("auto" to "跟隨系統", "zh-Hant" to "繁體中文", "zh-Hans" to "简体中文", "en" to "English", "ru" to "Русский")
    var preference by remember { mutableStateOf("auto") }
    var step by remember { mutableIntStateOf(0) }
    var useRemote by remember { mutableStateOf(false) }
    var originalRemote by remember { mutableStateOf(false) }
    var token by remember { mutableStateOf("") }
    var original by remember { mutableStateOf<Map<String,String>>(emptyMap()) }
    val draft = remember { mutableStateMapOf<String,String>() }
    var editor by remember { mutableStateOf("") }
    var saving by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    fun submit(patch: JSONObject? = null) {
        failed = false
        saving = patch != null
        token = java.util.UUID.randomUUID().toString()
        request(JSONObject().put("token", token).put("patch", patch))
    }
    LaunchedEffect(Unit) { submit() }
    val responseToken = reply.optString("token")
    LaunchedEffect(responseToken) {
        if (token.isEmpty() || token != responseToken) return@LaunchedEffect
        if (reply.optBoolean("saved")) {
            onFinish(useRemote != originalRemote)
        } else {
            saving = false
            failed = reply.optBoolean("failed")
            if (!failed && reply.has("language")) preference = reply.getString("language")
            reply.optJSONObject("values")?.let { values ->
                original = values.keys().asSequence().associateWith { values.getString(it) }
                draft.clear()
                draft.putAll(original)
                originalRemote = reply.optBoolean("remote")
                useRemote = originalRemote
            }
        }
    }
    fun finish() {
        if (saving || original.isEmpty()) return
        val changes = draft.filter { (key, value) -> original[key] != value }
        if (changes.isEmpty()) onFinish(useRemote != originalRemote)
        else submit(JSONObject().put("before", JSONObject(original)).put("changes", JSONObject(changes)))
    }
    val bodyHeight = (460 * scale).dp
    val content = listOf("Backup_Mode" to "備份應用資料", "backup_messages" to "備份簡訊紀錄", "backup_calllogs" to "備份通話記錄")
    val power = listOf("power" to "電源鍵切換（預設）", "volume" to "音量鍵切換（備用）")
    val compression = listOf("zstd" to "Zstandard 壓縮", "tar" to "Tar 僅打包，不壓縮")
    val ready = original.isNotEmpty()

    Dialog(
        onDismissRequest = { if (!saving) { if (editor.isNotEmpty()) editor = "" else onDismiss() } },
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 24.dp)
                .widthIn(max = 420.dp)
                .clip(RoundedCornerShape(28.dp))
                .background(cardBg)
                .border(1.dp, ink.copy(alpha = 0.08f), RoundedCornerShape(28.dp))
                .padding(horizontal = 20.dp, vertical = 18.dp)
                .height(bodyHeight),
        ) {
            // Top bar: step indicator dots + compact language pill + skip
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    for (i in 0..2) {
                        Box(
                            modifier = Modifier
                                .height(8.dp)
                                .width(if (i == step) 22.dp else 8.dp)
                                .clip(CircleShape)
                                .background(if (i == step) accent else ink.copy(alpha = 0.2f))
                        )
                    }
                }
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (ready && editor.isEmpty()) {
                        val langLabel = languages.firstOrNull { it.first == preference }?.second
                        Row(
                            modifier = Modifier
                                .clip(RoundedCornerShape(999.dp))
                                .background(surfaceBg)
                                .clickable(enabled = !saving, role = Role.Button) { editor = "language" }
                                .padding(horizontal = 10.dp, vertical = 5.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            androidx.compose.material3.Icon(
                                imageVector = Icons.Filled.Translate,
                                contentDescription = tr("介面語言"),
                                tint = accent,
                                modifier = Modifier.size(14.dp),
                            )
                            BasicText(
                                text = if (preference == "auto" || langLabel == null) tr("跟隨系統") else langLabel,
                                style = nativeTextStyle(color = ink, fontSize = 12.sp, fontWeight = FontWeight.Medium, scale = scale),
                                maxLines = 1,
                            )
                        }
                    }
                    BasicText(
                        text = tr("跳過"),
                        modifier = Modifier
                            .clip(RoundedCornerShape(999.dp))
                            .clickable(enabled = !saving, role = Role.Button) { onDismiss() }
                            .padding(horizontal = 8.dp, vertical = 5.dp),
                        style = nativeTextStyle(color = muted, fontSize = 13.sp, fontWeight = FontWeight.Medium, scale = scale),
                    )
                }
            }

            Spacer(Modifier.height(10.dp))

            AnimatedContent(
                targetState = step,
                modifier = Modifier.fillMaxWidth().weight(1f),
                transitionSpec = {
                    val dir = if (targetState > initialState) 1 else -1
                    (slideInHorizontally { dir * it } + fadeIn()) togetherWith
                        (slideOutHorizontally { -dir * it } + fadeOut())
                },
                label = "guideStep",
            ) { page ->
              key(editor) {
                Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
                when {
                    !ready -> {
                        BasicText(tr(if(failed) "設定無法讀取或格式錯誤" else "載入中"),
                            style = nativeTextStyle(color = ink, fontSize = 15.sp, scale = scale))
                    }
                    editor == "language" -> {
                        BasicText(tr("介面語言"), style = nativeTextStyle(color = ink, fontSize = 20.sp, scale = scale))
                        languages.forEach { (id, name) ->
                            OnboardingSummaryRow(if (id == "auto") tr(name) else name,
                                if (preference == id) "✓" else "○", accent, ink, scale, true) {
                                if (!saving && id != preference) {
                                    saving = true
                                    failed = false
                                    token = java.util.UUID.randomUUID().toString()
                                    request(JSONObject().put("token", token).put("language", id))
                                }
                            }
                        }
                    }
                    editor.isNotEmpty() -> {
                        val multi = editor == "content"
                        val options = when(editor) {
                            "content" -> content
                            "display_control_mode" -> power
                            else -> compression
                        }
                        BasicText(tr(when(editor) {
                            "content" -> "備份內容"
                            "display_control_mode" -> "息屏控制"
                            else -> "壓縮格式"
                        }), style = nativeTextStyle(color = ink, fontSize = 20.sp, scale = scale))
                        Spacer(Modifier.height(16.dp))
                        if(multi) BasicText("APK", style = nativeTextStyle(color = muted, fontSize = 14.sp, scale = scale))
                        options.forEach { (id, label) ->
                            val selected = if(multi) draft[id] == "1" else draft[editor] == id
                            OnboardingSummaryRow(tr(label), if(selected) "✓" else "○", accent, ink, scale, true) {
                                if(multi) draft[id] = if(selected) "0" else "1"
                                else draft[editor] = id
                            }
                        }
                    }
                    page == 0 -> {
                        OnboardingHero(
                            icon = Icons.Filled.Storage,
                            tint = accent,
                            title = tr("選擇備份存放位置"),
                            subtitle = tr("決定你的應用與資料要備份到手機內部儲存，還是直接傳到電腦／NAS。"),
                            ink = ink,
                            muted = muted,
                            scale = scale,
                        )
                        Spacer(Modifier.height(14.dp))
                        OnboardingChoiceCard(
                            icon = Icons.Filled.Smartphone,
                            title = tr("本機儲存（預設）"),
                            subtitle = tr("儲存於 /sdcard/SpeedBackup，高速穩定、免設定網路。"),
                            selected = !useRemote,
                            accent = accent,
                            surfaceBg = surfaceBg,
                            ink = ink,
                            muted = muted,
                            scale = scale,
                            onClick = { useRemote = false },
                        )
                        Spacer(Modifier.height(10.dp))
                        OnboardingChoiceCard(
                            icon = Icons.Filled.Cloud,
                            title = tr("電腦 / NAS（WebDAV・SMB）"),
                            subtitle = tr("完成後自動開啟區域網路服務發現與連線設定，省下手機空間。"),
                            selected = useRemote,
                            accent = accent,
                            surfaceBg = surfaceBg,
                            ink = ink,
                            muted = muted,
                            scale = scale,
                            onClick = { useRemote = true },
                        )
                    }
                    page == 1 -> {
                        OnboardingHero(
                            icon = Icons.Filled.ScreenLockPortrait,
                            tint = accent,
                            title = tr("任務期間會自動「偽裝息屏」"),
                            subtitle = tr("備份或恢復開始 3 秒後會自動關閉螢幕面板以維持全速運行，這不是當機或閃退。"),
                            ink = ink,
                            muted = muted,
                            scale = scale,
                        )
                        Spacer(Modifier.height(14.dp))
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(18.dp))
                                .background(surfaceBg)
                                .padding(14.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            OnboardingTipRow(tr("短按電源鍵"), tr("隨時切換亮屏查看進度或再次息屏"), accent, ink, scale)
                            OnboardingTipRow(tr("長按 / 截圖"), tr("長按關機選單與電源＋音量截圖照常可用"), okColor, ink, scale)
                            OnboardingTipRow(tr("備用方案"), tr("若習慣音量鍵控制，隨時可在設定頁切換"), warnColor, ink, scale)
                        }
                    }
                    else -> {
                        OnboardingHero(
                            icon = Icons.Rounded.CheckCircle,
                            tint = okColor,
                            title = tr("一切就緒，立即開始"),
                            subtitle = tr("設定選項"),
                            ink = ink,
                            muted = muted,
                            scale = scale,
                        )
                        Spacer(Modifier.height(14.dp))
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(18.dp))
                                .background(surfaceBg)
                                .padding(horizontal = 14.dp, vertical = 6.dp),
                        ) {
                            val scope = listOfNotNull("APK",
                                tr("資料").takeIf { draft["Backup_Mode"] == "1" },
                                tr("簡訊").takeIf { draft["backup_messages"] == "1" },
                                tr("通話記錄").takeIf { draft["backup_calllogs"] == "1" }).joinToString(" · ")
                            OnboardingSummaryRow(tr("備份存放位置"), tr(if (useRemote) "電腦 / NAS（遠端）" else "本機儲存"), accent, ink, scale, true) { if(!saving) step = 0 }
                            OnboardingSummaryRow(tr("備份內容"), scope, accent, ink, scale, true) { if(!saving) editor = "content" }
                            OnboardingSummaryRow(tr("息屏控制"), tr(power.firstOrNull { it.first == draft["display_control_mode"] }?.second ?: power[0].second), accent, ink, scale, true) { if(!saving) editor = "display_control_mode" }
                            OnboardingSummaryRow(tr("壓縮格式"), tr(compression.find { it.first == draft["Compression_method"] }?.second ?: "留空（原預設）"), accent, ink, scale, false) { if(!saving) editor = "Compression_method" }
                        }
                    }
                }
            }

              }
            }
            if (failed && ready) BasicText(tr("操作失敗"), style = nativeTextStyle(color = warnColor, fontSize = 14.sp, scale = scale))
            Spacer(Modifier.height(18.dp))

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (step > 0 && editor.isEmpty()) {
                    Box(
                        modifier = Modifier
                            .weight(0.45f)
                            .clip(RoundedCornerShape(999.dp))
                            .background(surfaceBg)
                            .clickable(enabled = !saving, role = Role.Button) { step-- }
                            .padding(vertical = 13.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        BasicText(
                            text = tr("上一步"),
                            style = nativeTextStyle(color = ink, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, scale = scale),
                        )
                    }
                }
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .clip(RoundedCornerShape(999.dp))
                        .background(accent)
                        .clickable(enabled = !saving && (ready || failed), role = Role.Button) {
                            when {
                                !ready -> submit()
                                editor.isNotEmpty() -> editor = ""
                                step < 2 -> step++
                                else -> finish()
                            }
                        }
                        .padding(vertical = 13.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    BasicText(
                        text = tr(when { saving -> "處理中"; !ready && failed -> "重新整理"; editor.isNotEmpty() -> "完成"; step < 2 -> "下一步"; else -> "開始使用" }),
                        style = nativeTextStyle(color = Color.White, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, scale = scale),
                    )
                }
            }
        }
    }
}

@Composable
private fun OnboardingHero(
    icon: ImageVector,
    tint: Color,
    title: String,
    subtitle: String,
    ink: Color,
    muted: Color,
    scale: Float,
) {
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            modifier = Modifier
                .size(62.dp)
                .clip(RoundedCornerShape(20.dp))
                .background(tint.copy(alpha = 0.15f)),
            contentAlignment = Alignment.Center,
        ) {
            androidx.compose.material3.Icon(
                imageVector = icon,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(32.dp),
            )
        }
        Spacer(Modifier.height(14.dp))
        BasicText(
            text = title,
            style = nativeTextStyle(color = ink, fontSize = 20.sp, fontWeight = FontWeight.Bold, scale = scale)
                .copy(textAlign = TextAlign.Center),
        )
        Spacer(Modifier.height(6.dp))
        BasicText(
            text = subtitle,
            style = nativeTextStyle(color = muted, fontSize = 13.sp, scale = scale)
                .copy(textAlign = TextAlign.Center, lineHeight = (19 * scale).sp),
        )
    }
}

@Composable
private fun OnboardingChoiceCard(
    icon: ImageVector,
    title: String,
    subtitle: String,
    selected: Boolean,
    accent: Color,
    surfaceBg: Color,
    ink: Color,
    muted: Color,
    scale: Float,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(18.dp))
            .background(if (selected) accent.copy(alpha = 0.12f) else surfaceBg)
            .border(
                width = if (selected) 1.5.dp else 1.dp,
                color = if (selected) accent else ink.copy(alpha = 0.08f),
                shape = RoundedCornerShape(18.dp),
            )
            .clickable(role = Role.RadioButton, onClick = onClick)
            .padding(14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(
            modifier = Modifier
                .size(40.dp)
                .clip(RoundedCornerShape(12.dp))
                .background(accent.copy(alpha = 0.16f)),
            contentAlignment = Alignment.Center,
        ) {
            androidx.compose.material3.Icon(
                imageVector = icon,
                contentDescription = null,
                tint = accent,
                modifier = Modifier.size(22.dp),
            )
        }
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            BasicText(
                text = title,
                style = nativeTextStyle(color = ink, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, scale = scale),
            )
            BasicText(
                text = subtitle,
                style = nativeTextStyle(color = muted, fontSize = 12.sp, scale = scale)
                    .copy(lineHeight = (17 * scale).sp),
            )
        }
    }
}

@Composable
private fun OnboardingTipRow(
    tag: String,
    body: String,
    tagColor: Color,
    ink: Color,
    scale: Float,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(
            modifier = Modifier
                .clip(RoundedCornerShape(999.dp))
                .background(tagColor.copy(alpha = 0.16f))
                .padding(horizontal = 10.dp, vertical = 4.dp),
        ) {
            BasicText(
                text = tag,
                style = nativeTextStyle(color = tagColor, fontSize = 11.sp, fontWeight = FontWeight.SemiBold, scale = scale),
            )
        }
        BasicText(
            text = body,
            modifier = Modifier.weight(1f),
            style = nativeTextStyle(color = ink, fontSize = 13.sp, scale = scale)
                .copy(lineHeight = (18 * scale).sp),
        )
    }
}

@Composable
private fun OnboardingSummaryRow(
    label: String,
    value: String,
    accent: Color,
    ink: Color,
    scale: Float,
    showDivider: Boolean,
    onClick: () -> Unit,
) {
    Column(Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button, onClick = onClick).padding(vertical = 10.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BasicText(
                text = label,
                modifier = Modifier.weight(1f).padding(end = 6.dp),
                style = nativeTextStyle(color = ink.copy(alpha = 0.78f), fontSize = 13.sp, scale = scale),
            )
            BasicText(
                text = if(value == "✓" || value == "○") value else "$value  ›",
                modifier = Modifier.weight(1.6f),
                style = nativeTextStyle(color = accent, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, scale = scale).copy(textAlign = TextAlign.End),
            )
        }
        if (showDivider) {
            Box(Modifier.fillMaxWidth().height(0.5.dp).background(ink.copy(alpha = 0.1f)))
        }
    }
}
