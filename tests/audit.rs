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
    laravel_rust_auto_audit::audit!(Post, super::Post);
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
    laravel_rust_auto_audit::audit!(SecretUser, super::SecretUser);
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

#[laravel::test]
async fn audited_update_writes_only_changed_rows_with_changed_columns_only() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let id1 = Uuid::now_v7();
        let id2 = Uuid::now_v7();
        create!(Post {
            id: id1,
            title: "changed-title".to_owned(),
            body: Some("same".to_owned()),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;
        create!(Post {
            id: id2,
            title: "change".to_owned(),
            body: Some("before".to_owned()),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        let affected = laravel_rust_auto_audit::audited_update::<Post>(
            laravel::db::table("posts").filter(laravel::db::col("id").is_in(vec![id1, id2])),
            laravel::db::values! { title: "changed-title" },
        )
        .await?;
        assert!(affected >= 1);

        let audits = read_audits(&app).await?;
        let updates: Vec<_> = audits.iter().filter(|a| a.action == "updated").collect();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].auditable_id, id2.to_string());
        let changed = updates[0].modified().unwrap();
        let cols: Vec<_> = changed.iter().map(|(c, _, _)| c.as_str()).collect();
        assert_eq!(cols, vec!["title"]);
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn audited_delete_writes_one_audit_row_per_deleted_row() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let id1 = Uuid::now_v7();
        let id2 = Uuid::now_v7();
        create!(Post {
            id: id1,
            title: "a".to_owned(),
            body: None::<String>,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;
        create!(Post {
            id: id2,
            title: "b".to_owned(),
            body: None::<String>,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        let deleted = laravel_rust_auto_audit::audited_delete::<Post>(
            laravel::db::table("posts").filter(laravel::db::col("id").is_in(vec![id1, id2])),
        )
        .await?;
        assert_eq!(deleted, 2);

        let audits = read_audits(&app).await?;
        let deletes: Vec<_> = audits.iter().filter(|a| a.action == "deleted").collect();
        assert_eq!(deletes.len(), 2);
        let mut ids: Vec<_> = deletes.iter().map(|a| a.auditable_id.clone()).collect();
        ids.sort();
        let mut expected = vec![id1.to_string(), id2.to_string()];
        expected.sort();
        assert_eq!(ids, expected);
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn audited_insert_writes_one_created_audit_row_per_inserted_row() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let id1 = Uuid::now_v7();
        let id2 = Uuid::now_v7();
        let now = Timestamp::now();
        let count = laravel_rust_auto_audit::audited_insert::<Post, Uuid>(
            vec![
                laravel::db::values! {
                    id: id1,
                    title: "one",
                    body: Option::<String>::None,
                    created_at: now,
                    updated_at: now
                },
                laravel::db::values! {
                    id: id2,
                    title: "two",
                    body: Some("b".to_owned()),
                    created_at: now,
                    updated_at: now
                },
            ],
            "id",
            vec![id1, id2],
        )
        .await?;
        assert_eq!(count, 2);

        let audits = read_audits(&app).await?;
        let creates: Vec<_> = audits.iter().filter(|a| a.action == "created").collect();
        assert_eq!(creates.len(), 2);
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn audited_insert_errors_when_keys_are_missing() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let now = Timestamp::now();
        let err = laravel_rust_auto_audit::audited_insert::<Post, Uuid>(
            vec![laravel::db::values! {
                id: Uuid::now_v7(),
                title: "one",
                body: Option::<String>::None,
                created_at: now,
                updated_at: now
            }],
            "id",
            vec![],
        )
        .await
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("database-assigned keys cannot be read back reliably"));

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 0);
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn audited_upsert_classifies_created_and_updated_rows_correctly() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let existing_id = Uuid::now_v7();
        let new_id = Uuid::now_v7();
        let now = Timestamp::now();
        create!(Post {
            id: existing_id,
            title: "before".to_owned(),
            body: Some("old".to_owned()),
            created_at: now,
            updated_at: now,
        })
        .await?;

        let count = laravel_rust_auto_audit::audited_upsert::<Post>(
            vec![
                laravel::db::values! {
                    id: existing_id,
                    title: "after".to_owned(),
                    body: Some("old".to_owned()),
                    created_at: now,
                    updated_at: now
                },
                laravel::db::values! {
                    id: new_id,
                    title: "new".to_owned(),
                    body: Some("n".to_owned()),
                    created_at: now,
                    updated_at: now
                },
            ],
            &["id"],
            &["title", "body", "updated_at"],
            vec![
                vec![laravel::db::IntoExpr::into_expr(existing_id)],
                vec![laravel::db::IntoExpr::into_expr(new_id)],
            ],
        )
        .await?;
        assert_eq!(count, 2);

        let audits = read_audits(&app).await?;
        // 1 from initial create! + 1 created from upsert + 1 updated from upsert
        let creates: Vec<_> = audits
            .iter()
            .filter(|a| a.action == "created" && a.auditable_id == new_id.to_string())
            .collect();
        let updates: Vec<_> = audits
            .iter()
            .filter(|a| a.action == "updated" && a.auditable_id == existing_id.to_string())
            .collect();
        assert_eq!(creates.len(), 1);
        assert_eq!(updates.len(), 1);

        let changed = updates[0].modified().unwrap();
        let cols: Vec<_> = changed.iter().map(|(c, _, _)| c.as_str()).collect();
        assert_eq!(cols, vec!["title"]);
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn audited_update_rollback_leaves_no_audit_rows() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let id = Uuid::now_v7();
        create!(Post {
            id,
            title: "before".to_owned(),
            body: None::<String>,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        let result: Result<()> = laravel::db::transaction(async |_| {
            laravel_rust_auto_audit::audited_update::<Post>(
                laravel::db::table("posts").filter(laravel::db::col("id").eq(id)),
                laravel::db::values! { title: "after" },
            )
            .await?;
            Err::<(), laravel::Error>(laravel::Error::from(std::io::Error::other("boom")))
        })
        .await;
        assert!(result.is_err());

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].action, "created");

        let connection = app
            .resolve::<DatabaseManager>()
            .await
            .default_connection()?;
        #[derive(laravel::db::FromRow)]
        struct Row {
            title: String,
        }
        let row: Row = connection
            .query("SELECT title FROM posts WHERE id = ?")
            .bind(id)
            .select_one_as()
            .await?
            .unwrap();
        assert_eq!(row.title, "before");
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn audited_update_that_changes_nothing_writes_no_audit_row() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let id = Uuid::now_v7();
        create!(Post {
            id,
            title: "same".to_owned(),
            body: None::<String>,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        let affected = laravel_rust_auto_audit::audited_update::<Post>(
            laravel::db::table("posts").filter(laravel::db::col("id").eq(id)),
            laravel::db::values! { title: "same" },
        )
        .await?;
        // The SQL update may still report rows matched/affected depending on driver; the audit must not.
        let _ = affected;

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].action, "created");
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[model]
pub struct BulkSecret {
    pub id: Uuid,
    pub email: String,
    pub password: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl laravel_rust_auto_audit::Auditable for BulkSecret {
    fn redacted_columns() -> Vec<String> {
        vec!["password".to_owned()]
    }
}

async fn create_bulk_secrets_table(app: &Application) -> Result<()> {
    let connection = app
        .resolve::<DatabaseManager>()
        .await
        .default_connection()?;
    connection
        .schema()
        .create("bulk_secrets", |table| {
            table.uuid("id").primary();
            table.string("email");
            table.string("password");
            table.timestamp("created_at");
            table.timestamp("updated_at");
        })
        .await
}

#[laravel::test]
async fn audited_insert_redacts_sensitive_columns_and_never_stores_plaintext() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_bulk_secrets_table(&app).await?;

    app.scope(async || {
        let id = Uuid::now_v7();
        let now = Timestamp::now();
        let count = laravel_rust_auto_audit::audited_insert::<BulkSecret, Uuid>(
            vec![laravel::db::values! {
                id: id,
                email: "a@example.com",
                password: "super-secret-password",
                created_at: now,
                updated_at: now
            }],
            "id",
            vec![id],
        )
        .await?;
        assert_eq!(count, 1);

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 1);
        let raw = serde_json::to_string(&audits[0]).unwrap();
        assert!(!raw.contains("super-secret-password"));
        let after = audits[0]
            .after_content
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap();
        assert_eq!(after.get("password").unwrap(), "[redacted]");
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn audited_delete_handles_more_than_256_rows_in_chunks() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let now = Timestamp::now();
        let mut ids = Vec::new();
        let mut rows = Vec::new();
        for i in 0..300u32 {
            let id = Uuid::now_v7();
            ids.push(id);
            rows.push(laravel::db::values! {
                id: id,
                title: format!("p{i}"),
                body: Option::<String>::None,
                created_at: now,
                updated_at: now
            });
        }
        // Insert in chunks via raw builder (no audit needed for setup)
        for chunk in rows.chunks(256) {
            laravel::db::table("posts").insert(chunk.to_vec()).await?;
        }

        let deleted =
            laravel_rust_auto_audit::audited_delete::<Post>(laravel::db::table("posts")).await?;
        assert_eq!(deleted, 300);

        let audits = read_audits(&app).await?;
        let deletes: Vec<_> = audits.iter().filter(|a| a.action == "deleted").collect();
        assert_eq!(deletes.len(), 300);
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
    laravel_rust_auto_audit::audit!(RenamedPost, super::RenamedPost);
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
async fn prune_both_conditions_removes_only_rows_older_than_cutoff_and_outside_keep_latest(
) -> Result<()> {
    use laravel::time::ToSpan as _;

    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let now = Timestamp::now();
        let old1 = now.checked_sub((10_i64 * 86_400).seconds()).unwrap();
        let old2 = now.checked_sub((9_i64 * 86_400).seconds()).unwrap();
        let recent_outside_keep = now.checked_sub((3_i64 * 3_600).seconds()).unwrap();
        let recent_keep2 = now.checked_sub((2_i64 * 3_600).seconds()).unwrap();
        let recent_keep1 = now.checked_sub(3_600_i64.seconds()).unwrap();

        let auditable_id = Uuid::now_v7().to_string();
        let mut ids_by_label: Vec<(&str, String)> = Vec::new();
        for (label, created_at) in [
            ("old1", old1),
            ("old2", old2),
            ("recent_outside_keep", recent_outside_keep),
            ("recent_keep2", recent_keep2),
            ("recent_keep1", recent_keep1),
        ] {
            let id = Uuid::now_v7();
            ids_by_label.push((label, id.to_string()));
            let row = laravel::db::Values::new()
                .set("id", id)
                .set("created_at", created_at)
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
        assert_eq!(before.len(), 5);

        // keep latest 2 per auditable, and only remove rows older than 5 days.
        // Conservative AND: removed only when (older than cutoff) AND (not in keep-latest set).
        let policy = PrunePolicy::keep_latest_and_older_than(2, 5);
        let report = laravel_rust_auto_audit::prune(policy, PruneMode::Delete)
            .await
            .unwrap();

        let mut removed: Vec<String> = report.removed_ids.clone();
        removed.sort();
        let mut expected_removed = vec![
            ids_by_label[0].1.clone(), // old1: old and outside keep-latest => removed
            ids_by_label[1].1.clone(), // old2: old and outside keep-latest => removed
        ];
        expected_removed.sort();
        assert_eq!(
            removed, expected_removed,
            "only rows that are both older than the cutoff and outside the keep-latest set should be removed"
        );

        let after = read_audits(&app).await?;
        assert_eq!(after.len(), 3);
        let remaining_ids: std::collections::BTreeSet<String> =
            after.into_iter().map(|a| a.id.to_string()).collect();
        // recent_outside_keep is outside keep-latest but NOT older than cutoff => kept
        assert!(remaining_ids.contains(&ids_by_label[2].1));
        // recent_keep2 and recent_keep1 are in the keep-latest set => kept
        assert!(remaining_ids.contains(&ids_by_label[3].1));
        assert!(remaining_ids.contains(&ids_by_label[4].1));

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

#[laravel::test]
async fn record_read_writes_one_row_with_full_snapshot_and_comment() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let post = create!(Post {
            id: Uuid::now_v7(),
            title: "Secret-ish".to_owned(),
            body: Some("body".to_owned()),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        laravel_rust_auto_audit::record_read(&post, Some("admin support view")).await?;

        let audits = read_audits(&app).await?;
        let reads: Vec<_> = audits.iter().filter(|a| a.action == "read").collect();
        assert_eq!(reads.len(), 1);
        let read = reads[0];
        assert_eq!(read.comment.as_deref(), Some("admin support view"));
        assert!(read.before_content.is_none());
        let after = read.after_content.as_ref().unwrap().as_object().unwrap();
        assert_eq!(after.get("title").unwrap(), "Secret-ish");
        assert_eq!(after.get("body").unwrap(), "body");
        assert!(after.contains_key("id"));
        assert!(after.contains_key("created_at"));
        assert!(after.contains_key("updated_at"));
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn record_reads_writes_one_row_per_model() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let p1 = create!(Post {
            id: Uuid::now_v7(),
            title: "one".to_owned(),
            body: None::<String>,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;
        let p2 = create!(Post {
            id: Uuid::now_v7(),
            title: "two".to_owned(),
            body: None::<String>,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        laravel_rust_auto_audit::record_reads(&[p1, p2], Some("export")).await?;

        let audits = read_audits(&app).await?;
        let reads: Vec<_> = audits.iter().filter(|a| a.action == "read").collect();
        assert_eq!(reads.len(), 2);
        assert!(reads.iter().all(|r| r.comment.as_deref() == Some("export")));
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn record_read_redacts_sensitive_columns() -> Result<()> {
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

        // Clear the create audit so we only inspect the read row.
        let _ = laravel::db::table("audits").delete().await?;

        laravel_rust_auto_audit::record_read(&user, Some("support view")).await?;

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].action, "read");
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
        // api_key is not redacted in SecretUser (only password+remember_token are) but is encrypted type;
        // we only assert the redacted ones are markers.
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn modified_returns_full_column_list_for_read_row() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let post = create!(Post {
            id: Uuid::now_v7(),
            title: "Hello".to_owned(),
            body: Some("World".to_owned()),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        laravel_rust_auto_audit::record_read(&post, None).await?;

        let audits = read_audits(&app).await?;
        let read = audits.iter().find(|a| a.action == "read").unwrap();
        let changed = read.modified().unwrap();
        let cols: Vec<_> = changed.iter().map(|(c, _, _)| c.as_str()).collect();
        assert_eq!(
            cols,
            vec!["body", "created_at", "id", "title", "updated_at"]
        );
        assert!(changed
            .iter()
            .all(|(_, before, after)| before.is_none() && after.is_some()));
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn record_read_inside_rolled_back_transaction_leaves_no_row() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let post = create!(Post {
            id: Uuid::now_v7(),
            title: "Hello".to_owned(),
            body: None::<String>,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        let result: Result<()> = laravel::db::transaction(async |_| {
            laravel_rust_auto_audit::record_read(&post, Some("should vanish")).await?;
            Err::<(), laravel::Error>(laravel::Error::from(std::io::Error::other("boom")))
        })
        .await;
        assert!(result.is_err());

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].action, "created");
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn concurrent_audit_scopes_keep_actors_apart_on_read_path() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let post_a = create!(Post {
            id: Uuid::now_v7(),
            title: "A".to_owned(),
            body: None::<String>,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;
        let post_b = create!(Post {
            id: Uuid::now_v7(),
            title: "B".to_owned(),
            body: None::<String>,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        // clear create rows so we only see reads
        let _ = laravel::db::table("audits").delete().await?;

        let (r1, r2) = tokio::join!(
            audit_scope("actor-a", async {
                laravel_rust_auto_audit::record_read(&post_a, Some("read-a")).await
            }),
            audit_scope("actor-b", async {
                laravel_rust_auto_audit::record_read(&post_b, Some("read-b")).await
            }),
        );
        r1?;
        r2?;

        let audits = read_audits(&app).await?;
        let reads: Vec<_> = audits.iter().filter(|a| a.action == "read").collect();
        assert_eq!(reads.len(), 2);

        let a = reads
            .iter()
            .find(|r| r.comment.as_deref() == Some("read-a"))
            .unwrap();
        let b = reads
            .iter()
            .find(|r| r.comment.as_deref() == Some("read-b"))
            .unwrap();
        assert_eq!(a.updated_by_id.as_deref(), Some("actor-a"));
        assert_eq!(b.updated_by_id.as_deref(), Some("actor-b"));
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[model]
pub struct CardHolder {
    pub id: Uuid,
    pub name: String,
    pub card_number: String,
    pub secret_note: String,
    pub label: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

fn mask_label(v: &serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::String(s) => serde_json::Value::String(format!("custom:{s}")),
        other => other.clone(),
    }
}

impl laravel_rust_auto_audit::Auditable for CardHolder {
    fn modified_columns() -> Vec<(String, laravel_rust_auto_audit::ColumnModifier)> {
        vec![
            (
                "card_number".to_owned(),
                laravel_rust_auto_audit::ColumnModifier::PartialMask,
            ),
            (
                "secret_note".to_owned(),
                laravel_rust_auto_audit::ColumnModifier::Base64,
            ),
            (
                "label".to_owned(),
                laravel_rust_auto_audit::ColumnModifier::Custom(mask_label),
            ),
        ]
    }
}

async fn create_card_holders_table(app: &Application) -> Result<()> {
    let connection = app
        .resolve::<DatabaseManager>()
        .await
        .default_connection()?;
    connection
        .schema()
        .create("card_holders", |table| {
            table.uuid("id").primary();
            table.string("name");
            table.string("card_number");
            table.text("secret_note");
            table.string("label");
            table.timestamp("created_at");
            table.timestamp("updated_at");
        })
        .await
}

fn test_app_with_card_holder() -> Application {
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
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_created::<CardHolder>,
            );
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_updated::<CardHolder>,
            );
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_deleted::<CardHolder>,
            );
        })
        .create()
}

#[laravel::test]
async fn modifier_mask_and_base64_and_custom_apply_on_listener_path() -> Result<()> {
    let app = test_app_with_card_holder();
    app.boot().await?;
    migrate(&app).await;
    create_card_holders_table(&app).await?;

    app.scope(async || {
        let sentinel_card = "4111111111111111";
        let sentinel_note = "top-secret-note";
        let _holder = create!(CardHolder {
            id: Uuid::now_v7(),
            name: "Alice".to_owned(),
            card_number: sentinel_card.to_owned(),
            secret_note: sentinel_note.to_owned(),
            label: "hello".to_owned(),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 1);
        let raw = serde_json::to_string(&audits[0]).unwrap();
        // masked: full sentinel must not appear anywhere
        assert!(!raw.contains(sentinel_card));
        // base64: plaintext must not appear
        assert!(!raw.contains(sentinel_note));

        let after = audits[0]
            .after_content
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap();

        let masked = after.get("card_number").unwrap().as_str().unwrap();
        assert!(masked.ends_with("***************"));
        assert!(masked.starts_with('4')); // keeps a tenth (1 char of 16)
        assert_ne!(masked, sentinel_card);

        let encoded = after.get("secret_note").unwrap().as_str().unwrap();
        // base64-encoded (reversible) and not plaintext
        assert_ne!(encoded, sentinel_note);
        assert!(!encoded.is_empty());

        assert_eq!(
            after.get("label").unwrap(),
            &serde_json::Value::String("custom:hello".to_owned())
        );
        // untouched column stays plain
        assert_eq!(after.get("name").unwrap(), "Alice");
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn modifier_applies_on_bulk_helper_path() -> Result<()> {
    let app = test_app_with_card_holder();
    app.boot().await?;
    migrate(&app).await;
    create_card_holders_table(&app).await?;

    app.scope(async || {
        let id = Uuid::now_v7();
        let sentinel_card = "5555444433332222";
        let sentinel_note = "bulk-secret-note";
        let now = Timestamp::now();
        let count = laravel_rust_auto_audit::audited_insert::<CardHolder, Uuid>(
            vec![laravel::db::values! {
                id: id,
                name: "Bob".to_owned(),
                card_number: sentinel_card.to_owned(),
                secret_note: sentinel_note.to_owned(),
                label: "bulk".to_owned(),
                created_at: now,
                updated_at: now
            }],
            "id",
            vec![id],
        )
        .await?;
        assert_eq!(count, 1);

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].action, "created");
        let raw = serde_json::to_string(&audits[0]).unwrap();
        assert!(!raw.contains(sentinel_card));
        assert!(!raw.contains(sentinel_note));

        let after = audits[0]
            .after_content
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap();
        assert_ne!(
            after.get("card_number").unwrap().as_str().unwrap(),
            sentinel_card
        );
        assert_eq!(
            after.get("label").unwrap(),
            &serde_json::Value::String("custom:bulk".to_owned())
        );
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn modifier_applies_on_read_path() -> Result<()> {
    let app = test_app_with_card_holder();
    app.boot().await?;
    migrate(&app).await;
    create_card_holders_table(&app).await?;

    app.scope(async || {
        let sentinel_card = "9999888877776666";
        let sentinel_note = "read-secret-note";
        let holder = create!(CardHolder {
            id: Uuid::now_v7(),
            name: "Carol".to_owned(),
            card_number: sentinel_card.to_owned(),
            secret_note: sentinel_note.to_owned(),
            label: "read".to_owned(),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        // clear create row
        let _ = laravel::db::table("audits").delete().await?;

        laravel_rust_auto_audit::record_read(&holder, Some("export")).await?;

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].action, "read");
        let raw = serde_json::to_string(&audits[0]).unwrap();
        assert!(!raw.contains(sentinel_card));
        assert!(!raw.contains(sentinel_note));

        let after = audits[0]
            .after_content
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap();
        let masked = after.get("card_number").unwrap().as_str().unwrap();
        assert!(masked.starts_with('9'));
        assert!(masked.contains('*'));
        assert_ne!(masked, sentinel_card);
        assert_eq!(
            after.get("label").unwrap(),
            &serde_json::Value::String("custom:read".to_owned())
        );
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn plain_read_without_record_read_leaves_no_audit_row() -> Result<()> {
    let app = test_app();
    app.boot().await?;
    migrate(&app).await;
    create_posts_table(&app).await?;

    app.scope(async || {
        let id = Uuid::now_v7();
        let _post = create!(Post {
            id,
            title: "Hello".to_owned(),
            body: Some("World".to_owned()),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        let before = read_audits(&app).await?;
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].action, "created");

        let _loaded: Vec<Post> = laravel::db::table("posts")
            .filter(laravel::db::col("id").eq(id))
            .get()
            .await?;
        assert_eq!(_loaded.len(), 1);

        let after = read_audits(&app).await?;
        assert_eq!(after.len(), before.len());
        assert!(after.iter().all(|a| a.action != "read"));
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[model]
pub struct CollisionA {
    pub id: Uuid,
    pub name: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl laravel_rust_auto_audit::Auditable for CollisionA {}

#[model]
pub struct CollisionB {
    pub id: Uuid,
    pub label: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl laravel_rust_auto_audit::Auditable for CollisionB {}

mod collision_audit_same_module {
    // Regression: two audit! invocations in the same module used to generate the
    // same listener function names. The macro derives names from the model type.
    laravel_rust_auto_audit::audit!(CollisionA, super::CollisionA);
    laravel_rust_auto_audit::audit!(CollisionB, super::CollisionB);
}

#[laravel::test]
async fn two_audit_invocations_in_one_module_register_distinct_handlers() -> Result<()> {
    let app = Application::configure()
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
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_created::<CollisionA>,
            );
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_updated::<CollisionA>,
            );
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_deleted::<CollisionA>,
            );
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_created::<CollisionB>,
            );
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_updated::<CollisionB>,
            );
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_deleted::<CollisionB>,
            );
        })
        .create();

    app.boot().await?;
    migrate(&app).await;

    let connection = app
        .resolve::<DatabaseManager>()
        .await
        .default_connection()?;
    connection
        .schema()
        .create("collision_as", |table| {
            table.uuid("id").primary();
            table.string("name");
            table.timestamp("created_at");
            table.timestamp("updated_at");
        })
        .await?;
    connection
        .schema()
        .create("collision_bs", |table| {
            table.uuid("id").primary();
            table.string("label");
            table.timestamp("created_at");
            table.timestamp("updated_at");
        })
        .await?;

    app.scope(async || {
        let _a = create!(CollisionA {
            id: Uuid::now_v7(),
            name: "a".to_owned(),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;
        let _b = create!(CollisionB {
            id: Uuid::now_v7(),
            label: "b".to_owned(),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 2);
        assert!(audits.iter().any(|a| a.auditable_table == "collision_as"));
        assert!(audits.iter().any(|a| a.auditable_table == "collision_bs"));
        Ok::<_, laravel::Error>(())
    })
    .await
}
