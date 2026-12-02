//! Context keys and helpers for audit attribution.

/// Context key for the actor id (hidden value).
pub const AUDIT_ACTOR_ID_KEY: &str = "laravel_rust_auto_audit.actor_id";
/// Context key for request IP address (hidden value).
pub const AUDIT_IP_KEY: &str = "laravel_rust_auto_audit.ip";
/// Context key for request path (hidden value).
pub const AUDIT_PATH_KEY: &str = "laravel_rust_auto_audit.path";
/// Context key for request user agent (hidden value).
pub const AUDIT_USER_AGENT_KEY: &str = "laravel_rust_auto_audit.user_agent";

pub fn audit_actor_id_key() -> &'static str {
    AUDIT_ACTOR_ID_KEY
}
pub fn audit_ip_key() -> &'static str {
    AUDIT_IP_KEY
}
pub fn audit_path_key() -> &'static str {
    AUDIT_PATH_KEY
}
pub fn audit_user_agent_key() -> &'static str {
    AUDIT_USER_AGENT_KEY
}
