package io.github.yawasau.speedbackup.webview

import android.Manifest
import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.drawable.Icon
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.SystemClock
import android.provider.Settings
import android.util.Base64
import android.util.LruCache
import androidx.annotation.RequiresApi

/**
 * Android 16+ (API 36+) Live Updates integration using Notification.ProgressStyle
 * and promoted ongoing notifications (status bar chip + AOD / lockscreen progress card).
 */
internal object LiveUpdateNotifier {
    private const val PREFS = "native_live_updates_v1"
    private const val KEY_ENABLED = "enabled"
    internal const val CHANNEL_ID = "task-live-updates-v1"
    internal const val NOTIFICATION_ID = 1062
    private const val MIN_UPDATE_INTERVAL_MS = 350L

    private val lock = Any()
    private val worker: Handler by lazy {
        HandlerThread("sb-live-update").apply { start() }.let { Handler(it.looper) }
    }
    private var lastPostAtMs = 0L
    private var lastKey = ""
    private var lastItemKey = ""
    private var activePosted = false
    private var lastTerminal = false
    private var pendingApp: Context? = null
    private var pendingSnap: TaskOverlaySnapshot? = null
    private var lastPostedSnap: TaskOverlaySnapshot? = null
    private var flushScheduled = false
    @Volatile private var serviceRef: LiveUpdateService? = null
    @Volatile private var serviceStarting = false
    @Volatile private var smallIconCache: Icon? = null
    @Volatile private var trackerRunningCache: Icon? = null
    @Volatile private var trackerDoneCache: Icon? = null
    @Volatile private var trackerErrorCache: Icon? = null
    @Volatile private var trackerStoppedCache: Icon? = null
    @Volatile private var cachedAccent: Int = 0xFF3975F6.toInt()
    @Volatile private var cachedAccentAtMs: Long = 0L
    private val appIconCache = LruCache<String, Icon>(24)

    private val flushTask = Runnable {
        val app: Context?
        val snap: TaskOverlaySnapshot?
        synchronized(lock) {
            flushScheduled = false
            app = pendingApp
            snap = pendingSnap
            pendingApp = null
            pendingSnap = null
            if (app != null && snap != null) {
                lastPostAtMs = SystemClock.elapsedRealtime()
                lastPostedSnap = snap
            }
        }
        if (Build.VERSION.SDK_INT >= 36 && app != null && snap != null) {
            postApi36(app, snap)
        }
    }

    internal fun attachService(s: LiveUpdateService) {
        val snap: TaskOverlaySnapshot?
        val active: Boolean
        val terminal: Boolean
        synchronized(lock) {
            serviceRef = s
            serviceStarting = false
            snap = pendingSnap ?: lastPostedSnap
            active = activePosted && enabled(s)
            terminal = lastTerminal
        }
        if (Build.VERSION.SDK_INT >= 36) {
            // Android 12+ requires startForeground() after startForegroundService() even if stopping immediately.
            val n = buildNotificationApi36(s.applicationContext, snap ?: TaskOverlaySnapshot(active = true))
            val promoted = s.promoteForeground(n)
            if (!promoted || !active) {
                s.stopGracefully(detachNotification = terminal)
            }
        } else {
            s.stopGracefully(detachNotification = false)
        }
    }

    internal fun detachService(s: LiveUpdateService) = synchronized(lock) {
        if (serviceRef === s) serviceRef = null
        serviceStarting = false
    }

    fun isSupported(): Boolean = Build.VERSION.SDK_INT >= 36

    private fun prefs(c: Context) =
        c.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    fun enabled(c: Context): Boolean = synchronized(lock) {
        if (!isSupported()) return false
        prefs(c).getBoolean(KEY_ENABLED, true)
    }

    fun setEnabled(c: Context, on: Boolean) {
        val app = c.applicationContext
        synchronized(lock) {
            prefs(app).edit().putBoolean(KEY_ENABLED, on).commit()
        }
        if (!on) cancel(app, preserveTerminal = false)
    }

