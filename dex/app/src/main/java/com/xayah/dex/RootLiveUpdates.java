package com.xayah.dex;

import android.app.*;
import io.github.yawasau.speedbackup.notifications.IconRetry;
import com.xayah.dex.compat.HiddenApiServices;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.drawable.Icon;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.util.Base64;
import org.json.JSONObject;
import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.Locale;

/** One notification per authenticated console stream. EOF retires only this operation. */
public final class RootLiveUpdates {
    private static final String PKG="io.github.yawasau.speedbackup.webview";
    private static final Uri URI=Uri.parse("content://"+PKG+".notifications");
    private static final int ID=1062;
    private final String tag="live-"+java.util.UUID.randomUUID();
    private final Context resolver, host, rootContext;
    private final NotificationManager manager;
    private final Icon small;
    private PendingIntent tap;
    // One lease per live stream. Never retain a window or the daemon from a
    // remote Binder reference. Only an explicit user dismissal sets this bit.
    static final class PillLease extends android.os.Binder {
        private final int hostUid;
        volatile boolean dismissed;
        PillLease(int hostUid) { this.hostUid = hostUid; }

        @Override protected boolean onTransact(int code, android.os.Parcel data,
                android.os.Parcel reply, int flags) throws android.os.RemoteException {
            if (code != FIRST_CALL_TRANSACTION) return super.onTransact(code, data, reply, flags);
            if (getCallingUid() != hostUid) return false;
            data.enforceInterface("io.github.yawasau.speedbackup.taskpill.v1");
            dismissed = true;
            return true;
        }
    }
    private final PillLease pillLease;
    private String pillJob = "";
    private void dismissNative() {
        pillLease.dismissed = true;
        try {
            if (!pillJob.isEmpty()) call("live-dismiss", null);
        } catch (RuntimeException | LinkageError unavailable) {
            trace("pill_dismiss_unavailable");
        }
    }
    private boolean pillEnabled, pillVisible, nativeFailed;
    private DaemonTaskPill nativePill;
    private synchronized void nativeFailure(DaemonTaskPill failed) {
        if (closed || nativePill != failed) return;
        nativeFailed = true;
        stopNative();
        if (latest != null) {
            try { routePill(latest, new JSONObject(latest)); }
            catch (Exception | LinkageError e) { trace("pill_delivery_failed"); }
        }
    }

    private void stopNative() {
        if (nativePill != null) {
            nativePill.close();
            nativePill = null;
        }
    }

    private boolean pillRequested;
    private synchronized void routePill(String line, JSONObject data) {
        boolean show = data.optBoolean("detached") || data.optBoolean("pillBackground");
        // A local overlay may have been dismissed after live-open, including
        // before the UI process detached. Check only on a new visibility edge.
        if (show && !pillRequested && !closed && pillEnabled && !pillLease.dismissed && !pillJob.isEmpty()) {
            try {
                if (call("live-dismissed", null).getBoolean("dismissed")) pillLease.dismissed = true;
            } catch (RuntimeException | LinkageError unavailable) {
                trace("pill_dismiss_check_unavailable");
            }
        }
        pillRequested = show;
        if (!show || closed || !pillEnabled || pillLease.dismissed) {
            stopNative();
            if (pillVisible) updatePill(null, false);
            return;
        }
        if (!nativeFailed && DaemonTaskPill.supported()) {
            try {
                if (nativePill == null) {
                    nativePill = new DaemonTaskPill(rootContext,
                            host.getApplicationInfo().uid, pillLease, this::dismissNative, this::nativeFailure);
                }
                nativePill.update(data, itemIcon);
                return;
            } catch (RuntimeException | LinkageError e) {
                nativeFailed = true;
                stopNative();
            }
        }
        updatePill(line, true);
    }

