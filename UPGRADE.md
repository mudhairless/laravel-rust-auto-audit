# Upgrade guide

What to change in your application when moving between laravel-rust-auto-audit releases. Newest release first. A section appears only when that release contains breaking changes or required steps.

## 0.1.0 to 0.2.0

### The short version

0.2.0 targets laravel-rust 0.2. Version 0.1.0 targeted laravel-rust 0.1. Upgrade the framework and this crate together: laravel-rust-auto-audit 0.2 does not compile against laravel-rust 0.1, and 0.1.0 does not compile against laravel-rust 0.2. No audit API in this crate changed, so code that uses the crate keeps working as written. The required code changes below come from laravel-rust 0.2 itself and only affect application code that uses the changed framework APIs.

### Step 1: bump both dependencies

In your Cargo.toml, move both crates to the 0.2 series in the same edit:

```toml
laravel-rust = { version = "0.2", default-features = false, features = ["database"] }
laravel-rust-auto-audit = { version = "0.2", default-features = false, features = ["database-postgres"] }
```

Keep the driver feature you already use (database-sqlite, database-postgres, or database-mysql). If you relied on the default SQLite feature, the plain form still works:

```toml
laravel-rust-auto-audit = "0.2"
```

### Step 2: update migrations! declarations (laravel-rust 0.2 change)

laravel-rust 0.2 changed the `migrations!` macro from an inline expression to a module-level declaration. This crate's own provider already uses the new form, so nothing in this crate asks you to change anything. But if your application or another package declares migrations with the old form, it will not compile:

```rust
// 0.1 form, no longer compiles
app.migrations().add(laravel::db::migrations!("database/migrations"))
```

```rust
// 0.2 form
laravel::db::migrations!(fn app_migrations = "database/migrations");

// then, where you register them:
app.migrations().add(app_migrations())
```

### Step 3: import MakesConsoleRequests in console tests (laravel-rust 0.2 change)

In laravel-rust 0.2, the console test helper `app.command(...)` comes from the `MakesConsoleRequests` trait, which must be in scope. Tests that call it need the import:

```rust
use laravel::testing::MakesConsoleRequests;
```

### What did not change in this crate

- The `Auditable` trait: `redacted_columns()` and `excluded_columns()` work as before.
- Registration: `audit!(Post)` works as before for plain type names. A second form, `audit!(Post, path::to::Post)`, is new in 0.2.0 for models named by path. You only need it if the one-argument form does not fit your model.
- The audits table schema, `AuditConfig` (table name and connection), the middleware, `audit_scope`, `scope_suspended`, `quietly()` suspension, and the prune policy API are unchanged. No migration changes are needed; the audits table you already have keeps working.
- Action strings, snapshot shape, and redaction behavior are unchanged.

### Fixed in 0.2.0

Found by running the test suite against real Postgres and MySQL databases before this release. Both bugs were also present in 0.1.0 and were invisible on SQLite.

- MySQL: the audits table migration indexed two TEXT columns, which MySQL rejects, so the migration failed and the crate could not be installed on MySQL at all. The indexed columns (`auditable_table`, `auditable_id`) are now VARCHAR. If you tried MySQL on 0.1.0 and the migration failed, 0.2.0 installs cleanly. No data migration is involved.
- Postgres: pruning deleted rows by text ids, which Postgres rejects when comparing against the UUID primary key, so prune failed on Postgres. Prune now binds UUID values and works on Postgres. SQLite and MySQL behavior is unchanged.

### New in 0.2.0 (optional, no changes required)

- Bulk helpers for the raw builder paths: `audited_update`, `audited_delete`, `audited_insert`, and `audited_upsert`. The raw paths themselves are still unaudited when called directly; the helpers are the audited route.
- Explicit read events: `record_read` and `record_reads`. Read auditing stays explicit-only; nothing starts recording reads on its own.
- Per-column value modifiers through `modified_columns()` (`PartialMask`, `Base64`, `Custom`). Optional. Note the warning in the README: a modifier cannot guarantee the original value does not leak; `redacted_columns()` remains the no-leak treatment.

### Verify the upgrade

Run your test suite. Then, if you want an end-to-end check of the audit path, create, update, and delete an audited model and confirm one audit row per action in the audits table, same as before the upgrade.
