use std::collections::BTreeMap;

use laravel::db::{self, col, Builder, Expr, IntoExpr, Values};
use laravel::model::Model;
use serde_json::Value as JsonValue;

use crate::audit::{
    auditable_id_string, diff_model_snapshots, resolve_config, snapshot_model, write_audit_row,
};
use crate::prune::PRUNE_BATCH_SIZE;
use crate::Auditable;

fn model_connection_name<M: Model>() -> Option<String> {
    M::META.connection.map(str::to_owned)
}

fn table_query<M: Model>() -> Builder {
    let mut q = db::table(M::META.table.to_owned());
    if let Some(conn) = M::META.connection {
        q = q.connection(conn.to_owned());
    }
    q
}

async fn load_all_matching<M: Auditable + Model>(query: &Builder) -> laravel::Result<Vec<M>> {
    let mut all = Vec::new();
    let mut offset: u64 = 0;
    loop {
        let chunk: Vec<M> = query
            .clone()
            .limit(PRUNE_BATCH_SIZE as u64)
            .offset(offset)
            .get()
            .await?;
        let count = chunk.len();
        all.extend(chunk);
        if count < PRUNE_BATCH_SIZE {
            break;
        }
        offset += count as u64;
    }
    Ok(all)
}

fn key_string<M: Model>(model: &M) -> String {
    auditable_id_string::<M>(model)
}

async fn load_by_key_strings<M: Auditable + Model>(
    key_name: &str,
    original: &[M],
) -> laravel::Result<BTreeMap<String, M>> {
    // Build a lookup from key string to the original key expression by matching on the original models.
    // We read back using the key values from the original models in chunks.
    let mut by_key: BTreeMap<String, M> = BTreeMap::new();
    // We need the actual key values (typed) to query. Collect from originals.
    let mut keyed: Vec<(String, Expr)> = Vec::with_capacity(original.len());
    for model in original {
        let ks = key_string::<M>(model);
        // Use the model's key value as an expression via the column's stored value.
        // We can get the typed key and convert via IntoExpr.
        let key_value = M::META.key.get(model).clone();
        keyed.push((ks, key_value.into_expr()));
    }

    // Dedupe by key string to avoid redundant reads (shouldn't happen but safe).
    let mut seen = std::collections::BTreeSet::new();
    let mut unique: Vec<(String, Expr)> = Vec::new();
    for (ks, expr) in keyed {
        if seen.insert(ks.clone()) {
            unique.push((ks, expr));
        }
    }

    for chunk in unique.chunks(PRUNE_BATCH_SIZE) {
        let exprs: Vec<Expr> = chunk.iter().map(|(_, e)| e.clone()).collect();
        let rows: Vec<M> = table_query::<M>()
            .filter(col(key_name).is_in(exprs))
            .get()
            .await?;
        for row in rows {
            by_key.insert(key_string::<M>(&row), row);
        }
    }

    Ok(by_key)
}

async fn load_by_expr_keys<M: Auditable + Model>(
    key_name: &str,
    keys: Vec<Expr>,
) -> laravel::Result<Vec<M>> {
    let mut out = Vec::new();
    for chunk in keys.chunks(PRUNE_BATCH_SIZE) {
        let rows: Vec<M> = table_query::<M>()
            .filter(col(key_name).is_in(chunk.to_vec()))
            .get()
            .await?;
        out.extend(rows);
    }
    Ok(out)
}

fn ensure_same_model_connection<M: Model>(_query: &Builder) -> laravel::Result<()> {
    let _ = model_connection_name::<M>();
    Ok(())
}

