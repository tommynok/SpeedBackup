package com.xayah.dex;

import android.app.AppOpsManager;
import android.app.KeyguardManager;
import android.content.Context;
import android.graphics.*;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.Icon;
import android.hardware.display.DisplayManager;
import android.os.*;
import android.text.TextPaint;
import android.text.TextUtils;
import android.view.*;
import java.util.Locale;
import org.json.JSONObject;

/** Owned by one authenticated console stream, independent of the notification binder. */
final class DaemonTaskPill {
    private static final String HOST = "io.github.yawasau.speedbackup.webview";
    private static final String OP = AppOpsManager.OPSTR_SYSTEM_ALERT_WINDOW;
    private static final int TYPE = WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY;
    private static volatile boolean windowUnsupported;
    private final Context context;
    private final int uid;
    private final RootLiveUpdates.PillLease lease;
    private final Runnable dismiss;
    private final java.util.function.Consumer<DaemonTaskPill> fallback;
    private final HandlerThread thread = new HandlerThread("sb-task-pill");
    private final Handler ui;
    private final AppOpsManager ops;
    private final AppOpsManager.OnOpChangedListener watcher;
    private volatile boolean closed;
    private boolean watching, hidden;
    private WindowManager manager;
    private WindowManager.LayoutParams params;
    private Pill view;

    static boolean supported() { return !windowUnsupported && Build.VERSION.SDK_INT >= 28; }

    DaemonTaskPill(Context context, int uid, RootLiveUpdates.PillLease lease, Runnable dismiss,
            java.util.function.Consumer<DaemonTaskPill> fallback) {
        this.context = context;
        this.uid = uid;
        this.lease = lease;
        this.dismiss = dismiss;
        this.fallback = fallback;
        ops = context.getSystemService(AppOpsManager.class);
        thread.setDaemon(true);
        thread.setUncaughtExceptionHandler((unused, failure) -> {
            try { hide(); } catch (RuntimeException ignored) { }
            if (!closed) fallback.accept(this);
        });
        thread.start();
        ui = new Handler(thread.getLooper());
        watcher = (op, pkg) -> ui.post(() -> {
            try { if (!granted()) hide(); } catch (RuntimeException e) { hide(); }
        });
    }

    private boolean granted() {
        return ops.checkOpNoThrow(OP, uid, HOST) == AppOpsManager.MODE_ALLOWED;
    }

    void update(JSONObject frame, Icon icon) {
        if (closed) return;
        ui.post(() -> {
            if (closed || hidden || lease.dismissed) return;
            try {
                if (view == null) {
                    if (!AppListReturn.pillHost(uid) || !granted()) { hide(); return; }
                    ops.startWatchingMode(OP, HOST, watcher);
                    watching = true;
                    if (!granted()) { hide(); return; }
                    open();
                }
                if (view != null) view.update(frame, icon);
            } catch (Exception | LinkageError e) {
                // Never substitute a system window, alternate UID or privileged surface.
                String reason = String.valueOf(e.getMessage());
                if (e instanceof WindowManager.BadTokenException ||
                        reason.contains("Unknown pid") || reason.contains("ApplicationSharedMemory")) {
                    windowUnsupported = true;
                }
                android.util.Log.i("SpeedBackupPill", "guardian fallback " + e.getClass().getSimpleName()
                        + (reason.contains("Unknown pid") ? " unregistered-process" :
                           reason.contains("ApplicationSharedMemory") ? " missing-window-runtime" : ""));
                hide();
                if (!closed) fallback.accept(this);
            }
        });
    }

    private void open() {
        Display display = context.getSystemService(DisplayManager.class).getDisplay(Display.DEFAULT_DISPLAY);
        Context target = context.createDisplayContext(display);
        if (Build.VERSION.SDK_INT >= 30) target = target.createWindowContext(TYPE, null);
        manager = target.getSystemService(WindowManager.class);
        Pill next = new Pill(target);
        params = new WindowManager.LayoutParams(next.dp(244), next.dp(40), TYPE,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE, PixelFormat.TRANSLUCENT);
        params.packageName = "root";
        params.setTitle("SpeedBackup Task Pill");
        params.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
        params.y = next.dp(48);
        manager.addView(next, params);
        view = next;
        android.util.Log.i("SpeedBackupPill", "native attached");
    }

