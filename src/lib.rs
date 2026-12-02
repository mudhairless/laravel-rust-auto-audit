//! Audit logging for Laravel Rust models.

pub mod context;
pub mod prune;
pub mod scope;
pub mod snapshot;

pub mod auditable;
mod provider;

pub use auditable::Auditable;
pub use context::{audit_actor_id_key, audit_ip_key, audit_path_key, audit_user_agent_key};
pub use provider::AuditServiceProvider;
pub use prune::{prune, PruneMode, PrunePolicy, PruneReport};
pub use scope::{audit_scope, scope_suspended};
