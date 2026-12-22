package io.github.yawasau.speedbackup.webview

import android.app.*
import io.github.yawasau.speedbackup.notifications.IconRetry
import android.content.*
import android.content.pm.ServiceInfo
import android.graphics.*
import android.graphics.drawable.BitmapDrawable
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.os.*
import android.provider.Settings
import android.text.TextUtils
import android.util.Base64
import android.util.LruCache
import android.util.TypedValue
import android.view.*
import android.widget.*
import kotlin.math.abs
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

// One opaque operation id, never a token or backup path. Shared by the UI
// and guardian processes. Only read on a new job or a stream handshake.
internal object PillDismissal {
    private fun marker(c: Context) = java.io.File(c.noBackupFilesDir, "task-pill-dismissed")
    private fun valid(job: String?) = job != null && job.length in 32..64 &&
        job.all { it in '0'..'9' || it in 'a'..'f' }

    fun matches(c: Context, job: String?): Boolean = valid(job) && runCatching {
        val file = marker(c)
        file.length() == job!!.length.toLong() && file.readText() == job
    }.getOrDefault(false)

    fun save(c: Context, job: String?) {
        if (!valid(job)) return
        runCatching {
            val dest = marker(c)
            val tmp = java.io.File.createTempFile("pill-", ".tmp", dest.parentFile)
            try {
                tmp.writeText(job!!)
                android.system.Os.rename(tmp.path, dest.path)
            } finally {
                tmp.delete()
            }
        }.onFailure { android.util.Log.w("SpeedBackupPill", "dismissal unavailable") }
    }
}

internal data class TaskOverlaySnapshot(
    val job: String = "",
    val active: Boolean = false,
    val itemKind: String = "app",
    val packageName: String = "",
    val iconBase64: String = "",
    val iconUser: Int = -1,
    val iconRevision: Long = -1L,
    val pillBitmap: Bitmap? = null,
    val modeLabel: String = "任務執行中",
    val appName: String = "準備中",
    val countText: String = "",
    val stepText: String = "正在執行…",
    val percent: Int = 0,
    val speedText: String = "—",
    val doneSizeText: String = "—",
    val etaText: String = "—",
    val isDone: Boolean = false,
    val isError: Boolean = false,
    val restoring: Boolean = false,
    val stopping: Boolean = false,
    val isTerminal: Boolean = false
)

internal object TaskOverlayState {
    private val lock = Any()
    private val main = Handler(Looper.getMainLooper())
    private var snapshot = TaskOverlaySnapshot()
    private var appInForeground = true
    private var service: TaskOverlayService? = null
    private var starting = false
    private var checkedJob = ""
    private var dismissedJob: String? = null

    fun dismiss(c: Context, job: String) {
        synchronized(lock) {
            if (job.isEmpty() || snapshot.job != job) return
            dismissedJob = job
        }
        PillDismissal.save(c, job)
    }

    // The App can dismiss while the guardian is starting. Share the per-job
    // decision with the handoff path, including a dismissal not yet on disk.
    fun dismissed(c: Context, job: String): Boolean = synchronized(lock) {
        if (checkedJob != job) {
            checkedJob = job
            dismissedJob = job.takeIf { PillDismissal.matches(c.applicationContext, it) }
        }
        dismissedJob == job
    }

    fun presentable(job: String): Boolean = synchronized(lock) {
        snapshot.active && snapshot.job == job && dismissedJob != job && !appInForeground
    }

    private fun prefs(c: Context) =
        c.applicationContext.getSharedPreferences("native_task_overlay_v1", Context.MODE_PRIVATE)

    fun enabled(c: Context): Boolean = synchronized(lock) {
        prefs(c).getBoolean("enabled", false)
    }

    fun setEnabled(c: Context, on: Boolean) {
        val app = c.applicationContext
        synchronized(lock) {
            prefs(app).edit().putBoolean("enabled", on).commit()
        }
        reconcile(app)
    }

    fun attach(s: TaskOverlayService) {
        val snap: TaskOverlaySnapshot
        val shouldShow: Boolean
        synchronized(lock) {
            service = s
            starting = false
            snap = snapshot
            shouldShow = enabled(s) && snap.active && dismissedJob != snap.job && !appInForeground && Settings.canDrawOverlays(s)
        }
        main.post {
            if (shouldShow) s.render(snap) else s.stopGracefully()
        }
    }

    fun detach(s: TaskOverlayService) = synchronized(lock) {
        if (service === s) service = null
        starting = false
    }

    fun update(c: Context, next: TaskOverlaySnapshot, foreground: Boolean) {
        val app = c.applicationContext
        synchronized(lock) {
            dismissed(app, next.job)
            snapshot = next
            appInForeground = foreground
        }
        reconcile(app)
    }

    fun setForeground(c: Context, foreground: Boolean) {
        val app = c.applicationContext
        synchronized(lock) {
            appInForeground = foreground
        }
        reconcile(app)
    }

