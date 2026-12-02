use serde_json::{Map, Number, Value as JsonValue};
use std::collections::BTreeMap;

/// Convert a framework/database value to the JSON form specified by this crate.
pub fn framework_value_to_json(v: &laravel::db::Value) -> JsonValue {
    use laravel::db::Value;
    match v {
        Value::Null => JsonValue::Null,
        Value::Bool(b) => JsonValue::Bool(*b),
        Value::Int(i) => JsonValue::Number(Number::from(*i)),
        Value::BigInt(i) => JsonValue::Number(Number::from(*i)),
        Value::Float(f) => Number::from_f64(*f)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null),
        Value::Text(s) => JsonValue::String(s.clone()),
        Value::Bytes(b) => {
            use base64::Engine;
            let s = base64::engine::general_purpose::STANDARD.encode(b);
            JsonValue::String(s)
        }
        Value::Json(j) => j.clone(),
        Value::Decimal(d) => JsonValue::String(d.clone()),
        Value::DateTime(dt) => JsonValue::String(dt.to_rfc3339()),
        Value::Date(d) => JsonValue::String(d.to_string()),
        Value::Time(t) => JsonValue::String(t.to_string()),
        Value::Uuid(u) => JsonValue::String(u.to_string()),
        Value::Ulid(u) => JsonValue::String(u.to_string()),
        _ => JsonValue::Null,
    }
}