    fun canPostPromoted(c: Context): Boolean {
        if (Build.VERSION.SDK_INT < 36) return false
        val nm = c.getSystemService(NotificationManager::class.java) ?: return false
        return nm.canPostPromotedNotifications()
    }

    fun openPromotionSettings(c: Context): Boolean {
        if (Build.VERSION.SDK_INT < 36) return false
        return runCatching {
            val intent = Intent(Settings.ACTION_APP_NOTIFICATION_PROMOTION_SETTINGS).apply {
                putExtra(Settings.EXTRA_APP_PACKAGE, c.packageName)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            c.startActivity(intent)
            true
        }.getOrDefault(false)
    }

    fun update(c: Context, snap: TaskOverlaySnapshot) {
        if (Build.VERSION.SDK_INT < 36) return
        val app = c.applicationContext
        if (!snap.active || !enabled(app)) {
            cancel(app, preserveTerminal = false)
            return
        }
        if (app.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            return
        }
        val key = "${snap.modeLabel}|${snap.iconUser}|${snap.packageName}|${snap.appName}|${snap.countText}|${snap.stepText}|${snap.percent}|${snap.speedText}|${snap.etaText}|${snap.isDone}|${snap.isError}|${snap.isTerminal}"
        val itemKey = "${snap.iconUser}|${snap.packageName}|${snap.appName}|${snap.countText}"
        val now = SystemClock.elapsedRealtime()
        val terminal = snap.isDone || snap.isError || snap.isTerminal
        val delayMs: Long
        synchronized(lock) {
            val previous = pendingSnap ?: lastPostedSnap
            if (key == lastKey && previous?.itemKind == snap.itemKind &&
                (snap.itemKind != "restore_app" || previous.iconBase64 == snap.iconBase64)) return
            val itemChanged = itemKey != lastItemKey
            lastKey = key
            lastItemKey = itemKey
            activePosted = !terminal
            lastTerminal = terminal
            pendingApp = app
            pendingSnap = snap
            val elapsed = now - lastPostAtMs
            delayMs = if (terminal || itemChanged || !activePosted || elapsed >= MIN_UPDATE_INTERVAL_MS) 0L else (MIN_UPDATE_INTERVAL_MS - elapsed)
            if (flushScheduled && delayMs == 0L) {
                worker.removeCallbacks(flushTask)
                flushScheduled = false
            }
            if (!flushScheduled) {
                flushScheduled = true
                if (delayMs == 0L) worker.post(flushTask) else worker.postDelayed(flushTask, delayMs)
            }
        }
    }

    fun cancel(c: Context, preserveTerminal: Boolean = false) {
        if (Build.VERSION.SDK_INT < 36) return
        val app = c.applicationContext
        val shouldCancel: Boolean
        synchronized(lock) {
            if (!activePosted && !lastTerminal && lastKey.isEmpty() && !flushScheduled) return
            val keepTerminal = preserveTerminal && lastTerminal
            shouldCancel = !keepTerminal
            if (!keepTerminal) {
                if (flushScheduled) {
                    worker.removeCallbacks(flushTask)
                    flushScheduled = false
                }
                pendingApp = null
                pendingSnap = null
            }
            activePosted = false
            lastTerminal = false
            lastKey = ""
            lastItemKey = ""
            lastPostAtMs = 0L
        }
        if (shouldCancel) {
            worker.post {
                serviceRef?.stopGracefully(detachNotification = false)
                runCatching {
                    app.getSystemService(NotificationManager::class.java)?.cancel(NOTIFICATION_ID)
                }
            }
        } else {
            worker.post {
                serviceRef?.stopGracefully(detachNotification = true)
            }
        }
    }

    /** Keep Live Update body strictly single-line so the card never jumps height. */
    private fun conciseStep(app: Context, snap: TaskOverlaySnapshot): String {
        val raw = NativeLanguage.text(app, snap.stepText)
            .substringBefore(" · ")
            .replace(Regex("（[^）]*）"), "")
            .replace(Regex("\\([^)]*\\)"), "")
            .trim()
        return when {
            snap.isDone -> NativeLanguage.text(app, "全部項目處理完成")
            snap.isError -> NativeLanguage.text(app, "點擊查看原因與日誌")
            snap.isTerminal -> NativeLanguage.text(app, "工作已結束，點擊查看日誌")
            raw.isEmpty() || raw.contains("日誌") || raw.contains("日志") || raw.contains("журнал", ignoreCase = true) -> NativeLanguage.text(app, "處理中")
            raw.length > (if (NativeLanguage.get() == "ru") 18 else 10) -> raw.take(if (NativeLanguage.get() == "ru") 17 else 9) + "…"
            else -> raw
        }
    }

    private fun cacheAppIcon(cacheKey: String, rawBitmap: Bitmap): Icon {
        val rounded = runCatching {
            val size = 72
            val out = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
            val canvas = Canvas(out)
            val path = Path().apply {
                addRoundRect(RectF(0f, 0f, size.toFloat(), size.toFloat()), size * 0.24f, size * 0.24f, Path.Direction.CW)
            }
            canvas.clipPath(path)
            val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
            canvas.drawBitmap(rawBitmap, null, RectF(0f, 0f, size.toFloat(), size.toFloat()), paint)
            out
        }.getOrNull() ?: rawBitmap
        val icon = Icon.createWithBitmap(rounded)
        synchronized(appIconCache) { appIconCache.put(cacheKey, icon) }
        return icon
    }

    // Worker and foreground-service startup can request the same snapshot.
    // Keep just the current source-to-key mapping. Icons stay in the shared LRU.
    private val restoreIconLock = Any()
    private var restoreSource: String? = null
    private var restoreKey: String? = null

    private fun restoreIcon(source: String): Icon? = synchronized(restoreIconLock) {
        if (restoreSource == source) {
            val key = restoreKey ?: return null // malformed image, already checked
            synchronized(appIconCache) { appIconCache.get(key) }?.let { return it }
        }
        restoreSource = source
        restoreKey = null
        runCatching {
            val bytes = Base64.decode(source, Base64.DEFAULT)
            val digest = java.security.MessageDigest.getInstance("SHA-256").digest(bytes)
            val key = "b64:${Base64.encodeToString(digest, Base64.NO_WRAP)}"
            val icon = synchronized(appIconCache) { appIconCache.get(key) } ?: run {
                val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
                if (opts.outWidth !in 1..512 || opts.outHeight !in 1..512) return null
                val bitmap = BitmapFactory.decodeByteArray(bytes, 0, bytes.size) ?: return null
                cacheAppIcon(key, bitmap)
            }
            restoreKey = key
            icon
        }.getOrNull()
    }

    private fun resolveItemIcon(app: Context, snap: TaskOverlaySnapshot): Icon {
        if (snap.isDone) return buildCategoryIcon("done")
        if (snap.isError) return buildCategoryIcon("error")
        if (snap.isTerminal) return buildCategoryIcon("stopped")
        if (snap.itemKind == "restore_app" && snap.iconBase64.isNotBlank()) {
            restoreIcon(snap.iconBase64)?.let { return it }
        } else if ((snap.itemKind == "app" || snap.itemKind == "restore_app") && snap.packageName.isNotBlank()) {
            val key = "pkg:${snap.iconUser}:${snap.packageName}"
            synchronized(appIconCache) { appIconCache.get(key) }?.let { return it }
            runCatching { InstalledIcons.bitmap(app, snap.iconUser, snap.packageName) }
                .getOrNull()?.let { return cacheAppIcon(key, it) }
        }
        val catKey = when (snap.itemKind) {
            "comms" -> when {
                snap.appName.contains("通話") || snap.appName.contains("通话") || snap.appName.contains("вызов", true) || snap.appName.contains("звонк", true) -> "call"
                snap.appName.contains("聯絡") || snap.appName.contains("联系") || snap.appName.contains("контакт", true) -> "contacts"
                else -> "sms"
            }
            "media", "wifi", "verify" -> snap.itemKind
            else -> return smallIconCache ?: Icon.createWithResource(app, R.drawable.brand_mark).also { smallIconCache = it }
        }
        return buildCategoryIcon(catKey)
    }

    private fun buildCategoryIcon(kind: String): Icon {
        val cacheKey = "cat:$kind"
        synchronized(appIconCache) { appIconCache.get(cacheKey) }?.let { return it }
        val size = 72
        val w = size.toFloat()
        val h = size.toFloat()
        val bmp = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
        val c = Canvas(bmp)
        val bg = when (kind) {
            "media" -> 0xFFF59E0B.toInt()
            "wifi" -> 0xFF0EA5E9.toInt()
            "call" -> 0xFF22C55E.toInt()
            "sms" -> 0xFF06B6D4.toInt()
            "contacts" -> 0xFF6366F1.toInt()
            "verify" -> 0xFF8B5CF6.toInt()
            "done" -> 0xFF10B981.toInt()
            "error" -> 0xFFEF4444.toInt()
            "stopped" -> 0xFF64748B.toInt()
            else -> 0xFF3975F6.toInt()
        }
        val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = bg; style = Paint.Style.FILL }
        c.drawRoundRect(RectF(0f, 0f, w, h), w * 0.26f, h * 0.26f, fill)

        val stroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = 0xFFFFFFFF.toInt()
            style = Paint.Style.STROKE
            strokeWidth = w * 0.085f
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
        }
        val whiteFill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xFFFFFFFF.toInt(); style = Paint.Style.FILL }

        when (kind) {
            "media" -> {
                val p = Path().apply {
                    moveTo(w * 0.22f, h * 0.34f); lineTo(w * 0.43f, h * 0.34f)
                    lineTo(w * 0.49f, h * 0.42f); lineTo(w * 0.78f, h * 0.42f)
                    lineTo(w * 0.78f, h * 0.72f); lineTo(w * 0.22f, h * 0.72f); close()
                }
                c.drawPath(p, stroke)
            }
            "wifi" -> {
                c.drawCircle(w * 0.5f, h * 0.70f, w * 0.06f, whiteFill)
                for (rad in floatArrayOf(w * 0.19f, w * 0.32f)) {
                    c.drawArc(RectF(w * 0.5f - rad, h * 0.70f - rad, w * 0.5f + rad, h * 0.70f + rad), -135f, 90f, false, stroke)
                }
            }
            "call" -> {
                val p = Path().apply {
                    moveTo(w * 0.30f, h * 0.28f)
                    quadTo(w * 0.24f, h * 0.56f, w * 0.50f, h * 0.70f)
                    quadTo(w * 0.64f, h * 0.76f, w * 0.74f, h * 0.66f)
                }
                c.drawPath(p, stroke)
                c.drawCircle(w * 0.32f, h * 0.30f, w * 0.07f, whiteFill)
                c.drawCircle(w * 0.70f, h * 0.66f, w * 0.07f, whiteFill)
            }
            "contacts" -> {
                c.drawCircle(w * 0.50f, h * 0.36f, w * 0.13f, stroke)
                c.drawArc(RectF(w * 0.26f, h * 0.54f, w * 0.74f, h * 0.88f), 180f, 180f, false, stroke)
            }
            "sms" -> {
                c.drawRoundRect(RectF(w * 0.22f, h * 0.26f, w * 0.78f, h * 0.64f), w * 0.12f, h * 0.12f, stroke)
                c.drawLine(w * 0.35f, h * 0.64f, w * 0.28f, h * 0.76f, stroke)
            }
            "verify" -> {
                val shield = Path().apply {
                    moveTo(w * 0.50f, h * 0.20f); lineTo(w * 0.76f, h * 0.32f)
                    lineTo(w * 0.72f, h * 0.60f); lineTo(w * 0.50f, h * 0.78f)
                    lineTo(w * 0.28f, h * 0.60f); lineTo(w * 0.24f, h * 0.32f); close()
                }
                c.drawPath(shield, stroke)
            }
            "done" -> {
                val check = Path().apply {
                    moveTo(w * 0.28f, h * 0.52f); lineTo(w * 0.44f, h * 0.68f); lineTo(w * 0.74f, h * 0.34f)
                }
                c.drawPath(check, stroke)
            }
            "error" -> {
                c.drawLine(w * 0.50f, h * 0.26f, w * 0.50f, h * 0.56f, stroke)
                c.drawCircle(w * 0.50f, h * 0.72f, w * 0.055f, whiteFill)
            }
            "stopped" -> {
                c.drawRoundRect(RectF(w * 0.30f, h * 0.30f, w * 0.70f, h * 0.70f), w * 0.08f, h * 0.08f, whiteFill)
            }
        }
        val icon = Icon.createWithBitmap(bmp)
        synchronized(appIconCache) { appIconCache.put(cacheKey, icon) }
        return icon
    }

    private fun buildTrackerIcon(isDone: Boolean, isError: Boolean, isStopped: Boolean): Icon {
        if (isError) trackerErrorCache?.let { return it }
        else if (isDone) trackerDoneCache?.let { return it }
        else if (isStopped) trackerStoppedCache?.let { return it }
        else trackerRunningCache?.let { return it }

        val size = 48
        val bmp = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
        val c = Canvas(bmp)
        val p = Paint(Paint.ANTI_ALIAS_FLAG)
        val bgColor = when {
            isError -> 0xFFEF4444.toInt()
            isDone -> 0xFF10B981.toInt()
            isStopped -> 0xFF64748B.toInt()
            else -> 0xFFC6F432.toInt()
        }
        p.color = bgColor
        p.style = Paint.Style.FILL
        c.drawCircle(size / 2f, size / 2f, size * 0.46f, p)

        if (isError) {
            p.color = 0xFFFFFFFF.toInt()
            p.strokeWidth = size * 0.11f
            p.strokeCap = Paint.Cap.ROUND
            p.style = Paint.Style.STROKE
            c.drawLine(size * 0.5f, size * 0.27f, size * 0.5f, size * 0.55f, p)
            p.style = Paint.Style.FILL
            c.drawCircle(size * 0.5f, size * 0.72f, size * 0.06f, p)
        } else if (isDone) {
            p.color = 0xFFFFFFFF.toInt()
            p.strokeWidth = size * 0.11f
            p.strokeCap = Paint.Cap.ROUND
            p.strokeJoin = Paint.Join.ROUND
            p.style = Paint.Style.STROKE
            val check = Path().apply {
                moveTo(size * 0.29f, size * 0.52f)
                lineTo(size * 0.44f, size * 0.67f)
                lineTo(size * 0.72f, size * 0.36f)
            }
            c.drawPath(check, p)
        } else if (isStopped) {
            p.color = 0xFFFFFFFF.toInt()
            p.style = Paint.Style.FILL
            c.drawRoundRect(RectF(size * 0.33f, size * 0.33f, size * 0.67f, size * 0.67f), size * 0.08f, size * 0.08f, p)
        } else {
            // Crisp dark lightning bolt inside electric-lime tracker disc.
            p.color = 0xFF0B111C.toInt()
            p.style = Paint.Style.FILL
            val bolt = Path().apply {
                moveTo(size * 0.56f, size * 0.18f)
                lineTo(size * 0.29f, size * 0.54f)
                lineTo(size * 0.48f, size * 0.54f)
                lineTo(size * 0.41f, size * 0.83f)
                lineTo(size * 0.71f, size * 0.45f)
                lineTo(size * 0.52f, size * 0.45f)
                close()
            }
            c.drawPath(bolt, p)
        }

        val icon = Icon.createWithBitmap(bmp)
        when {
            isError -> trackerErrorCache = icon
            isDone -> trackerDoneCache = icon
            isStopped -> trackerStoppedCache = icon
            else -> trackerRunningCache = icon
        }
        return icon
    }

    private fun themeAccent(app: Context): Int {
        val now = SystemClock.elapsedRealtime()
        if (cachedAccentAtMs != 0L && now - cachedAccentAtMs < 5000L) return cachedAccent
        val resolved = runCatching {
            val model = NativeAppearance(app).run { loadLocal(); apply(org.json.JSONObject()) }
            model.optLong("accent", 0xFF3975F6L).toInt()
        }.getOrDefault(0xFF3975F6.toInt())
        cachedAccent = resolved
        cachedAccentAtMs = now
        return resolved
    }

    @SuppressLint("MissingPermission")
    @RequiresApi(36)
    private fun postApi36(app: Context, snap: TaskOverlaySnapshot) {
        val nm = app.getSystemService(NotificationManager::class.java) ?: return
        val notification = buildNotificationApi36(app, snap)
        val terminal = snap.isDone || snap.isError || snap.isTerminal
        if (!terminal) {
            val needStart = synchronized(lock) {
                if (serviceRef == null && !serviceStarting) {
                    serviceStarting = true
                    true
                } else false
            }
            if (needStart) {
                runCatching {
                    app.startForegroundService(Intent(app, LiveUpdateService::class.java))
                }.onFailure {
                    synchronized(lock) { serviceStarting = false }
                }
            }
        }
        runCatching {
            nm.notify(NOTIFICATION_ID, notification)
        }
        if (terminal) {
            serviceRef?.stopGracefully(detachNotification = true)
        }
    }

    @RequiresApi(36)
    internal fun buildNotificationApi36(app: Context, snap: TaskOverlaySnapshot): Notification {
        val nm = app.getSystemService(NotificationManager::class.java)
        if (nm != null) ensureChannel(app, nm)

        val terminal = snap.isDone || snap.isError || snap.isTerminal
        val pct = snap.percent.coerceIn(0, 100)
        val mode = NativeLanguage.text(app, snap.modeLabel)
        val appName = NativeLanguage.text(app, snap.appName)

        val title = when {
            snap.isDone -> if (mode.contains("完成") || mode.contains("завершен", true)) mode else NativeLanguage.text(app, "${snap.modeLabel}已完成")
            snap.isError -> if (mode.contains("失敗") || mode.contains("異常") || mode.contains("失败") || mode.contains("异常") || mode.contains("ошиб", true) || mode.contains("сбой", true)) mode else NativeLanguage.text(app, "${snap.modeLabel}發生異常")
            snap.isTerminal -> if (mode.contains("停止") || mode.contains("取消") || mode.contains("結束") || mode.contains("结束") || mode.contains("останов", true) || mode.contains("отмен", true) || mode.contains("завершен", true)) mode else NativeLanguage.text(app, "${snap.modeLabel}已結束")
            appName.isNotEmpty() && appName != mode -> "$mode · $appName"
            else -> mode
        }

        // Single concise line in body: step + speed (no duplicated countText or long parentheticals).
        val step = conciseStep(app, snap)
        val speed = if (!terminal && snap.speedText.isNotBlank() && snap.speedText != "—" && snap.speedText != snap.modeLabel) {
            snap.speedText
        } else ""
        val contentText = if (speed.isNotEmpty()) "$step · $speed" else step

        // Put overall percentage + count + ETA in compact header subText so body stays fixed 1-line height.
        val subParts = ArrayList<String>(3)
        if (!terminal && pct in 1..100) subParts += "$pct%"
        if (snap.countText.isNotBlank()) subParts += snap.countText
        if (!terminal && snap.etaText.isNotBlank() && snap.etaText != "—" && snap.etaText != "00:00") {
            subParts += NativeLanguage.text(app, "剩餘 ${snap.etaText}")
        }
        val subText = subParts.joinToString(" · ")

        val chipText = when {
            snap.isDone -> NativeLanguage.text(app, "完成")
            snap.isError -> NativeLanguage.text(app, "異常")
            snap.isTerminal -> NativeLanguage.text(app, "已停止")
            pct in 1..100 -> "$pct%"
            snap.countText.isNotBlank() && snap.countText.length <= 7 -> snap.countText
            else -> NativeLanguage.text(app, "執行中")
        }

        val accent = themeAccent(app)
        val segmentColor = when {
            snap.isError -> 0xFFEF4444.toInt()
            snap.isDone -> 0xFF10B981.toInt()
            snap.isTerminal -> 0xFF64748B.toInt()
            else -> accent
        }

        val style = Notification.ProgressStyle()
            .setStyledByProgress(true)
            .addProgressSegment(Notification.ProgressStyle.Segment(100).setColor(segmentColor))
            .setProgressTrackerIcon(buildTrackerIcon(snap.isDone, snap.isError, snap.isTerminal && !snap.isDone && !snap.isError))
        if (!terminal && pct <= 0) {
            style.setProgressIndeterminate(true)
        } else {
            style.setProgress(if (snap.isDone) 100 else pct)
        }

        val tapIntent = Intent(app, MainActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        val contentPending = PendingIntent.getActivity(
            app,
            NOTIFICATION_ID,
            tapIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        val smallIcon = smallIconCache ?: Icon.createWithResource(app, R.drawable.brand_mark).also { smallIconCache = it }

        val builder = Notification.Builder(app, CHANNEL_ID)
            .setSmallIcon(smallIcon)
            .setLargeIcon(resolveItemIcon(app, snap))
            .setColor(segmentColor)
            .setContentTitle(title)
            .setContentText(contentText)
            .setContentIntent(contentPending)
            .setOnlyAlertOnce(true)
            .setOngoing(!terminal)
            .setAutoCancel(terminal)
            .setCategory(Notification.CATEGORY_PROGRESS)
            .setStyle(style)
            .setRequestPromotedOngoing(!terminal)
            .setShortCriticalText(chipText)

        if (subText.isNotEmpty()) {
            builder.setSubText(subText)
        }
        return builder.build()
    }

    @RequiresApi(36)
    private fun ensureChannel(app: Context, nm: NotificationManager) {
        if (nm.getNotificationChannel(CHANNEL_ID) != null) return
        // IMPORTANCE_DEFAULT (silent) is required by Android 16 for Live Update promotion.
        val channel = NotificationChannel(
            CHANNEL_ID,
            NativeLanguage.text(app, "任務即時進度 (Live Updates)"),
            NotificationManager.IMPORTANCE_DEFAULT
        ).apply {
            setSound(null, null)
            enableVibration(false)
            enableLights(false)
            setShowBadge(false)
            description = NativeLanguage.text(app, "於狀態列、鎖屏與 AOD 即時顯示備份與還原進度。")
        }
        nm.createNotificationChannel(channel)
    }
}

/**
 * Lightweight main-process Foreground Service (Android 16+) that shares NOTIFICATION_ID=1062
 * with LiveUpdateNotifier so Android's Cached App Freezer never freezes the UI process while
 * a backup/restore task is running in the background.
 */
class LiveUpdateService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (Build.VERSION.SDK_INT < 36) {
            stopSelf()
            return START_NOT_STICKY
        }
        LiveUpdateNotifier.attachService(this)
        return START_NOT_STICKY
    }

    internal fun promoteForeground(notification: Notification): Boolean {
        return runCatching {
            if (Build.VERSION.SDK_INT >= 34) {
                startForeground(
                    LiveUpdateNotifier.NOTIFICATION_ID,
                    notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
                )
            } else {
                startForeground(LiveUpdateNotifier.NOTIFICATION_ID, notification)
            }
            true
        }.getOrDefault(false)
    }

    internal fun stopGracefully(detachNotification: Boolean) {
        runCatching {
            stopForeground(if (detachNotification) STOP_FOREGROUND_DETACH else STOP_FOREGROUND_REMOVE)
        }
        LiveUpdateNotifier.detachService(this)
        stopSelf()
    }

    override fun onDestroy() {
        LiveUpdateNotifier.detachService(this)
        super.onDestroy()
    }
}