    fun clear(c: Context) {
        val app = c.applicationContext
        synchronized(lock) {
            checkedJob = "" // A guardian may dismiss the job while it owns the window.
            snapshot = TaskOverlaySnapshot(active = false)
        }
        reconcile(app)
    }

    private fun reconcile(app: Context) {
        val snap: TaskOverlaySnapshot
        val shouldShow: Boolean
        val currentService: TaskOverlayService?
        val needStart: Boolean
        synchronized(lock) {
            snap = snapshot
            shouldShow = enabled(app) && snap.active && dismissedJob != snap.job && !appInForeground && Settings.canDrawOverlays(app)
            currentService = service
            needStart = shouldShow && currentService == null && !starting
            if (needStart) starting = true
        }
        main.post {
            if (shouldShow) {
                if (currentService != null) {
                    currentService.render(snap)
                } else if (needStart) {
                    synchronized(lock) {
                        if (!snapshot.active || appInForeground || snapshot.job == dismissedJob) {
                            starting = false
                            return@post
                        }
                    }
                    try {
                        app.startForegroundService(
                            Intent(app, TaskOverlayService::class.java).setAction(TaskOverlayService.ACTION_SHOW)
                        )
                    } catch (_: Exception) {
                        synchronized(lock) { starting = false }
                    }
                }
            } else {
                currentService?.stopGracefully()
            }
        }
    }
}

/**
 * Plan A: Dynamic Pill floating overlay showing live SpeedBackup backup/restore progress
 * over other apps, with real App icons (DEX-resolved resources for backup, JSON icon_png_base64 for
 * restore), category icons for Media/Wi-Fi/Comms/Verify, and smooth pill <-> card toggle.
 */
class TaskOverlayService : Service() {
    companion object {
        const val ACTION_SHOW = "io.github.yawasau.speedbackup.TASK_OVERLAY_SHOW"
        private const val ACTION_STOP = "io.github.yawasau.speedbackup.TASK_OVERLAY_STOP"
        private const val CHANNEL_ID = "task-overlay-pill-v1"
        private const val NOTIFICATION_ID = 1061
    }

    private lateinit var window: TaskPillWindow
    private var presentedJob = ""
    internal fun render(s: TaskOverlaySnapshot) {
        if (!TaskOverlayState.presentable(s.job)) return
        presentedJob = s.job
        window.render(s)
    }
    private fun dismiss() {
        TaskOverlayState.dismiss(this, presentedJob)
        stopGracefully()
    }
    private fun t(value: String): String = NativeLanguage.text(this, value)

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        window = TaskPillWindow(this, ::stopGracefully, ::dismiss)
        if (ensureForeground()) TaskOverlayState.attach(this) else stopSelf()
    }

    private fun buildNotification(): Notification {
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL_ID, t("任務懸浮藥丸"), NotificationManager.IMPORTANCE_LOW)
        )
        val stopIntent = PendingIntent.getService(
            this, NOTIFICATION_ID,
            Intent(this, TaskOverlayService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        return Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_menu_info_details)
            .setContentTitle("SpeedBackup")
            .setContentText(t("任務懸浮藥丸顯示中"))
            .setContentIntent(WorkGuardService.workTap(this, NOTIFICATION_ID))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .addAction(Notification.Action.Builder(null, t("隱藏"), stopIntent).build())
            .build()
    }

    private fun ensureForeground(): Boolean = try {
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(NOTIFICATION_ID, buildNotification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(NOTIFICATION_ID, buildNotification())
        }
        true
    } catch (_: Exception) {
        false
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            dismiss()
            return START_NOT_STICKY
        }
        if (!ensureForeground()) {
            stopGracefully()
            return START_NOT_STICKY
        }
        if (!Settings.canDrawOverlays(this)) {
            stopGracefully()
            return START_NOT_STICKY
        }
        // Only render() may open a window, after checking the current job.
        return START_NOT_STICKY
    }

    internal fun stopGracefully() {
        window.dispose()
        try { stopForeground(STOP_FOREGROUND_REMOVE) } catch (_: Exception) {}
        stopSelf()
    }

    override fun onDestroy() {
        TaskOverlayState.detach(this)
        window.dispose()
        super.onDestroy()
    }
}

