use laravel::config::database::ConnectionConfig;
use laravel::config::Env;
use laravel::db::{self, DatabaseManager};
use laravel::model::{create, model, update};
use laravel::testing::MakesConsoleRequests;
use laravel::time::Timestamp;
use laravel::{Application, Result};
use laravel_rust_auto_audit::{
    audit, audit_scope, audited_delete, audited_update, record_read, Audit, AuditConfig,
    AuditServiceProvider, ColumnModifier,
};
use uuid::Uuid;

#[model]
pub struct Post {
    pub id: Uuid,
    pub title: String,
    pub body: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl laravel_rust_auto_audit::Auditable for Post {
    fn modified_columns() -> Vec<(String, ColumnModifier)> {
        vec![("title".to_owned(), ColumnModifier::PartialMask)]
    }
}

audit!(Post);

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

#[tokio::main]
async fn main() -> Result<()> {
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
        .with_providers(|providers| {
            providers.add(AuditServiceProvider);
        })
        .with_events(|events, _| {
            events.listen_at_dispatch(laravel_rust_auto_audit::auditable::handle_created::<Post>);
            events.listen_at_dispatch(laravel_rust_auto_audit::auditable::handle_updated::<Post>);
            events.listen_at_dispatch(laravel_rust_auto_audit::auditable::handle_deleted::<Post>);
        })
        .create();

    app.boot().await?;
    app.command("migrate").await.assert_successful();
    create_posts_table(&app).await?;

    app.scope(async || {
        audit_scope("user-42", async {
            let mut post = create!(Post {
                id: Uuid::now_v7(),
                title: "Hello".to_owned(),
                body: Some("World".to_owned()),
                created_at: Timestamp::now(),
                updated_at: Timestamp::now(),
            })
            .await?;

            // Explicit read event: records who read this row and when.
            // A find() with no record_read leaves no audit row.
            record_read(&post, Some("admin support view")).await?;

            update!(post { title: "Hello, audited".to_owned() }).await?;
            post.delete().await?;

            // Bulk helpers: raw builder paths are unaudited when called directly.
            // These helpers make the audited route explicit.
            let bulk_id = Uuid::now_v7();
            let now = Timestamp::now();
            db::table("posts")
                .insert(db::values! {
                    id: bulk_id,
                    title: "Bulk".to_owned(),
                    body: Option::<String>::None,
                    created_at: now,
                    updated_at: now
                })
                .await?;

            audited_update::<Post>(
                db::table("posts").filter(db::col("id").eq(bulk_id)),
                db::values! { title: "Bulk updated".to_owned() },
            )
            .await?;

            audited_delete::<Post>(db::table("posts").filter(db::col("id").eq(bulk_id))).await?;

            Ok::<_, laravel::Error>(())
        })
        .await?;

        let audits: Vec<Audit> = app
            .resolve::<DatabaseManager>()
            .await
            .default_connection()?
            .query(
                "SELECT id, created_at, auditable_table, auditable_id, action, before_content, after_content, updated_by_id, ip_address, url, user_agent, comment FROM audits ORDER BY created_at, id",
            )
            .select_as()
            .await?;

        for audit in &audits {
            let changed = audit.modified().unwrap();
            let changed_cols: Vec<_> = changed.iter().map(|(c, _, _)| c.as_str()).collect();
            println!(
                "action={} table={} actor={} comment={} changed={:?}",
                audit.action,
                audit.auditable_table,
                audit.updated_by_id.as_deref().unwrap_or("<none>"),
                audit.comment.as_deref().unwrap_or("<none>"),
                changed_cols
            );
            if audit.action == "read" {
                if let Some(after) = audit.after_content.as_ref().and_then(|v| v.as_object()) {
                    println!("  read snapshot title(masked)={:?}", after.get("title"));
                }
            }
        }

        Ok::<_, laravel::Error>(())
    })
    .await
}
