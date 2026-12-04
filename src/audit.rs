use laravel::db::{self, FromRow, Value, Values};
use laravel::model::Model;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use uuid::Uuid;

use crate::config::AuditConfig;
use crate::context;
use crate::snapshot::framework_value_to_json;
use crate::Auditable;

/// A row in the audits table.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Audit {
    pub id: Uuid,
    pub created_at: Timestamp,
    pub auditable_table: String,
    pub auditable_id: String,
    pub action: String,
    pub before_content: Option<JsonValue>,
    pub after_content: Option<JsonValue>,
    pub updated_by_id: Option<String>,
    pub ip_address: Option<String>,
    pub url: Option<String>,
    pub user_agent: Option<String>,
    pub comment: Option<String>,
}

impl Audit {
    /// Return the stored changes as a sorted list of `(column, before, after)`.
    ///
    /// - creates report every stored column with no before
    /// - deletes report every stored column with no after
    /// - a redaction marker pair counts as a change
    /// - an unknown action is an error
    #[allow(clippy::type_complexity)]
    pub fn modified(&self) -> Result<Vec<(String, Option<JsonValue>, Option<JsonValue>)>, String> {
        let before = object_or_empty(self.before_content.as_ref())?;
        let after = object_or_empty(self.after_content.as_ref())?;

        match self.action.as_str() {
            "created" | "read" => {
                let mut out: Vec<_> = after
                    .into_iter()
                    .map(|(col, value)| (col, None, Some(value)))
                    .collect();
                out.sort_by(|a, b| a.0.cmp(&b.0));
                Ok(out)
            }
            "deleted" => {
                let mut out: Vec<_> = before
                    .into_iter()
                    .map(|(col, value)| (col, Some(value), None))
                    .collect();
                out.sort_by(|a, b| a.0.cmp(&b.0));
                Ok(out)
            }
            "updated" => {
                let mut out = Vec::new();
                let mut keys: Vec<_> = before.keys().chain(after.keys()).cloned().collect();
                keys.sort();
                keys.dedup();
                for key in keys {
                    let b = before.get(&key).cloned();
                    let a = after.get(&key).cloned();
                    if b != a {
                        out.push((key, b, a));
                    }
                }
                Ok(out)
            }
            other => Err(format!("unknown audit action: {other}")),
        }
    }
}

fn object_or_empty(
    value: Option<&JsonValue>,
) -> Result<serde_json::Map<String, JsonValue>, String> {
    match value {
        None => Ok(serde_json::Map::new()),
        Some(JsonValue::Object(map)) => Ok(map.clone()),
        Some(JsonValue::Null) => Ok(serde_json::Map::new()),
        Some(other) => Err(format!(
            "audit snapshot must be a JSON object or null, got {other}"
        )),
    }
}

pub(crate) fn resolve_config() -> (String, Option<String>) {
    let config = laravel::config();
    let audit = config.section::<AuditConfig>();
    (audit.table.clone(), audit.connection.clone())
}

fn actor_id_from_context() -> Option<String> {
    crate::scope::current_actor()
        .or_else(|| laravel::context::get_hidden::<String>(context::AUDIT_ACTOR_ID_KEY))
        .or_else(|| {
            laravel::context::get_hidden::<i64>(context::AUDIT_ACTOR_ID_KEY).map(|v| v.to_string())
        })
        .or_else(|| {
            laravel::context::get_hidden::<u64>(context::AUDIT_ACTOR_ID_KEY).map(|v| v.to_string())
        })
        .or_else(|| {
            laravel::context::get_hidden::<Uuid>(context::AUDIT_ACTOR_ID_KEY).map(|v| v.to_string())
        })
}