// Both hosts use the same app-owned overlay. No privileged window types.
private class TaskPillWindow(
    context: Context,
    private val stopGracefully: () -> Unit,
    private val onDismiss: () -> Unit = stopGracefully
) : ContextWrapper(context) {
    private val wm = getSystemService(WindowManager::class.java)
    private lateinit var params: WindowManager.LayoutParams
    private var rootFrame: FrameLayout? = null
    private var compactView: LinearLayout? = null
    private var expandedView: LinearLayout? = null
    private var expanded = false
    private var destroyed = false
    private var lastSnapshot = TaskOverlaySnapshot()
    private val iconScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var iconJob: Job? = null
    private var appBitmap: Bitmap? = null
    private val iconRetry = IconRetry()
    private val iconCache = LruCache<String, Bitmap>(48)

    // Compact pill views
    private lateinit var pillRing: RingProgressView
    private lateinit var pillIcon: OverlayIconView
    private lateinit var pillApp: TextView
    private lateinit var pillCount: TextView
    private lateinit var pillSpeed: TextView

    // Expanded card views
    private lateinit var cardMode: TextView
    private lateinit var cardPct: TextView
    private lateinit var cardIcon: OverlayIconView
    private lateinit var cardApp: TextView
    private lateinit var cardStep: TextView
    private lateinit var cardBar: GradientBarView
    private lateinit var cardSpeedVal: TextView
    private lateinit var cardSizeVal: TextView
    private lateinit var cardEtaVal: TextView

    private fun dp(v: Float): Int = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP, v, resources.displayMetrics
    ).toInt()

    private fun dpF(v: Float): Float = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP, v, resources.displayMetrics
    )

    private fun t(value: String): String = NativeLanguage.text(this, value)

    private var overlayDark = true
    private var overlayMaterial = false
    private var overlayInk = Color.WHITE
    private var overlayMuted = 0xFF98A2B3.toInt()
    private var overlayStroke = 0x2EFFFFFF
    private var overlayTileBg = 0x0DFFFFFF
    private var overlayPillBg = 0xD912161E.toInt()
    private var overlayCardBg = 0xE612161E.toInt()
    private val cardModeBg by lazy { GradientDrawable().apply { cornerRadius = dpF(999f) } }

    private fun loadOverlayTheme() {
        val appearance = NativeAppearance(this).apply { loadLocal() }
        overlayDark = appearance.dark()
        overlayMaterial = appearance.values["style"] == "material"
        if (overlayDark) {
            overlayInk = Color.WHITE
            overlayMuted = 0xFF98A2B3.toInt()
            overlayStroke = 0x2EFFFFFF
            overlayTileBg = 0x0DFFFFFF
            overlayPillBg = 0xD912161E.toInt()
            overlayCardBg = 0xE612161E.toInt()
        } else {
            overlayInk = 0xFF111827.toInt()
            overlayMuted = 0xFF64748B.toInt()
            overlayStroke = 0x1F0F172A
            overlayTileBg = 0x0D0F172A
            overlayPillBg = 0xEBFFFFFF.toInt()
            overlayCardBg = 0xF2FFFFFF.toInt()
        }
    }

    fun ensureWindow() {
        if (destroyed || rootFrame != null) return
        loadOverlayTheme()
        expanded = false
        val frame = FrameLayout(this).apply {
            contentDescription = t("SpeedBackup 進度懸浮窗")
        }
        val pill = buildCompactPill()
        val card = buildExpandedCard()
        card.visibility = View.GONE
        frame.addView(pill, FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT
        ))
        frame.addView(card, FrameLayout.LayoutParams(
            dp(308f), ViewGroup.LayoutParams.WRAP_CONTENT
        ))
        compactView = pill
        expandedView = card
        rootFrame = frame

        val lp = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT
        ).apply {
            gravity = Gravity.TOP or Gravity.CENTER_HORIZONTAL
            x = 0
            y = dp(48f)
        }
        params = lp
        attachDrag(frame) { toggleExpanded() }
        try {
            wm.addView(frame, lp)
        } catch (_: Exception) {
            rootFrame = null
            stopGracefully()
        }
    }

    private fun glassDrawable(radiusDp: Float, fillColor: Int): GradientDrawable =
        GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = dpF(radiusDp)
            setColor(fillColor)
            setStroke(dp(1f).coerceAtLeast(1), overlayStroke)
        }

    private fun buildCompactPill(): LinearLayout {
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = glassDrawable(999f, overlayPillBg)
            elevation = dpF(12f)
            setPadding(dp(8f), dp(6f), dp(13f), dp(6f))
        }
        val ringBox = FrameLayout(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(26f), dp(26f)).apply {
                marginEnd = dp(8f)
            }
        }
        pillRing = RingProgressView(this)
        pillIcon = OverlayIconView(this)
        ringBox.addView(pillRing, FrameLayout.LayoutParams(dp(26f), dp(26f)))
        ringBox.addView(pillIcon, FrameLayout.LayoutParams(dp(16f), dp(16f), Gravity.CENTER))

        pillApp = TextView(this).apply {
            setTextColor(overlayInk)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTypeface(Typeface.DEFAULT_BOLD)
            maxLines = 1
            maxWidth = dp(104f)
            ellipsize = TextUtils.TruncateAt.END
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { marginEnd = dp(8f) }
        }
        pillCount = TextView(this).apply {
            setTextColor(overlayMuted)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            fontFeatureSettings = "tnum"
            maxLines = 1
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { marginEnd = dp(8f) }
        }
        val sep = View(this).apply {
            setBackgroundColor(overlayStroke)
            layoutParams = LinearLayout.LayoutParams(dp(1f).coerceAtLeast(1), dp(13f)).apply {
                marginEnd = dp(8f)
            }
        }
        pillSpeed = TextView(this).apply {
            setTextColor(if (overlayDark) 0xFF38BDF8.toInt() else 0xFF0284C7.toInt())
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setTypeface(Typeface.DEFAULT_BOLD)
            fontFeatureSettings = "tnum"
            maxLines = 1
        }
        row.addView(ringBox)
        row.addView(pillApp)
        row.addView(pillCount)
        row.addView(sep)
        row.addView(pillSpeed)
        return row
    }

    private fun buildExpandedCard(): LinearLayout {
        val cardRadius = if (overlayMaterial) 22f else 18f
        val card = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = glassDrawable(cardRadius, overlayCardBg)
            elevation = dpF(16f)
            setPadding(dp(15f), dp(14f), dp(15f), dp(14f))
        }

        // Row 1: Mode badge + large percentage
        val topRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { bottomMargin = dp(10f) }
        }
        cardMode = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 10f)
            setTypeface(Typeface.DEFAULT_BOLD)
            setPadding(dp(8f), dp(3f), dp(8f), dp(3f))
            maxLines = 1
        }
        val spacer = View(this).apply {
            layoutParams = LinearLayout.LayoutParams(0, 1, 1f)
        }
        cardPct = TextView(this).apply {
            setTextColor(overlayInk)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            setTypeface(Typeface.DEFAULT_BOLD)
            fontFeatureSettings = "tnum"
            maxLines = 1
        }
        topRow.addView(cardMode)
        topRow.addView(spacer)
        topRow.addView(cardPct)
        card.addView(topRow)

        // Row 2: Real App / Category icon + App name & step
        val appRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { bottomMargin = dp(10f) }
        }
        cardIcon = OverlayIconView(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(34f), dp(34f)).apply {
                marginEnd = dp(10f)
            }
        }
        val appTextCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        }
        cardApp = TextView(this).apply {
            setTextColor(overlayInk)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f)
            setTypeface(Typeface.DEFAULT_BOLD)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
        }
        cardStep = TextView(this).apply {
            setTextColor(overlayMuted)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
        }
        appTextCol.addView(cardApp)
        appTextCol.addView(cardStep)
        appRow.addView(cardIcon)
        appRow.addView(appTextCol)
        card.addView(appRow)

        // Row 3: 3-stop gradient progress bar
        cardBar = GradientBarView(this).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(6f)
            ).apply { bottomMargin = dp(10f) }
        }
        card.addView(cardBar)

        // Row 4: 3-column glass stat cells
        val statsRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { bottomMargin = dp(10f) }
        }
        fun statCell(label: String, isLast: Boolean): Pair<LinearLayout, TextView> {
            val box = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                background = GradientDrawable().apply {
                    cornerRadius = dpF(10f)
                    setColor(overlayTileBg)
                }
                setPadding(dp(7f), dp(6f), dp(7f), dp(6f))
                layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
                    if (!isLast) marginEnd = dp(6f)
                }
            }
            val k = TextView(this).apply {
                text = t(label)
                setTextColor(overlayMuted)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 10f)
                maxLines = 1
            }
            val v = TextView(this).apply {
                setTextColor(overlayInk)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
                setTypeface(Typeface.DEFAULT_BOLD)
                fontFeatureSettings = "tnum"
                maxLines = 1
                ellipsize = TextUtils.TruncateAt.END
            }
            box.addView(k)
            box.addView(v)
            return box to v
        }
        val (c1, v1) = statCell("即時速率", false)
        val (c2, v2) = statCell("已處理", false)
        val (c3, v3) = statCell("封存預估剩餘", true)
        cardSpeedVal = v1
        cardSizeVal = v2
        cardEtaVal = v3
        statsRow.addView(c1)
        statsRow.addView(c2)
        statsRow.addView(c3)
        card.addView(statsRow)

        // Row 5: Action buttons
        val btnRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
            )
        }
        fun actionBtn(label: String, primary: Boolean, weight: Float, marginEndDp: Float, onClick: () -> Unit): TextView =
            TextView(this).apply {
                text = t(label)
                contentDescription = t(label)
                gravity = Gravity.CENTER
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
                setTypeface(Typeface.DEFAULT_BOLD)
                setTextColor(if (primary) (if (overlayDark) 0xFFE0F2FE.toInt() else 0xFF0369A1.toInt()) else overlayInk)
                background = GradientDrawable().apply {
                    cornerRadius = dpF(10f)
                    setColor(if (primary) (if (overlayDark) 0x3838BDF8 else 0x220284C7) else overlayTileBg)
                }
                setPadding(dp(8f), dp(8f), dp(8f), dp(8f))
                layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, weight).apply {
                    if (marginEndDp > 0f) marginEnd = dp(marginEndDp)
                }
                setOnClickListener { onClick() }
            }
        btnRow.addView(actionBtn("返回應用", true, 1.2f, 6f) { bringAppToFront() })
        btnRow.addView(actionBtn("收合", false, 0.9f, 6f) { setExpanded(false) })
        btnRow.addView(actionBtn("隱藏", false, 0.9f, 0f) { onDismiss() })
        card.addView(btnRow)
        return card
    }

    private fun resolveAppBitmap(s: TaskOverlaySnapshot): Bitmap? {
        if (s.itemKind != "app" && s.itemKind != "restore_app") return null
        val sizePx = dp(36f).coerceAtLeast(48)
        // 1. Restore JSON icon_png_base64 takes precedence for restore_app
        if (s.itemKind == "restore_app" && s.iconBase64.isNotEmpty()) {
            try {
                val raw = Base64.decode(s.iconBase64, Base64.DEFAULT)
                val digest = java.security.MessageDigest.getInstance("SHA-256").digest(raw)
                val key = "json:$sizePx:${Base64.encodeToString(digest, Base64.NO_WRAP)}"
                iconCache.get(key)?.let { return it }
                val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                BitmapFactory.decodeByteArray(raw, 0, raw.size, opts)
                if (opts.outWidth in 1..512 && opts.outHeight in 1..512) {
                    BitmapFactory.decodeByteArray(raw, 0, raw.size)?.let { bmp ->
                        val scaled = Bitmap.createScaledBitmap(bmp, sizePx, sizePx, true)
                        iconCache.put(key, scaled)
                        return scaled
                    }
                }
            } catch (_: Exception) {}
        }
        return InstalledIcons.bitmap(this,s.iconUser,s.packageName)
    }

    private fun attachDrag(view: View, onTap: () -> Unit) {
        val slop = ViewConfiguration.get(this).scaledTouchSlop
        var downX = 0f
        var downY = 0f
        var startX = 0
        var startY = 0
        var moved = false
        view.setOnTouchListener { _, ev ->
            when (ev.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downX = ev.rawX
                    downY = ev.rawY
                    startX = params.x
                    startY = params.y
                    moved = false
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = (ev.rawX - downX).toInt()
                    val dy = (ev.rawY - downY).toInt()
                    if (!moved && (abs(dx) > slop || abs(dy) > slop)) moved = true
                    if (moved && rootFrame != null) {
                        val dm = resources.displayMetrics
                        val maxX = ((dm.widthPixels - (rootFrame?.width ?: dp(140f))) / 2).coerceAtLeast(dp(24f))
                        val maxY = (dm.heightPixels - (rootFrame?.height ?: dp(60f)) - dp(24f)).coerceAtLeast(dp(48f))
                        params.x = (startX + dx).coerceIn(-maxX, maxX)
                        params.y = (startY + dy).coerceIn(dp(16f), maxY)
                        try { wm.updateViewLayout(rootFrame, params) } catch (_: Exception) {}
                    }
                    true
                }
                MotionEvent.ACTION_UP -> {
                    if (!moved && !expanded) onTap()
                    true
                }
                else -> false
            }
        }
    }

    private fun toggleExpanded() = setExpanded(!expanded)

    private fun setExpanded(next: Boolean) {
        expanded = next
        if (rootFrame != null) render(lastSnapshot)
        compactView?.visibility = if (next) View.GONE else View.VISIBLE
        expandedView?.visibility = if (next) View.VISIBLE else View.GONE
        if (rootFrame != null) {
            try { wm.updateViewLayout(rootFrame, params) } catch (_: Exception) {}
        }
    }

    private fun bringAppToFront() {
        try {
            startActivity(
                Intent(this, LauncherActivity::class.java).addFlags(
                    Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT
                )
            )
        } catch (_: Exception) {}
    }

    internal fun render(s: TaskOverlaySnapshot) {
        if (destroyed) return
        ensureWindow()
        if (rootFrame == null) return
        val previous = lastSnapshot
        lastSnapshot = s
        val iconOwnerChanged = previous.job != s.job || previous.packageName != s.packageName || previous.itemKind != s.itemKind ||
            previous.iconUser != s.iconUser
        val iconSourceChanged = previous.iconRevision != s.iconRevision || previous.iconBase64 != s.iconBase64
        if (iconOwnerChanged || iconSourceChanged || previous.pillBitmap !== s.pillBitmap) {
            iconJob?.cancel()
            iconRetry.reset()
        }
        if (iconOwnerChanged) appBitmap = null
        if (s.pillBitmap != null) appBitmap = s.pillBitmap
        if (s.pillBitmap == null && !iconRetry.resolved() && iconJob?.isActive != true &&
            (s.itemKind == "app" || s.itemKind == "restore_app") && (s.packageName.isNotEmpty() || s.iconBase64.isNotEmpty()) &&
            iconRetry.begin(SystemClock.elapsedRealtime())) {
            iconJob = iconScope.launch {
                val loaded = withContext(Dispatchers.IO) { resolveAppBitmap(s) }
                if (loaded != null) {
                    appBitmap = loaded
                    iconRetry.success()
                }
                if (!destroyed && rootFrame != null) {
                    val current = lastSnapshot
                    (if (expanded) cardIcon else pillIcon).setContent(appBitmap,current.itemKind,!expanded)
                }
            }
        }
        val pct = s.percent.coerceIn(0, 100)
        val isStopping = s.stopping || (s.isTerminal && !s.isDone && !s.isError) || s.modeLabel.contains("停止") || s.modeLabel.contains("取消")
        val isRestore = s.restoring || s.modeLabel.contains("還原") || s.modeLabel.contains("还原") || s.modeLabel.contains("恢復") || s.modeLabel.contains("恢复")
        val accent = when {
            s.isError -> 0xFFEF4444.toInt()
            isStopping -> 0xFF64748B.toInt()
            s.isDone || isRestore -> 0xFF10B981.toInt()
            else -> 0xFF277AF7.toInt()
        }

        if (!expanded) {
            pillRing.setProgress(pct / 100f, accent)
            pillIcon.setContent(appBitmap, s.itemKind, compact = true)
            pillApp.text = s.appName
            pillCount.text = s.countText.ifEmpty { "$pct%" }
            pillSpeed.text = s.speedText
            pillSpeed.setTextColor(accent)
            return
        }

        // Expanded card
        cardMode.text = t(s.modeLabel)
        val modeBg = when {
            s.isError -> 0x2EEF4444
            isStopping -> 0x2E64748B
            s.isDone || isRestore -> 0x2E10B981
            else -> 0x29277AF7
        }
        cardMode.setTextColor(accent)
        cardModeBg.setColor(modeBg)
        if (cardMode.background !== cardModeBg) cardMode.background = cardModeBg
        cardPct.text = "$pct%"
        cardIcon.setContent(appBitmap, s.itemKind, compact = false)
        cardApp.text = s.appName
        cardStep.text = s.stepText
        cardBar.setProgress(pct / 100f, s.isError)
        cardSpeedVal.text = s.speedText
        cardSizeVal.text = s.doneSizeText
        cardEtaVal.text = s.etaText
    }

    private fun cleanupWindow() {
        val f = rootFrame ?: return
        rootFrame = null
        compactView = null
        expandedView = null
        try { wm.removeViewImmediate(f) } catch (_: Exception) {}
    }

    fun dispose() {
        destroyed = true
        iconScope.cancel()
        cleanupWindow()
    }

    private class OverlayIconView(context: Context) : View(context) {
        private var bitmap: Bitmap? = null
        private var kind: String = "app"
        private var compact: Boolean = false
        private val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG)
        private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
        }
        private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
        private val clipPath = Path()
        private val rect = RectF()

        fun setContent(bmp: Bitmap?, itemKind: String, compact: Boolean) {
            if (bitmap === bmp && kind == itemKind && this.compact == compact) return
            bitmap = bmp
            kind = itemKind
            this.compact = compact
            invalidate()
        }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val w = width.toFloat()
            val h = height.toFloat()
            if (w <= 0f || h <= 0f) return
            val r = if (compact) w * 0.5f else w * 0.28f
            rect.set(0f, 0f, w, h)

            val bmp = bitmap
            if (bmp != null) {
                canvas.save()
                clipPath.reset()
                clipPath.addRoundRect(rect, r, r, Path.Direction.CW)
                canvas.clipPath(clipPath)
                canvas.drawBitmap(bmp, null, rect, null)
                canvas.restore()
                return
            }

            // Category badge background + crisp vector icon
            val (bg, fg) = when (kind) {
                "media" -> 0x33F59E0B to 0xFFFBBF24.toInt()
                "wifi" -> 0x3338BDF8 to 0xFF38BDF8.toInt()
                "comms" -> 0x3334D399 to 0xFF34D399.toInt()
                "verify" -> 0x33818CF8 to 0xFFA5B4FC.toInt()
                "done" -> 0x3334D399 to 0xFF34D399.toInt()
                "error" -> 0x33FB7185 to 0xFFFB7185.toInt()
                else -> 0x3322C55E to 0xFF34D399.toInt()
            }
            bgPaint.color = bg
            canvas.drawRoundRect(rect, r, r, bgPaint)
            strokePaint.color = fg
            strokePaint.strokeWidth = (w * 0.085f).coerceAtLeast(1.8f)
            fillPaint.color = fg

            when (kind) {
                "media" -> {
                    // Folder icon
                    val p = Path().apply {
                        moveTo(w * 0.22f, h * 0.34f)
                        lineTo(w * 0.42f, h * 0.34f)
                        lineTo(w * 0.48f, h * 0.42f)
                        lineTo(w * 0.78f, h * 0.42f)
                        lineTo(w * 0.78f, h * 0.72f)
                        lineTo(w * 0.22f, h * 0.72f)
                        close()
                    }
                    canvas.drawPath(p, strokePaint)
                }
                "wifi" -> {
                    // 3-arc Wi-Fi icon
                    val cx = w * 0.5f
                    val cy = h * 0.70f
                    canvas.drawCircle(cx, cy, w * 0.06f, fillPaint)
                    for (rad in floatArrayOf(w * 0.19f, w * 0.32f)) {
                        val arc = RectF(cx - rad, cy - rad, cx + rad, cy + rad)
                        canvas.drawArc(arc, -135f, 90f, false, strokePaint)
                    }
                }
                "comms" -> {
                    // Chat bubble icon
                    val b = RectF(w * 0.22f, h * 0.26f, w * 0.78f, h * 0.64f)
                    canvas.drawRoundRect(b, w * 0.12f, w * 0.12f, strokePaint)
                    canvas.drawLine(w * 0.34f, h * 0.64f, w * 0.28f, h * 0.76f, strokePaint)
                }
                "verify", "done" -> {
                    // Checkmark icon
                    val p = Path().apply {
                        moveTo(w * 0.28f, h * 0.52f)
                        lineTo(w * 0.44f, h * 0.67f)
                        lineTo(w * 0.73f, h * 0.35f)
                    }
                    canvas.drawPath(p, strokePaint)
                }
                "error" -> {
                    // Exclamation icon
                    canvas.drawLine(w * 0.5f, h * 0.28f, w * 0.5f, h * 0.56f, strokePaint)
                    canvas.drawCircle(w * 0.5f, h * 0.70f, w * 0.055f, fillPaint)
                }
                else -> {
                    val spacing = minOf(w, h) * 0.17f
                    val tile = spacing * 0.72f
                    for (row in -1..1) for (column in -1..1) {
                        val left = (w - tile) / 2f + column * spacing
                        val top = (h - tile) / 2f + row * spacing
                        canvas.drawRoundRect(left, top, left + tile, top + tile, tile * .18f, tile * .18f, fillPaint)
                    }
                }
            }
        }
    }

    private class RingProgressView(context: Context) : View(context) {
        private var fraction = 0f
        private var strokeColor = 0xFF38BDF8.toInt()
        private val trackPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            color = 0x24FFFFFF
        }
        private val arcPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            color = strokeColor
        }
        private val rect = RectF()

        fun setProgress(value: Float, color: Int) {
            fraction = value.coerceIn(0f, 1f)
            strokeColor = color
            arcPaint.color = color
            invalidate()
        }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val stroke = resources.displayMetrics.density * 2.5f
            trackPaint.strokeWidth = stroke
            arcPaint.strokeWidth = stroke
            val half = stroke / 2f + 1f
            rect.set(half, half, width - half, height - half)
            canvas.drawArc(rect, 0f, 360f, false, trackPaint)
            if (fraction > 0f) {
                canvas.drawArc(rect, -90f, 360f * fraction.coerceAtLeast(0.03f), false, arcPaint)
            }
        }
    }

    private class GradientBarView(context: Context) : View(context) {
        private var fraction = 0f
        private var isError = false
        private val trackPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0x1AFFFFFF }
        private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG)
        private val rect = RectF()

        fun setProgress(value: Float, error: Boolean) {
            fraction = value.coerceIn(0f, 1f)
            isError = error
            invalidate()
        }

        private var cachedWidth = -1f
        private var cachedError = false

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val r = height / 2f
            rect.set(0f, 0f, width.toFloat(), height.toFloat())
            canvas.drawRoundRect(rect, r, r, trackPaint)
            if (fraction > 0f && width > 0) {
                val w = (width * fraction.coerceAtLeast(0.04f)).coerceAtMost(width.toFloat())
                if (w != cachedWidth || isError != cachedError || fillPaint.shader == null) {
                    val colors = if (isError) {
                        intArrayOf(0xFFF59E0B.toInt(), 0xFFFB7185.toInt())
                    } else {
                        intArrayOf(0xFFF59E0B.toInt(), 0xFF34D399.toInt(), 0xFF38BDF8.toInt())
                    }
                    fillPaint.shader = LinearGradient(0f, 0f, w, 0f, colors, null, Shader.TileMode.CLAMP)
                    cachedWidth = w
                    cachedError = isError
                }
                rect.set(0f, 0f, w, height.toFloat())
                canvas.drawRoundRect(rect, r, r, fillPaint)
            }
        }
    }
}


