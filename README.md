# laravel-rust-auto-audit

Audit logging for [Laravel Rust](https://github.com/laravel/rust-framework) (`laravel-rust` 0.1.4). Each create, update, or delete of an audited model writes one row to an `audits` table in the same database transaction as the change. If the change rolls back, the audit row rolls back too.

## Install

`laravel-rust-auto-audit` enables `laravel-rust`'s `database` feature only. It does not enable a database driver. Your application must enable a driver on its own `laravel-rust` dependency, or enable one of this crate's forwarding features.

```toml
[dependencies]
laravel-rust-auto-audit = { version = "0.1", features = ["database-sqlite"] }
laravel-rust = { version = "0.1", default-features = false, features = ["database", "database-sqlite"] }
```

Forwarding features: `database-sqlite`, `database-postgres`, `database-mysql`.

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

`Audit::modified()` returns the stored changes as a sorted list of `(column, before, after)`. Creates report every stored column with no before; deletes with no after; a redaction marker pair counts as a change; an unknown action returns an error.

## Prune

`prune(policy, mode)` is standalone. It never prunes on write and never schedules jobs.

- `PrunePolicy` requires at least one of: keep latest N per `(auditable_table, auditable_id)`, or delete audits older than a given age. It has no `Default`.
- Modes: `DryRun` (report, delete nothing), `Dump` (return removed rows), `Delete`.
- Batched read/delete operations slice at 256 rows (`PRUNE_BATCH_SIZE`).

## Bulk helpers

Raw builder writes (`db::table(..).insert`, `insert_or_ignore`, `insert_using`, `upsert`), mass updates (`.update()`, `.increment()`, `.decrement()`), and query-level `.delete()` do not run model hooks or events, so the 0.1 listeners do not see them. Use these helpers when you need audit rows for those paths:

- `audited_update::<M>(query, values)`: reads matching rows (full snapshots), runs the mass update, re-reads the same keys, and writes one `updated` audit row per row that actually changed (changed columns only). A row the statement touched but did not change writes no row.
- `audited_delete::<M>(query)`: reads matching rows (full snapshots), runs the query delete, and writes one `deleted` audit row per deleted row.
- `audited_insert::<M>(rows, read_back_column, read_back_keys)`: inserts rows through the builder, reads them back by the given key column, and writes one `created` audit row per row.
- `audited_upsert::<M>(rows, unique_by, updates, unique_values)`: reads existing rows by unique keys, runs the upsert, re-reads, and classifies each row as `created` or `updated` from the before/after state. It does not trust driver affected-row counts for classification.

All helpers are model-typed, reuse the 0.1 snapshot builder, redaction, exclusion, and the single audit write path. Each helper runs its before-read, write, after-read, and audit inserts in one transaction; a failure rolls everything back. Reads and audit inserts are processed in 256-row chunks.

**`audited_insert` caller-key contract:** rows must carry their primary keys (or a caller-named unique column set passed as `read_back_column` / `read_back_keys`). A batch whose keys are database-assigned and unknown cannot be read back reliably, so the helper returns an error instead of guessing.

**`create_many` note:** `create_many` is already audited. The framework runs each create through the model create path inside one transaction and fires `Created` per model, so the 0.1 listeners already audit it. No helper is needed (a helper would double the rows).

## Blind spots

- Raw builder writes, mass updates, and query-level deletes are still unaudited when called directly. Use the bulk helpers above for the audited route.
- No read events in this release (`comment` column exists for future use).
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

This crate cannot be checked with no driver feature enabled because `laravel-rust-database` 0.1.4 requires a driver feature to compile. Use `--features database-sqlite` for local checks.
