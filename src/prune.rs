use serde_json::Value as JsonValue;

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
    pub removed_rows: Vec<JsonValue>, // populated in Dump or DryRun if desired
}

pub async fn prune(_policy: PrunePolicy, _mode: PruneMode) -> Result<PruneReport, String> {
    // TODO: implement with batched queries (256) against audits table
    Err("prune not yet implemented".to_string())
}