// The guardian has no MainActivity icon session. A root tile is a delta,
// scoped to this lease and exact owner. Never carry artwork between users.
internal class PillArtwork {
    private var kind = ""
    private var pkg = ""
    private var user = -1
    var revision = -1L
        private set
    var icon = ""
        private set
    var bitmap: Bitmap? = null
        private set

    fun update(data: org.json.JSONObject, tile: Bitmap?) {
        val nextKind = data.optString("kind")
        val nextPkg = data.optString("pkg")
        val nextUser = data.optInt("iconUser", -1)
        val nextRevision = data.optLong("iconRevision", -1)
        if (kind != nextKind || pkg != nextPkg || user != nextUser || revision != nextRevision) {
            kind = nextKind
            pkg = nextPkg
            user = nextUser
            revision = nextRevision
            icon = ""
            bitmap = null
        }
        if (pkg.isEmpty() || (kind != "app" && kind != "restore_app")) return
        if (tile != null && user in 0..99999 && tile.width == 96 && tile.height == 96) bitmap = tile
        if (kind == "restore_app" && data.has("icon"))
            icon = data.optString("icon").takeIf { it.length <= 262144 }.orEmpty()
    }
}

// Runs in :guardian. Dex owns the lease and feeds the same coalesced Rust
// progress frames even when the UI process no longer exists.
internal object DetachedTaskPill {
    private val main = Handler(Looper.getMainLooper())
    private var current: Session? = null
    private class Session(val tag: String, val lease: IBinder, val app: Context, val job: String) : IBinder.DeathRecipient {
        var window: TaskPillWindow? = null
        var hidden = false
        val artwork = PillArtwork()
        override fun binderDied() { main.post { if (current === this) release() } }
        fun dismiss() {
            if (current !== this || hidden) return
            // Send only a user tap, never a teardown, render error or permission loss.
            // A one-way transaction on the existing lease survives guardian restarts.
            PillDismissal.save(app, job)
            val parcel = android.os.Parcel.obtain()
            try {
                parcel.writeInterfaceToken("io.github.yawasau.speedbackup.taskpill.v1")
                lease.transact(IBinder.FIRST_CALL_TRANSACTION, parcel, null, IBinder.FLAG_ONEWAY)
            } catch (_: RemoteException) {
                // The stream already ended.
            } finally {
                parcel.recycle()
                hide()
            }
        }
        fun hide() {
            hidden = true
            window?.dispose()
            window = null
        }
    }

