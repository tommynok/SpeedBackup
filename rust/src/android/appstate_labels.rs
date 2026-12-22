//! AppState display fields. Never run OpenCC over package names, raw machine keys or JSON.
use std::io::{self, Read, Write};
fn lookup(raw: &str) -> Option<&'static str> {
    if let Some(label) = builtin(raw) {
        return Some(label);
    }
    let base = ["android.permission.", "android:", "OP_", "op_name_"]
        .iter()
        .find_map(|p| raw.strip_prefix(p))
        .unwrap_or(raw);
    let upper = base.to_uppercase();
    let lower = base.to_lowercase();
    builtin(base)
        .or_else(|| builtin(&upper))
        .or_else(|| builtin(&format!("op_name_{upper}")))
        .or_else(|| builtin(&format!("OP_{upper}")))
        .or_else(|| builtin(&format!("android.permission.{upper}")))
        .or_else(|| builtin(&format!("android:{lower}")))
        .or_else(|| builtin(&format!("permission_group_{lower}")))
        .or_else(|| builtin(&format!("op_mode_{lower}")))
}
fn permission(raw: &str) -> String {
    if let Some(s) = lookup(raw)
        .filter(|v| *v != raw)
        .or_else(|| permissions(raw))
    {
        return s.into();
    }
    if let Some(s) = raw.strip_prefix("android:op_") {
        return format!("未知AppOps({s})");
    }
    raw.into()
}
pub(crate) fn is_english() -> bool {
    match std::env::var("SPEEDBACKUP_UI_LANGUAGE").as_deref() {
        Ok("en") => true,
        Ok("zh-Hans" | "zh-Hant") => false,
        _ => matches!(std::env::var("SCRIPT_LANG").as_deref(), Ok("EN" | "en")),
    }
}
fn english_humanize(raw: &str) -> String {
    let base = ["android.permission.", "android:", "op_name_", "OP_", "op_mode_", "permission_group_"]
        .iter()
        .find_map(|p| raw.strip_prefix(p))
        .unwrap_or(raw);
    base.split(['_', '.'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str().to_lowercase()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
pub(crate) fn simplified() -> bool {
    match std::env::var("SPEEDBACKUP_UI_LANGUAGE").as_deref() {
        Ok("zh-Hans") => true,
        Ok("zh-Hant" | "en") => false,
        _ => matches!(
            std::env::var("SCRIPT_LANG").as_deref(),
            Ok("CN" | "cn" | "zh-Hans")
        ),
    }
}
pub(crate) fn label(kind: &str, raw: &str, hans: bool) -> String {
    let key = raw.trim();
    if key.is_empty() {
        return String::new();
    }
    if is_english() {
        return match kind.trim().to_ascii_lowercase().as_str() {
            "mode" | "appstate_mode" | "modecn" | "appopmodecn" => match key {
                "null" => "Unset".into(),
                "allow" => "Allow".into(),
                "ignore" => "Ignore".into(),
                "deny" => "Deny".into(),
                "default" => "Default".into(),
                "foreground" => "Foreground only".into(),
                "missing" => "Removed".into(),
                "不支援" => "Unsupported".into(),
                _ => format!("Mode {key}"),
            },
            "battery" => match key {
                "unrestricted" | "whitelist" => "Unrestricted".into(),
                "optimized" => "Optimized".into(),
                "restricted" => "Restricted".into(),
                _ => english_humanize(key),
            },
            _ => {
                if let Some(s) = key.strip_prefix("android:op_") {
                    format!("Unknown AppOps ({s})")
                } else {
                    english_humanize(key)
                }
            }
        };
    }
    let kind = kind.trim().to_ascii_lowercase();
    let text = match kind.as_str() {
        "special" | "appstate_special" | "keycn" => special(key)
            .map(str::to_owned)
            .unwrap_or_else(|| permission(key)),
        "permission"
        | "perm"
        | "namecn"
        | "appopnamecn"
        | "publicnamecn"
        | "manifestpermissioncn" => permission(key),
        "battery" => battery(key).unwrap_or(key).into(),
        "mode" | "appstate_mode" | "modecn" | "appopmodecn" => match key {
            "null" => "未設定".into(),
            "allow" => "允許".into(),
            "ignore" => "忽略".into(),
            "deny" => "拒絕".into(),
            "default" => "預設".into(),
            "foreground" => "僅前台".into(),
            "missing" => "已移除".into(),
            "不支援" => "不支援".into(),
            _ => modes(key)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("模式{key}")),
        },
        _ => lookup(key).unwrap_or(key).into(),
    };
    if hans && (text != key || (key == "不支援" && matches!(kind.as_str(), "mode" | "appstate_mode" | "modecn" | "appopmodecn"))) {
        // Unknown mode and op suffixes are caller data. Convert only the prefix.
        if let Some(s) = key
            .strip_prefix("android:op_")
            .filter(|_| text.starts_with("未知AppOps("))
        {
            return format!("未知AppOps({s})");
        }
        if text.strip_prefix("模式") == Some(key) {
            return text;
        }
        crate::speedscan::opencc::t2s(&text)
    } else {
        text
    }
}
fn batch(body: &str, hans: bool) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for line in body
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        let Some((kind, key)) = line
            .split_once('\t')
            .or_else(|| line.split_once(char::is_whitespace))
        else {
            continue;
        };
        let (kind, key) = (kind.trim(), key.trim());
        if !kind.is_empty() && !key.is_empty() {
            let _ = writeln!(out, "{kind}\t{key}\t{}", label(kind, key, hans));
        }
    }
    out
}
fn translate(mode: &str, input: &str, hans: bool) -> io::Result<String> {
    match mode {
        "batch" => Ok(batch(input, hans)),
        "fields" => {
            let keys: Vec<(String, String)> = serde_json::from_str(input)?;
            let values: Vec<_> = keys
                .iter()
                .map(|(kind, key)| label(kind, key, hans))
                .collect();
            Ok(serde_json::to_string(&values)?)
        }
        _ => Err(io::ErrorKind::InvalidInput.into()),
    }
}
pub(crate) fn run(args: &[String]) -> i32 {
    let [mode] = args else { return 2 };
    let mut input = String::new();
    const MAX: u64 = 16 * 1024 * 1024;
    if io::stdin()
        .take(MAX + 1)
        .read_to_string(&mut input)
        .is_err()
        || input.len() as u64 > MAX
    {
        return 2;
    }
    match translate(mode, &input, simplified())
        .and_then(|s| io::stdout().lock().write_all(s.as_bytes()))
    {
        Ok(()) => 0,
        Err(_) => 1,
    }
}
#[test]
fn wire_and_fallbacks() {
    assert_eq!(batch("# ignored\nperm\tandroid:op_zzz\r\nmode 4\nbattery deviceidleWhitelist\n",false),"perm\tandroid:op_zzz\t未知AppOps(zzz)\nmode\t4\t僅前台(4)\nbattery\tdeviceidleWhitelist\tDoze白名單\n");
    for kind in ["modeCn", " MODECN ", "appOpModeCn", "appstate_mode", "mode"] {
        assert_eq!(label(kind, "不支援", false), "不支援");
        assert_eq!(label(kind, "不支援", true), crate::speedscan::opencc::t2s("不支援"));
    }
    assert_eq!(label("mode", "0", true), "允许(0)");
    assert_eq!(label("permission", "org.測試", true), "org.測試");
    assert_eq!(
        label("appstate_special", "SYSTEM_ALERT_WINDOW", false),
        "懸浮窗權限"
    );
    assert_eq!(
        label("perm", "android.permission.CAMERA", false),
        label("lookup", "CAMERA", false)
    );
    assert_eq!(
        translate(
            "fields",
            r#"[["modeCn","null"],["appOpModeCn","37"],["nameCn","org.test"]]"#,
            false
        )
        .unwrap(),
        r#"["未設定","模式37","org.test"]"#
    );
}
fn builtin(key: &str) -> Option<&'static str> {
    match key {
        "op_mode_allow" => Some("允許"),
        "op_mode_default" => Some("預設"),
        "op_mode_default_description" => Some("系統設定或應用程式資訊中的設定控制。"),
        "op_mode_deny" => Some("拒絕"),
        "op_mode_deny_crash" => Some("拒絕（可能讓應用程式崩潰）"),
        "op_mode_foreground" => Some("僅限應用程式使用期間允許"),
        "op_mode_ignore" => Some("忽略"),
        "op_mode_ignore_description_others" => Some("應用程式會得到空資料或操作不被執行"),
        "op_mode_ignore_description_runtime" => {
            Some("「授予」應用程式權限，但是應用程式會得到空資料或操作不會被執行")
        }
        "op_mode_onetime" => Some("每次都詢問"),
        "op_mode_unknown" => Some("未知 (%1$d)"),
        "op_mode_unspecified" => Some("尚未設定"),
        "op_name_ACCEPT_HANDOVER" => Some("繼續進行來自其他應用程式的通話"),
        "op_name_ACCESS_MEDIA_LOCATION" => Some("從媒體檔案讀取位置資訊"),
        "op_name_ACCESS_NOTIFICATIONS" => Some("存取通知"),
        "op_name_ACTIVATE_VPN" => Some("激活 VPN"),
        "op_name_ACTIVITY_RECOGNITION" => Some("識別身體活動"),
        "op_name_ADD_VOICEMAIL" => Some("新增語音郵件"),
        "op_name_ANSWER_PHONE_CALLS" => Some("接聽電話"),
        "op_name_ASSIST_SCREENSHOT" => Some("輔助螢幕截圖"),
        "op_name_ASSIST_STRUCTURE" => Some("輔助結構"),
        "op_name_AUDIO_ACCESSIBILITY_VOLUME" => Some("協助工具音量"),
        "op_name_AUDIO_ALARM_VOLUME" => Some("鬧鐘音量"),
        "op_name_AUDIO_BLUETOOTH_VOLUME" => Some("藍牙音量"),
        "op_name_AUDIO_MASTER_VOLUME" => Some("主音量"),
        "op_name_AUDIO_MEDIA_VOLUME" => Some("媒體音量"),
        "op_name_AUDIO_NOTIFICATION_VOLUME" => Some("通知音量"),
        "op_name_AUDIO_RING_VOLUME" => Some("鈴聲音量"),
        "op_name_AUDIO_VOICE_VOLUME" => Some("語音音量"),
        "op_name_BIND_ACCESSIBILITY_SERVICE" => Some("使用無障礙服務"),
        "op_name_BLUETOOTH_CHANGE" => Some("開啟藍牙"),
        "op_name_BLUETOOTH_SCAN" => Some("藍芽掃描"),
        "op_name_BODY_SENSORS" => Some("身體傳感器"),
        "op_name_BOOT_COMPLETED" => Some("開機時執行"),
        "op_name_CALL_PHONE" => Some("撥打電話"),
        "op_name_CAMERA" => Some("相機"),
        "op_name_COARSE_LOCATION" => Some("粗略位置"),
        "op_name_DATA_CONNECT_CHANGE" => Some("切換移動數據"),
        "op_name_FINE_LOCATION" => Some("精凖位置"),
        "op_name_GET_ACCOUNTS" => Some("取得帳號"),
        "op_name_GET_USAGE_STATS" => Some("取得使用情況統計資訊"),
        "op_name_GPS" => Some("GPS"),
        "op_name_LOCATION" => Some("使用位置"),
        "op_name_LOCK_APP" => Some("鎖定程式"),
        "op_name_MANAGE_EXTERNAL_STORAGE" => Some("管理所有檔案"),
        "op_name_MANAGE_IPSEC_TUNNELS" => Some("建立和管理 IPsec Tunnels"),
        "op_name_MOCK_LOCATION" => Some("模擬位置"),
        "op_name_MONITOR_HIGH_POWER_LOCATION" => Some("監控高耗電位置資訊服務"),
        "op_name_MONITOR_LOCATION" => Some("監測位置"),
        "op_name_MUTE_MICROPHONE" => Some("將麥克風靜音或取消靜音"),
        "op_name_NEIGHBORING_CELLS" => Some("手機網路掃描"),
        "op_name_NFC_CHANGE" => Some("切換 NFC"),
        "op_name_PICTURE_IN_PICTURE" => Some("畫中畫"),
        "op_name_PLAY_AUDIO" => Some("播放音訊"),
        "op_name_POST_NOTIFICATION" => Some("通知"),
        "op_name_PROCESS_OUTGOING_CALLS" => Some("處理撥出電話"),
        "op_name_PROJECT_MEDIA" => Some("投影媒體"),
        "op_name_QUERY_ALL_PACKAGES" => Some("查詢所有套件"),
        "op_name_READ_CALENDAR" => Some("讀取日曆"),
        "op_name_READ_CALL_LOG" => Some("讀取通話記錄"),
        "op_name_READ_CELL_BROADCASTS" => Some("讀取小區廣播"),
        "op_name_READ_CLIPBOARD" => Some("讀取剪貼簿內容"),
        "op_name_READ_CONTACTS" => Some("讀取連絡人"),
        "op_name_READ_DEVICE_IDENTIFIERS" => Some("讀取裝置識別碼"),
        "op_name_READ_EXTERNAL_STORAGE" => Some("讀取儲存空間"),
        "op_name_READ_ICC_SMS" => Some("讀取 ICC 簡訊"),
        "op_name_READ_MEDIA_AUDIO" => Some("讀取你的音樂收藏"),
        "op_name_READ_MEDIA_IMAGES" => Some("讀取你的相片收藏"),
        "op_name_READ_MEDIA_VIDEO" => Some("讀取你的影片收藏"),
        "op_name_READ_PHONE_NUMBERS" => Some("讀取手機號碼"),
        "op_name_READ_PHONE_STATE" => Some("讀取手機狀態"),
        "op_name_READ_SMS" => Some("讀取簡訊"),
        "op_name_RECEIVE_EMERGECY_SMS" => Some("接收緊急簡訊"),
        "op_name_RECEIVE_MMS" => Some("接收多媒體簡訊"),
        "op_name_RECEIVE_SMS" => Some("接收文字簡訊"),
        "op_name_RECEIVE_WAP_PUSH" => Some("接收 WAP PUSH 消息"),
        "op_name_RECORD_AUDIO" => Some("錄制音訊"),
        "op_name_REQUEST_DELETE_PACKAGES" => Some("請求刪除程式"),
        "op_name_REQUEST_INSTALL_PACKAGES" => Some("請求安裝程式"),
        "op_name_RUN_IN_BACKGROUND" => Some("在背景執行"),
        "op_name_SEND_SMS" => Some("發送簡訊"),
        "op_name_SMS_FINANCIAL_TRANSACTIONS" => Some("付費短訊權限"),
        "op_name_START_FOREGROUND" => Some("執行前景服務"),
        "op_name_SU" => Some("取得 ROOT 權限"),
        "op_name_SYSTEM_ALERT_WINDOW" => Some("顯示在其他應用程式上層"),
        "op_name_TAKE_AUDIO_FOCUS" => Some("音訊焦點"),
        "op_name_TAKE_MEDIA_BUTTONS" => Some("媒體按鈕"),
        "op_name_TOAST_WINDOW" => Some("顯示 Toast"),
        "op_name_TURN_ON_SCREEN" => Some("開啟螢幕"),
        "op_name_USE_BIOMETRIC" => Some("使用生物識別硬體"),
        "op_name_USE_FINGERPRINT" => Some("指紋"),
        "op_name_USE_SIP" => Some("使用 SIP"),
        "op_name_VIBRATE" => Some("振動"),
        "op_name_WAKE_LOCK" => Some("保持喚醒狀態"),
        "op_name_WIFI_CHANGE" => Some("更改 Wi-Fi 狀態"),
        "op_name_WIFI_SCAN" => Some("Wi-Fi掃描"),
        "op_name_WRITE_CALENDAR" => Some("修改日曆"),
        "op_name_WRITE_CALL_LOG" => Some("修改通話記錄"),
        "op_name_WRITE_CLIPBOARD" => Some("修改剪貼簿內容"),
        "op_name_WRITE_CONTACTS" => Some("修改連絡人"),
        "op_name_WRITE_EXTERNAL_STORAGE" => Some("寫入儲存空間"),
        "op_name_WRITE_ICC_SMS" => Some("寫入 ICC 簡訊"),
        "op_name_WRITE_MEDIA_AUDIO" => Some("寫入你的音樂收藏"),
        "op_name_WRITE_MEDIA_IMAGES" => Some("寫入你的相片收藏"),
        "op_name_WRITE_MEDIA_VIDEO" => Some("寫入你的影片收藏"),
        "op_name_WRITE_SETTINGS" => Some("修改系統設定"),
        "op_name_WRITE_SMS" => Some("編寫簡訊"),
        "op_name_WRITE_WALLPAPER" => Some("寫入壁紙"),
        "op_name_special_SENSORS" => Some("傳感器"),
        "permission_group_activity_recognition" => Some("體能活動"),
        "permission_group_calendar" => Some("日曆"),
        "permission_group_calender" => Some("日曆"),
        "permission_group_camera" => Some("相機"),
        "permission_group_clipboard" => Some("剪貼簿"),
        "permission_group_contacts" => Some("通訊錄"),
        "permission_group_device_identifiers" => Some("裝置識別碼"),
        "permission_group_location" => Some("位置"),
        "permission_group_microphone" => Some("麥克風"),
        "permission_group_other" => Some("其他"),
        "permission_group_phone" => Some("電話"),
        "permission_group_sensors" => Some("傳感器"),
        "permission_group_sms" => Some("簡訊"),
        "permission_group_storage" => Some("儲存空間"),
        _ => None,
    }
}
fn permissions(key: &str) -> Option<&'static str> {
    match key {
        "*" => Some("$1"),
        "android.permission.ACCEPT_HANDOVER" => Some("接管通話"),
        "android.permission.ACCESS_BACKGROUND_LOCATION" => Some("背景定位"),
        "android.permission.ACCESS_COARSE_LOCATION" => Some("粗略定位"),
        "android.permission.ACCESS_FINE_LOCATION" => Some("精確定位"),
        "android.permission.ACCESS_MEDIA_LOCATION" => Some("媒體位置訪問"),
        "android.permission.ACCESS_NETWORK_STATE" => Some("查看網絡狀態"),
        "android.permission.ACCESS_NOTIFICATION_POLICY" => Some("勿擾模式存取"),
        "android.permission.ACCESS_WIFI_STATE" => Some("查看WiFi狀態"),
        "android.permission.ACTIVITY_RECOGNITION" => Some("活動識別"),
        "android.permission.ADD_VOICEMAIL" => Some("新增語音信箱"),
        "android.permission.ANSWER_PHONE_CALLS" => Some("接聽電話"),
        "android.permission.AUTHENTICATE_ACCOUNTS" => Some("驗證帳戶"),
        "android.permission.BIND_ACCESSIBILITY_SERVICE" => Some("無障礙服務綁定"),
        "android.permission.BIND_NFC_SERVICE" => Some("NFC服務綁定"),
        "android.permission.BIND_NOTIFICATION_LISTENER_SERVICE" => Some("通知監聽服務綁定"),
        "android.permission.BIND_QUICK_ACCESS_WALLET_SERVICE" => Some("快捷錢包服務綁定"),
        "android.permission.BIND_VPN_SERVICE" => Some("VPN服務綁定"),
        "android.permission.BIND_WALLPAPER" => Some("壁紙服務綁定"),
        "android.permission.BLUETOOTH" => Some("使用藍牙"),
        "android.permission.BLUETOOTH_ADMIN" => Some("藍牙管理"),
        "android.permission.BLUETOOTH_ADVERTISE" => Some("藍牙廣播"),
        "android.permission.BLUETOOTH_CONNECT" => Some("藍牙連接"),
        "android.permission.BLUETOOTH_SCAN" => Some("藍牙掃描"),
        "android.permission.BODY_SENSORS" => Some("身體傳感器"),
        "android.permission.BROADCAST_STICKY" => Some("粘性廣播"),
        "android.permission.CALL_COMPANION_APP" => Some("車機配對通話"),
        "android.permission.CALL_PHONE" => Some("直接撥打電話"),
        "android.permission.CAMERA" => Some("相機權限"),
        "android.permission.CHANGE_NETWORK_STATE" => Some("修改網絡狀態"),
        "android.permission.CHANGE_WIFI_MULTICAST_STATE" => Some("修改WiFi多播狀態"),
        "android.permission.CHANGE_WIFI_STATE" => Some("修改WiFi狀態"),
        "android.permission.DISABLE_KEYGUARD" => Some("禁用鎖屏"),
        "android.permission.DUMP" => Some("系統信息轉儲"),
        "android.permission.EXPAND_STATUS_BAR" => Some("展開狀態欄"),
        "android.permission.FLASHLIGHT" => Some("手電筒"),
        "android.permission.FOREGROUND_SERVICE" => Some("前台服務"),
        "android.permission.FOREGROUND_SERVICE_CAMERA" => Some("前台服務-相機"),
        "android.permission.FOREGROUND_SERVICE_CONNECTED_DEVICE" => Some("前台服務-連接設備"),
        "android.permission.FOREGROUND_SERVICE_DATA_SYNC" => Some("前台服務-數據同步"),
        "android.permission.FOREGROUND_SERVICE_HEALTH" => Some("前台服務-健康"),
        "android.permission.FOREGROUND_SERVICE_LOCATION" => Some("前台服務-定位"),
        "android.permission.FOREGROUND_SERVICE_MEDIA_PLAYBACK" => Some("前台服務-媒體播放"),
        "android.permission.FOREGROUND_SERVICE_MEDIA_PROJECTION" => Some("前台服務-畫面錄製"),
        "android.permission.FOREGROUND_SERVICE_MICROPHONE" => Some("前台服務-麥克風"),
        "android.permission.FOREGROUND_SERVICE_PHONE_CALL" => Some("前台服務-通話"),
        "android.permission.FOREGROUND_SERVICE_REMOTE_MESSAGING" => Some("前台服務-遠程消息"),
        "android.permission.FOREGROUND_SERVICE_SPECIAL_USE" => Some("前台服務-特殊用途"),
        "android.permission.FOREGROUND_SERVICE_SYSTEM_EXEMPTED" => Some("前台服務-系統豁免"),
        "android.permission.GET_ACCOUNTS" => Some("獲取帳戶列表"),
        "android.permission.GET_TASKS" => Some("獲取任務"),
        "android.permission.GET_USAGE_STATS" => Some("獲取使用情況統計"),
        "android.permission.HIGH_SAMPLING_RATE_SENSORS" => Some("高採樣率傳感器"),
        "android.permission.INTERACT_ACROSS_USERS" => Some("跨用戶互動"),
        "android.permission.INTERNET" => Some("訪問網絡"),
        "android.permission.LEGACY_STORAGE" => Some("舊版儲存模式"),
        "android.permission.MANAGE_ACCOUNTS" => Some("管理帳戶"),
        "android.permission.MANAGE_EXTERNAL_STORAGE" => Some("管理所有檔案"),
        "android.permission.MANAGE_OWN_CALLS" => Some("管理自有通話"),
        "android.permission.MODIFY_AUDIO_SETTINGS" => Some("修改音頻設置"),
        "android.permission.MUTE_MICROPHONE" => Some("靜音麥克風"),
        "android.permission.NEARBY_WIFI_DEVICES" => Some("鄰近WiFi設備"),
        "android.permission.NFC" => Some("NFC權限"),
        "android.permission.PACKAGE_USAGE_STATS" => Some("使用情況存取"),
        "android.permission.POST_NOTIFICATIONS" => Some("發送通知"),
        "android.permission.PROCESS_OUTGOING_CALLS" => Some("處理撥出電話"),
        "android.permission.QUERY_ALL_PACKAGES" => Some("查詢所有應用"),
        "android.permission.READ_CALENDAR" => Some("讀取日曆"),
        "android.permission.READ_CALL_LOG" => Some("讀取通話記錄"),
        "android.permission.READ_CELL_BROADCASTS" => Some("讀取緊急廣播"),
        "android.permission.READ_CLIPBOARD" => Some("讀取剪貼板"),
        "android.permission.READ_CONTACTS" => Some("讀取聯絡人"),
        "android.permission.READ_EXTERNAL_STORAGE" => Some("讀取外部存儲"),
        "android.permission.READ_MEDIA_AUDIO" => Some("讀取音頻"),
        "android.permission.READ_MEDIA_IMAGES" => Some("讀取圖片"),
        "android.permission.READ_MEDIA_VIDEO" => Some("讀取視頻"),
        "android.permission.READ_MEDIA_VISUAL_USER_SELECTED" => Some("讀取用戶選擇的媒體"),
        "android.permission.READ_PHONE_NUMBERS" => Some("讀取電話號碼"),
        "android.permission.READ_PHONE_STATE" => Some("讀取手機狀態"),
        "android.permission.READ_PRIVILEGED_PHONE_STATE" => Some("讀取特權手機狀態"),
        "android.permission.READ_SMS" => Some("讀取短信"),
        "android.permission.RECEIVE_BOOT_COMPLETED" => Some("開機啟動"),
        "android.permission.RECEIVE_MMS" => Some("接收彩信"),
        "android.permission.RECEIVE_SMS" => Some("接收短信"),
        "android.permission.RECEIVE_USER_PRESENT" => Some("用戶解鎖設備"),
        "android.permission.RECEIVE_WAP_PUSH" => Some("接收WAP推送"),
        "android.permission.RECORD_AUDIO" => Some("麥克風權限"),
        "android.permission.REORDER_TASKS" => Some("重新排序任務"),
        "android.permission.REQUEST_DELETE_PACKAGES" => Some("刪除應用"),
        "android.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS" => Some("忽略電池優化"),
        "android.permission.REQUEST_INSTALL_PACKAGES" => Some("安裝應用"),
        "android.permission.RUN_ANY_IN_BACKGROUND" => Some("任意背景執行"),
        "android.permission.RUN_IN_BACKGROUND" => Some("在背景執行"),
        "android.permission.SCHEDULE_EXACT_ALARM" => Some("精確鬧鐘"),
        "android.permission.SEND_SMS" => Some("發送短信"),
        "android.permission.SMARTCARD" => Some("智能卡權限"),
        "android.permission.START_FOREGROUND" => Some("啟動前台服務"),
        "android.permission.SYSTEM_ALERT_WINDOW" => Some("懸浮窗權限"),
        "android.permission.USE_BIOMETRIC" => Some("使用生物識別"),
        "android.permission.USE_CREDENTIALS" => Some("使用憑據"),
        "android.permission.USE_FACERECOGNITION" => Some("使用面部識別"),
        "android.permission.USE_FINGERPRINT" => Some("使用指紋"),
        "android.permission.USE_FULL_SCREEN_INTENT" => Some("全螢幕通知"),
        "android.permission.USE_SIP" => Some("使用SIP通話"),
        "android.permission.UWB_RANGING" => Some("超寬頻測距"),
        "android.permission.VIBRATE" => Some("振動權限"),
        "android.permission.WAKE_LOCK" => Some("保持喚醒"),
        "android.permission.WRITE_CALENDAR" => Some("寫入日曆"),
        "android.permission.WRITE_CALL_LOG" => Some("寫入通話記錄"),
        "android.permission.WRITE_CLIPBOARD" => Some("寫入剪貼板"),
        "android.permission.WRITE_CONTACTS" => Some("寫入聯絡人"),
        "android.permission.WRITE_EXTERNAL_STORAGE" => Some("寫入外部存儲"),
        "android.permission.WRITE_SETTINGS" => Some("寫入系統設置"),
        "android.permission.WRITE_SMS" => Some("寫入短信"),
        "android.permission.health.READ_BLOOD_GLUCOSE" => Some("讀取血糖"),
        "android.permission.health.READ_BLOOD_PRESSURE" => Some("讀取血壓"),
        "android.permission.health.READ_BODY_TEMPERATURE" => Some("讀取體溫"),
        "android.permission.health.READ_EXERCISE" => Some("讀取運動記錄"),
        "android.permission.health.READ_HEART_RATE" => Some("讀取心率"),
        "android.permission.health.READ_MEDICAL_DATA_IMMUNIZATION" => Some("讀取疫苗醫療記錄"),
        "android.permission.health.READ_NUTRITION" => Some("讀取營養記錄"),
        "android.permission.health.READ_OXYGEN_SATURATION" => Some("讀取血氧"),
        "android.permission.health.READ_SLEEP" => Some("讀取睡眠數據"),
        "android.permission.health.READ_STEPS" => Some("讀取步數"),
        "android.permission.health.READ_WEIGHT" => Some("讀取體重"),
        "android.permission.health.WRITE_MEDICAL_DATA" => Some("寫入醫療記錄"),
        "android:accept_handover" => Some("接管通話(AppOps)"),
        "android:access_accessibility" => Some("無障礙存取(AppOps)"),
        "android:access_media_location" => Some("媒體位置存取(AppOps)"),
        "android:access_notification_policy" => Some("勿擾模式存取(AppOps)"),
        "android:access_notifications" => Some("通知存取(AppOps)"),
        "android:access_restricted_settings" => Some("存取受限設定(AppOps)"),
        "android:activate_platform_vpn" => Some("啟用平台VPN(AppOps)"),
        "android:activate_vpn" => Some("啟用VPN(AppOps)"),
        "android:activity_recognition" => Some("活動識別(AppOps)"),
        "android:activity_recognition_source" => Some("活動識別來源(AppOps)"),
        "android:add_voicemail" => Some("新增語音信箱(AppOps)"),
        "android:answer_phone_calls" => Some("接聽電話(AppOps)"),
        "android:assist_screenshot" => Some("輔助截圖存取(AppOps)"),
        "android:assist_structure" => Some("輔助結構存取(AppOps)"),
        "android:audio_accessibility_volume" => Some("無障礙音量控制(AppOps)"),
        "android:audio_alarm_volume" => Some("鬧鐘音量控制(AppOps)"),
        "android:audio_bluetooth_volume" => Some("藍牙音量控制(AppOps)"),
        "android:audio_master_volume" => Some("主音量控制(AppOps)"),
        "android:audio_media_volume" => Some("媒體音量控制(AppOps)"),
        "android:audio_notification_volume" => Some("通知音量控制(AppOps)"),
        "android:audio_ring_volume" => Some("鈴聲音量控制(AppOps)"),
        "android:audio_voice_volume" => Some("通話音量控制(AppOps)"),
        "android:auto_revoke_managed_by_installer" => Some("安裝器管理自動撤銷(AppOps)"),
        "android:auto_revoke_permissions_if_unused" => Some("未使用自動撤銷權限(AppOps)"),
        "android:bind_accessibility_service" => Some("綁定無障礙服務(AppOps)"),
        "android:bluetooth_advertise" => Some("藍牙廣播(AppOps)"),
        "android:bluetooth_connect" => Some("藍牙連接(AppOps)"),
        "android:bluetooth_scan" => Some("藍牙掃描(AppOps)"),
        "android:body_sensors" => Some("身體傳感器(AppOps)"),
        "android:call_phone" => Some("直接撥打電話(AppOps)"),
        "android:camera" => Some("相機(AppOps)"),
        "android:camera_sandboxed" => Some("沙盒相機(AppOps)"),
        "android:capture_consentless_bugreport_on_userdebug_build" => {
            Some("擷取無同意錯誤報告(AppOps)")
        }
        "android:change_wifi_state" => Some("修改WiFi狀態(AppOps)"),
        "android:coarse_location" => Some("粗略定位(AppOps)"),
        "android:coarse_location_source" => Some("粗略定位來源(AppOps)"),
        "android:establish_vpn_manager" => Some("建立VPN管理器(AppOps)"),
        "android:establish_vpn_service" => Some("建立VPN服務(AppOps)"),
        "android:fine_location" => Some("精確定位(AppOps)"),
        "android:fine_location_source" => Some("精確定位來源(AppOps)"),
        "android:foreground_service_special_use" => Some("前台服務特殊用途(AppOps)"),
        "android:get_accounts" => Some("獲取帳戶列表(AppOps)"),
        "android:get_usage_stats" => Some("使用情況存取(AppOps)"),
        "android:gps" => Some("GPS定位(AppOps)"),
        "android:instant_app_start_foreground" => Some("即時應用啟動前台服務(AppOps)"),
        "android:interact_across_profiles" => Some("跨設定檔互動(AppOps)"),
        "android:legacy_storage" => Some("舊版儲存模式(AppOps)"),
        "android:loader_usage_stats" => Some("載入器使用情況(AppOps)"),
        "android:manage_credentials" => Some("管理憑證(AppOps)"),
        "android:manage_external_storage" => Some("管理所有檔案(AppOps)"),
        "android:manage_ipsec_tunnels" => Some("管理IPSec通道(AppOps)"),
        "android:manage_media" => Some("管理媒體(AppOps)"),
        "android:manage_ongoing_calls" => Some("管理進行中通話(AppOps)"),
        "android:mock_location" => Some("模擬位置(AppOps)"),
        "android:monitor_high_power_location" => Some("高功耗定位監控(AppOps)"),
        "android:monitor_location" => Some("監控定位(AppOps)"),
        "android:mute_microphone" => Some("靜音麥克風(AppOps)"),
        "android:nearby_wifi_devices" => Some("鄰近WiFi設備(AppOps)"),
        "android:neighboring_cells" => Some("鄰近基地台(AppOps)"),
        "android:no_isolated_storage" => Some("停用隔離儲存(AppOps)"),
        "android:phone_call_camera" => Some("通話相機(AppOps)"),
        "android:phone_call_microphone" => Some("通話麥克風(AppOps)"),
        "android:picture_in_picture" => Some("子母畫面"),
        "android:play_audio" => Some("播放音訊(AppOps)"),
        "android:post_notification" => Some("發送通知(AppOps)"),
        "android:process_outgoing_calls" => Some("處理撥出電話(AppOps)"),
        "android:project_media" => Some("媒體投放/投影(AppOps)"),
        "android:query_all_packages" => Some("查詢所有應用(AppOps)"),
        "android:read_calendar" => Some("讀取日曆(AppOps)"),
        "android:read_call_log" => Some("讀取通話記錄(AppOps)"),
        "android:read_cell_broadcasts" => Some("讀取緊急廣播(AppOps)"),
        "android:read_clipboard" => Some("讀取剪貼板(AppOps)"),
        "android:read_contacts" => Some("讀取聯絡人(AppOps)"),
        "android:read_device_identifiers" => Some("讀取裝置識別碼(AppOps)"),
        "android:read_external_storage" => Some("讀取外部存儲(AppOps)"),
        "android:read_icc_sms" => Some("讀取SIM短信(AppOps)"),
        "android:read_media_audio" => Some("讀取音頻(AppOps)"),
        "android:read_media_images" => Some("讀取圖片(AppOps)"),
        "android:read_media_video" => Some("讀取視頻(AppOps)"),
        "android:read_media_visual_user_selected" => Some("讀取使用者選擇媒體(AppOps)"),
        "android:read_phone_numbers" => Some("讀取電話號碼(AppOps)"),
        "android:read_phone_state" => Some("讀取手機狀態(AppOps)"),
        "android:read_sms" => Some("讀取短信(AppOps)"),
        "android:read_write_health_data" => Some("讀寫健康資料(AppOps)"),
        "android:receive_emergency_broadcast" => Some("接收緊急廣播(AppOps)"),
        "android:receive_explicit_user_interaction_audio" => Some("接收明確互動音訊(AppOps)"),
        "android:receive_mms" => Some("接收彩信(AppOps)"),
        "android:receive_sandbox_trigger_audio" => Some("接收沙盒觸發音訊(AppOps)"),
        "android:receive_sms" => Some("接收短信(AppOps)"),
        "android:receive_soundtrigger_audio" => Some("接收聲音觸發音訊(AppOps)"),
        "android:receive_wap_push" => Some("接收WAP推送(AppOps)"),
        "android:record_audio" => Some("麥克風(AppOps)"),
        "android:record_audio_hotword" => Some("熱詞錄音(AppOps)"),
        "android:record_audio_output" => Some("錄製系統音訊輸出(AppOps)"),
        "android:record_audio_sandboxed" => Some("沙盒錄音(AppOps)"),
        "android:record_incoming_phone_audio" => Some("錄製來電音訊(AppOps)"),
        "android:request_delete_packages" => Some("刪除應用(AppOps)"),
        "android:request_install_packages" => Some("安裝未知應用(AppOps)"),
        "android:run_any_in_background" => Some("任意背景執行(AppOps)"),
        "android:run_in_background" => Some("背景執行(AppOps)"),
        "android:run_user_initiated_jobs" => Some("執行使用者發起工作(AppOps)"),
        "android:schedule_exact_alarm" => Some("精確鬧鐘(AppOps)"),
        "android:send_sms" => Some("發送短信(AppOps)"),
        "android:sms_financial_transactions" => Some("金融短信交易(AppOps)"),
        "android:start_foreground" => Some("啟動前台服務(AppOps)"),
        "android:system_alert_window" => Some("懸浮窗權限(AppOps)"),
        "android:system_exempt_from_activity_bg_start_restriction" => {
            Some("系統豁免背景啟動限制(AppOps)")
        }
        "android:system_exempt_from_dismissible_notifications" => {
            Some("系統豁免可清除通知(AppOps)")
        }
        "android:system_exempt_from_hibernation" => Some("系統豁免休眠(AppOps)"),
        "android:system_exempt_from_power_restrictions" => Some("系統豁免電源限制(AppOps)"),
        "android:system_exempt_from_suspension" => Some("系統豁免暫停(AppOps)"),
        "android:take_audio_focus" => Some("取得音訊焦點(AppOps)"),
        "android:take_media_buttons" => Some("接收媒體按鍵(AppOps)"),
        "android:toast_window" => Some("Toast視窗(AppOps)"),
        "android:turn_screen_on" => Some("喚醒螢幕(AppOps)"),
        "android:use_biometric" => Some("使用生物識別(AppOps)"),
        "android:use_fingerprint" => Some("使用指紋(AppOps)"),
        "android:use_full_screen_intent" => Some("全螢幕通知(AppOps)"),
        "android:use_icc_auth_with_device_identifier" => Some("SIM認證使用裝置識別碼(AppOps)"),
        "android:use_sip" => Some("使用SIP通話(AppOps)"),
        "android:uwb_ranging" => Some("超寬頻測距(AppOps)"),
        "android:vibrate" => Some("振動(AppOps)"),
        "android:wake_lock" => Some("保持喚醒(AppOps)"),
        "android:wifi_scan" => Some("WiFi掃描(AppOps)"),
        "android:write_calendar" => Some("寫入日曆(AppOps)"),
        "android:write_call_log" => Some("寫入通話記錄(AppOps)"),
        "android:write_clipboard" => Some("寫入剪貼板(AppOps)"),
        "android:write_contacts" => Some("寫入聯絡人(AppOps)"),
        "android:write_external_storage" => Some("寫入外部存儲(AppOps)"),
        "android:write_icc_sms" => Some("寫入SIM短信(AppOps)"),
        "android:write_media_audio" => Some("寫入音頻(AppOps)"),
        "android:write_media_images" => Some("寫入圖片(AppOps)"),
        "android:write_media_video" => Some("寫入視頻(AppOps)"),
        "android:write_settings" => Some("寫入系統設置(AppOps)"),
        "android:write_sms" => Some("寫入短信(AppOps)"),
        "android:write_wallpaper" => Some("修改壁紙(AppOps)"),
        _ => None,
    }
}
fn special(key: &str) -> Option<&'static str> {
    match key {
        "ACCESS_NOTIFICATION_POLICY" => Some("勿擾模式存取"),
        "GET_USAGE_STATS" => Some("使用情況存取"),
        "MANAGE_EXTERNAL_STORAGE" => Some("管理所有檔案"),
        "PICTURE_IN_PICTURE" => Some("子母畫面"),
        "REQUEST_INSTALL_PACKAGES" => Some("安裝未知應用"),
        "SCHEDULE_EXACT_ALARM" => Some("精確鬧鐘"),
        "SYSTEM_ALERT_WINDOW" => Some("懸浮窗權限"),
        "USE_FULL_SCREEN_INTENT" => Some("全螢幕通知"),
        "WRITE_SETTINGS" => Some("修改系統設定"),
        _ => None,
    }
}
fn battery(key: &str) -> Option<&'static str> {
    match key {
        "BATTERY:RUN_ANY_IN_BACKGROUND" => Some("任意背景執行"),
        "BATTERY:RUN_IN_BACKGROUND" => Some("背景執行"),
        "BATTERY:deviceidle_whitelist" => Some("Doze白名單"),
        "RUN_ANY_IN_BACKGROUND" => Some("任意背景執行"),
        "RUN_IN_BACKGROUND" => Some("背景執行"),
        "deviceidleWhitelist" => Some("Doze白名單"),
        _ => None,
    }
}
fn modes(key: &str) -> Option<&'static str> {
    match key {
        "*" => Some("模式$1"),
        "0" => Some("允許(0)"),
        "1" => Some("忽略(1)"),
        "2" => Some("拒絕(2)"),
        "3" => Some("預設(3)"),
        "4" => Some("僅前台(4)"),
        "5" => Some("每次詢問(5)"),
        "missing" => Some("已移除"),
        "null|''" => Some("未設定"),
        _ => None,
    }
}
