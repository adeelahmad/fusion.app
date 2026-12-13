//! Preferences in the system's own place, one native value a setting: CFPreferences on macOS (the plist
//! `~/Library/Preferences/<domain>.plist`, which `defaults read <domain>` shows), the registry on Windows
//! (`HKEY_CURRENT_USER\Software\<domain>`, which regedit shows). Linux's own place is `$XDG_CONFIG_HOME`, where
//! Fusion's files already are: [`available`] is false there and callers keep their files. ADR-043.
//!
//! Values go in and out as JSON values. macOS keeps them as plist types (string, integer, real, boolean,
//! array, dictionary). Windows keeps a string as REG_SZ, a whole number as REG_QWORD, true or false as
//! REG_DWORD 1 or 0, and anything else (a fraction, a list, a mapping) as REG_SZ holding its JSON; the caller,
//! which knows each setting's type, reads a number back as a boolean or a JSON text back as a list.

use serde_json::{Map, Value};

/// Whether this system has a native place for preferences (macOS, Windows).
pub fn available() -> bool {
    cfg!(any(target_os = "macos", windows))
}

/// Where the domain's preferences are, for messages.
pub fn location(domain: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("~/Library/Preferences/{domain}.plist")
    } else if cfg!(windows) {
        format!("HKEY_CURRENT_USER\\Software\\{}", domain.replace('/', "\\"))
    } else {
        String::new()
    }
}

/// Every value the domain has.
pub fn load(domain: &str) -> Result<Map<String, Value>, String> {
    imp::load(domain)
}

/// The domain made to hold exactly these values (keys it has that `values` hasn't are removed); a null
/// value removes its key.
pub fn save(domain: &str, values: &Map<String, Value>) -> Result<(), String> {
    imp::save(domain, values)
}

/// Every value removed.
pub fn clear(domain: &str) -> Result<(), String> {
    imp::save(domain, &Map::new())
}

#[cfg(target_os = "macos")]
mod imp {
    use core_foundation::array::CFArray;
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::number::CFNumber;
    use core_foundation::propertylist::{CFPropertyList, CFPropertyListSubClass};
    use core_foundation::string::CFString;
    use core_foundation_sys::number::{CFNumberIsFloatType, CFNumberRef};
    use core_foundation_sys::preferences::{
        CFPreferencesAppSynchronize, CFPreferencesCopyAppValue, CFPreferencesCopyKeyList,
        CFPreferencesSetAppValue, kCFPreferencesAnyHost, kCFPreferencesCurrentUser,
    };
    use serde_json::{Map, Number, Value};

    fn keys(app: &CFString) -> Vec<String> {
        // SAFETY: `app` is a live CFString and the two constants are the framework's own; the call follows
        // the Copy rule, so the array (or null) is ours and wrap_under_create_rule releases it.
        let list = unsafe {
            CFPreferencesCopyKeyList(
                app.as_concrete_TypeRef(),
                kCFPreferencesCurrentUser,
                kCFPreferencesAnyHost,
            )
        };
        if list.is_null() {
            return Vec::new();
        }
        // SAFETY: non-null, owned (Copy rule), and an array of CFStrings as the function documents.
        let list: CFArray<CFString> = unsafe { CFArray::wrap_under_create_rule(list) };
        list.iter().map(|k| k.to_string()).collect()
    }

    pub fn load(domain: &str) -> Result<Map<String, Value>, String> {
        let app = CFString::new(domain);
        // SAFETY: `app` is a live CFString; synchronising only re-reads the domain.
        unsafe { CFPreferencesAppSynchronize(app.as_concrete_TypeRef()) };
        let mut out = Map::new();
        for k in keys(&app) {
            let key = CFString::new(&k);
            // SAFETY: both strings are live; the Copy rule gives us the value (or null).
            let v = unsafe {
                CFPreferencesCopyAppValue(key.as_concrete_TypeRef(), app.as_concrete_TypeRef())
            };
            if v.is_null() {
                continue;
            }
            // SAFETY: non-null and owned (Copy rule); a property list as the function documents.
            let v = unsafe { CFPropertyList::wrap_under_create_rule(v) };
            if let Some(v) = to_json(&v) {
                out.insert(k, v);
            }
        }
        Ok(out)
    }

