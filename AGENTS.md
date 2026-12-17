# Repository Instructions (`cli`)

## Scope
Official Suyori operator CLI (`suyori-cli` / binary `suyori`) for declarative configuration validation, read-only `OpsService` inspection, and portable export archive verification.

## Rules
- Preserve `Apache-2.0` licensing across the crate and strictly permissive dependencies; never depend on copyleft (`AGPL-3.0-or-later`, `GPL-*`) crates.
- Maintain `#![forbid(unsafe_code)]`, `#![warn(missing_docs)]`, and zero `.unwrap()` / `.expect()` calls in library and binary paths.
- Keep embedded `schemas/v1/*.schema.json` files synchronized with `suyori-project/contracts` (`MIT OR Apache-2.0`).
- Remain strictly read-only against `OpsService` and never print or leak secret values.
- Remain strictly protocol-generic; never reference private repositories, unofficial scrapers, or commercial debrid providers.

## Validation
- Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --locked`, and `cargo-deny check` before pushing.
- Sign commits with SSH (`git commit -S`).
