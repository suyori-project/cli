# Suyori CLI

Operator and validation command-line tool (`suyori`) for [Suyori](https://github.com/suyori-project), licensed under `Apache-2.0`.

## Commands

- **`suyori validate <path> [--kind auto|server|catalog|smart-view|shelf] [--json]`** — Parses YAML/JSON declarative files, validates them against the embedded Draft 2020-12 Suyori v1 JSON Schemas, and enforces high-availability topology fail-fast rules (`ha_mode: true` rejects `in_memory` backends, external `valkey`/`redis`/`nats` backends require `endpoint`, duplicate IDs are rejected).
- **`suyori status --ops-url <url> [--json]`** — Queries read-only `OpsService.GetSystemOverview` and `OpsService.GetInfrastructureStatus` over ConnectRPC.
- **`suyori plugins --ops-url <url> [--json]`** — Queries `OpsService.ListPluginStatuses`.
- **`suyori conflicts --ops-url <url> [--json]`** — Queries `OpsService.ListAllSyncConflicts`.
- **`suyori config --ops-url <url> [--json]`** — Displays the secret-redacted effective configuration via `OpsService.GetEffectiveConfig`.
- **`suyori verify-export <archive.tar.zst> [--json]`** — Decompresses a portable `.tar.zst` export archive, validates `manifest.json` against `export-manifest.schema.json` (verifying `includes_secrets: false`), and verifies the SHA-256 digest and NDJSON record count of every declared stream.

The `--ops-url` flag can also be supplied via the `SUYORI_OPS_URL` environment variable.

## Examples

```bash
# Validate a declarative ServerConfig YAML file
suyori validate ./config.yaml

# Inspect a live Suyori instance over its read-only ops endpoint
suyori status --ops-url http://127.0.0.1:9090
suyori plugins --ops-url http://127.0.0.1:9090 --json
suyori conflicts --ops-url http://127.0.0.1:9090
suyori config --ops-url http://127.0.0.1:9090

# Verify integrity and checksums of a portable export archive
suyori verify-export ./suyori-export.tar.zst
```

## Development & Validation

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```

## Documentation & Contributing

- Operator guides and architecture: [`suyori-project/docs`](https://github.com/suyori-project/docs).
- Contracts and JSON Schemas: [`suyori-project/contracts`](https://github.com/suyori-project/contracts).
- Contribution guidelines: [CONTRIBUTING.md](https://github.com/suyori-project/.github/blob/main/CONTRIBUTING.md).
