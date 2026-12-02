use crate::context;
use crate::snapshot::framework_value_to_json;
use serde_json::{json, Map, Value as JsonValue};
use uuid::Uuid;

/// Models that opt into auditing implement this trait.
pub trait Auditable {
    /// Column names whose values are replaced with "[redacted]" in snapshots.
    fn redacted_columns() -> Vec<String> {
        Vec::new()
    }

    /// Column names omitted entirely from snapshots.
    fn excluded_columns() -> Vec<String> {
        Vec::new()
    }
}

/// Helper: check if column is redacted
pub fn is_redacted<M: Auditable>(col: &str) -> bool {
    M::redacted_columns().iter().any(|c| c == col)
}
/// Helper: check if column is excluded
pub fn is_excluded<M: Auditable>(col: &str) -> bool {
    M::excluded_columns().iter().any(|c| c == col)
}

// Manual handlers (stubs). Wire these to your own listeners if auto-discovery
// does not register the macro-generated listeners in your crate.
pub fn handle_created<M: Auditable>(_event: &()) {
    let _ = Uuid::now_v7();
    // TODO: implement using framework model events and DB insert.
}

pub fn handle_updated<M: Auditable>(_event: &()) {
    // TODO
}

pub fn handle_deleted<M: Auditable>(_event: &()) {
    // TODO
}

/// Macro to register audit listeners for a model (sugar over manual handlers).
/// Note: listener discovery behavior depends on the framework and crate naming.
#[macro_export]
macro_rules! audit {
    ($model:ty) => {
        // Intentionally left as a placeholder: implement with `#[laravel::event::listener(at_dispatch)]`
        // functions in the application crate that call into this crate's handlers.
    };
}
