# laravel-rust-auto-audit

Audit logging for [Laravel Rust](https://github.com/laravel/rust-framework) (`laravel-rust` 0.1.4). Each create, update, or delete of an audited model writes one row to an `audits` table in the same database transaction as the change. If the change rolls back, the audit row rolls back too.

This crate is inspired by the owner’s earlier `seaorm-auto-audit` work, adapted to Laravel Rust’s model events and context APIs.

## Install

Add the dependency (with the database feature enabled on `laravel-rust` in your app as usual):

```toml
[dependencies]
laravel-rust-auto-audit = "0.1"
laravel-rust = { version = "0.1", default-features = false, features = ["database", "database-sqlite"] }
```

Register the service provider in your application bootstrap (example):

```rust
use laravel_rust_auto_audit::AuditServiceProvider;

Application::configure()
    // ...
    .with_providers([Box::new(AuditServiceProvider)])
    // ...
```

Run migrations:

```bash
cargo run -- migrate
```

Package migrations are registered by the provider via `app.migrations().add(...)` and run with your application migrations in filename order (Laravel Rust does not publish vendor migrations).

## Configuration (two fields)

Only two fields are configurable (via your app’s config mechanism as provided by the framework), with defaults:

- **table name**: `audits` (default)
- **connection name**: application default connection (default)

## Opting a model in

Implement `Auditable` and register audit listeners for the model.

```rust
use laravel_rust_auto_audit::Auditable;

impl Auditable for User {
    // fn redacted_columns() -> Vec<String> { vec!["password_hash".into()] }
    // fn excluded_columns() -> Vec<String> { vec!["remember_token".into()] }
}
```

Then register listeners (manual handlers or the `audit!(User)` macro). The macro generates listeners registered with `at_dispatch` semantics so audit writes happen inside the same transaction as the model change. If automatic discovery does not find listeners in your library crate (non-`"app"` library name), wire the manual handler functions instead.

## Redacted and excluded columns (important)

- **Redacted columns** (`redacted_columns()`): the stored value becomes the literal string `"[redacted]"` on both sides of a snapshot. If a redacted column changes, the audit records a marker pair; if unchanged, it is omitted like any other unchanged field.
- **Excluded columns** (`excluded_columns()`): omitted entirely from snapshots (no marker).

**Security warning (no auto-detection):** Laravel Rust model metadata does **not** expose per-column sensitivity flags, and some sensitive fields (e.g. password/hash/token representations) may surface as plain text `Value::Text` in snapshots. **You must list sensitive columns in `redacted_columns()` yourself**, especially password/token fields. The crate cannot reliably detect them. Examples you should redact explicitly: password hashes, remember tokens, API secrets stored as text, etc.

## Actor attribution

There is no ambient auth lookup inside listeners. Use the context helpers:

- `audit_scope(user_id, future)` sets the actor id (as text) into a hidden context value for the duration of the future, then runs it.
- Optional middleware can resolve the current user in your application and populate actor id plus request metadata (`ip_address`, `url` path only without query string, `user_agent`) into hidden context values. Query strings are never stored.

## Suspension

Use `scope_suspended(future)` (or framework `model::without_events`) to run code that must not produce audit rows. This is a greppable escape hatch; it does not change persistence rules beyond disabling events/auditing paths that depend on events.

**Limits:** because this crate relies on model events, any write path that does not emit events is not audited (e.g. bulk/query writes that bypass hooks/events). See “Blind spots” below.

## Prune

Use the standalone `prune` function. It never prunes on write and never schedules jobs.

- Policy requires at least one of: keep latest N per `(auditable_table, auditable_id)`, or delete audits older than a given age (or both). `PrunePolicy` has no default.
- Modes: **dry run** (report what would be removed, delete nothing), **dump** (return removed rows to caller as part of delete flow/reporting), **delete**.
- Batched operations use chunks of **256** rows (SQLite variable limits).

## Blind spots (documented)

- **Not audited:** bulk inserts/upserts and query-level updates/deletes that do not run model hooks/events (framework behavior). Writes through those paths produce no audit rows.
- **No read events** in this release (`comment` column exists for future use).
- **No auto-redaction** of password/token-like columns; you must configure `redacted_columns()`.

## Example

See `examples/sqlite_audit.rs` (runnable SQLite example) that performs create/update/delete inside an actor scope and prints audit rows.

## Development notes

If framework APIs differ from this crate’s expectations, implementation stops at that point with reported evidence; other independent items may still proceed.
