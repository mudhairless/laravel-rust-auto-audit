use laravel::config::database::ConnectionConfig;
use laravel::config::Env;
use laravel::db::{self, DatabaseManager};
use laravel::model::{create, model, update};
use laravel::testing::MakesConsoleRequests;
use laravel::time::Timestamp;
use laravel::{Application, Result};
use laravel_rust_auto_audit::{
    audited_delete, audited_insert, audited_update, prune, record_read, Audit, AuditConfig,
    PruneMode, PrunePolicy,
};
use uuid::Uuid;

laravel::db::migrations!(fn audit_migrations = "database/migrations");

fn driver_url(var_primary: &str, var_alt: &str) -> Option<String> {
    std::env::var(var_primary)
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var(var_alt).ok().filter(|v| !v.is_empty()))
}

fn make_app(_driver: &str, url: &str) -> Application {
    let url = url.to_owned();
    Application::configure()
        .replace_env(Env::from_iter([("APP_ENV", "testing")]))
        .with_config(move |config, _| {
            config.database.default = "primary".into();
            let mut conn = ConnectionConfig::new(url.clone());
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
                laravel_rust_auto_audit::auditable::handle_created::<DriverPost>,
            );
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_updated::<DriverPost>,
            );
            events.listen_at_dispatch(
                laravel_rust_auto_audit::auditable::handle_deleted::<DriverPost>,
            );
        })
        .create()
}

