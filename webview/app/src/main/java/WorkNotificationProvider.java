package io.github.yawasau.speedbackup.webview;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.graphics.drawable.Icon;
import android.net.Uri;
import android.os.Binder;
import android.os.Bundle;
import java.util.ArrayList;

/** Constructs notifications with the registered host identity on ROMs that require it. */
public final class WorkNotificationProvider extends ContentProvider {
    private Icon smallIcon;
    @Override public boolean onCreate() { return true; }

    @Override public Bundle call(String method, String arg, Bundle data) {
        if (Binder.getCallingUid() != 0) throw new SecurityException("root worker required");
        if ("schedule-result".equals(method)) {
            if (arg == null || arg.length() > 200) throw new IllegalArgumentException("invalid schedule result");
            Context context = getContext();
            String language = context.getSharedPreferences(WorkGuardService.PREFS, 0).getString("uiLanguage", "ru");
            NativeCatalog catalog = NativeCatalog.Companion.get(context);
            String title = catalog.text("排程備份", language);
            data = new Bundle();
            NotificationChannel ch = new NotificationChannel("scheduled-backup-silent", title, NotificationManager.IMPORTANCE_LOW);
            ch.setSound(null, null);
            ch.enableVibration(false);
            data.putParcelable("channel", ch);
            data.putString("title", title);
            data.putString("text", catalog.text(arg, language));
            data.putString("tag", "scheduled-backup");
            data.putInt("id", 1445);
            data.putBoolean("showWhen", true);
            data.putLong("when", System.currentTimeMillis());
            data.putBoolean("autoCancel", true);
            method = "post";
        }
        if (!"post".equals(method) || data == null) throw new IllegalArgumentException("invalid request");
        long token = Binder.clearCallingIdentity();
        try {
            Context ctx = getContext();
            String uiLang = ctx.getSharedPreferences(WorkGuardService.PREFS, 0).getString("uiLanguage", "ru");
            NativeCatalog uiCatalog = "ru".equals(uiLang) ? NativeCatalog.Companion.get(ctx) : null;
            NotificationManager manager = ctx.getSystemService(NotificationManager.class);
            NotificationChannel channel = data.getParcelable("channel");
            Bundle result = new Bundle();
            if (channel == null || !manager.areNotificationsEnabled()) return result;
            if (uiCatalog != null && channel.getName() != null) {
                channel = new NotificationChannel(channel.getId(), uiCatalog.text(channel.getName().toString(), uiLang), channel.getImportance());
            }
            manager.createNotificationChannel(channel);
            if (manager.getNotificationChannel(channel.getId()).getImportance() == NotificationManager.IMPORTANCE_NONE)
                return result;
            if (smallIcon == null) smallIcon = Icon.createWithBitmap(com.xayah.dex.SpeedBackupIcons.notificationBitmap(96));
            String nTitle = data.getString("title");
            String nText = data.getString("text");
            String nSub = data.getString("sub");
            if (uiCatalog != null) {
                if (nTitle != null) nTitle = uiCatalog.text(nTitle, uiLang);
                if (nText != null) nText = uiCatalog.text(nText, uiLang);
                if (nSub != null) nSub = uiCatalog.text(nSub, uiLang);
            }
            Notification.Builder b = new Notification.Builder(ctx, channel.getId())
                    .setSmallIcon(smallIcon).setColor(0xff2f6fed)
                    .setContentTitle(nTitle).setContentText(nText)
                    .setOngoing(data.getBoolean("ongoing")).setAutoCancel(data.getBoolean("autoCancel"))
                    .setOnlyAlertOnce(data.getBoolean("once")).setShowWhen(data.getBoolean("showWhen"))
                    .setWhen(data.getLong("when")).setSubText(nSub)
                    .setGroup(data.getString("group")).setGroupSummary(data.getBoolean("summary"));
            Bitmap icon = data.getParcelable("icon");
            if (icon != null) b.setLargeIcon(icon);
            if (data.getBoolean("hasProgress")) {
                int max = Math.max(0, data.getInt("max"));
                int progress = Math.max(0, data.getInt("progress"));
                b.setProgress(max, max > 0 ? Math.min(max, progress) : progress, data.getBoolean("indeterminate"));
            }
            ArrayList<String> lines = data.getStringArrayList("lines");
            String big = data.getString("big");
            if (uiCatalog != null && big != null) big = uiCatalog.text(big, uiLang);
            String metric = data.getString("metric");
            if (uiCatalog != null && metric != null) metric = uiCatalog.text(metric, uiLang);
            if (lines != null && !lines.isEmpty()) {
                Notification.InboxStyle style = new Notification.InboxStyle();
                if (big != null && !big.isEmpty()) style.setBigContentTitle(nTitle);
                for (String line : lines) style.addLine(uiCatalog != null ? uiCatalog.text(line, uiLang) : line);
                if (metric != null) style.setSummaryText(metric);
                b.setStyle(style);
            } else if (big != null && !big.isEmpty()) b.setStyle(new Notification.BigTextStyle().bigText(big));
            manager.notify(data.getString("tag"), data.getInt("id"), b.build());
            result.putBoolean("posted", true);
            return result;
        } finally { Binder.restoreCallingIdentity(token); }
    }
    @Override public Cursor query(Uri u, String[] columns, String where, String[] args, String order) { throw new UnsupportedOperationException(); }
    @Override public String getType(Uri u) { return null; }
    @Override public Uri insert(Uri u, ContentValues v) { throw new UnsupportedOperationException(); }
    @Override public int update(Uri u, ContentValues v, String where, String[] args) { throw new UnsupportedOperationException(); }
    @Override public int delete(Uri u, String where, String[] args) { throw new UnsupportedOperationException(); }
}
