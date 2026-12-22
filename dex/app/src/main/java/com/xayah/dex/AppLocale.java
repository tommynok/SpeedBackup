package com.xayah.dex;

import java.util.Locale;

class AppLocale {
    private record State(Locale label, String language) {}
    private static volatile State current = new State(parse(System.getenv("APP_LABEL_LOCALE")),
            System.getenv("SPEEDBACKUP_UI_LANGUAGE"));

    static Locale label() { return current.label(); }
    static String language() { return current.language(); }

    static boolean update(String language, String tag) {
        if (!("en".equals(language) || "ru".equals(language) || "zh-Hant".equals(language) || "zh-Hans".equals(language))
                || tag == null || tag.length() > 96 || !tag.matches("[A-Za-z0-9_-]+")) return false;
        Locale locale = Locale.forLanguageTag(tag.replace('_', '-'));
        if (locale.getLanguage().isEmpty()) return false;
        current = new State(locale, language);
        return true;
    }

    static Locale parse(String value) {
        if (value == null || value.trim().isEmpty()) {
            return null;
        }

        Locale locale = Locale.forLanguageTag(value.trim().replace('_', '-'));
        for (String language : Locale.getISOLanguages()) {
            if (language.equals(locale.getLanguage())) {
                return locale;
            }
        }
        return null;
    }
}
