use laravel::config::database::ConnectionConfig;
use laravel::config::Env;
use laravel::db::DatabaseManager;
use laravel::model::{create, model};
use laravel::testing::MakesConsoleRequests;
use laravel::time::Timestamp;
use laravel::Application;
use laravel_rust_auto_audit::{Audit, AuditConfig, AuditServiceProvider};
use uuid::Uuid;

#[model]
pub struct Post {
    pub id: Uuid,
    pub title: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl laravel_rust_auto_audit::Auditable for Post {}

// Registered in the `app` crate so framework auto-discovery can find the listeners.
// No manual with_events registration.
laravel_rust_auto_audit::audit!(Post);

fn test_app() -> Application {
    Application::configure()
        .replace_env(Env::from_iter([("APP_ENV", "testing")]))
        .with_config(|config, _| {
            config.database.default = "primary".into();
            let mut conn = ConnectionConfig::new("sqlite::memory:");
            conn.max_connections = 1;
            config.database.connections.insert("primary".into(), conn);
            config.set(AuditConfig {
                table: "audits".into(),
                connection: None,
            });
        })
        .with_providers(|providers| {
            providers.add(AuditServiceProvider);
        })
        .create()
}

#[laravel::test]
async fn auto_discovery_registers_audit_listener_without_manual_registration() -> laravel::Result<()> {
    let app = test_app();
    app.boot().await?;
    app.command("migrate").await.assert_successful();

    let connection = app
        .resolve::<DatabaseManager>()
        .await
        .default_connection()?;
    connection
        .schema()
        .create("posts", |table| {
            table.uuid("id").primary();
            table.string("title");
            table.timestamp("created_at");
            table.timestamp("updated_at");
        })
        .await?;

    app.scope(async || {
        let _post = create!(Post {
            id: Uuid::now_v7(),
            title: "Hello".to_owned(),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        let audits: Vec<Audit> = app
            .resolve::<DatabaseManager>()
            .await
            .default_connection()?
            .query("SELECT id, created_at, auditable_table, auditable_id, action, before_content, after_content, updated_by_id, ip_address, url, user_agent, comment FROM audits ORDER BY created_at, id")
            .select_as()
            .await?;
        assert_eq!(audits.len(), 1, "expected auto-discovered listener to write one audit row");
        assert_eq!(audits[0].action, "created");
        Ok::<_, laravel::Error>(())
    })
    .await
}