    // The window belongs to the remote guardian. Binder death destroys its
    // windows; a new owner receives a fresh snapshot, never the old view.
    private synchronized void updatePill(String line, boolean detached) {
        if ((!pillEnabled && !pillVisible) || owner == null) return;
        try {
            boolean show = line != null && pillEnabled && detached;
            if (!show && !pillVisible) return;
            Bundle data = new Bundle();
            data.putBinder("lease", pillLease);
            if (!show) deliveredIcon = null;
            if (show) {
                data.putString("frame", line);
                // One bounded bitmap per change, on the existing root-only call.
                // Re-send on a new window/guardian or an unacknowledged delivery.
                if (itemBitmap != null && itemBitmap != deliveredIcon)
                    data.putParcelable("pillIcon", itemBitmap);
            }
            if (show) pillVisible = true;
            Bundle result = resolver.getContentResolver().call(URI, "live-pill", tag, data);
            if (result != null) {
                if (result.getBoolean("disabled")) pillEnabled = false;
                if (!show) pillVisible = false;
                if (show) deliveredIcon = pillEnabled ? itemBitmap : null;
            }
        } catch (Exception | LinkageError e) {
            trace("pill_delivery_failed");
        }
    }
    private android.os.IBinder owner;
    private android.os.IBinder.DeathRecipient watch;
    private boolean closed, initialized, enabled;
    private boolean scheduleLive = true;
    private String latest;

    // Force-stop can invalidate the host PendingIntent while Rust and this
    // process keep running. Reacquire it even if progress is currently idle.
    private void watchOwner(android.os.IBinder binder) {
        if (binder == null) return; // older APK
        android.os.IBinder.DeathRecipient listener = () -> {
            Thread recovery = new Thread(() -> refresh(binder), "live-rebind");
            recovery.setDaemon(true);
            recovery.start();
        };
        try {
            binder.linkToDeath(listener, 0);
        } catch (android.os.RemoteException e) {
            throw new IllegalStateException("guardian disconnected", e);
        }
        owner = binder;
        watch = listener;
    }

    private void trace(String event) {
        String interactive = "unknown";
        try {
            interactive = Boolean.toString(resolver.getSystemService(android.os.PowerManager.class).isInteractive());
        } catch (RuntimeException | LinkageError ignored) { }
        String line = "LIVE_UPDATE event=" + event + " elapsedMs=" + android.os.SystemClock.elapsedRealtime()
                + " interactive=" + interactive;
        try { line += " panel=" + HiddenApiUtil.panelPower(); }
        catch (RuntimeException | LinkageError ignored) { }
        System.err.println(line);
        android.util.Log.i("SpeedBackupLive", line);
    }

    private void refresh(android.os.IBinder lost) {
        synchronized (this) {
            if (closed || owner != lost) return;
            trace("guardian_died");
            owner = null;
            deliveredIcon = null;
            watch = null;
            pillVisible = false;
            // Keep the last authorized session publishing. A provider restart must
            // not stall progress or clear the user's permission/opt-in decision.
            if (latest != null && !viaHost) frame(latest);
        }
        // Only a lost owner schedules retries. EOF wakes us immediately, even
        // during backoff. Do not block the progress reader on a provider call.
        for (long delay = 40; ; delay = Math.min(10000L, delay * 2)) {
            synchronized (this) {
                if (closed || owner != null) return;
                try {
                    wait(delay);
                } catch (InterruptedException stop) {
                    Thread.currentThread().interrupt();
                    return;
                }
                if (closed || owner != null) return;
            }
            try {
                Bundle options = call("live-open", null);
                synchronized (this) {
                    if (closed || owner != null) return;
                    enabled = bind(options);
                    if (!enabled) {
                        trace("disabled");
                        cancel();
                        if (!pillEnabled) return;
                    }
                    trace("tap_rebound");
                    if (latest != null) frame(latest);
                    return;
                }
            } catch (RuntimeException | LinkageError e) {
                trace("tap_retry");
            }
        }
    }