    pub fn save(domain: &str, values: &Map<String, Value>) -> Result<(), String> {
        let app = CFString::new(domain);
        for k in keys(&app) {
            if !values.contains_key(&k) {
                set(&app, &k, None);
            }
        }
        for (k, v) in values {
            let p = if v.is_null() {
                None
            } else {
                Some(to_plist(v)?)
            };
            set(&app, k, p.as_ref());
        }
        // SAFETY: `app` is a live CFString.
        if unsafe { CFPreferencesAppSynchronize(app.as_concrete_TypeRef()) } == 0 {
            return Err(format!("macOS didn't save the preferences ({domain})"));
        }
        Ok(())
    }

    fn set(app: &CFString, k: &str, v: Option<&CFPropertyList>) {
        let key = CFString::new(k);
        let raw = v.map_or(std::ptr::null(), CFPropertyList::as_concrete_TypeRef);
        // SAFETY: the strings are live, and `raw` is a live property list or null (null removes the key);
        // the function retains what it keeps.
        unsafe {
            CFPreferencesSetAppValue(key.as_concrete_TypeRef(), raw, app.as_concrete_TypeRef())
        };
    }

    fn to_plist(v: &Value) -> Result<CFPropertyList, String> {
        Ok(match v {
            Value::Null => return Err("a null inside a preference".into()),
            Value::Bool(b) => if *b {
                CFBoolean::true_value()
            } else {
                CFBoolean::false_value()
            }
            .to_CFPropertyList(),
            Value::Number(n) => match (n.as_i64(), n.as_f64()) {
                (Some(i), _) => CFNumber::from(i).to_CFPropertyList(),
                (None, Some(f)) => CFNumber::from(f).to_CFPropertyList(),
                _ => return Err(format!("{n} is too big for a preference")),
            },
            Value::String(s) => CFString::new(s).to_CFPropertyList(),
            Value::Array(a) => {
                let items: Vec<CFType> = a
                    .iter()
                    .map(|x| to_plist(x).map(CFPropertyList::into_CFType))
                    .collect::<Result<_, _>>()?;
                CFArray::from_CFTypes(&items)
                    .to_untyped()
                    .to_CFPropertyList()
            }
            Value::Object(o) => {
                let pairs: Vec<(CFString, CFType)> = o
                    .iter()
                    .map(|(k, x)| Ok((CFString::new(k), to_plist(x)?.into_CFType())))
                    .collect::<Result<_, String>>()?;
                CFDictionary::from_CFType_pairs(&pairs)
                    .to_untyped()
                    .to_CFPropertyList()
            }
        })
    }

    fn to_json(p: &CFPropertyList) -> Option<Value> {
        if let Some(s) = p.downcast::<CFString>() {
            return Some(Value::String(s.to_string()));
        }
        if let Some(b) = p.downcast::<CFBoolean>() {
            return Some(Value::Bool(b.into()));
        }
        if let Some(n) = p.downcast::<CFNumber>() {
            // SAFETY: `n` is a live CFNumber.
            let float = unsafe { CFNumberIsFloatType(n.as_concrete_TypeRef() as CFNumberRef) } != 0;
            return if float {
                n.to_f64().and_then(Number::from_f64).map(Value::Number)
            } else {
                n.to_i64().map(|i| Value::Number(i.into()))
            };
        }
        if let Some(a) = p.downcast::<CFArray>() {
            let mut out = Vec::new();
            for item in a.iter() {
                // SAFETY: an array's items are live while the array is; get rule retains it.
                let item = unsafe { CFPropertyList::wrap_under_get_rule(*item) };
                out.push(to_json(&item)?);
            }
            return Some(Value::Array(out));
        }
        if let Some(d) = p.downcast::<CFDictionary>() {
            let (ks, vs) = d.get_keys_and_values();
            let mut out = Map::new();
            for (k, v) in ks.into_iter().zip(vs) {
                // SAFETY: the dictionary's keys and values are live while it is; get rule retains them.
                let (k, v) = unsafe {
                    (
                        CFPropertyList::wrap_under_get_rule(k),
                        CFPropertyList::wrap_under_get_rule(v),
                    )
                };
                out.insert(k.downcast::<CFString>()?.to_string(), to_json(&v)?);
            }
            return Some(Value::Object(out));
        }
        None
    }
}

