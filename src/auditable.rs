use laravel::event::Event;
use laravel::model::{Created, Deleted, Model, Updated};

use crate::audit;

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
}

/// Returns whether `col` is redacted for model `M`.
pub fn is_redacted<M: Auditable>(col: &str) -> bool {
    M::redacted_columns().iter().any(|c| c == col)
}

/// Returns whether `col` is excluded for model `M`.
pub fn is_excluded<M: Auditable>(col: &str) -> bool {
    M::excluded_columns().iter().any(|c| c == col)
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
    )
    .await
}

/// Register audit listeners for a model.
///
/// Generates three `at_dispatch` listeners in the calling crate that forward to
/// the crate's handler functions. Listener discovery depends on framework
/// behavior; applications whose crate is not named `app` may need to wire
/// manual handlers.
#[macro_export]
macro_rules! audit {
    ($model:ty) => {
        #[::laravel::event::listener(at_dispatch)]
        async fn __audit_created(
            event: ::laravel::event::Event<::laravel::model::Created<$model>>,
        ) -> ::laravel::Result<()> {
            $crate::auditable::handle_created::<$model>(event).await
        }

        #[::laravel::event::listener(at_dispatch)]
        async fn __audit_updated(
            event: ::laravel::event::Event<::laravel::model::Updated<$model>>,
        ) -> ::laravel::Result<()> {
            $crate::auditable::handle_updated::<$model>(event).await
        }

        #[::laravel::event::listener(at_dispatch)]
        async fn __audit_deleted(
            event: ::laravel::event::Event<::laravel::model::Deleted<$model>>,
        ) -> ::laravel::Result<()> {
            $crate::auditable::handle_deleted::<$model>(event).await
        }
    };
}