    private synchronized void frame(String line) {
        if (closed) return;
        latest = line;
        if (!initialized) {
            try {
                JSONObject first = new JSONObject(line);
                scheduleLive = Build.VERSION.SDK_INT < 36 || first.optBoolean("scheduleLive", true);
                String job = first.optString("pillJob");
                if (job.matches("[a-f0-9]{32,64}")) pillJob = job;
                enabled = bind(call("live-open", null));
                trace(enabled ? "tap_bound" : "disabled");
                initialized = true;
                System.err.println("LIVE_UPDATE ready enabled="+enabled+" promoted="+promoted+" tag="+tag);
            } catch (Exception | LinkageError e) {
                System.err.println("LIVE_UPDATE initialization "+e.getClass().getSimpleName());
                return;
            }
        }
        if (!enabled && !pillEnabled && !pillVisible && nativePill == null) return;
        try {
            JSONObject progress = new JSONObject(line);
            // Restore PNGs are deltas. Retain them even while the pill is hidden.
            JSONObject data = progress.optJSONObject("data");
            if (data == null) {
                // A malformed frame cannot keep an earlier item's window visible.
                pillRequested = false;
                stopNative();
                if (pillVisible) updatePill(null, false);
                return;
            }
            icon(data, enabled || progress.optBoolean("detached")
                    || progress.optBoolean("pillBackground"));
            routePill(line, progress);
            if (enabled) send(build(progress));
        }
        catch (Exception | LinkageError e) { System.err.println("LIVE_UPDATE frame "+e.getClass().getSimpleName()); }
    }
    private boolean promoted, simplified, english, russian, viaHost, posted;
    private Icon itemIcon;
    private Bitmap itemBitmap, deliveredIcon;
    private String savedImage = "";
    private final IconRetry iconRetry = new IconRetry();
    private String item="";
    private long iconRevision=-1;

