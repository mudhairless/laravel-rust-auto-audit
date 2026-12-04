//! Audit logging for Laravel Rust models.

pub mod audit;
pub mod auditable;
pub mod bulk;
pub mod config;
pub mod context;
pub mod middleware;
pub mod prune;
pub mod scope;
pub mod snapshot;

mod provider;

pub use audit::{record_read, record_reads, Audit};
pub use auditable::{Auditable, ColumnModifier};
pub use bulk::{audited_delete, audited_insert, audited_update, audited_upsert};
pub use config::AuditConfig;
pub use context::{audit_actor_id_key, audit_ip_key, audit_path_key, audit_user_agent_key};
pub use middleware::AuditMiddleware;
pub use provider::AuditServiceProvider;
pub use prune::{prune, PruneMode, PrunePolicy, PruneReport};
pub use scope::{audit_scope, scope_suspended};

#[doc(hidden)]
pub use paste::paste as __paste;
