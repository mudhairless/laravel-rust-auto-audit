use std::future::Future;

use crate::context;

tokio::task_local! {
    static AUDIT_ACTOR: String;
}

pub(crate) fn current_actor() -> Option<String> {
    AUDIT_ACTOR.try_with(|v| v.clone()).ok()
}

/// Run `fut` with the given actor id attached to the current context (hidden).
///
/// The actor id is stored as text. The previous value (or absence) of the actor
/// context key is restored after the future completes, so the value does not
/// leak to a parent scope.
pub async fn audit_scope<T>(user_id: impl ToString, fut: impl Future<Output = T>) -> T {
    let actor = user_id.to_string();
    let key = context::AUDIT_ACTOR_ID_KEY;
    laravel::context::add_hidden(key, actor.clone());

    struct SyncOnDrop {
        key: &'static str,
    }

    impl Drop for SyncOnDrop {
        fn drop(&mut self) {
            if laravel::context::Context::current().is_none() {
                return;
            }
            match current_actor() {
                Some(actor) => laravel::context::add_hidden(self.key, actor),
                None => laravel::context::forget_hidden(self.key),
            }
        }
    }

    let guard = SyncOnDrop { key };
    let result = AUDIT_ACTOR.scope(actor, fut).await;
    drop(guard);
    result
}

/// Run `fut` while model events are disabled (no audit rows emitted by this crate).
pub async fn scope_suspended<T>(fut: impl Future<Output = T>) -> T {
    laravel::model::without_events(fut).await
}
