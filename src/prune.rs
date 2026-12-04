use laravel::db;
use serde_json::Value as JsonValue;

use crate::audit::{resolve_config, Audit};

pub const PRUNE_BATCH_SIZE: usize = 256;

#[derive(Debug, Clone)]
pub struct PrunePolicy {
    pub keep_latest_per_auditable: Option<usize>,
    pub older_than_days: Option<u64>,
}

impl PrunePolicy {
    pub fn keep_latest(n: usize) -> Self {
        Self {
            keep_latest_per_auditable: Some(n),
            older_than_days: None,
        }
    }

    pub fn older_than_days(days: u64) -> Self {
        Self {
            keep_latest_per_auditable: None,
            older_than_days: Some(days),
        }
    }

    pub fn keep_latest_and_older_than(n: usize, days: u64) -> Self {
        Self {
            keep_latest_per_auditable: Some(n),
            older_than_days: Some(days),
        }
    }

    fn validate(&self) -> Result<(), String> {
        if self.keep_latest_per_auditable.is_none() && self.older_than_days.is_none() {
            return Err(
                "prune policy requires at least one of keep_latest_per_auditable or older_than_days"
                    .to_owned(),
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PruneMode {
    DryRun,
    Dump,
    Delete,
}

#[derive(Debug, Clone, Default)]
pub struct PruneReport {
    pub removed_ids: Vec<String>,
    pub removed_rows: Vec<JsonValue>,
}

pub async fn prune(policy: PrunePolicy, mode: PruneMode) -> Result<PruneReport, String> {
    policy.validate()?;

    let (table_name, connection) = resolve_config();
    let audits = load_all_audits(&table_name, connection.as_deref()).await?;

    let cutoff = policy.older_than_days.map(|days| {
        use laravel::time::ToSpan as _;
        let now = laravel::time::Timestamp::now();
        let secs = i64::try_from(days.saturating_mul(86_400)).unwrap_or(i64::MAX);
        now.checked_sub(secs.seconds())
            .unwrap_or(laravel::time::Timestamp::MIN)
    });

    let to_remove = select_for_prune(&audits, policy.keep_latest_per_auditable, cutoff);

    let mut report = PruneReport::default();

    for chunk in to_remove.chunks(PRUNE_BATCH_SIZE) {
        for audit in chunk {
            report.removed_ids.push(audit.id.to_string());
            if matches!(mode, PruneMode::Dump | PruneMode::DryRun) {
                let value = serde_json::to_value(audit).map_err(|e| e.to_string())?;
                report.removed_rows.push(value);
            }
        }
    }

    if !matches!(mode, PruneMode::DryRun) {
        let ids: Vec<uuid::Uuid> = to_remove.iter().map(|a| a.id).collect();
        delete_ids(&table_name, connection.as_deref(), &ids).await?;
    }

    // Dump mode returns removed rows; Delete mode should not keep them in report.rows
    // as per spec "dump (return the removed rows ...)"; dry run also reports.
    if matches!(mode, PruneMode::Delete) {
        report.removed_rows.clear();
    }

    Ok(report)
}

async fn load_all_audits(table_name: &str, connection: Option<&str>) -> Result<Vec<Audit>, String> {
    let mut all = Vec::new();
    let mut offset: usize = 0;

    loop {
        let mut query = db::table(table_name.to_owned())
            .select([
                "id",
                "created_at",
                "auditable_table",
                "auditable_id",
                "action",
                "before_content",
                "after_content",
                "updated_by_id",
                "ip_address",
                "url",
                "user_agent",
                "comment",
            ])
            .order_by("created_at")
            .order_by("id")
            .limit(PRUNE_BATCH_SIZE as u64)
            .offset(offset as u64);

        if let Some(conn) = connection {
            query = query.connection(conn.to_owned());
        }

        let rows: Vec<Audit> = query.get().await.map_err(|e| e.to_string())?;
        let count = rows.len();
        all.extend(rows);
        if count < PRUNE_BATCH_SIZE {
            break;
        }
        offset += count;
    }

    Ok(all)
}

fn select_for_prune(
    audits: &[Audit],
    keep_latest: Option<usize>,
    cutoff: Option<laravel::time::Timestamp>,
) -> Vec<&Audit> {
    use std::collections::{BTreeMap, BTreeSet};

    let mut keep_ids: BTreeSet<String> = BTreeSet::new();

    if let Some(n) = keep_latest {
        let mut groups: BTreeMap<(String, String), Vec<&Audit>> = BTreeMap::new();
        for audit in audits {
            groups
                .entry((audit.auditable_table.clone(), audit.auditable_id.clone()))
                .or_default()
                .push(audit);
        }
        for (_key, mut group) in groups {
            group.sort_by(|a, b| {
                b.created_at
                    .cmp(&a.created_at)
                    .then_with(|| b.id.cmp(&a.id))
            });
            for audit in group.into_iter().take(n) {
                keep_ids.insert(audit.id.to_string());
            }
        }
    }

    let mut to_remove = Vec::new();
    for audit in audits {
        let id = audit.id.to_string();
        if keep_ids.contains(&id) {
            continue;
        }

        let older_than_cutoff = cutoff.map(|c| audit.created_at < c).unwrap_or(false);

        let should_remove = match (keep_latest.is_some(), cutoff.is_some()) {
            (true, true) => older_than_cutoff,
            (true, false) => true, // not in keep set (we already continued if in keep set)
            (false, true) => older_than_cutoff,
            (false, false) => false,
        };

        if should_remove {
            to_remove.push(audit);
        }
    }

    to_remove
}

async fn delete_ids(
    table_name: &str,
    connection: Option<&str>,
    ids: &[uuid::Uuid],
) -> Result<(), String> {
    for chunk in ids.chunks(PRUNE_BATCH_SIZE) {
        let mut query =
            db::table(table_name.to_owned()).filter(db::col("id").is_in(chunk.to_vec()));
        if let Some(conn) = connection {
            query = query.connection(conn.to_owned());
        }
        query.delete().await.map_err(|e| e.to_string())?;
    }
    Ok(())
}