#[model]
pub struct DriverPost {
    pub id: Uuid,
    pub title: String,
    pub body: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl laravel_rust_auto_audit::Auditable for DriverPost {}

mod driver_post_audit {
    laravel_rust_auto_audit::audit!(DriverPost, super::DriverPost);
}

async fn reset_schema(app: &Application) -> Result<()> {
    let conn = app
        .resolve::<DatabaseManager>()
        .await
        .default_connection()?;
    // Best-effort cleanup for reruns. Ignore errors when tables don't exist.
    let _ = conn.schema().drop_if_exists("driver_posts").await;
    let _ = conn.schema().drop_if_exists("audits").await;
    let _ = app
        .scope(async || db::table("migrations").delete().await)
        .await;
    Ok(())
}

async fn create_posts_table(app: &Application) -> Result<()> {
    let conn = app
        .resolve::<DatabaseManager>()
        .await
        .default_connection()?;
    conn.schema()
        .create("driver_posts", |table| {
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

async fn run_audit_prune_bulk_read_suite(driver: &str, url: &str) -> Result<()> {
    let app = make_app(driver, url);
    app.boot().await?;
    reset_schema(&app).await?;
    app.command("migrate").await.assert_successful();
    create_posts_table(&app).await?;

    // Audit (create/update/delete)
    app.scope(async || {
        let mut post = create!(DriverPost {
            id: Uuid::now_v7(),
            title: "Hello".to_owned(),
            body: Some("World".to_owned()),
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;
        update!(post {
            title: "Hello 2".to_owned()
        })
        .await?;
        post.delete().await?;

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 3, "{driver}: expected 3 audit rows");
        assert_eq!(audits[0].action, "created");
        assert_eq!(audits[1].action, "updated");
        assert_eq!(audits[2].action, "deleted");
        Ok::<_, laravel::Error>(())
    })
    .await?;

    // Read event
    app.scope(async || {
        // clear audits for a clean read assertion
        db::table("audits").delete().await?;
        let post = create!(DriverPost {
            id: Uuid::now_v7(),
            title: "Read me".to_owned(),
            body: None::<String>,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        })
        .await?;
        // clear the create audit
        db::table("audits").delete().await?;
        record_read(&post, Some("driver read test")).await?;
        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 1, "{driver}: expected 1 read audit row");
        assert_eq!(audits[0].action, "read");
        assert_eq!(audits[0].comment.as_deref(), Some("driver read test"));
        Ok::<_, laravel::Error>(())
    })
    .await?;

    // Bulk helpers (insert/update/delete)
    app.scope(async || {
        db::table("audits").delete().await?;
        let id = Uuid::now_v7();
        let now = Timestamp::now();
        let inserted = audited_insert::<DriverPost, _>(
            vec![db::values! {
                id: id,
                title: "Bulk".to_owned(),
                body: Option::<String>::None,
                created_at: now,
                updated_at: now
            }],
            "id",
            vec![id],
        )
        .await?;
        assert_eq!(inserted, 1, "{driver}: bulk insert count");

        let updated = audited_update::<DriverPost>(
            db::table("driver_posts").filter(db::col("id").eq(id)),
            db::values! { title: "Bulk updated".to_owned() },
        )
        .await?;
        assert_eq!(updated, 1, "{driver}: bulk update count");

        let deleted =
            audited_delete::<DriverPost>(db::table("driver_posts").filter(db::col("id").eq(id)))
                .await?;
        assert_eq!(deleted, 1, "{driver}: bulk delete count");

        let audits = read_audits(&app).await?;
        assert_eq!(audits.len(), 3, "{driver}: expected bulk audit rows");
        assert_eq!(audits[0].action, "created");
        assert_eq!(audits[1].action, "updated");
        assert_eq!(audits[2].action, "deleted");
        Ok::<_, laravel::Error>(())
    })
    .await?;

    // Prune (both-conditions conservative AND)
    app.scope(async || {
        db::table("audits").delete().await?;
        use laravel::time::ToSpan as _;
        let now_ts = Timestamp::now();
        let old = now_ts.checked_sub((10_i64 * 86_400).seconds()).unwrap();
        let recent_outside_keep = now_ts.checked_sub((3_i64 * 3_600).seconds()).unwrap();
        let recent_keep = now_ts.checked_sub(3_600_i64.seconds()).unwrap();
        let auditable_id = Uuid::now_v7().to_string();

        let mut ids: Vec<String> = Vec::new();
        for created_at in [old, recent_outside_keep, recent_keep] {
            let id = Uuid::now_v7();
            ids.push(id.to_string());
            let row = db::Values::new()
                .set("id", id)
                .set("created_at", created_at)
                .set("auditable_table", "driver_posts".to_owned())
                .set("auditable_id", auditable_id.clone())
                .set("action", "updated".to_owned())
                .set("before_content", db::Value::Json(None))
                .set("after_content", db::Value::Json(None))
                .set("updated_by_id", Option::<String>::None)
                .set("ip_address", Option::<String>::None)
                .set("url", Option::<String>::None)
                .set("user_agent", Option::<String>::None)
                .set("comment", Option::<String>::None);
            db::table("audits").insert(row).await?;
        }

        let report = prune(
            PrunePolicy::keep_latest_and_older_than(1, 5),
            PruneMode::Delete,
        )
        .await
        .unwrap();
        assert_eq!(
            report.removed_ids.len(),
            1,
            "{driver}: prune should remove only old+outside-keep"
        );
        assert_eq!(report.removed_ids[0], ids[0]);
        let remaining = read_audits(&app).await?;
        assert_eq!(
            remaining.len(),
            2,
            "{driver}: recent-outside-keep and keep-latest remain"
        );
        Ok::<_, laravel::Error>(())
    })
    .await?;

    Ok(())
}

#[laravel::test]
async fn postgres_runtime_audit_prune_bulk_read() -> Result<()> {
    let Some(url) = driver_url("POSTGRES_URL", "DATABASE_URL_POSTGRES") else {
        eprintln!("skipping postgres runtime suite: POSTGRES_URL not set");
        return Ok(());
    };
    run_audit_prune_bulk_read_suite("postgres", &url).await
}

#[laravel::test]
async fn mysql_runtime_audit_prune_bulk_read() -> Result<()> {
    let Some(url) = driver_url("MYSQL_URL", "DATABASE_URL_MYSQL") else {
        eprintln!("skipping mysql runtime suite: MYSQL_URL not set");
        return Ok(());
    };
    run_audit_prune_bulk_read_suite("mysql", &url).await
}