#[cfg(windows)]
mod imp {
    use serde_json::{Map, Value};
    use windows_registry::{CURRENT_USER, Type};

    fn path(domain: &str) -> String {
        format!("Software\\{}", domain.replace('/', "\\"))
    }

    fn err(e: windows_registry::Result<impl Sized>, what: &str) -> Result<(), String> {
        e.map(|_| ())
            .map_err(|e| format!("the registry {what}: {e}"))
    }

    pub fn load(domain: &str) -> Result<Map<String, Value>, String> {
        let Ok(key) = CURRENT_USER.open(path(domain)) else {
            return Ok(Map::new());
        };
        let mut out = Map::new();
        let values = key
            .values()
            .map_err(|e| format!("the registry didn't list values: {e}"))?;
        for (name, v) in values {
            let j = match v.ty() {
                Type::U32 => u32::try_from(v).ok().map(|n| Value::Number(n.into())),
                Type::U64 => u64::try_from(v)
                    .ok()
                    .map(|n| Value::Number(i64::from_ne_bytes(n.to_ne_bytes()).into())),
                Type::String | Type::ExpandString => String::try_from(v).ok().map(Value::String),
                _ => None,
            };
            if let Some(j) = j {
                out.insert(name, j);
            }
        }
        Ok(out)
    }

    pub fn save(domain: &str, values: &Map<String, Value>) -> Result<(), String> {
        let key = CURRENT_USER
            .create(path(domain))
            .map_err(|e| format!("the registry didn't make {}: {e}", path(domain)))?;
        let have: Vec<String> = key
            .values()
            .map(|vs| vs.map(|(n, _)| n).collect())
            .unwrap_or_default();
        for n in have {
            if !values.contains_key(&n) {
                err(key.remove_value(&n), "didn't remove a value")?;
            }
        }
        for (n, v) in values {
            let done = match v {
                Value::Null => key.remove_value(n),
                Value::Bool(b) => key.set_u32(n, u32::from(*b)),
                Value::String(s) => key.set_string(n, s),
                Value::Number(x) if x.is_i64() => {
                    let i = x.as_i64().unwrap_or_default();
                    key.set_u64(n, u64::from_ne_bytes(i.to_ne_bytes()))
                }
                other => key.set_string(n, other.to_string()),
            };
            err(done, "didn't keep a value")?;
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    use serde_json::{Map, Value};

    pub fn load(_domain: &str) -> Result<Map<String, Value>, String> {
        Ok(Map::new())
    }

    pub fn save(_domain: &str, _values: &Map<String, Value>) -> Result<(), String> {
        Err("this system keeps preferences in files ($XDG_CONFIG_HOME)".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_has_no_native_place() {
        if cfg!(any(target_os = "macos", windows)) {
            return;
        }
        assert!(!available());
        assert_eq!(location("x"), "");
        assert!(load("x").is_ok_and(|m| m.is_empty()));
        assert!(save("x", &Map::new()).is_err());
    }

    /// Writes and reads back a test domain (macOS, Windows only): run with FUSION_TEST_NATIVE_PREFS=1.
    #[test]
    fn values_come_back_as_they_went() -> Result<(), String> {
        if !available() || std::env::var_os("FUSION_TEST_NATIVE_PREFS").is_none() {
            return Ok(());
        }
        let domain = "local.fusion.test";
        let v: Map<String, Value> = serde_json::from_str(
            r#"{"s": "text", "i": 8080, "b": true, "f": 0.5, "l": ["a", "b"], "d": {"k": 1}}"#,
        )
        .map_err(|e| e.to_string())?;
        save(domain, &v)?;
        let back = load(domain)?;
        assert_eq!(back["s"], "text");
        assert_eq!(back["i"], 8080);
        if cfg!(target_os = "macos") {
            assert_eq!(back, v);
        }
        clear(domain)?;
        assert!(load(domain)?.is_empty());
        Ok(())
    }
}