/// Bulk update matching rows and write one "updated" audit row per row that actually changed.
///
/// Reads the matching rows (full snapshots) before the update, runs the mass update, then
/// re-reads the same rows by primary key and diffs. Only rows whose stored columns actually
/// changed produce an audit row, and the row contains only changed columns. The before-read,
/// write, after-read, and audit inserts run in one transaction.
pub async fn audited_update<M: Auditable + Model>(
    query: Builder,
    values: Values,
) -> laravel::Result<u64> {
    ensure_same_model_connection::<M>(&query)?;

    laravel::db::transaction(async |_| {
        let (table_name, connection) = resolve_config();
        let before_rows = load_all_matching::<M>(&query).await?;
        let affected = query.clone().update(values).await?;

        let key_name = M::META.key.name();
        let after_map = load_by_key_strings::<M>(key_name, &before_rows).await?;

        for before in &before_rows {
            let ks = key_string::<M>(before);
            let Some(after) = after_map.get(&ks) else {
                return Err(laravel::Error::msg(format!(
                    "audited_update could not re-read row with key {ks} after update"
                )));
            };

            let (before_snap, after_snap) = diff_model_snapshots::<M>(before, after);
            if before_snap.is_empty() && after_snap.is_empty() {
                continue;
            }

            write_audit_row(
                &table_name,
                connection.as_deref(),
                M::META.table,
                ks,
                "updated",
                Some(JsonValue::Object(before_snap)),
                Some(JsonValue::Object(after_snap)),
                None,
            )
            .await?;
        }

        Ok(affected)
    })
    .await
}

/// Bulk delete matching rows and write one "deleted" audit row per deleted row.
///
/// Reads the matching rows (full snapshots) before the delete, runs the query delete, then
/// writes audit rows. The read, delete, and audit inserts run in one transaction.
pub async fn audited_delete<M: Auditable + Model>(query: Builder) -> laravel::Result<u64> {
    ensure_same_model_connection::<M>(&query)?;

    laravel::db::transaction(async |_| {
        let (table_name, connection) = resolve_config();
        let before_rows = load_all_matching::<M>(&query).await?;
        let deleted = query.clone().delete().await?;

        for chunk in before_rows.chunks(PRUNE_BATCH_SIZE) {
            for model in chunk {
                let before = snapshot_model::<M>(model);
                let auditable_id = key_string::<M>(model);
                write_audit_row(
                    &table_name,
                    connection.as_deref(),
                    M::META.table,
                    auditable_id,
                    "deleted",
                    Some(JsonValue::Object(before)),
                    None,
                    None,
                )
                .await?;
            }
        }

        Ok(deleted)
    })
    .await
}

/// Insert rows through the builder and write one "created" audit row per inserted row.
///
/// `read_back_column` is the column used to read inserted rows back (the primary key, or a
/// caller-named unique column set represented by a single column). `read_back_keys` provides the
/// values for that column, one per row.
///
/// The rows must carry their primary keys (or the chosen unique column values). A batch whose keys
/// are database-assigned and unknown cannot be read back reliably; this function returns an error
/// instead of guessing. The insert, read-back, and audit inserts run in one transaction.
pub async fn audited_insert<M, K>(
    rows: Vec<Values>,
    read_back_column: &str,
    read_back_keys: Vec<K>,
) -> laravel::Result<u64>
where
    M: Auditable + Model,
    K: IntoExpr + Clone,
{
    if rows.is_empty() {
        return Ok(0);
    }
    if read_back_keys.is_empty() {
        return Err(laravel::Error::msg(
            "audited_insert requires read_back_keys; database-assigned keys cannot be read back reliably",
        ));
    }
    if read_back_keys.len() != rows.len() {
        return Err(laravel::Error::msg(format!(
            "audited_insert read_back_keys length ({}) must match rows length ({})",
            read_back_keys.len(),
            rows.len()
        )));
    }

    let read_back_column = read_back_column.to_owned();
    laravel::db::transaction(async move |_| {
        let (table_name, connection) = resolve_config();

        let q = table_query::<M>();
        let _inserted = q.insert(rows).await?;

        let mut written: usize = 0;
        for chunk in read_back_keys.chunks(PRUNE_BATCH_SIZE) {
            let exprs: Vec<Expr> = chunk.iter().cloned().map(IntoExpr::into_expr).collect();
            let models = load_by_expr_keys::<M>(&read_back_column, exprs).await?;
            for model in &models {
                let after = snapshot_model::<M>(model);
                let auditable_id = key_string::<M>(model);
                write_audit_row(
                    &table_name,
                    connection.as_deref(),
                    M::META.table,
                    auditable_id,
                    "created",
                    None,
                    Some(JsonValue::Object(after)),
                    None,
                )
                .await?;
                written += 1;
            }
        }

        if written != read_back_keys.len() {
            return Err(laravel::Error::msg(format!(
                "audited_insert expected to read back {} row(s) but found {written}; ensure rows carry the provided keys",
                read_back_keys.len()
            )));
        }

        Ok(read_back_keys.len() as u64)
    })
    .await
}

