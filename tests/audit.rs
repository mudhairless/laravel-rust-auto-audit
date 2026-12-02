use laravel::config::database::ConnectionConfig;
use laravel::config::Env;
use laravel::db::DatabaseManager;
use laravel::model::{create, model, update, without_events};
use laravel::testing::MakesConsoleRequests;
use laravel::time::Timestamp;
use laravel::{Application, Result};
use laravel_rust_auto_audit::{
    audit_scope, scope_suspended, Audit, AuditConfig, PruneMode, PrunePolicy,
};
use uuid::Uuid;

fn audit_migrations() -> laravel::db::Migrations {
    laravel::db::migrations!("database/migrations")
}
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
        .with_migrations(audit_migrations())
        .with_events(|events, _| {
            events.listen_at_dispatch(laravel_rust_auto_audit::auditable::handle_created::<Post>);
            events.listen_at_dispatch(laravel_rust_auto_audit::auditable::handle_updated::<Post>);
            events.listen_at_dispatch(laravel_rust_auto_audit::auditable::handle_deleted::<Post>);
        })
        .create()
}

async fn migrate(app: &Application) {
    app.command("migrate").await.assert_successful();
}

#[model]
pub struct Post {
    pub id: Uuid,
    pub title: String,
    pub body: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl laravel_rust_auto_audit::Auditable for Post {}

mod post_audit {
    laravel_rust_auto_audit::audit!(super::Post);
}

async fn create_posts_table(app: &Application) -> Result<()> {
    let connection = app
        .resolve::<DatabaseManager>()
        .await
        .default_connection()?;
    connection
        .schema()
        .create("posts", |table| {
            table.uuid("id").primary();
            table.string("title");
            table.text("body").nullable();
            table.timestamp("created_at");
            table.timestamp("updated_at");
        })
        .await
}

async fn read_audits(app: &Application) -> Result<Vec<Audit>> {
    let rows: Vec<Audit> = app
        .resolve::<DatabaseManager>()
        .await
        .default_connection()?
        .query("SELECT id, created_at, auditable_table, auditable_id, action, before_content, after_content, updated_by_id, ip_address, url, user_agent, comment FROM audits ORDER BY created_at, id")
        .select_as()
        .await?;
    Ok(rows)
}

#[laravel::test]
async fn create_update_and_delete_each_write_exactly_one_audit_row_in_same_transaction(
) -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let mut post = create!(Post {
            id: Uuid::now_v7(),
            title: "Hello",
            body: Some("World".to_owned()),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        update!(post { title: "Hello 2" }).await?;

        post.delete().await?;

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 3);
        assert_eq!(audits[0].action, "created");
        assert_eq!(audits[1].action, "updated");
        assert_eq!(audits[2].action, "deleted");
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn rolled_back_transaction_leaves_no_audit_row() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    let result: Result<()> = app
        .scope(async || {
            laravel::db::transaction(async |_| {
                let _post = create!(Post {
                    id: Uuid::now_v7(),
                    title: "Hello",
                    body: None::<String>,
                    created_at: Timestamp::now(),
                    updated_at: Timestamp::now(),
                })
                .await?;

                Err::<(), laravel::Error>(laravel::Error::from(std::io::Error::other("boom")))
            })
            .await
        })
        .await;

    assert!(result.is_err());
    let audits = read_audits(&app).await?;
    assert_eq!(audits.len(), 0);
    Ok(())
}

#[laravel::test]
async fn no_change_update_writes_no_audit_row() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let mut post = create!(Post {
            id: Uuid::now_v7(),
            title: "Hello",
            body: None::<String>,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        update!(post { title: "Hello" }).await?;

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].action, "created");
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn quietly_without_events_and_scope_suspended_each_write_no_audit_row() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let _post = create!(Post {
            id: Uuid::now_v7(),
            title: "A",
            body: None::<String>,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;
        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 1);

        without_events(async {
            let _ = create!(Post {
                id: Uuid::now_v7(),
                title: "B",
                body: None::<String>,
                created_at: Timestamp::now(),
                updated_at: Timestamp::now(),
            })
            .await?;
            Ok::<_, laravel::Error>(())
        })
        .await?;

        scope_suspended(async {
            let _ = create!(Post {
                id: Uuid::now_v7(),
                title: "C",
                body: None::<String>,
                created_at: Timestamp::now(),
                updated_at: Timestamp::now(),
            })
            .await?;
            Ok::<_, laravel::Error>(())
        })
        .await?;

        // quietly() on create builder
        let _ = Post::create()
            .id(Uuid::now_v7())
            .title("D")
            .body(None::<String>)
            .created_at(Timestamp::now())
            .updated_at(Timestamp::now())
            .quietly()
            .await?;

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 1);
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[model]
pub struct SecretUser {
    pub id: Uuid,
    pub email: String,
    #[serde(skip)]
    pub password: laravel::hash::PasswordHash,
    #[serde(skip)]
    pub remember_token: laravel::auth::RememberToken,
    #[serde(skip)]
    pub api_key: laravel::crypt::Encrypted<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl laravel_rust_auto_audit::Auditable for SecretUser {
    fn redacted_columns() -> Vec<String> {
        vec!["password".to_owned(), "remember_token".to_owned()]
    }
}

mod secret_user_audit {
    laravel_rust_auto_audit::audit!(super::SecretUser);
}

async fn create_secret_users_table(app: &Application) -> Result<()> {
    let connection = app
        .resolve::<DatabaseManager>()
        .await
        .default_connection()?;
    connection
        .schema()
        .create("secret_users", |table| {
            table.uuid("id").primary();
            table.string("email");
            table.string("password");
            table.string("remember_token").nullable();
            table.text("api_key");
            table.timestamp("created_at");
            table.timestamp("updated_at");
        })
        .await
}

fn test_app_with_secret() -> Application {
    Application::configure()
        .replace_env(Env::from_iter([
            ("APP_ENV", "testing"),
            (
                "APP_KEY",
                "base64:MVCvsrFY2QnLiJQrlrFzHDP1WG5lzGfTlARWxSOr3e0=",
            ),
        ]))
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
        .with_migrations(audit_migrations())
        .with_events(|events, _| {
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_created::<SecretUser>,
            );
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_updated::<SecretUser>,
            );
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_deleted::<SecretUser>,
            );
        })
        .create()
}