fn hidden_string(key: &str) -> Option<String> {
    laravel::context::get_hidden::<String>(key)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn write_audit_row(
    table_name: &str,
    connection: Option<&str>,
    auditable_table: &str,
    auditable_id: String,
    action: &str,
    before_content: Option<JsonValue>,
    after_content: Option<JsonValue>,
    comment: Option<String>,
) -> laravel::Result<()> {
    let id = Uuid::now_v7();
    let created_at = Timestamp::now();

    let mut row = Values::new()
        .set("id", id)
        .set("created_at", created_at)
        .set("auditable_table", auditable_table.to_owned())
        .set("auditable_id", auditable_id)
        .set("action", action.to_owned());

    row = match before_content {
        Some(v) => row.set("before_content", Value::json(v)),
        None => row.set("before_content", Value::Json(None)),
    };
    row = match after_content {
        Some(v) => row.set("after_content", Value::json(v)),
        None => row.set("after_content", Value::Json(None)),
    };

    row = match actor_id_from_context() {
        Some(v) => row.set("updated_by_id", v),
        None => row.set("updated_by_id", Option::<String>::None),
    };
    row = match hidden_string(context::AUDIT_IP_KEY) {
        Some(v) => row.set("ip_address", v),
        None => row.set("ip_address", Option::<String>::None),
    };
    row = match hidden_string(context::AUDIT_PATH_KEY) {
        Some(v) => row.set("url", v),
        None => row.set("url", Option::<String>::None),
    };
    row = match hidden_string(context::AUDIT_USER_AGENT_KEY) {
        Some(v) => row.set("user_agent", v),
        None => row.set("user_agent", Option::<String>::None),
    };
    row = row.set("comment", comment);

    let mut query = db::table(table_name.to_owned());
    if let Some(conn) = connection {
        query = query.connection(conn.to_owned());
    }
    query.insert(row).await?;
    Ok(())
}

pub(crate) fn snapshot_model<M: Auditable + Model>(
    model: &M,
) -> serde_json::Map<String, JsonValue> {
    let mut out = serde_json::Map::new();
    for field in M::META.columns {
        let col = field.name;
        if crate::auditable::is_excluded::<M>(col) {
            continue;
        }
        out.insert(
            col.to_owned(),
            snapshot_field_value::<M>(col, &(field.value)(model)),
        );
    }
    out
}

pub(crate) fn snapshot_field_value<M: Auditable>(
    col: &str,
    value: &laravel::db::Value<'_>,
) -> JsonValue {
    if crate::auditable::is_redacted::<M>(col) {
        JsonValue::String("[redacted]".to_owned())
    } else {
        let json = framework_value_to_json(value);
        match crate::auditable::modifier_for::<M>(col) {
            Some(modifier) => modifier.apply(&json),
            None => json,
        }
    }
}

/// Diff two full model snapshots, returning only changed columns.
pub(crate) fn diff_model_snapshots<M: Auditable + Model>(
    before: &M,
    after: &M,
) -> (
    serde_json::Map<String, JsonValue>,
    serde_json::Map<String, JsonValue>,
) {
    let mut b = serde_json::Map::new();
    let mut a = serde_json::Map::new();
    for field in M::META.columns {
        let col = field.name;
        if crate::auditable::is_excluded::<M>(col) {
            continue;
        }
        let bv = snapshot_field_value::<M>(col, &(field.value)(before));
        let av = snapshot_field_value::<M>(col, &(field.value)(after));
        if bv != av {
            b.insert(col.to_owned(), bv);
            a.insert(col.to_owned(), av);
        }
    }
    (b, a)
}

pub(crate) fn snapshot_changes<M: Auditable + Model>(
    changes: &laravel::model::Changes<M>,
) -> (
    serde_json::Map<String, JsonValue>,
    serde_json::Map<String, JsonValue>,
) {
    let mut before = serde_json::Map::new();
    let mut after = serde_json::Map::new();

    for change in changes.iter() {
        let col = change.column;
        if crate::auditable::is_excluded::<M>(col) {
            continue;
        }
        let bv = snapshot_field_value::<M>(col, &change.old);
        let av = snapshot_field_value::<M>(col, &change.new);
        before.insert(col.to_owned(), bv);
        after.insert(col.to_owned(), av);
    }

    (before, after)
}

pub(crate) fn auditable_id_string<M: Model>(model: &M) -> String {
    let key_name = M::META.key.name();
    for field in M::META.columns {
        if field.name == key_name {
            return match framework_value_to_json(&(field.value)(model)) {
                JsonValue::String(s) => s,
                JsonValue::Number(n) => n.to_string(),
                JsonValue::Bool(b) => b.to_string(),
                JsonValue::Null => "null".to_owned(),
                other => other.to_string(),
            };
        }
    }
    "unknown".to_owned()
}

/// Record an explicit read of one audited model.
///
/// Writes one audit row with action `"read"`, a full after-content snapshot, and
/// no before-content. The `comment` is stored in the audit row's `comment` column.
///
/// This is an explicit call: a `find()` with no `record_read` leaves no audit row.
/// Read auditing is not automatic and there is no global switch.
pub async fn record_read<M: Auditable + Model>(
    model: &M,
    comment: Option<&str>,
) -> laravel::Result<()> {
    let (table_name, connection) = resolve_config();
    let after = snapshot_model::<M>(model);
    let auditable_id = auditable_id_string::<M>(model);

    write_audit_row(
        &table_name,
        connection.as_deref(),
        M::META.table,
        auditable_id,
        "read",
        None,
        Some(JsonValue::Object(after)),
        comment.map(str::to_owned),
    )
    .await
}

/// Record explicit reads of multiple audited models.
///
/// Writes one `"read"` audit row per model. See [`record_read`].
pub async fn record_reads<M: Auditable + Model>(
    models: &[M],
    comment: Option<&str>,
) -> laravel::Result<()> {
    for model in models {
        record_read(model, comment).await?;
    }
    Ok(())
}