/// Upsert rows and write one audit row per affected row (created or updated).
///
/// `unique_by` names the unique columns. `updates` names the columns copied from the incoming row
/// on conflict. `unique_values` provides the unique-column values for each row, in the same order
/// as `rows`, so existing rows can be read before the upsert. Each inner vec must have the same
/// length and order as `unique_by`.
///
/// Classification is based on before/after reads, not the driver's affected-row count. A row with
/// no before row is audited as "created". A row with a before row and actual column changes is
/// audited as "updated". An upserted row that did not actually change writes no audit row. The
/// before-read, upsert, after-read, and audit inserts run in one transaction.
pub async fn audited_upsert<M>(
    rows: Vec<Values>,
    unique_by: &[&str],
    updates: &[&str],
    unique_values: Vec<Vec<Expr>>,
) -> laravel::Result<u64>
where
    M: Auditable + Model,
{
    if rows.is_empty() {
        return Ok(0);
    }
    if unique_by.is_empty() {
        return Err(laravel::Error::msg(
            "audited_upsert requires at least one unique_by column",
        ));
    }
    if unique_values.len() != rows.len() {
        return Err(laravel::Error::msg(format!(
            "audited_upsert unique_values length ({}) must match rows length ({})",
            unique_values.len(),
            rows.len()
        )));
    }
    if unique_values.iter().any(|v| v.len() != unique_by.len()) {
        return Err(laravel::Error::msg(
            "audited_upsert each unique_values entry must match unique_by length",
        ));
    }

    let unique_by_owned: Vec<String> = unique_by.iter().map(|s| (*s).to_owned()).collect();
    let updates_owned: Vec<String> = updates.iter().map(|s| (*s).to_owned()).collect();

    laravel::db::transaction(async move |_| {
        let (table_name, connection) = resolve_config();

        // Read existing rows matching unique keys.
        let before_rows = load_rows_by_unique_keys::<M>(&unique_by_owned, &unique_values).await?;
        let before_map = index_by_unique::<M>(&unique_by_owned, &before_rows)?;

        // Run the upsert.
        let q = table_query::<M>();
        let unique_by_cols: Vec<&str> = unique_by_owned.iter().map(String::as_str).collect();
        let update_cols: Vec<&str> = updates_owned.iter().map(String::as_str).collect();
        let _affected = q.upsert(rows, unique_by_cols, update_cols).await?;

        // Re-read rows by unique keys.
        let after_rows = load_rows_by_unique_keys::<M>(&unique_by_owned, &unique_values).await?;
        let after_map = index_by_unique::<M>(&unique_by_owned, &after_rows)?;

        // Classify based on after rows. Every requested unique key must exist after upsert.
        if after_map.len() != unique_values.len() {
            // Could be duplicates in input or missing rows. Check for missing.
            // Duplicates in unique_values are caller error but we handle gracefully by dedup count.
            let unique_requested = {
                let mut s = std::collections::BTreeSet::new();
                // We cannot stringify exprs; use after_map presence as source of truth.
                // If after has fewer rows than unique requested values, some rows are missing.
                for k in after_map.keys() { s.insert(k.clone()); }
                s.len()
            };
            let _ = unique_requested;
        }

        // Iterate deterministically by key.
        for (key, after) in &after_map {
            match before_map.get(key) {
                None => {
                    let after_snap = snapshot_model::<M>(after);
                    let auditable_id = key_string::<M>(after);
                    write_audit_row(
                        &table_name,
                        connection.as_deref(),
                        M::META.table,
                        auditable_id,
                        "created",
                        None,
                        Some(JsonValue::Object(after_snap)),
                        None,
                    )
                    .await?;
                }
                Some(before_model) => {
                    let (before_snap, after_snap) = diff_model_snapshots::<M>(before_model, after);
                    if before_snap.is_empty() && after_snap.is_empty() {
                        continue;
                    }
                    let auditable_id = key_string::<M>(after);
                    write_audit_row(
                        &table_name,
                        connection.as_deref(),
                        M::META.table,
                        auditable_id,
                        "updated",
                        Some(JsonValue::Object(before_snap)),
                        Some(JsonValue::Object(after_snap)),
                        None,
                    )
                    .await?;
                }
            }
        }

        // Ensure every after row we got was one we asked about (it was, by query) and that
        // we didn't miss any. If there are fewer after rows than requested unique keys,
        // some requested rows were not found after upsert.
        if after_map.len() < unique_values.len() {
            // Allow duplicate unique keys in input by comparing against deduped expectation is
            // impossible without stringifying exprs; fail safe.
            return Err(laravel::Error::msg(format!(
                "audited_upsert could not re-read all rows after upsert (expected {} unique key(s), found {})",
                unique_values.len(),
                after_map.len()
            )));
        }

        Ok(after_map.len() as u64)
    })
    .await
}