    private void hide() {
        hidden = true;
        if (view != null) {
            try { manager.removeViewImmediate(view); } catch (RuntimeException ignored) { }
            view = null;
        }
        if (watching) {
            try { ops.stopWatchingMode(watcher); } catch (RuntimeException ignored) { }
            watching = false;
        }
    }

    void close() {
        closed = true;
        if (!ui.post(() -> { try { hide(); } finally { thread.quitSafely(); } })) thread.quitSafely();
    }

    private void resume() {
        try {
            if (closed || !granted()
                    || context.getSystemService(KeyguardManager.class).isDeviceLocked()) return;
            AppListReturn.openPillHost(uid);
        } catch (Exception | LinkageError e) {
            android.util.Log.w("SpeedBackupPill", "launcher unavailable");
        }
    }

    private final class Pill extends View {
        final float density;
        final TextPaint paint = new TextPaint(Paint.ANTI_ALIAS_FLAG);
        final RectF rect = new RectF();
        final int slop;
        boolean expanded, moved, restore, stopping;
        float downX, downY;
        int baseX, baseY, percent;
        String name="", count="", speed="", size="", eta="";
        Icon source;
        Drawable image;
        Pill(Context target) {
            super(target);
            density = getResources().getDisplayMetrics().density;
            slop = ViewConfiguration.get(target).getScaledTouchSlop();
            setFilterTouchesWhenObscured(true);
            setContentDescription("SpeedBackup");
        }
        int dp(float v) { return Math.round(v * density); }
        String local(String tw, String cn, String en) {
            String lang = AppLocale.language();
            return "en".equals(lang) ? en : "zh-Hans".equals(lang) ? cn : tw;
        }
        String field(JSONObject data, String key) {
            String value = data.optString(key, "").replace('\n',' ').replace('\r',' ').trim();
            return value.substring(0, Math.min(value.length(), 96));
        }
        void update(JSONObject frame, Icon icon) {
            JSONObject data = frame.optJSONObject("data");
            if (data == null) return;
            restore = "restore".equals(frame.optString("mode"));
            stopping = frame.optBoolean("stopping");
            name = field(data, "app");
            count = field(data, "count");
            speed = field(data, "speed");
            size = field(data, "size");
            int secs = data.optInt("etaSec", -1);
            eta = secs < 0 ? "—" : String.format(Locale.ROOT, "%02d:%02d", secs / 60, secs % 60);
            percent = Math.min(99, Math.max(0, data.optInt("pct")));
            if (source != icon) {
                source = icon;
                try { image = icon == null ? null : icon.loadDrawable(context); }
                catch (RuntimeException e) { image = null; }
            }
            setContentDescription("SpeedBackup " + name + " " + percent + "% " + speed);
            invalidate();
        }
        void box(Canvas c, float x, float y, float w, float h, float radius, int color) {
            paint.setColor(color);
            rect.set(x, y, x + w, y + h);
            c.drawRoundRect(rect, radius, radius, paint);
        }
        void text(Canvas c, String value, float x, float y, float w, float sp, int color) {
            paint.setColor(color);
            paint.setTextSize(sp);
            paint.setTypeface(Typeface.DEFAULT_BOLD);
            c.drawText(TextUtils.ellipsize(value.isEmpty() ? "—" : value, paint, w, TextUtils.TruncateAt.END).toString(), x, y, paint);
        }
        @Override protected void onDraw(Canvas c) {
            c.save();
            c.scale(density, density);
            float w = getWidth()/density, h = getHeight()/density;
            int accent = stopping ? 0xff94a3b8 : restore ? 0xff36d399 : 0xff65acff;
            int white = 0xfff8fafc, muted = 0xffadbacc;
            box(c,0,0,w,h,expanded ? 18 : 20,0xf2121924);
            String mode = stopping ? local("正在停止","正在停止","Stopping") :
                    restore ? local("還原","还原","Restore") : local("備份","备份","Backup");
            int top = expanded ? 40 : 6;
            box(c,8,top,28,28,14,0xff2a3548);
            if (image != null) {
                image.setBounds(13,top+5,31,top+23);
                image.draw(c);
            } else text(c,"SB",14,top+18,20,10,accent);
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(2);
            c.drawArc(rect,-90,3.6f*percent,false,paintWithColor(accent));
            paint.setStyle(Paint.Style.FILL);
            if (!expanded) {
                text(c,name.isEmpty()?mode:name,44,24,w-160,12,white);
                text(c,percent+"%",w-112,24,34,11,muted);
                text(c,speed,w-76,24,71,11,accent);
            } else {
                text(c,mode,14,24,w-70,13,accent);
                text(c,percent+"%",w-50,24,46,14,white);
                text(c,name,44,58,w-142,14,white);
                text(c,count,w-86,58,76,11,muted);
                box(c,13,77,w-26,5,3,0xff344052);
                box(c,13,77,(w-26)*percent/100,5,3,accent);
                float col=(w-24)/3;
                String[] labels={local("即時速率","即时速率","Speed"),local("已處理","已处理","Processed"),local("預估剩餘","预计剩余","Remaining")};
                String[] stats={speed,size,eta};
                String[] actions={local("返回應用","返回应用","Open app"),local("收合","收合","Collapse"),local("隱藏","隐藏","Hide")};
                for(int i=0;i<3;i++){
                    float x=12+i*col;
                    text(c,labels[i],x+3,104,col-5,10,muted);
                    text(c,stats[i],x+3,122,col-5,12,white);
                    box(c,x,138,col-4,34,10,i==0?0xff204463:0xff263142);
                    text(c,actions[i],x+10,159,col-16,11,white);
                }
            }
            c.restore();
        }
        Paint paintWithColor(int color) { paint.setColor(color); return paint; }
        void layoutPill() {
            android.util.DisplayMetrics metrics = getResources().getDisplayMetrics();
            params.width = Math.min(metrics.widthPixels, dp(expanded ? 308 : 244));
            params.height = dp(expanded ? 184 : 40);
            int max = Math.max(0,(metrics.widthPixels-params.width)/2);
            params.x = Math.max(-max, Math.min(max,params.x));
            params.y = Math.max(0, Math.min(params.y,metrics.heightPixels-params.height-dp(60)));
            manager.updateViewLayout(this,params);
        }
        @Override public boolean onTouchEvent(MotionEvent e) {
            if (closed || hidden || e.getPointerCount()!=1) return false;
            switch(e.getActionMasked()){
                case MotionEvent.ACTION_DOWN:
                    baseX=params.x; baseY=params.y; downX=e.getRawX(); downY=e.getRawY(); moved=false; return true;
                case MotionEvent.ACTION_MOVE:
                    int dx=(int)(e.getRawX()-downX),dy=(int)(e.getRawY()-downY);
                    if(Math.abs(dx)>slop||Math.abs(dy)>slop)moved=true;
                    if(moved){params.x=baseX+dx; params.y=baseY+dy; layoutPill();}
                    return true;
                case MotionEvent.ACTION_UP:
                    if(moved)return true;
                    if(!expanded){expanded=true;layoutPill();}
                    else if(e.getY()>=dp(138)&&e.getY()<=dp(172)){
                        float col=(getWidth()-dp(24))/3f;
                        float x=e.getX()-dp(12);
                        if(x>=0 && x<3*col && x%col<col-dp(4)){
                            int btn=(int)(x/col);
                            if(btn==0)resume();
                            else if(btn==1){expanded=false;layoutPill();}
                            else { lease.dismissed = true; hide(); dismiss.run(); }
                        }
                    }
                    return true;
                default:return false;
            }
        }
    }
}
