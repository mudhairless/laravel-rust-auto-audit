use std::future::Future;

use laravel::http::{Middleware, Next, Request, Response};

use crate::context;

/// Middleware that populates audit attribution hidden context values.
///
/// It writes the actor id returned by the resolver, plus request metadata:
/// `ip_address`, `url` (path only, no query string), and `user_agent`.
/// Query strings are never stored.
pub struct AuditMiddleware<F> {
    resolver: F,
}

impl<F> AuditMiddleware<F> {
    /// Create middleware with an application-provided resolver for the
    /// authenticated user id.
    pub fn new(resolver: F) -> Self {
        Self { resolver }
    }
}

impl<F, R> Middleware for AuditMiddleware<F>
where
    F: Fn(&Request) -> R + Send + Sync + 'static,
    R: Into<Option<String>> + Send + 'static,
{
    fn handle(
        &self,
        request: Request,
        next: Next,
    ) -> impl Future<Output = laravel::Result<Response>> + Send {
        let actor_id = (self.resolver)(&request).into();
        let ip = request.ip().to_string();
        let path = request.path().to_owned();
        let user_agent = request
            .headers()
            .get("user-agent")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);

        async move {
            if let Some(id) = actor_id {
                laravel::context::add_hidden(context::AUDIT_ACTOR_ID_KEY, id);
            }
            laravel::context::add_hidden(context::AUDIT_IP_KEY, ip);
            laravel::context::add_hidden(context::AUDIT_PATH_KEY, path);
            if let Some(ua) = user_agent {
                laravel::context::add_hidden(context::AUDIT_USER_AGENT_KEY, ua);
            }

            Ok(next.run(request).await)
        }
    }
}
