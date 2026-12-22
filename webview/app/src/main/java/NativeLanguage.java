package io.github.yawasau.speedbackup.webview;
import android.content.Context;
import java.util.Locale;
/** App language synced with system locale by default (zh-Hans, zh-Hant, or en for all other locales). */
public final class NativeLanguage {
    public static String systemDefault(){
        Locale loc=Locale.getDefault();
        if(loc==null)return "en";
        String lang=loc.getLanguage();
        if("ru".equalsIgnoreCase(lang))return "ru";
        if(!"zh".equalsIgnoreCase(lang))return "en";
        String script=loc.getScript();
        String country=loc.getCountry();
        if("Hant".equalsIgnoreCase(script)||"TW".equalsIgnoreCase(country)||"HK".equalsIgnoreCase(country)||"MO".equalsIgnoreCase(country))return "zh-Hant";
        return "zh-Hans";
    }
    private static volatile String current=systemDefault();
    public static String normalize(String value){
        String choice=preference(value);
        return "auto".equals(choice)?systemDefault():choice;
    }
    // Keep the preference separate from the currently resolved locale.
    public static String preference(String value){
        if("zh-Hans".equals(value)||"zh-CN".equalsIgnoreCase(value)||"1".equals(value))return "zh-Hans";
        if("zh-Hant".equals(value)||"zh-TW".equalsIgnoreCase(value)||"0".equals(value))return "zh-Hant";
        if("en".equalsIgnoreCase(value)||"2".equals(value))return "en";
        if("ru".equalsIgnoreCase(value)||"3".equals(value))return "ru";
        return "auto";
    }
    // Startup and :guardian read the same selection as the UI. A previously
    // resolved locale cannot distinguish a manual choice from Follow system.
    public static String saved(Context context){
        NativeAppearance appearance=new NativeAppearance(context);
        appearance.loadLocal();
        return normalize(appearance.getValues().get("language"));
    }
    public static void set(String value){current=normalize(value);}
    public static String get(){return current;}
    // The first Activity frame can draw before the model worker loads i18n/OpenCC.
    public static String openingText(){
        if("ru".equals(current))return "Открытие…";
        if("en".equals(current))return "Opening…";
        return "zh-Hans".equals(current) ? "正在打开…" : "正在開啟…";
    }
    public static String text(Context context,String value){return NativeCatalog.Companion.get(context).text(value,current);}
}
