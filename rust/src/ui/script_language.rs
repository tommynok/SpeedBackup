//! Native output language selection.
use std::io::{self, Write};
pub(crate) fn selection<'a>(setting: &str, locale: &'a str) -> (&'static str, &'static str, &'a str, bool) {
    let locale = locale.split(',').next().unwrap_or_default().trim();
    let tw = ("TW", "zh-TW", "zh-TW", false);
    let cn = ("CN", "zh-CN", "zh-CN", false);
    let en = ("EN", "en", "en", false);
    let ru = ("RU", "ru", "ru", false);
    // Empty is the persisted "follow system" selection, including on upgrades.
    // Explicit choices take precedence over the system locale.
    match setting {
        "0" | "zh-Hant" | "zh-TW" => tw,
        "1" | "zh-Hans" | "zh-CN" => cn,
        "2" | "en" | "EN" => en,
        "3" | "ru" | "RU" => ru,
        _ if [
            "zh-Hant", "zh_Hant", "zh-TW", "zh_TW", "zh-HK", "zh_HK", "zh-MO", "zh_MO",
        ]
        .iter()
        .any(|s| locale.starts_with(s)) =>
        {
            tw
        }
        _ if locale.starts_with("zh") => cn,
        _ if locale.starts_with("ru") => ru,
        _ => (
            "EN",
            "en",
            if locale.is_empty() || locale.chars().any(char::is_control) {
                "en-US"
            } else {
                locale
            },
            !locale.starts_with("en"),
        ),
    }
}

fn execute(args: &[String]) -> io::Result<()> {
    match args {
        [op, setting, socket] if op == "locale" => {
            let locale = if matches!(setting.as_str(), "0" | "1" | "2" | "3" | "en" | "EN" | "ru" | "RU") {
                String::new()
            } else {
                crate::android_settings::locales(socket)
            };
            let (code, target, label, fallback) = selection(setting, &locale);
            writeln!(
                io::stdout().lock(),
                "{code}\t{target}\t{label}\t{}",
                u8::from(fallback)
            )
        }
        _ => Err(io::ErrorKind::InvalidInput.into()),
    }
}
pub(super) fn run(args: &[String]) -> i32 {
    match execute(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("SCRIPT_LANGUAGE_FAILED {e}");
            1
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn locale_preserves_labels() {
        assert_eq!(selection("", "zh-TW").0, "TW");
        assert_eq!(selection("", "zh-Hant-TW,en-US").0, "TW");
        assert_eq!(selection("", "zh-Hans-CN,zh-TW").0, "CN");
        assert_eq!(selection("", "en-GB,zh-TW").2, "en-GB");
        assert_eq!(selection("1", "zh-TW").0, "CN");
        assert_eq!(selection("0", "zh-CN").0, "TW");
        assert_eq!(selection("en", "zh-CN").0, "EN");
        assert_eq!(selection("", "zh_Hant_HK").1, "zh-TW");
        assert_eq!(selection("", "zh-SG").1, "zh-CN");
        assert_eq!(selection("", "fr-FR"), selection("auto", "fr-FR"));
        assert_eq!(selection("0", "fr-FR").0, "TW");
        assert_eq!(selection("1", "fr-FR").0, "CN");
        assert_eq!(selection("", "fr-FR").0, "EN");
        assert_eq!(selection("", "fr-FR").2, "fr-FR");
        assert_eq!(selection("", "").0, "EN");
        assert_eq!(selection("", "").2, "en-US");
    }
}
