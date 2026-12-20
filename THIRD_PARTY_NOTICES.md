# Third-Party Notices

`suyori-project/cli` is licensed under `Apache-2.0`.

Embedded JSON Schemas in `schemas/v1/` are sourced from `suyori-project/contracts` (`MIT OR Apache-2.0`).

Key upstream dependencies (all permissively licensed; enforced via `deny.toml` and `cargo-deny` in CI):
- `suyori-contracts` (MIT OR Apache-2.0) — Generated Protobuf and ConnectRPC v1 contracts
- `connectrpc`, `buffa`, `buffa-types` (Apache-2.0) — ConnectRPC and pure-Rust Protocol Buffers runtimes
- `suyori-plugin-sdk`, `clap`, `http`, `libc`, `serde`, `serde_json`, `serde_norway`, `sha2`, `tar`, `thiserror`, `time`, `uuid` (MIT OR Apache-2.0)
- `rustls` (Apache-2.0 OR ISC OR MIT), `tempfile` (MIT OR Apache-2.0)
- `jsonschema`, `tokio`, `zstd` (MIT; `zstd-sys` uses MIT/Apache-2.0/BSD-3-Clause)