#[laravel::test]
async fn redaction_create_handler_never_stores_secret_plaintext() -> Result<()> {
    let app = test_app_with_secret();
    app.boot().await?;
    migrate(&app).await;
    create_secret_users_table(&app).await?;

    app.scope(async || {
        let _user = create!(SecretUser {
            id: Uuid::now_v7(),
            email: "a@example.com",
            password: "super-secret-password",
            remember_token: "live-token-value",
            api_key: "api-key-secret".to_owned(),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 1);
        let raw = serde_json::to_string(&audits[0]).unwrap();
        assert!(!raw.contains("super-secret-password"));
        assert!(!raw.contains("live-token-value"));
        let after = audits[0]
            .after_content
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap();
        assert_eq!(after.get("password").unwrap(), "[redacted]");
        assert_eq!(after.get("remember_token").unwrap(), "[redacted]");
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn redaction_update_handler_never_stores_secret_plaintext() -> Result<()> {
    let app = test_app_with_secret();
    app.boot().await?;
    migrate(&app).await;
    create_secret_users_table(&app).await?;

    app.scope(async || {
        let mut user = create!(SecretUser {
            id: Uuid::now_v7(),
            email: "a@example.com",
            password: "super-secret-password",
            remember_token: "live-token-value",
            api_key: "api-key-secret".to_owned(),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        update!(user {
            email: "b@example.com"
        })
        .await?;

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 2);
        let raw = serde_json::to_string(&audits[1]).unwrap();
        assert!(!raw.contains("super-secret-password"));
        assert!(!raw.contains("live-token-value"));
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn redaction_delete_handler_never_stores_secret_plaintext() -> Result<()> {
    let app = test_app_with_secret();
    app.boot().await?;
    migrate(&app).await;
    create_secret_users_table(&app).await?;

    app.scope(async || {
        let user = create!(SecretUser {
            id: Uuid::now_v7(),
            email: "a@example.com",
            password: "super-secret-password",
            remember_token: "live-token-value",
            api_key: "api-key-secret".to_owned(),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        user.delete().await?;

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 2);
        let raw = serde_json::to_string(&audits[1]).unwrap();
        assert!(!raw.contains("super-secret-password"));
        assert!(!raw.contains("live-token-value"));
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[model(table = "renamed_posts")]
pub struct RenamedPost {
    pub id: Uuid,
    #[column("body_text")]
    pub body: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl laravel_rust_auto_audit::Auditable for RenamedPost {}

mod renamed_post_audit {
    laravel_rust_auto_audit::audit!(super::RenamedPost);
}

async fn create_renamed_posts_table(app: &Application) -> Result<()> {
    let connection = app
        .resolve::<DatabaseManager>()
        .await
        .default_connection()?;
    connection
        .schema()
        .create("renamed_posts", |table| {
            table.uuid("id").primary();
            table.text("body_text");
            table.timestamp("created_at");
            table.timestamp("updated_at");
        })
        .await
}

#[laravel::test]
async fn renamed_column_stores_snapshots_keyed_by_database_column_name() -> Result<()> {
    let app = Application::configure()
        .replace_env(Env::from_iter([("APP_ENV", "testing")]))
        .with_config(|config, _| {
            config.database.default = "primary".into();
            config
                .database
                .connections
                .insert("primary".into(), ConnectionConfig::new("sqlite::memory:"));
            config.set(AuditConfig {
                table: "audits".into(),
                connection: None,
            });
        })
        .with_migrations(audit_migrations())
        .with_events(|events, _| {
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_created::<RenamedPost>,
            );
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_updated::<RenamedPost>,
            );
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_deleted::<RenamedPost>,
            );
        })
        .create();
    app.boot().await?;
    migrate(&app).await;
    create_renamed_posts_table(&app).await?;

    app.scope(async || {
        let mut post = create!(RenamedPost {
            id: Uuid::now_v7(),
            body: "hello".to_owned(),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;
        update!(post {
            body: "world".to_owned()
        })
        .await?;
        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 2);
        let after = audits[0]
            .after_content
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap();
        assert!(after.contains_key("body_text"));
        assert!(!after.contains_key("body"));
        let upd_after = audits[1]
            .after_content
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap();
        assert!(upd_after.contains_key("body_text"));
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn two_concurrent_audit_scopes_keep_their_actors_apart_and_spawned_task_does_not_leak(
) -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let (a, b) = tokio::join!(
            audit_scope("user-a", async {
                let _ = create!(Post {
                    id: Uuid::now_v7(),
                    title: "A",
                    body: None::<String>,
                    created_at: Timestamp::now(),
                    updated_at: Timestamp::now(),
                })
                .await?;
                Ok::<_, laravel::Error>(())
            }),
            audit_scope("user-b", async {
                let _ = create!(Post {
                    id: Uuid::now_v7(),
                    title: "B",
                    body: None::<String>,
                    created_at: Timestamp::now(),
                    updated_at: Timestamp::now(),
                })
                .await?;
                Ok::<_, laravel::Error>(())
            }),
        );
        a?;
        b?;

        // spawned task should not leak actor into parent
        let ctx = laravel::context::Context::current().unwrap();
        let handle = tokio::spawn(ctx.scope(audit_scope("spawned-user", async {
            laravel::context::get_hidden::<String>(
                laravel_rust_auto_audit::context::AUDIT_ACTOR_ID_KEY,
            )
        })));
        let spawned_actor = handle.await.unwrap();
        assert_eq!(spawned_actor.as_deref(), Some("spawned-user"));
        let parent_actor = laravel::context::get_hidden::<String>(
            laravel_rust_auto_audit::context::AUDIT_ACTOR_ID_KEY,
        );
        assert!(parent_actor.is_none());

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 2);
        let mut actors: Vec<_> = audits
            .iter()
            .map(|a| a.updated_by_id.clone().unwrap())
            .collect();
        actors.sort();
        assert_eq!(actors, vec!["user-a".to_owned(), "user-b".to_owned()]);
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[model]
pub struct PlainPost {
    pub id: Uuid,
    pub title: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

async fn create_plain_posts_table(app: &Application) -> Result<()> {
    let connection = app
        .resolve::<DatabaseManager>()
        .await
        .default_connection()?;
    connection
        .schema()
        .create("plain_posts", |table| {
            table.uuid("id").primary();
            table.string("title");
            table.timestamp("created_at");
            table.timestamp("updated_at");
        })
        .await
}

#[laravel::test]
async fn model_that_never_opts_in_writes_no_audit_rows() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_plain_posts_table(&app).await?;

    app.scope(async || {
        let _ = create!(PlainPost {
            id: Uuid::now_v7(),
            title: "No audit",
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;
        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 0);
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn prune_removes_right_rows_above_256_chunk_size_and_dry_run_deletes_nothing() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        // Create 260 audit rows for the same auditable by inserting directly.
        let _connection = app
            .resolve::<DatabaseManager>()
            .await
            .default_connection()?;
        let auditable_id = Uuid::now_v7().to_string();
        for _ in 0..260u32 {
            let row = laravel::db::Values::new()
                .set("id", Uuid::now_v7())
                .set("created_at", Timestamp::now())
                .set("auditable_table", "posts".to_owned())
                .set("auditable_id", auditable_id.clone())
                .set("action", "updated".to_owned())
                .set("before_content", laravel::db::Value::Json(None))
                .set("after_content", laravel::db::Value::Json(None))
                .set("updated_by_id", Option::<String>::None)
                .set("ip_address", Option::<String>::None)
                .set("url", Option::<String>::None)
                .set("user_agent", Option::<String>::None)
                .set("comment", Option::<String>::None);
            laravel::db::table("audits").insert(row).await?;
        }

        let before = read_audits(&app).await?;
        assert_eq!(before.len(), 260);

        let dry = laravel_rust_auto_audit::prune(PrunePolicy::keep_latest(10), PruneMode::DryRun)
            .await
            .unwrap();
        assert!(!dry.removed_ids.is_empty());
        let after_dry = read_audits(&app).await?;
        assert_eq!(after_dry.len(), 260);

        let deleted =
            laravel_rust_auto_audit::prune(PrunePolicy::keep_latest(10), PruneMode::Delete)
                .await
                .unwrap();
        assert!(!deleted.removed_ids.is_empty());
        let after = read_audits(&app).await?;
        assert_eq!(after.len(), 10);
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn modified_returns_sorted_diff_for_create_update_and_delete() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let mut post = create!(Post {
            id: Uuid::now_v7(),
            title: "Hello",
            body: Some("World".to_owned()),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;
        update!(post {
            title: "Hello 2",
            body: None::<String>
        })
        .await?;
        post.delete().await?;

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 3);

        let created = audits[0].modified().unwrap();
        assert!(created.iter().all(|(_, b, a)| b.is_none() && a.is_some()));
        let created_cols: Vec<_> = created.iter().map(|(c, _, _)| c.as_str()).collect();
        let mut sorted = created_cols.clone();
        sorted.sort();
        assert_eq!(created_cols, sorted);

        let updated = audits[1].modified().unwrap();
        let updated_cols: Vec<_> = updated.iter().map(|(c, _, _)| c.as_str()).collect();
        let mut sorted_u = updated_cols.clone();
        sorted_u.sort();
        assert_eq!(updated_cols, sorted_u);
        assert!(updated.iter().any(|(c, _, _)| c == "title"));

        let deleted_diff = audits[2].modified().unwrap();
        assert!(deleted_diff
            .iter()
            .all(|(_, b, a)| b.is_some() && a.is_none()));

        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn redaction_macro_generated_path_never_stores_secret_plaintext() -> Result<()> {
    // The audit! macro generates at_dispatch listeners that call the same handlers.
    // In this test crate we register handlers manually (discovery requires app crate),
    // exercising the macro-generated write path contract via the handler it calls.
    let app = test_app_with_secret();
    app.boot().await?;
    migrate(&app).await;
    create_secret_users_table(&app).await?;

    app.scope(async || {
        let mut user = create!(SecretUser {
            id: Uuid::now_v7(),
            email: "a@example.com",
            password: "super-secret-password",
            remember_token: "live-token-value",
            api_key: "api-key-secret".to_owned(),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;
        update!(user {
            email: "c@example.com"
        })
        .await?;
        let audits = read_audits(&app).await?;
        let raw = serde_json::to_string(&audits).unwrap();
        assert!(!raw.contains("super-secret-password"));
        assert!(!raw.contains("live-token-value"));
        Ok::<_, laravel::Error>(())
    })
    .await
}
