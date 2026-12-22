//! Device facts outside the Android Build bridge. Read system properties
//! directly in the process already resolving the static model table.
use serde_json::{json, Value};

const MODEL_PROPERTIES: &[&str] = &[
    "ro.product.model_for_attestation",
    "ro.product.model",
    "ro.product.odm.model",
    "ro.product.product.model",
    "ro.product.odm.model_for_attestation",
    "ro.product.product.model_for_attestation",
    "ro.product.vendor.model_for_attestation",
    "ro.product.system.model_for_attestation",
    "ro.product.bootimage.model_for_attestation",
    "ro.product.vendor.model",
    "ro.product.system.model",
    "ro.product.bootimage.model",
    "persist.sys.device_name",
    "ro.product.name",
    "ro.product.odm.name",
    "ro.product.product.name",
    "ro.product.vendor.name",
    "ro.product.system.name",
];

#[cfg(target_os = "android")]
fn property(key: &str) -> String {
    use std::ffi::{c_char, c_void, CStr, CString};
    // API 26+, including read-only properties beyond PROP_VALUE_MAX.
    unsafe extern "C" {
        fn __system_property_find(key: *const c_char) -> *const c_void;
        fn __system_property_read_callback(
            prop: *const c_void,
            callback: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, u32),
            cookie: *mut c_void,
        );
    }
    unsafe extern "C" fn receive(
        cookie: *mut c_void,
        _: *const c_char,
        value: *const c_char,
        _: u32,
    ) {
        // Bionic invokes the callback synchronously with a terminated value.
        if !value.is_null() {
            if let Ok(s) = unsafe { CStr::from_ptr(value) }.to_str() {
                unsafe { &mut *cookie.cast::<String>() }
                    .push_str(s.trim_matches(|c: char| c <= ' '));
            }
        }
    }
    let Ok(key) = CString::new(key) else {
        return String::new();
    };
    let mut out = String::new();
    // prop_info pointers remain valid for the life of this process.
    unsafe {
        let p = __system_property_find(key.as_ptr());
        if !p.is_null() {
            __system_property_read_callback(p, receive, (&mut out as *mut String).cast());
        }
    }
    out
}

#[cfg(not(target_os = "android"))]
fn property(_: &str) -> String {
    String::new()
}

pub(super) fn enrich(raw: &[u8]) -> Option<Vec<u8>> {
    let mut v: Value = serde_json::from_slice(raw).ok()?;
    if v["schema"] != "speedbackup.device_facts.v1" {
        return None;
    }
    if v.get("modelProperties").is_none() {
        append(&mut v, property)?;
    }
    serde_json::to_vec(&v).ok()
}

fn append(v: &mut Value, get: impl Fn(&str) -> String) -> Option<()> {
    let first = |keys: &[&str]| {
        keys.iter()
            .map(|k| get(k))
            .find(|s| !s.is_empty())
            .unwrap_or_default()
    };
    let mut props = serde_json::Map::new();
    for &key in MODEL_PROPERTIES {
        let value = get(key);
        if !value.is_empty() {
            props.insert(key.to_owned(), Value::String(value));
        }
    }
    v["modelProperties"] = Value::Object(props);
    v["socModel"] = get("ro.soc.model").into();
    v["socManufacturer"] = get("ro.soc.manufacturer").into();
    v["propMarketName"] = first(&[
        "ro.product.marketname",
        "ro.product.vendor.marketname",
        "ro.product.odm.marketname",
    ])
    .into();
    let base = format!("{} {}", v["fingerprint"].as_str()?, v["display"].as_str()?);
    let hyper = format!(
        "{} {}",
        first(&["ro.mi.os.version.name", "ro.miui.ui.version.name"]),
        base
    )
    .to_ascii_lowercase();
    let color = format!(
        "{} {} {} {}",
        first(&["ro.build.version.oplusrom", "ro.build.version.ota"]),
        base,
        v["brand"].as_str()?,
        v["manufacturer"].as_str()?
    )
    .to_ascii_lowercase();
    v["rom"] = json!({
        "miui": !get("ro.miui.ui.version.name").is_empty(),
        "hyperos": (["hyperos","os1.","os2.","os3."].iter().any(|s|hyper.contains(*s))),
        "coloros": (["coloros","oplus","oneplus","oppo","realme"].iter().any(|s|color.contains(*s))),
        "oneui": !get("ro.build.version.oneui").is_empty()
    });
    Some(())
}

#[test]
fn facts_keep_model_priority_and_independent_rom_flags() {
    let mut v = json!({"schema":"speedbackup.device_facts.v1","brand":"RealMe","manufacturer":"x","fingerprint":"","display":"OS3.0"});
    append(&mut v, |k| {
        match k {
            "ro.product.vendor.marketname" => "Vendor",
            "ro.product.odm.marketname" => "Odm",
            "ro.product.model_for_attestation" => "Public",
            "ro.miui.ui.version.name" => "V14",
            _ => "",
        }
        .into()
    })
    .unwrap();
    assert_eq!(
        v["rom"],
        json!({"miui":true,"hyperos":true,"coloros":true,"oneui":false})
    );
    assert_eq!(v["propMarketName"], "Vendor");
    assert_eq!(
        v["modelProperties"],
        json!({"ro.product.model_for_attestation":"Public"})
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&enrich(&serde_json::to_vec(&v).unwrap()).unwrap())
            .unwrap(),
        v
    );
}
