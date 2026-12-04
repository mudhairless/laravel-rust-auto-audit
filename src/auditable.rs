use base64::Engine as _;
use laravel::event::Event;
use laravel::model::{Created, Deleted, Model, Updated};
use serde_json::Value as JsonValue;

use crate::audit;

/// How a column's value is transformed in audit snapshots.
///
/// # Warning
///
/// A modifier cannot guarantee the original value does not leak. A partial mask
/// keeps part of the value visible, and base64 is reversible. Choosing a modifier
/// for a column is the end user's responsibility. Only
/// [`Auditable::redacted_columns()`] (which stores the fixed `"[redacted]"` marker)
/// provides a no-leak guarantee.
#[derive(Clone, Copy)]
pub enum ColumnModifier {
    /// Keep a small visible prefix (one tenth of the character count, at least one
    /// character for non-empty strings) and mask the rest with `*`.
    PartialMask,
    /// Store the JSON value as a base64-encoded string (reversible).
    Base64,
    /// Apply a caller-supplied function to the JSON value.
    Custom(fn(&JsonValue) -> JsonValue),
}

impl ColumnModifier {
    /// Apply this modifier to a JSON snapshot value.
    pub fn apply(&self, value: &JsonValue) -> JsonValue {
        match self {
            Self::PartialMask => mask_partial(value),
            Self::Base64 => {
                let bytes = serde_json::to_vec(value).unwrap_or_default();
                JsonValue::String(base64::engine::general_purpose::STANDARD.encode(bytes))
            }
            Self::Custom(f) => f(value),
        }
    }
}

fn mask_partial(value: &JsonValue) -> JsonValue {
    match value {
        JsonValue::String(s) => JsonValue::String(mask_str(s)),
        JsonValue::Null => JsonValue::Null,
        other => JsonValue::String(mask_str(&other.to_string())),
    }
}

fn mask_str(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    let visible = std::cmp::max(1, chars.len() / 10);
    let total = chars.len();
    let mut out: String = chars.into_iter().take(visible).collect();
    out.extend(std::iter::repeat_n('*', total - visible));
    out
}

/// Models that opt into auditing implement this trait.
pub trait Auditable {
    /// Column names whose values are replaced with `"[redacted]"` in snapshots.
    fn redacted_columns() -> Vec<String> {
        Vec::new()
    }

    /// Column names omitted entirely from snapshots.
    fn excluded_columns() -> Vec<String> {
        Vec::new()
    }

    /// Column names paired with a value modifier applied in audit snapshots.
    ///
    /// # Warning
    ///
    /// A modifier cannot guarantee the original value does not leak. A partial mask
    /// keeps part of the value visible, and base64 is reversible. Choosing a modifier
    /// for a column is the end user's responsibility. Only
    /// [`Self::redacted_columns()`] (the fixed `"[redacted]"` marker) provides a
    /// no-leak guarantee.
    fn modified_columns() -> Vec<(String, ColumnModifier)> {
        Vec::new()
    }
}

/// Returns whether `col` is redacted for model `M`.
pub fn is_redacted<M: Auditable>(col: &str) -> bool {
    M::redacted_columns().iter().any(|c| c == col)
}

/// Returns whether `col` is excluded for model `M`.
pub fn is_excluded<M: Auditable>(col: &str) -> bool {
    M::excluded_columns().iter().any(|c| c == col)
}

/// Returns the modifier configured for `col` on model `M`, if any.
pub fn modifier_for<M: Auditable>(col: &str) -> Option<ColumnModifier> {
    M::modified_columns()
        .into_iter()
        .find(|(c, _)| c == col)
        .map(|(_, m)| m)
}

/// Handle a model-created event by writing one audit row.
pub async fn handle_created<M: Auditable + Model>(event: Event<Created<M>>) -> laravel::Result<()> {
    let (table_name, connection) = audit::resolve_config();
    let after = audit::snapshot_model::<M>(&event.model);
    let auditable_id = audit::auditable_id_string::<M>(&event.model);

    audit::write_audit_row(
        &table_name,
        connection.as_deref(),
        M::META.table,
        auditable_id,
        "created",
        None,
        Some(serde_json::Value::Object(after)),
        None,
    )
    .await
}

/// Handle a model-updated event by writing one audit row when there are changes.
pub async fn handle_updated<M: Auditable + Model>(event: Event<Updated<M>>) -> laravel::Result<()> {
    let (before, after) = audit::snapshot_changes::<M>(&event.changes);
    if before.is_empty() && after.is_empty() {
        return Ok(());
    }

    let (table_name, connection) = audit::resolve_config();
    let auditable_id = audit::auditable_id_string::<M>(&event.model);

    audit::write_audit_row(
        &table_name,
        connection.as_deref(),
        M::META.table,
        auditable_id,
        "updated",
        Some(serde_json::Value::Object(before)),
        Some(serde_json::Value::Object(after)),
        None,
    )
    .await
}

/// Handle a model-deleted event by writing one audit row.
pub async fn handle_deleted<M: Auditable + Model>(event: Event<Deleted<M>>) -> laravel::Result<()> {
    let (table_name, connection) = audit::resolve_config();
    let before = audit::snapshot_model::<M>(&event.model);
    let auditable_id = audit::auditable_id_string::<M>(&event.model);

    audit::write_audit_row(
        &table_name,
        connection.as_deref(),
        M::META.table,
        auditable_id,
        "deleted",
        Some(serde_json::Value::Object(before)),
        None,
        None,
    )
    .await
}

/// Register audit listeners for a model.
///
/// Generates three `at_dispatch` listeners in the calling crate that forward to
/// the crate's handler functions. The generated function names are derived from
/// the model name so multiple `audit!` invocations can coexist in the same
/// module.
///
/// Listener discovery depends on framework behavior; applications whose crate is
/// not named `app` may need to wire manual handlers.
///
/// # Forms
///
/// - `audit!(Post)` - derives listener names from the model identifier.
/// - `audit!(Post, crate::models::Post)` - explicit name for a path type.
#[macro_export]
macro_rules! audit {
    ($name:ident, $model:path) => {
        $crate::__audit_listeners!($name, $model);
    };
    ($model:ident) => {
        $crate::__audit_listeners!($model, $model);
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __audit_listeners {
    ($name:ident, $model:path) => {
        $crate::__paste! {
            #[::laravel::event::listener(at_dispatch)]
            async fn [<__audit_created_ $name:snake>](
                event: ::laravel::event::Event<::laravel::model::Created<$model>>,
            ) -> ::laravel::Result<()> {
                $crate::auditable::handle_created::<$model>(event).await
            }

            #[::laravel::event::listener(at_dispatch)]
            async fn [<__audit_updated_ $name:snake>](
                event: ::laravel::event::Event<::laravel::model::Updated<$model>>,
            ) -> ::laravel::Result<()> {
                $crate::auditable::handle_updated::<$model>(event).await
            }

            #[::laravel::event::listener(at_dispatch)]
            async fn [<__audit_deleted_ $name:snake>](
                event: ::laravel::event::Event<::laravel::model::Deleted<$model>>,
            ) -> ::laravel::Result<()> {
                $crate::auditable::handle_deleted::<$model>(event).await
            }
        }
    };
}