    @Suppress("DEPRECATION")
    fun allowed(app: Context): Boolean =
        app.getSharedPreferences("native_task_overlay_v1", Context.MODE_MULTI_PROCESS)
            .getBoolean("enabled", false) && Settings.canDrawOverlays(app)

    private fun release() {
        val old = current ?: return
        current = null
        old.hide()
        runCatching { old.lease.unlinkToDeath(old, 0) }
    }

    fun accept(app: Context, tag: String, lease: IBinder, frame: String?, bitmap: Bitmap?): Boolean {
        val permitted = frame == null || allowed(app)
        val snapshot = if (permitted && frame != null) {
            try { org.json.JSONObject(frame) } catch (_: org.json.JSONException) { return true }
        } else null
        main.post {
            val old = current
            if (snapshot == null) {
                if (old?.tag == tag && old.lease == lease) release()
                return@post
            }
            if (!lease.isBinderAlive || !(snapshot.optBoolean("detached") || snapshot.optBoolean("pillBackground"))) return@post
            if (old?.tag != tag || old.lease != lease) {
                runCatching { NativeLanguage.set(NativeLanguage.saved(app)) }
                val next = Session(tag, lease, app, snapshot.optString("pillJob"))
                next.hidden = PillDismissal.matches(app, next.job)
                try { lease.linkToDeath(next, 0) } catch (_: RemoteException) { return@post }
                release()
                current = next
            }
            val session = current ?: return@post
            if (session.hidden) return@post
            try {
                val data = snapshot.getJSONObject("data")
                val restore = snapshot.optString("mode") == "restore"
                val stopping = snapshot.optBoolean("stopping")
                val mode = NativeLanguage.text(app, if (stopping) "正在停止" else if (restore) "還原" else "備份")
                val count = data.optString("count")
                val eta = data.optLong("etaSec", -1)
                val artwork = session.artwork
                artwork.update(data, bitmap)
                val window = session.window ?: run {
                    val host = if (Build.VERSION.SDK_INT >= 30) {
                        val display = app.getSystemService(android.hardware.display.DisplayManager::class.java)
                            .getDisplay(Display.DEFAULT_DISPLAY)
                        app.createDisplayContext(display).createWindowContext(WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY, null)
                    } else app
                    TaskPillWindow(host, session::hide, session::dismiss).also { session.window = it }
                }
                window.render(TaskOverlaySnapshot(
                    active = true, itemKind = data.optString("kind", "app"),
                    packageName = data.optString("pkg"), iconUser = data.optInt("iconUser", -1),
                    iconBase64 = artwork.icon, iconRevision = artwork.revision, pillBitmap = artwork.bitmap, modeLabel = mode, restoring = restore, stopping = stopping,
                    appName = data.optString("app").ifBlank { mode }, countText = count,
                    stepText = if (count.isEmpty()) mode else "$mode · $count",
                    percent = data.optInt("pct").coerceIn(0, 99),
                    speedText = data.optString("speed").ifBlank { "—" },
                    doneSizeText = data.optString("size").ifBlank { "—" },
                    etaText = if (eta < 0) "—" else String.format(java.util.Locale.ROOT, "%02d:%02d", eta / 60, eta % 60)
                ))
            } catch (e: Exception) {
                android.util.Log.w("SpeedBackupPill", "render failed " + e.javaClass.simpleName)
                session.hide()
            }
        }
        return permitted
    }
}
