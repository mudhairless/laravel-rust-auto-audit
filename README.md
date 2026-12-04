# laravel-rust-auto-audit

Audit logging for [Laravel Rust](https://github.com/laravel/rust-framework). `laravel-rust-auto-audit` 0.2 targets `laravel-rust` 0.2. Each create, update, or delete of an audited model writes one row to an `audits` table in the same database transaction as the change. If the change rolls back, the audit row rolls back too.

## Install

SQLite is the default driver (the `database-sqlite` feature is on by default), so a plain dependency compiles:

```toml
[dependencies]
laravel-rust-auto-audit = "0.2"
laravel-rust = { version = "0.2", default-features = false, features = ["database", "database-sqlite"] }
```

For Postgres or MySQL, disable the default feature and select the matching forwarding feature:

```toml
[dependencies]
laravel-rust-auto-audit = { version = "0.2", default-features = false, features = ["database-postgres"] }
laravel-rust = { version = "0.2", default-features = false, features = ["database", "database-postgres"] }
```

Forwarding features: `database-sqlite` (default), `database-postgres`, `database-mysql`.

Register the service provider:

```rust
use laravel_rust_auto_audit::AuditServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(AuditServiceProvider);
    })
    // ...
```

Run migrations:

```bash
cargo run -- migrate
```

The provider registers the package migration via `app.migrations().add(...)`; it runs with your application migrations in filename order.

## Configuration

Two fields, with defaults, in `AuditConfig`:

- `table`: audits table name, default `"audits"`
- `connection`: database connection name, default `None` (application default connection)

```rust
use laravel_rust_auto_audit::AuditConfig;

config.set(AuditConfig {
    table: "audits".into(),
    connection: None,
});
```

## Opting a model in

Implement `Auditable` and register listeners. The `audit!(Model)` macro generates three `at_dispatch` listeners in the calling crate that call this crate's handlers.

```rust
use laravel_rust_auto_audit::{audit, Auditable};

impl Auditable for User {
    // fn redacted_columns() -> Vec<String> { vec!["password".into()] }
    // fn excluded_columns() -> Vec<String> { vec!["remember_token".into()] }
}

audit!(User);
```

The `#[listener]` macro stamps listener registration with the invoking crate name; the framework auto-discovers listeners in the `app` crate. If your listeners live in a crate that is not auto-discovered, register handlers manually:

```rust
.with_events(|events, _| {
    events.listen_at_dispatch(laravel_rust_auto_audit::auditable::handle_created::<User>);
    events.listen_at_dispatch(laravel_rust_auto_audit::auditable::handle_updated::<User>);
    events.listen_at_dispatch(laravel_rust_auto_audit::auditable::handle_deleted::<User>);
})
```

## Redacted and excluded columns

- `redacted_columns()`: the stored value becomes the literal string `"[redacted]"` in snapshots. If a redacted column changes, the audit records a marker pair; if unchanged, it is omitted like any other unchanged field.
- `excluded_columns()`: omitted entirely from snapshots.

**Security warning:** Laravel Rust model metadata does not expose per-column sensitivity flags, and sensitive fields such as password hashes and remember tokens may surface as plain `Value::Text` in snapshots. You must list sensitive columns in `redacted_columns()` yourself. The crate cannot reliably detect them.

## Actor attribution

`audit_scope(user_id, future)` writes the actor id as a hidden context value for the duration of the future. The value does not leak to the parent scope.

`AuditMiddleware` is a public middleware that takes an application-provided resolver for the authenticated user id and writes actor id plus request metadata (`ip_address`, path-only `url`, `user_agent`) as hidden context values. Query strings are never stored.

## Suspension

Use `scope_suspended(future)` or framework `model::without_events(future)` to run code that must not produce audit rows.

## Diff helper

`Audit::modified()` returns the stored changes as a sorted list of `(column, before, after)`. Creates and reads report every stored column with no before; deletes with no after; a redaction marker pair counts as a change; an unknown action returns an error.

## Prune

`prune(policy, mode)` is standalone. It never prunes on write and never schedules jobs.

- `PrunePolicy` requires at least one of: keep latest N per `(auditable_table, auditable_id)`, or delete audits older than a given age. It has no `Default`.
- Modes: `DryRun` (report, delete nothing), `Dump` (return removed rows), `Delete`.
- Batched read/delete operations slice at 256 rows (`PRUNE_BATCH_SIZE`).

## Bulk helpers

Raw builder writes (`db::table(..).insert`, `insert_or_ignore`, `insert_using`, `upsert`), mass updates (`.update()`, `.increment()`, `.decrement()`), and query-level `.delete()` do not run model hooks or events, so the model event listeners do not see them. Use these helpers when you need audit rows for those paths:

- `audited_update::<M>(query, values)`: reads matching rows (full snapshots), runs the mass update, re-reads the same keys, and writes one `updated` audit row per row that actually changed (changed columns only). A row the statement touched but did not change writes no row.
- `audited_delete::<M>(query)`: reads matching rows (full snapshots), runs the query delete, and writes one `deleted` audit row per deleted row.
- `audited_insert::<M>(rows, read_back_column, read_back_keys)`: inserts rows through the builder, reads them back by the given key column, and writes one `created` audit row per row.
- `audited_upsert::<M>(rows, unique_by, updates, unique_values)`: reads existing rows by unique keys, runs the upsert, re-reads, and classifies each row as `created` or `updated` from the before/after state. It does not trust driver affected-row counts for classification.

All helpers are model-typed, reuse the same snapshot builder, redaction, exclusion, and single audit write path. Each helper runs its before-read, write, after-read, and audit inserts in one transaction; a failure rolls everything back. Reads and audit inserts are processed in 256-row chunks.

**`audited_insert` caller-key contract:** rows must carry their primary keys (or a caller-named unique column set passed as `read_back_column` / `read_back_keys`). A batch whose keys are database-assigned and unknown cannot be read back reliably, so the helper returns an error instead of guessing.

**`create_many` note:** `create_many` is already audited. The framework runs each create through the model create path inside one transaction and fires `Created` per model, so the model event listeners already audit it. No helper is needed (a helper would double the rows).

## Read events

Read auditing is explicit. The framework has no read hooks, so a `find()` with no `record_read` leaves no audit row.

- `record_read(&model, comment)` writes one audit row for one model that was read.
- `record_reads(&models, comment)` writes one row per model.

Read rows use action `"read"`, store a full after-content snapshot (the same snapshot builder as creates), and store `null` in `before_content`. The `comment` is stored in the `comment` column.

The read write joins the current transaction, like the write path: a read recorded inside a transaction that later rolls back leaves no audit row. Redaction and exclusion apply in full on the read path. Actor and request metadata come from the same hidden context as writes.

There is no global switch and no automatic per-model read auditing. Record reads where the read itself is the sensitive event, such as exports, admin and support views, or reads of sensitive models.

## Value modifiers

`redacted_columns()` replaces a value with the fixed `"[redacted]"` marker and is the only treatment with a no-leak guarantee. For cases where you need a different treatment, implement `modified_columns()` to return column names paired with a `ColumnModifier`:

- `ColumnModifier::PartialMask` keeps a small visible prefix (one tenth of the character count, at least one character for non-empty strings) and masks the rest with `*`.
- `ColumnModifier::Base64` stores the JSON value as a base64-encoded string (reversible).
- `ColumnModifier::Custom(fn(&serde_json::Value) -> serde_json::Value)` applies a function you supply.

Modifiers run in the same snapshot write path as redaction and exclusion, so they apply on listener paths, bulk-helper paths, and read paths.

**Warning:** a modifier cannot guarantee the original value does not leak. A partial mask keeps part of the value visible, and base64 is reversible. Choosing a modifier for a column is the end user's responsibility. Use `redacted_columns()` when you need a no-leak guarantee.

## Blind spots

- Raw builder writes, mass updates, and query-level deletes are still unaudited when called directly. Use the bulk helpers above for the audited route.
- Read auditing is explicit only. A `find()` or any other read with no `record_read` / `record_reads` call leaves no audit row. There is no global read switch and no automatic per-model read auditing.
- No auto-redaction of password/token-like columns; you must configure `redacted_columns()`.

## Example

See `examples/sqlite_audit.rs`. Run it with:

```bash
cargo +1.99 run --example sqlite_audit --features database-sqlite
```

It creates, updates, and deletes an audited model inside `audit_scope` and prints the three audit rows.

## Development

```bash
cargo +1.99 fmt --all -- --check
cargo +1.99 clippy --all-targets --all-features -- -D warnings
cargo +1.99 check --features database-sqlite
cargo +1.99 test --all-features
RUSTDOCFLAGS=-D warnings cargo +1.99 doc --all-features --no-deps
```

This crate cannot be checked with no driver feature enabled because `laravel-rust-database` 0.2 requires a driver feature to compile. Use `--features database-sqlite` for local checks.
