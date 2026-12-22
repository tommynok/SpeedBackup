package io.github.yawasau.speedbackup.notifications;

import java.util.function.UnaryOperator;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Parse only schedule result fields. Never translate a timestamp or exit code. */
public final class ScheduleText {
    private ScheduleText() {}
    private static final Pattern RESULT = Pattern.compile(
            "^((?:\\d{4}[-/]\\d{2}[-/]\\d{2} )?\\d{2}:\\d{2} )?(.+?)(?:（(-?\\d+)）)?$");
    private static final Pattern BATTERY = Pattern.compile(
            "^(未充電，且)?當時電量 (\\d{1,3})%，須高於 (\\d{1,3})%$");

    public static String format(String message, String language, UnaryOperator<String> translate) {
        if (message == null || message.length() > 200) return message;
        Matcher result = RESULT.matcher(message.trim());
        if (!result.matches()) return translate.apply(message);
        String body = result.group(2);
        String prefix = result.group(1) == null ? "" : result.group(1);
        String code = result.group(3);
        String text;
        if (body.startsWith("已略過，")) {
            String reason = body.substring("已略過，".length());
            Matcher battery = BATTERY.matcher(reason);
            String detail;
            if (battery.matches()) {
                String key = battery.group(1) == null
                        ? "當時電量 {0}%，須高於 {1}%" : "未充電，且當時電量 {0}%，須高於 {1}%";
                detail = translate.apply(key).replace("{0}", battery.group(2)).replace("{1}", battery.group(3));
            } else {
                detail = translate.apply(reason);
            }
            text = translate.apply("已略過，{0}").replace("{0}", detail);
        } else {
            text = translate.apply(body);
        }
        return prefix + text + (code == null ? "" :
                "en".equalsIgnoreCase(language) ? " (" + code + ")" : "（" + code + "）");
    }
}