    private RootLiveUpdates(int user) throws Exception {
        Context root=HiddenApiHelper.getContext();
        rootContext=root;
        resolver=new FakeContext(root,true,user,true);
        Context target=NotificationUtil.notificationUser(root,user);
        host=target.createPackageContext(PKG,0);
        pillLease = new PillLease(host.getApplicationInfo().uid);
        manager=target.getSystemService(NotificationManager.class);
        small=Icon.createWithBitmap(SpeedBackupIcons.notificationBitmap(96));
        viaHost=Build.VERSION.SDK_INT<29;
    }
    private Bundle call(String method,Notification notification) {
        Bundle b=new Bundle();
        if (!pillJob.isEmpty() && ("live-open".equals(method) || "live-dismiss".equals(method)
                || "live-dismissed".equals(method)))
            b.putString("pillJob", pillJob);
        if(notification!=null)b.putParcelable("notification",notification);
        Bundle reply=resolver.getContentResolver().call(URI,method,tag,b);
        if(reply==null)throw new IllegalStateException("no guardian");
        return reply;
    }
    private boolean bind(Bundle options) {
        if (options.getBoolean("dismissed")) pillLease.dismissed = true;
        pillEnabled = options.getBoolean("pill");
        if(!scheduleLive || !options.getBoolean("enabled")){
            if (pillEnabled) watchOwner(options.getBinder("owner"));
            return false;
        }
        PendingIntent next=options.getParcelable("tap");
        if(next==null||next.getCreatorUid()!=host.getApplicationInfo().uid)throw new SecurityException("bad tap");
        tap=next;
        promoted=Build.VERSION.SDK_INT>=36&&options.getBoolean("promoted");
        simplified=options.getBoolean("simplified");
        String language=options.getString("language");
        if(language==null||language.isEmpty())language=AppLocale.language();
        if(language==null||language.isEmpty())language=System.getenv("SCRIPT_LANG");
        english="en".equalsIgnoreCase(language);
        russian="ru".equalsIgnoreCase(language);
        watchOwner(options.getBinder("owner"));
        return true;
    }
    private static String text(JSONObject data,String field) {
        String s=data.optString(field,"").replace('\n',' ').replace('\r',' ').trim();
        return s.length()<=96?s:s.substring(0,96);
    }
    private static Bitmap roundAppIcon(Bitmap src) {
        final int size = 96;
        Bitmap out = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888);
        android.graphics.Canvas c = new android.graphics.Canvas(out);
        android.graphics.RectF rect = new android.graphics.RectF(1f, 1f, size - 1f, size - 1f);
        android.graphics.Path clip = new android.graphics.Path();
        clip.addRoundRect(rect, 24f, 24f, android.graphics.Path.Direction.CW);
        c.save();
        c.clipPath(clip);
        android.graphics.Paint p = new android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG | android.graphics.Paint.FILTER_BITMAP_FLAG);
        c.drawBitmap(src, null, rect, p);
        c.restore();
        android.graphics.Paint border = new android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG);
        border.setStyle(android.graphics.Paint.Style.STROKE);
        border.setStrokeWidth(2f);
        border.setColor(0x2e808080);
        c.drawRoundRect(rect, 24f, 24f, border);
        return out;
    }
    private void icon(JSONObject data, boolean visible) {
        String kind = data.optString("kind");
        String pkg = data.optString("pkg");
        int user = data.optInt("iconUser", -1);
        long revision = data.optLong("iconRevision", 0);
        String next = kind + ":" + user + ":" + pkg;
        boolean changed = !next.equals(item);
        if (changed) {
            item = next;
            iconRevision = -1;
            savedImage = "";
            itemIcon = null;
            itemBitmap = null;
            deliveredIcon = null;
            iconRetry.reset();
        }
        if (!("app".equals(kind) || "restore_app".equals(kind))
                || user < 0 || user > 99999 || pkg.isEmpty() || pkg.length() > 265) return;
        String image = data.optString("icon");
        if (revision != iconRevision) {
            iconRevision = revision;
            savedImage = "";
            iconRetry.reset();
        }
        if ("restore_app".equals(kind) && data.has("icon") && image.length() <= 262144
                && !image.equals(savedImage)) {
            savedImage = image;
            iconRetry.reset();
        }
        if (!visible || iconRetry.resolved()
                || !iconRetry.begin(android.os.SystemClock.elapsedRealtime())) return;
        Bitmap bmp = null;
        if (!savedImage.isEmpty()) {
            try {
                byte[] bytes = Base64.decode(savedImage, Base64.DEFAULT);
                BitmapFactory.Options opts = new BitmapFactory.Options();
                opts.inJustDecodeBounds = true;
                BitmapFactory.decodeByteArray(bytes, 0, bytes.length, opts);
                if (opts.outWidth > 0 && opts.outWidth <= 512 && opts.outHeight > 0 && opts.outHeight <= 512)
                    bmp = BitmapFactory.decodeByteArray(bytes, 0, bytes.length);
            } catch (RuntimeException ignored) { /* try the exact installed user below */ }
        }
        try {
            if (bmp == null) {
                Object pm = HiddenApiServices.interfaceService("package", "android.content.pm.IPackageManager$Stub");
                android.content.pm.ApplicationInfo app = AppListReturn.iconInfo(pm, user, pkg);
                if (app == null || app.uid < 0 || app.icon == 0) return;
                android.content.pm.PackageManager manager = host.getPackageManager();
                android.graphics.drawable.Drawable dr;
                try { dr = manager.getDrawable(pkg, app.icon, app); }
                catch (RuntimeException unavailable) { dr = null; }
                if (dr == null) {
                    // A system process may lack the OEM application drawable cache.
                    // Use a non-default density to bypass it, with the same verified owner.
                    android.content.res.Resources res = manager.getResourcesForApplication(app);
                    for (int density : new int[]{android.util.DisplayMetrics.DENSITY_XHIGH,
                            android.util.DisplayMetrics.DENSITY_HIGH, android.util.DisplayMetrics.DENSITY_LOW}) {
                        if (density == res.getDisplayMetrics().densityDpi) continue;
                        try { dr = res.getDrawableForDensity(app.icon, density, null); }
                        catch (RuntimeException unavailable) { continue; }
                        if (dr != null) break;
                    }
                }
                if (dr == null) return;
                bmp = Bitmap.createBitmap(96, 96, Bitmap.Config.ARGB_8888);
                dr.setBounds(0, 0, 96, 96);
                dr.draw(new android.graphics.Canvas(bmp));
            }
            Bitmap tile = roundAppIcon(bmp);
            itemIcon = Icon.createWithBitmap(tile);
            itemBitmap = tile;
            iconRetry.success();
        } catch (Exception | LinkageError ignored) { /* keep same-owner artwork on transient errors */ }
    }
    private Notification build(JSONObject frame) throws Exception {
        JSONObject d=frame.getJSONObject("data");
        int pct=Math.min(99,Math.max(0,d.optInt("pct",0)));
        boolean restore=frame.optString("mode").equals("restore");
        boolean remote=frame.optBoolean("remote",false)||d.optBoolean("remote",false);
        boolean stopping=frame.optBoolean("stopping");
        int accent=stopping?0xff64748b:(restore?0xff10b981:0xff277af7);
        String liveLanguage=AppLocale.language();
        if(liveLanguage!=null) {
            english="en".equals(liveLanguage);
            russian="ru".equals(liveLanguage);
            simplified="zh-Hans".equals(liveLanguage);
        }
        String title=russian?(restore?"Восстановление":"Бэкап"):english?(restore?"Restore":"Backup"):(restore?(simplified?"恢复":"還原"):(simplified?"备份":"備份"));
        if(stopping)title=russian?"Остановка":english?"Stopping":(simplified?"正在停止":"正在停止");
        String app=text(d,"app"),count=text(d,"count"),speed=text(d,"speed");
        if(!app.isEmpty())title+=" · "+app;
        StringBuilder body=new StringBuilder();
        if(pct>0||!count.isEmpty())body.append(pct).append('%');
        if(!speed.isEmpty()){if(body.length()>0)body.append(" · ");body.append(speed);}
        int eta=d.optInt("etaSec",0);
        if(eta>0){if(body.length()>0)body.append(" · ");body.append(String.format(Locale.ROOT,"%02d:%02d",eta/60,eta%60));}
        if(body.length()==0)body.append(russian?"Выполняется":english?"Processing":(simplified?"正在处理":"正在處理"));
        Notification.Builder b=new Notification.Builder(host,"task-live-updates-v1")
            .setContentIntent(tap).setSmallIcon(small).setColor(accent)
            .setContentTitle(title).setContentText(body.toString()).setOngoing(true)
            .setOnlyAlertOnce(true).setCategory(Notification.CATEGORY_PROGRESS);
        StringBuilder sub=new StringBuilder();
        if(!count.isEmpty())sub.append(count);
        if(remote){
            if(sub.length()>0)sub.append(" · ");
            sub.append(russian?"Сервер":english?"Remote":(simplified?"远程":"遠端"));
        }
        if(sub.length()>0)b.setSubText(sub.toString());
        if(itemIcon!=null)b.setLargeIcon(itemIcon);
        if(promoted) {
            try { return Modern.build(b,pct,restore,remote,stopping); }
            catch(LinkageError|RuntimeException unsupported){promoted=false;}
        }
        return b.setProgress(100,pct,pct==0).build();
    }
    private static final class Modern {
        private static final Icon TRACKER_BACKUP=tracker(0xff38bdf8,0xff2563eb);
        private static final Icon TRACKER_RESTORE=tracker(0xff34d399,0xff059669);
        private static final Icon TRACKER_STOP=tracker(0xff94a3b8,0xff475569);
        private static final Icon END_PHONE=endpointIcon("phone");
        private static final Icon END_DRIVE=endpointIcon("drive");
        private static final Icon END_CLOUD=endpointIcon("cloud");
        private static final Icon END_STOP=endpointIcon("stop");

        private static Icon tracker(int topColor,int bottomColor){
            final float size=48f;
            Bitmap image=Bitmap.createBitmap(48,48,Bitmap.Config.ARGB_8888);
            android.graphics.Canvas c=new android.graphics.Canvas(image);
            android.graphics.Paint p=new android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG);
            p.setShader(new android.graphics.LinearGradient(
                0f,0f,size,size,topColor,bottomColor,android.graphics.Shader.TileMode.CLAMP));
            c.drawCircle(size/2f,size/2f,size*.44f,p);
            p.setShader(null);
            // Dual subtle ring so the badge reads crisply on both light and dark notification cards.
            p.setStyle(android.graphics.Paint.Style.STROKE);
            p.setStrokeWidth(2.4f);
            p.setColor(0xdcffffff);
            c.drawCircle(size/2f,size/2f,size*.44f,p);
            p.setStrokeWidth(1f);
            p.setColor(0x28000000);
            c.drawCircle(size/2f,size/2f,size*.47f,p);
            p.setStyle(android.graphics.Paint.Style.FILL);
            p.setColor(0xffffffff);
            android.graphics.Path bolt=new android.graphics.Path();
            bolt.moveTo(size*.55f,size*.18f);
            bolt.lineTo(size*.30f,size*.53f);
            bolt.lineTo(size*.48f,size*.53f);
            bolt.lineTo(size*.42f,size*.82f);
            bolt.lineTo(size*.70f,size*.46f);
            bolt.lineTo(size*.52f,size*.46f);
            bolt.close();
            c.drawPath(bolt,p);
            return Icon.createWithBitmap(image);
        }

        private static Icon endpointIcon(String kind){
            final int size=36;
            Bitmap image=Bitmap.createBitmap(size,size,Bitmap.Config.ARGB_8888);
            android.graphics.Canvas c=new android.graphics.Canvas(image);
            android.graphics.Paint bg=new android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG);
            bg.setColor(0x2464748b);
            c.drawRoundRect(new android.graphics.RectF(2f,2f,size-2f,size-2f),9f,9f,bg);
            android.graphics.Paint st=new android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG);
            st.setStyle(android.graphics.Paint.Style.STROKE);
            st.setStrokeCap(android.graphics.Paint.Cap.ROUND);
            st.setStrokeJoin(android.graphics.Paint.Join.ROUND);
            st.setStrokeWidth(2.4f);
            st.setColor(0xff64748b);
            if("phone".equals(kind)){
                c.drawRoundRect(new android.graphics.RectF(11f,7f,25f,29f),3.2f,3.2f,st);
                c.drawLine(16f,25f,20f,25f,st);
            } else if("drive".equals(kind)){
                c.drawRoundRect(new android.graphics.RectF(8f,9f,28f,16.5f),2.5f,2.5f,st);
                c.drawRoundRect(new android.graphics.RectF(8f,19.5f,28f,27f),2.5f,2.5f,st);
                c.drawPoint(12.5f,12.8f,st);
                c.drawPoint(12.5f,23.2f,st);
            } else if("cloud".equals(kind)){
                android.graphics.Path path=new android.graphics.Path();
                path.moveTo(11f,25f);
                path.lineTo(25f,25f);
                path.cubicTo(29f,25f,29.5f,19f,25.5f,18.2f);
                path.cubicTo(25.2f,12.5f,17.5f,11f,14.8f,15.5f);
                path.cubicTo(10f,15f,7.5f,20f,11f,25f);
                c.drawPath(path,st);
            } else {
                c.drawRoundRect(new android.graphics.RectF(11f,11f,25f,25f),2.5f,2.5f,st);
            }
            return Icon.createWithBitmap(image);
        }

        static Notification build(Notification.Builder b,int pct,boolean restore,boolean remote,boolean stopping) {
            int c0=stopping?0xff475569:(restore?0xff047857:0xff1d4ed8);
            int c1=stopping?0xff64748b:(restore?0xff10b981:0xff2563eb);
            int c2=stopping?0xff94a3b8:(restore?0xff34d399:0xff06b6d4);
            Icon startIco=stopping?END_PHONE:(restore?(remote?END_CLOUD:END_DRIVE):END_PHONE);
            Icon endIco=stopping?END_STOP:(restore?END_PHONE:(remote?END_CLOUD:END_DRIVE));
            Notification.ProgressStyle style=new Notification.ProgressStyle()
                .setStyledByProgress(true)
                .setProgressTrackerIcon(stopping?TRACKER_STOP:(restore?TRACKER_RESTORE:TRACKER_BACKUP))
                .setProgressStartIcon(startIco)
                .setProgressEndIcon(endIco)
                .addProgressSegment(new Notification.ProgressStyle.Segment(33).setColor(c0))
                .addProgressSegment(new Notification.ProgressStyle.Segment(34).setColor(c1))
                .addProgressSegment(new Notification.ProgressStyle.Segment(33).setColor(c2))
                .addProgressPoint(new Notification.ProgressStyle.Point(33).setColor(c1))
                .addProgressPoint(new Notification.ProgressStyle.Point(67).setColor(c2));
            if(pct==0)style.setProgressIndeterminate(true);else style.setProgress(pct);
            b.setShortCriticalText(pct==0?"...":(stopping?"■ "+pct+"%":pct+"%"));
            b.getExtras().putBoolean("android.requestPromotedOngoing",true);
            return b.setStyle(style).build();
        }
    }
    private void send(Notification n) {
        if(!viaHost) {
            try { manager.notifyAsPackage(PKG,tag,ID,n);posted=true;return; }
            catch(RuntimeException|LinkageError e){viaHost=true;System.err.println("LIVE_UPDATE host fallback "+e.getClass().getSimpleName());}
        }
        call("live-post",n);
        posted=true;
    }
    private synchronized void close() {
        closed = true;
        notifyAll();
        trace("closed");
        stopNative();
        updatePill(null, false);
        if (owner != null) {
            try { owner.unlinkToDeath(watch, 0); }
            catch (java.util.NoSuchElementException alreadyDead) { /* death raced EOF */ }
        }
        cancel();
    }
    private void cancel() {
        if(!posted)return;
        try {
            if(!viaHost){manager.cancelAsPackage(PKG,tag,ID);return;}
        }catch(RuntimeException|LinkageError ignored){}
        call("live-cancel",null);
    }
    static void stream(java.io.InputStream in, java.io.OutputStream out) throws Exception {
        RootLiveUpdates live = new RootLiveUpdates(GuardLifecycle.hostUser());
        java.io.DataInputStream data = new java.io.DataInputStream(in);
        try {
            out.write("OK\n".getBytes(StandardCharsets.US_ASCII));
            out.flush();
            live.trace("resident");
            for (;;) {
                int size;
                try { size = data.readInt(); }
                catch (java.io.EOFException done) { break; }
                if (size <= 0 || size > 512 * 1024) throw new java.io.IOException("invalid live frame");
                live.frame(new String(DaemonBootstrap.readExactly(data, size), StandardCharsets.UTF_8));
            }
        } finally {
            live.close();
        }
    }

    public static void main(String[] args) throws Exception {
        if(android.os.Process.myUid()!=0||args.length!=1)throw new SecurityException();
        RootLiveUpdates live=new RootLiveUpdates(Integer.parseInt(args[0]));
        try(BufferedReader input=new BufferedReader(new InputStreamReader(System.in,StandardCharsets.UTF_8))){
            String line;
            while ((line = input.readLine()) != null) live.frame(line);
        } finally { live.close(); }
    }
}
