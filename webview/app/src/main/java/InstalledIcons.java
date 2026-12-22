package io.github.yawasau.speedbackup.webview;

import android.content.Context;
import android.content.pm.ApplicationInfo;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.os.IBinder;
import android.os.Parcel;
import android.os.SystemClock;
import android.util.LruCache;

/** DEX selects the target user's ApplicationInfo. The APK renders its Android resources. */
final class InstalledIcons {
    private static final class Tile {
        final byte[] png;
        final long time=SystemClock.elapsedRealtime();
        Tile(byte[] png){this.png=png;}
    }
    private static final LruCache<String,Tile> tiles=new LruCache<String,Tile>(4*1024*1024){
        protected int sizeOf(String key,Tile value){return value.png.length+128;}
    };
    private static final LruCache<Tile,Bitmap> decoded=new LruCache<Tile,Bitmap>(1024*1024){
        protected int sizeOf(Tile key,Bitmap value){return key.png.length+value.getAllocationByteCount()+128;}
    };
    static synchronized Bitmap cachedBitmap(int user,String pkg){
        if(session==null||user<0||pkg.isEmpty())return null;
        Tile tile=tiles.get(user+":"+pkg);
        return tile!=null&&SystemClock.elapsedRealtime()-tile.time<60000?decoded.get(tile):null;
    }
    private static IBinder session;
    static synchronized void attach(IBinder next){if(session!=next){tiles.evictAll();decoded.evictAll();session=next;}}
    static synchronized void detach(IBinder old){if(session==old)attach(null);}
    static byte[] fromInfo(IBinder owner,Context context,ApplicationInfo app){
        byte[] png=render(context,app);
        synchronized(InstalledIcons.class){
            if(session!=owner)return null;
            if(png!=null)tiles.put(app.uid/100000+":"+app.packageName,new Tile(png));
        }
        return png;
    }
    static Bitmap bitmap(Context context,int user,String pkg){
        if(user<0||pkg.isEmpty())return null;
        IBinder owner;byte[] png;
        synchronized(InstalledIcons.class){
            owner=session;if(owner==null)return null;
            Tile tile=tiles.get(user+":"+pkg);
            png=tile!=null&&SystemClock.elapsedRealtime()-tile.time<60000?tile.png:null;
        }
        if(png==null){
            Parcel request=Parcel.obtain(),reply=Parcel.obtain();
            try{
                request.writeInterfaceToken("speedbackup.webview.v1");request.writeInt(user);request.writeString(pkg);
                if(!owner.transact(10,request,reply,0))return null;
                reply.readException();if(reply.readInt()!=1)return null;
                ApplicationInfo app=ApplicationInfo.CREATOR.createFromParcel(reply);
                if(app.uid/100000!=user||!pkg.equals(app.packageName))return null;
                png=fromInfo(owner,context,app);
            }catch(android.os.RemoteException|RuntimeException unavailable){return null;}
            finally{request.recycle();reply.recycle();}
        }
        if(png==null)return null;
        Bitmap result=BitmapFactory.decodeByteArray(png,0,png.length);
        synchronized(InstalledIcons.class){
            if(session!=owner)return null;
            Tile tile=tiles.get(user+":"+pkg);
            if(result!=null&&tile!=null&&tile.png==png)decoded.put(tile,result);
        }
        return result;
    }
    private static byte[] render(android.content.Context context,android.content.pm.ApplicationInfo app){
        android.graphics.Bitmap bitmap=null;
        try{
            // ApplicationInfo comes from root's exact target-user query. Never fall back
            // to the foreground user's package lookup for a missing profile package.
            android.graphics.drawable.Drawable icon=context.getPackageManager().getApplicationIcon(app);
            if(icon==null)return null;
            for(int size:new int[]{128,64}){
                bitmap=android.graphics.Bitmap.createBitmap(size,size,android.graphics.Bitmap.Config.ARGB_8888);
                icon.setBounds(0,0,size,size);icon.draw(new android.graphics.Canvas(bitmap));
                java.io.ByteArrayOutputStream bytes=new java.io.ByteArrayOutputStream();
                if(bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG,100,bytes)&&bytes.size()<=32768)return bytes.toByteArray();
                bitmap.recycle();bitmap=null;
            }
        }catch(Throwable e){android.util.Log.w("SpeedBackupIcons","APK icon unavailable: "+e.getClass().getSimpleName());}
        finally{if(bitmap!=null)bitmap.recycle();}
        return null;
    }
}
