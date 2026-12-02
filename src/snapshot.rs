use base64::Engine as _;
use laravel::db::Value;
use serde_json::{Number, Value as JsonValue};

/// Convert a framework database value to the JSON form stored in audit snapshots.
///
/// Rules from the crate spec:
/// - integers, floats, booleans, text as-is
/// - decimal as a JSON string
/// - timestamps and dates as RFC 3339 UTC strings
/// - UUID and ULID as strings
/// - binary as base64
/// - JSON as-is
/// - null stays distinct from an absent column
pub fn framework_value_to_json(value: &Value<'_>) -> JsonValue {
    match value {
        Value::Boolean(None)
        | Value::SmallInteger(None)
        | Value::Integer(None)
        | Value::BigInteger(None)
        | Value::UnsignedInteger(None)
        | Value::Real(None)
        | Value::Double(None)
        | Value::Text(None)
        | Value::Binary(None)
        | Value::Date(None)
        | Value::Time(None)
        | Value::DateTime(None)
        | Value::Timestamp(None)
        | Value::Decimal(None)
        | Value::Json(None)
        | Value::Uuid(None)
        | Value::Ulid(None)
        | Value::Vector(None) => JsonValue::Null,

        Value::Boolean(Some(v)) => JsonValue::Bool(*v),
        Value::SmallInteger(Some(v)) => JsonValue::Number(Number::from(*v)),
        Value::Integer(Some(v)) => JsonValue::Number(Number::from(*v)),
        Value::BigInteger(Some(v)) => JsonValue::Number(Number::from(*v)),
        Value::UnsignedInteger(Some(v)) => JsonValue::Number(Number::from(*v)),
        Value::Real(Some(v)) => Number::from_f64(f64::from(*v))
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null),
        Value::Double(Some(v)) => Number::from_f64(*v)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null),
        Value::Text(Some(v)) => JsonValue::String(v.as_ref().to_owned()),
        Value::Binary(Some(v)) => {
            JsonValue::String(base64::engine::general_purpose::STANDARD.encode(v.as_ref()))
        }
        Value::Date(Some(v)) => JsonValue::String(format!("{v}T00:00:00Z")),
        Value::Time(Some(v)) => JsonValue::String(v.to_string()),
        Value::DateTime(Some(v)) => {
            // DateTime has no timezone; represent as RFC 3339 UTC by assuming UTC.
            JsonValue::String(format!("{v}Z"))
        }
        Value::Timestamp(Some(v)) => JsonValue::String(v.to_string()),
        Value::Decimal(Some(v)) => JsonValue::String(v.as_ref().to_string()),
        Value::Json(Some(encoded)) => serde_json::to_value(encoded).unwrap_or(JsonValue::Null),
        Value::Uuid(Some(v)) => JsonValue::String(v.to_string()),
        Value::Ulid(Some(v)) => JsonValue::String(v.to_string()),
        Value::Vector(Some(v)) => JsonValue::Array(
            v.as_ref()
                .iter()
                .map(|f| {
                    Number::from_f64(f64::from(*f))
                        .map(JsonValue::Number)
                        .unwrap_or(JsonValue::Null)
                })
                .collect(),
        ),

        // Non-exhaustive Value enum; unknown future variants become null.
        _ => JsonValue::Null,
    }
}
