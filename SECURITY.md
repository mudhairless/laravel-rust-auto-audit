# Security Policy

## Supported versions

| Version | Supported |
| ------- | --------- |
| 0.2.x   | Yes       |
| 0.1.x   | No        |

This crate is maintained by one person. Fixes land in the newest
release line; there are no backports to older lines.

## Reporting a vulnerability

Please do not open a public issue for a security problem. Report it
privately through GitHub:

https://github.com/mudhairless/laravel-rust-auto-audit/security/advisories/new

Include what you found, the version you found it in, and the smallest
reproduction you can put together. A failing test against a test
database is ideal, but a clear description of the steps is enough.

Expect an acknowledgement within a few days. This is a solo project,
so a fix may take longer than the acknowledgement; if the issue is
serious, say so in the report and it moves to the front of the queue.

## Scope

In scope:

- The `laravel-rust-auto-audit` library.
- Anything that puts data in an audit row that should not be there.
  The redaction and exclusion rules are a security feature of this
  crate: if a column named by `redacted_columns()` or
  `excluded_columns()` reaches the `audits` table through any of the
  crate's audited write paths (the model event listeners, the bulk
  helpers `audited_insert`, `audited_update`, `audited_delete`, and
  `audited_upsert`, and the read helpers `record_read` and
  `record_reads`), that is a vulnerability, not just a bug. Value
  modifiers (`ColumnModifier::PartialMask`, `Base64`, and `Custom`)
  are not a leak guarantee; only `redacted_columns()` guarantees the
  original value does not reach the audit row. That tradeoff is
  documented where modifiers are introduced, in the rustdoc and the
  README.
- Audit rows written for the wrong actor, or written by the
  listeners or bulk helpers when no audit scope was open and the
  caller did not explicitly request the row.

Out of scope:

- The example in `examples/` and the documentation.
- Vulnerabilities in dependencies, including laravel-rust itself,
  that do not affect this crate's behavior. Report those upstream;
  if an update here is needed once upstream fixes them, a regular
  issue is fine.
- The framework's unaudited write paths (raw builder `insert`,
  `upsert`, and query-level `update` and `delete` called directly).
  Those are a documented blind spot of the framework integration,
  described in the README; the bulk helpers are the audited route.
  A way to make those paths write an audit row that leaks a
  protected column would be in scope.
