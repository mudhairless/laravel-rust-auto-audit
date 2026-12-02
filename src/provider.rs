use laravel::prelude::*;

pub struct AuditServiceProvider;

impl ServiceProvider for AuditServiceProvider {
    fn register(&self, app: &Application) {
        // Register package migrations
        app.migrations()
            .add(laravel::db::migrations!("database/migrations"));
    }

    fn boot(&self, _app: &Application) {
        // nothing for now
    }
}