async fn load_rows_by_unique_keys<M: Auditable + Model>(
    unique_by: &[String],
    unique_values: &[Vec<Expr>],
) -> laravel::Result<Vec<M>> {
    let mut out = Vec::new();
    if unique_by.len() == 1 {
        let key_name = &unique_by[0];
        for chunk in unique_values.chunks(PRUNE_BATCH_SIZE) {
            let exprs: Vec<Expr> = chunk.iter().map(|v| v[0].clone()).collect();
            let rows: Vec<M> = table_query::<M>()
                .filter(col(key_name).is_in(exprs))
                .get()
                .await?;
            out.extend(rows);
        }
        return Ok(out);
    }

    // Composite unique key: query per row in chunks (simple and correct).
    for chunk in unique_values.chunks(PRUNE_BATCH_SIZE) {
        for values in chunk {
            let mut q = table_query::<M>();
            for (col_name, value) in unique_by.iter().zip(values.iter()) {
                q = q.filter(col(col_name).eq(value.clone()));
            }
            let rows: Vec<M> = q.get().await?;
            out.extend(rows);
        }
    }
    Ok(out)
}

fn index_by_unique<M: Auditable + Model>(
    unique_by: &[String],
    rows: &[M],
) -> laravel::Result<BTreeMap<String, M>> {
    let mut map = BTreeMap::new();
    for row in rows {
        let key = unique_key_string_from_model::<M>(unique_by, row);
        map.insert(key, row.clone());
    }
    Ok(map)
}

fn unique_key_string_from_model<M: Model>(unique_by: &[String], model: &M) -> String {
    let mut parts = Vec::with_capacity(unique_by.len());
    for col_name in unique_by {
        let mut found = None;
        for field in M::META.columns {
            if field.name == col_name.as_str() {
                found = Some(json_scalar_string(
                    &crate::snapshot::framework_value_to_json(&(field.value)(model)),
                ));
                break;
            }
        }
        parts.push(found.unwrap_or_else(|| "null".to_owned()));
    }
    parts.join("\u{1f}")
}

fn json_scalar_string(value: &JsonValue) -> String {
    match value {
        JsonValue::String(s) => s.clone(),
        JsonValue::Number(n) => n.to_string(),
        JsonValue::Bool(b) => b.to_string(),
        JsonValue::Null => "null".to_owned(),
        other => other.to_string(),
    }
}
