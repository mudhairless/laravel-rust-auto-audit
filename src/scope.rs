use std::future::Future;

/// Run `fut` with the given actor id attached to the current context (hidden).
///
/// The actor id is stored as text.
pub async fn audit_scope<T>(user_id: impl ToString, fut: impl Future<Output = T>) -> T {
    // TODO: set hidden context value for actor id using framework Context API.
    let _actor = user_id.to_string();
    let _ = _actor; // placeholder
    fut.await
}

/// Run `fut` while model events are disabled (no audit rows emitted by this crate).
pub async fn scope_suspended<T>(fut: impl Future<Output = T>) -> T {
    // Uses framework's model::without_events
    laravel::model::without_events(fut).await
}
