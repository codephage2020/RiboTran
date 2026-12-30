//! Small JSON helpers shared by configuration and the model client.

use serde_json::{Map, Value};

pub type JsonObject = Map<String, Value>;

/// Merge `extra` into `base` the way the configuration's `body` field is documented:
/// objects merge recursively and a `null` value removes the key.
pub fn merge_json(base: &mut Value, extra: &Value) {
    match (base, extra) {
        (Value::Object(base), Value::Object(extra)) => {
            for (key, value) in extra {
                if value.is_null() {
                    base.remove(key);
                } else if let Some(slot) = base.get_mut(key) {
                    merge_json(slot, value);
                } else {
                    base.insert(key.clone(), value.clone());
                }
            }
        }
        (base, extra) => *base = extra.clone(),
    }
}

pub fn compact(value: &Value) -> String {
    serde_json::to_string(value).expect("JSON values always serialize")
}

pub fn object(value: Value) -> JsonObject {
    value.as_object().cloned().unwrap_or_default()
}

/// The first string found along a path, used for the various error shapes providers return.
pub fn string_at<'a>(value: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut current = value;
    for part in path {
        current = current.get(*part)?;
    }
    current.as_str()
}
