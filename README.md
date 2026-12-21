# Suyori CLI

Use `suyori` to validate declarative configuration, inspect a running [Suyori](https://github.com/suyori-project) server, sync linked trackers and transfer personal libraries. The CLI is licensed under Apache-2.0.

## Transfer a library

The Public API requires an HTTPS URL and a private file containing the signed-in user's session bearer value. Use an absolute `file://` URI or a local path. On Unix, set the credential file to mode 0600 or 0400. Keep credentials out of commands, environment variables and URLs.

```sh
export SUYORI_API_URL=https://media.example.org
export SUYORI_BEARER_TOKEN_FILE=file:///run/secrets/session
suyori export --output library.tar.zst
suyori verify-export library.tar.zst
```

Export includes all profiles owned by the signed-in user. It writes a new file after verifying the completed transfer, manifest, stream checksums and record counts. Existing files are never overwritten. The archive includes personal history and notes. Store it privately. Checksums detect corruption, so verify the source of an archive separately.

To restore, select the destination server and its session file. Preview changes before writing.

```sh
export SUYORI_API_URL=https://destination.example.org
export SUYORI_BEARER_TOKEN_FILE=file:///run/secrets/destination-session
suyori import --input library.tar.zst --dry-run
suyori import --input library.tar.zst
```

The default `--merge-policy fail-on-conflict` stops on differences. Choose `keep-existing` to fill gaps or `prefer-archive` to replace matching values. A whole-user restore into an existing account may require room for additional profiles and `prefer-archive` to switch the default. Review the preview again after changing policy. Core rechecks ownership and current state on each request.

### Restore into an existing profile

If the destination account already has its only allowed profile, export one source profile and map it to that existing destination. The IDs below are examples. Use each server's own session and profile ID.

```sh
suyori export --profile-id 6f6ac024-6101-410c-ad8a-c854811e68da --output one.tar.zst \
  --api-url https://media.example.org --bearer-token-file file:///run/secrets/session

suyori import --input one.tar.zst --profile-id 396cba12-ec37-4ad5-84c7-13a3a34660e8 \
  --merge-policy prefer-archive --dry-run
```

After reviewing the counts, repeat the second command without `--dry-run`. The receiving profile keeps its default status and local sharing consent. Tracker links, credentials and server settings are outside the archive.

Live transfers accept only user or profile archives with all seven v1 streams. The compressed limit is 34 MiB, with up to 32 MiB of NDJSON and 150,000 records. Offline `verify-export` can also inspect earlier archives with fewer declared streams. See [Core’s transfer guide](https://github.com/suyori-project/core/blob/main/docs/portability.md) for the full format and limits.

## Inspect the server

These commands use the isolated read-only Ops listener. Keep it on a restricted network. Use the HTTPS endpoint of the authenticated Ops gateway when available.

```sh
export SUYORI_OPS_URL=https://ops.example.org
export SUYORI_OPS_BEARER_TOKEN_FILE=file:///run/secrets/ops
suyori status
suyori plugins
suyori sync
suyori conflicts --page-size 25
suyori traces --limit 20
suyori config
```

`sync` shows per-tracker pending deliveries, failures, conflicts and last successful sync. `traces` shows the latest 1–100 playback decisions with their steps, defaulting to 50 traces. `config` displays Core’s redacted active configuration.

### Trigger a tracker synchronization

Use the separate `sync trigger` action with the Public API session and an owned profile. Choose `pull`, `push` or `both` explicitly. Omitting `--plugin-id` targets all linked trackers.

```sh
suyori sync trigger --profile-id 396cba12-ec37-4ad5-84c7-13a3a34660e8 \
  --plugin-id library_anilist --direction pull
```

## Connection and output options

| Flag | Public API setting | Ops setting |
| --- | --- | --- |
| `--api-url` or `--ops-url` | `SUYORI_API_URL` | `SUYORI_OPS_URL` |
| `--bearer-token-file` | `SUYORI_BEARER_TOKEN_FILE` | `SUYORI_OPS_BEARER_TOKEN_FILE` |
| `--ca-file` | `SUYORI_CA_FILE` | `SUYORI_OPS_CA_FILE` |

TLS uses Mozilla WebPKI roots by default. A local PEM CA file replaces those roots. Both the certificate chain and hostname must verify. Only unauthenticated Ops inspections can use an explicitly configured HTTP listener. Credential and CA files must be regular files. Final symlinks are rejected.

Add `--json` to any command for machine-readable output. A command that fails returns a nonzero status. If a write is interrupted, check the destination before retrying.

## Validate configuration

```sh
suyori validate ./config.yaml
suyori validate ./catalog.yaml --kind catalog --json
```

Validation checks YAML or JSON against the embedded [v1 schemas](https://github.com/suyori-project/contracts/tree/main/schemas/v1) and enforces high-availability topology and playback policy rules. Supported kinds are `auto`, `server`, `catalog`, `smart-view` and `shelf`.

Validation errors identify the field or rule without repeating rejected values or unrecognized keys. In a field path, `*` indicates a list item or a map entry. For malformed YAML, check the reported line and column when available.

Roles, profile overrides and client variants must reference defined ranking profiles and delivery policies. Write integer settings without decimal points or exponents.

In a ranking profile, episode size and bitrate limits are inclusive. A minimum cannot exceed its corresponding maximum. Each key in `indexer_budgets` must name a configured plugin with the `indexer` category. A disabled indexer can keep its budget.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo deny check
bash tests/container/run.sh
```

The wire suite uses Python 3, OpenSSL and Docker. Pass `podman` as the final argument to use Podman. It builds the CLI and compares its ranking policy validation with Core at startup. Public API traffic goes through a test TLS terminator and the published client-web gateway to Core. A separate TLS listener protects the read-only Ops API. The plugin runner connects to a local test tracker.

The suite transfers a compressed user archive larger than 2 MiB, checks session expiry during upload, replaces a disposable PostgreSQL volume, and compares the restored export byte for byte. It repeats the import after restarting Core and the gateway. To check a specific release, set `CORE_IMAGE`, `RUNNER_IMAGE` or `WEB_IMAGE` to a full image name with a SHA-256 digest.

See the [operator guides](https://github.com/suyori-project/docs) and [contribution guidelines](https://github.com/suyori-project/.github/blob/main/CONTRIBUTING.md).
