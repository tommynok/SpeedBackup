package com.xayah.dex;

import android.content.Context;
import android.content.pm.PackageManager;
import android.content.res.Configuration;

import java.util.Locale;

final class PackageManagerUtil {
    private PackageManagerUtil() {
    }

    static PackageManagerWithLocale getPackageManager(Context context) {
        Locale locale = AppLocale.label();
        return new PackageManagerWithLocale(getPackageManager(context, locale), locale);
    }

    // Android's process-wide PackageManager text cache is keyed by package
    // and resource ID only. Read the localized resources of the captured PM.
    static CharSequence label(PackageManager pm, android.content.pm.ApplicationInfo app) {
        if (app.nonLocalizedLabel != null) return app.nonLocalizedLabel;
        if (app.labelRes != 0) {
            try {
                return pm.getResourcesForApplication(app).getText(app.labelRes).toString().trim();
            } catch (PackageManager.NameNotFoundException | RuntimeException ignored) {
                // Preserve framework fallback for missing or inaccessible resources.
            }
        }
        return app.loadLabel(pm);
    }

    static PackageManager getPackageManager(Context context, Locale locale) {
        if (locale == null) {
            return context.getPackageManager();
        }
        Configuration configuration = new Configuration(context.getResources().getConfiguration());
        configuration.setLocale(locale);
        return context.createConfigurationContext(configuration).getPackageManager();
    }

    record PackageManagerWithLocale(PackageManager packageManager, Locale locale) {
    }
}
