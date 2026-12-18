use std::fs::{self, File};
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use clap::Parser as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use suyori_cli::export::verify_export_archive;
use suyori_cli::validate::{DocumentKind, ValidateKind, validate_file, validate_str};
use suyori_cli::{Cli, CliError, run};
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use suyori_contracts::connectrpc::{
    ConnectError, Encodable, RequestContext, Response, Router, Server, ServiceRequest,
    ServiceResult,
};
use suyori_contracts::suyori::api::v1::SyncConflict;
use suyori_contracts::suyori::common::v1::{
    CanonicalRef, CircuitBreakerState, HealthState, MediaDomain, PageResponse,
};
use suyori_contracts::suyori::ops::v1::{
    GetEffectiveConfigRequest, GetEffectiveConfigResponse, GetInfrastructureStatusRequest,
    GetInfrastructureStatusResponse, GetSystemOverviewRequest, GetSystemOverviewResponse,
    InfrastructureBackendStatus, ListAllSyncConflictsRequest, ListAllSyncConflictsResponse,
    ListPlaybackTracesRequest, ListPlaybackTracesResponse, ListPluginStatusesRequest,
    ListPluginStatusesResponse, ListSyncStatusesRequest, ListSyncStatusesResponse, OpsService,
    OpsServiceExt, PluginStatusRecord,
};
use suyori_contracts::suyori::plugin::v1::{PluginCategory, PluginManifest};
use tempfile::TempDir;
use tokio::sync::oneshot;

const VALID_SERVER_CONFIG_YAML: &str = r#"
apiVersion: suyori.io/v1
kind: ServerConfig

server:
  public_listen: "0.0.0.0:8080"
  ops_listen: "0.0.0.0:9090"
  ha_mode: true
  hot_reload: true

database:
  postgres:
    dsn_file: "file:///run/secrets/postgres/dsn"
    max_connections: 30
    tls_mode: verify-full

security:
  token_encryption_key_file: "file:///run/secrets/security/kek"
  session_signing_key_file: "file:///run/secrets/security/session-key"

infrastructure:
  event_bus:
    backend: postgres
  client_transport:
    backend: websocket_and_sse
    heartbeat_seconds: 20
  distributed_cache:
    backend: valkey
    endpoint: "redis://valkey.suyori.svc:6379"
  presence_store:
    backend: postgres
  outbox_queue:
    backend: postgres
  lease_coordinator:
    backend: postgres

plugins:
  - id: identity_oidc
    endpoint: "http://plugin-identity-oidc.suyori.svc:50051"
    categories: [identity]
    timeout_ms: 5000
    secret_files:
      client_secret: "file:///run/secrets/oidc/client-secret"

  - id: metadata_primary
    endpoint: "http://plugin-metadata-primary.suyori.svc:50051"
    categories: [metadata, catalog]
    timeout_ms: 8000
"#;

const VALID_CATALOG_BUNDLE_YAML: &str = r#"
apiVersion: suyori.io/v1
kind: CatalogBundle

catalogs:
  - id: anime_trending
    title: "Trending Anime"
    domain: anime
    cache_ttl_seconds: 1800
    stale_while_revalidate_seconds: 86400
    source:
      type: plugin_catalog
      plugin_id: metadata_primary
      remote_catalog_id: trending
      filters:
        is_adult: "false"
  - id: local_anime_canonical
    title: "Local Canonical Anime"
    domain: anime
    source:
      type: local_canonical
"#;

const VALID_SMART_VIEW_BUNDLE_YAML: &str = r#"
apiVersion: suyori.io/v1
kind: SmartViewBundle

views:
  - id: continue_watching
    title: "Continue Watching"
    domain: mixed
    uses: [home]
    builtin: continue_watching
    sort:
      - by: library.last_watched_at
        direction: desc
    limit: 25

  - id: missed_sequels_anime
    title: "Sequels You Missed"
    domain: anime
    uses: [home, discovery, notification]
    builtin: missed_sequels
    filter:
      all:
        - field: media.domain
          op: eq
          value: anime
        - field: library.in_library
          op: eq
          value: false
        - relation_exists:
            relation_type: prequel
            max_depth: 1
            where:
              field: library.status
              op: eq
              value: completed
    scoring:
      - when:
          field: media.community_score
          op: gte
          value: 75
        weight: 15
    sort:
      - by: computed_score
        direction: desc
    deduplicate_by: canonical_id
    limit: 30
"#;

const VALID_SHELF_BUNDLE_YAML: &str = r#"
apiVersion: suyori.io/v1
kind: ShelfBundle

policy:
  allow_profile_overrides: true
  locked_shelf_ids: [home_continue_watching]

layouts:
  - placement: home
    shelves:
      - id: home_continue_watching
        title: "Continue Watching"
        source:
          smart_view_ref: continue_watching
        max_items: 20
        empty_behavior: hide

      - id: home_missed_sequels
        title: "Sequels You Missed"
        source:
          smart_view_ref: missed_sequels_anime
        max_items: 20
        exclude_items_from_shelves: [home_continue_watching]
        degraded_behavior: serve_stale
"#;

#[test]
fn validates_server_catalog_smart_view_and_shelf_bundles() {
    let dir = TempDir::new().expect("tempdir");

    let cfg_path = dir.path().join("config.yaml");
    fs::write(&cfg_path, VALID_SERVER_CONFIG_YAML).expect("write config");
    let cfg_report = validate_file(&cfg_path, ValidateKind::Auto).expect("valid ServerConfig");
    assert_eq!(cfg_report.kind, DocumentKind::ServerConfig);
    assert!(cfg_report.valid);

    let cat_path = dir.path().join("catalogs.yaml");
    fs::write(&cat_path, VALID_CATALOG_BUNDLE_YAML).expect("write catalogs");
    let cat_report = validate_file(&cat_path, ValidateKind::Catalog).expect("valid CatalogBundle");
    assert_eq!(cat_report.kind, DocumentKind::CatalogBundle);

    let sv_path = dir.path().join("smart-views.yaml");
    fs::write(&sv_path, VALID_SMART_VIEW_BUNDLE_YAML).expect("write smart views");
    let sv_report =
        validate_file(&sv_path, ValidateKind::SmartView).expect("valid SmartViewBundle");
    assert_eq!(sv_report.kind, DocumentKind::SmartViewBundle);

    let shelf_path = dir.path().join("shelves.yaml");
    fs::write(&shelf_path, VALID_SHELF_BUNDLE_YAML).expect("write shelves");
    let shelf_report = validate_file(&shelf_path, ValidateKind::Auto).expect("valid ShelfBundle");
    assert_eq!(shelf_report.kind, DocumentKind::ShelfBundle);
}

#[test]
fn server_config_ha_fail_fast_and_semantic_rules() {
    // 1. ha_mode=true rejects in_memory backend.
    let ha_in_memory = VALID_SERVER_CONFIG_YAML.replace(
        "  event_bus:\n    backend: postgres",
        "  event_bus:\n    backend: in_memory",
    );
    let err = validate_str(&ha_in_memory, ValidateKind::Server)
        .expect_err("ha_mode=true must reject in_memory");
    match err {
        CliError::ValidationFailed { errors, .. } => {
            assert!(
                errors
                    .iter()
                    .any(|e| e.contains("ha_mode=true") && e.contains("event_bus")),
                "unexpected errors: {errors:?}"
            );
        }
        other => panic!("unexpected error variant: {other:?}"),
    }

    // 2. ha_mode=false permits in_memory backend.
    let non_ha_in_memory = ha_in_memory.replace("ha_mode: true", "ha_mode: false");
    validate_str(&non_ha_in_memory, ValidateKind::Server)
        .expect("ha_mode=false should allow in_memory");

    // 3. valkey/redis/nats without endpoint is rejected.
    let missing_endpoint = VALID_SERVER_CONFIG_YAML.replace(
        "  distributed_cache:\n    backend: valkey\n    endpoint: \"redis://valkey.suyori.svc:6379\"",
        "  distributed_cache:\n    backend: valkey",
    );
    let err = validate_str(&missing_endpoint, ValidateKind::Server)
        .expect_err("valkey without endpoint must fail");
    assert!(err.to_string().contains("requires a non-empty 'endpoint'"));

    let nats_missing_endpoint = VALID_SERVER_CONFIG_YAML.replace(
        "  outbox_queue:\n    backend: postgres",
        "  outbox_queue:\n    backend: nats",
    );
    let err = validate_str(&nats_missing_endpoint, ValidateKind::Server)
        .expect_err("nats without endpoint must fail");
    assert!(err.to_string().contains("outbox_queue"));

    // 4. Duplicate plugin IDs are rejected.
    let dup_plugins = VALID_SERVER_CONFIG_YAML.replace("id: metadata_primary", "id: identity_oidc");
    let err = validate_str(&dup_plugins, ValidateKind::Server)
        .expect_err("duplicate plugin ids must fail");
    assert!(err.to_string().contains("duplicate plugin id"));

    // 5. Non-file:// secret URI is rejected by Draft 2020-12 JSON Schema.
    let bad_secret_uri = VALID_SERVER_CONFIG_YAML.replace(
        "dsn_file: \"file:///run/secrets/postgres/dsn\"",
        "dsn_file: \"postgres://inline-secret\"",
    );
    let err = validate_str(&bad_secret_uri, ValidateKind::Server)
        .expect_err("inline secret must fail schema check");
    assert!(err.to_string().contains("schema["));
}

#[test]
fn validates_new_m1_server_config_fields_and_rejects_invalid_uris() {
    let extended_yaml = r#"
apiVersion: suyori.io/v1
kind: ServerConfig

server:
  public_listen: "0.0.0.0:8080"
  ops_listen: "0.0.0.0:9090"
  ha_mode: false
  otel_endpoint: "https://otel.example.invalid:4318"
  cors_allowed_origins:
    - "https://app.suyori.example.invalid"
    - "http://127.0.0.1:3000"
  cookie_secure: true

database:
  postgres:
    dsn_file: "file:///run/secrets/postgres/dsn"

security:
  token_encryption_key_file: "file:///run/secrets/security/kek"
  session_signing_key_file: "file:///run/secrets/security/session-key"

infrastructure:
  event_bus:
    backend: in_memory
  client_transport:
    backend: websocket_and_sse
  distributed_cache:
    backend: in_memory
  presence_store:
    backend: in_memory
  outbox_queue:
    backend: postgres
  lease_coordinator:
    backend: postgres

identity:
  default_provider_plugin_id: identity_oidc
  provisioning_mode: scim_only
  session_ttl_seconds: 86400
  scim_bearer_token_file: "file:///run/secrets/security/scim-token"

plugins:
  - id: identity_oidc
    endpoint: "https://plugins.suyori.example.invalid/plugins/identity_oidc"
    categories: [identity]
"#;
    let report = validate_str(extended_yaml, ValidateKind::Server)
        .expect("extended Milestone 1 ServerConfig fields must pass validation");
    assert!(report.valid);
    assert_eq!(report.kind, DocumentKind::ServerConfig);

    // Invalid URI in cors_allowed_origins must fail Draft 2020-12 uri format validation.
    let bad_cors_uri = extended_yaml.replace(
        "\"https://app.suyori.example.invalid\"",
        "\"not-a-valid-uri\"",
    );
    let err = validate_str(&bad_cors_uri, ValidateKind::Server)
        .expect_err("invalid cors_allowed_origins URI must fail");
    assert!(
        err.to_string().contains("cors_allowed_origins"),
        "expected cors_allowed_origins error, got: {err}"
    );

    // Invalid URI in plugin endpoint must fail uri format validation.
    let bad_plugin_uri = extended_yaml.replace(
        "\"https://plugins.suyori.example.invalid/plugins/identity_oidc\"",
        "\"not a uri\"",
    );
    let err = validate_str(&bad_plugin_uri, ValidateKind::Server)
        .expect_err("invalid plugin endpoint URI must fail");
    assert!(
        err.to_string().contains("endpoint"),
        "expected endpoint error, got: {err}"
    );

    // Invalid provisioning_mode enum value must fail schema check.
    let bad_mode = extended_yaml.replace("provisioning_mode: scim_only", "provisioning_mode: open");
    assert!(validate_str(&bad_mode, ValidateKind::Server).is_err());

    // Inline (non-file://) scim_bearer_token_file must fail secretFileUri check.
    let bad_scim_secret = extended_yaml.replace(
        "scim_bearer_token_file: \"file:///run/secrets/security/scim-token\"",
        "scim_bearer_token_file: \"inline-token\"",
    );
    assert!(validate_str(&bad_scim_secret, ValidateKind::Server).is_err());
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn build_tar_zst(dest: &Path, entries: &[(&str, &[u8])]) {
    let out = File::create(dest).expect("create tar.zst");
    let encoder = zstd::stream::write::Encoder::new(out, 3).expect("zstd encoder");
    let mut tar_builder = tar::Builder::new(encoder);

    for &(path, bytes) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar_builder
            .append_data(&mut header, path, bytes)
            .expect("append tar entry");
    }

    let encoder = tar_builder.into_inner().expect("finish tar");
    let mut file = encoder.finish().expect("finish zstd");
    file.flush().expect("flush");
}

#[test]
fn verifies_valid_export_archive_and_rejects_corrupted_variants() {
    let dir = TempDir::new().expect("tempdir");

    let profiles_ndjson = b"{\"profile_id\":\"prof-1\",\"name\":\"Default\"}\n";
    let library_ndjson = concat!(
        "{\"canonical_media_id\":\"019b2e80-7f00-7000-8000-000000000010\",\"status\":\"watching\"}\n",
        "{\"canonical_media_id\":\"019b2e80-7f00-7000-8000-000000000011\",\"status\":\"completed\"}\n"
    )
    .as_bytes();

    let manifest = json!({
        "apiVersion": "suyori.io/v1",
        "kind": "ExportArchiveManifest",
        "archive_id": "019b2e80-7f00-7000-8000-000000000001",
        "exported_at": "2026-12-17T21:00:00Z",
        "server_version": "0.1.0",
        "scope": "profile",
        "includes_secrets": false,
        "streams": [
            {
                "path": "data/profiles.ndjson",
                "record_type": "profiles",
                "record_count": 1,
                "sha256": sha256_hex(profiles_ndjson)
            },
            {
                "path": "data/library_entries.ndjson",
                "record_type": "library_entries",
                "record_count": 2,
                "sha256": sha256_hex(library_ndjson)
            }
        ]
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).expect("manifest json");

    // 1. Valid archive passes.
    let valid_archive = dir.path().join("valid.tar.zst");
    build_tar_zst(
        &valid_archive,
        &[
            ("manifest.json", &manifest_bytes),
            ("data/profiles.ndjson", profiles_ndjson),
            ("data/library_entries.ndjson", library_ndjson),
        ],
    );
    let report = verify_export_archive(&valid_archive).expect("valid export");
    assert_eq!(report.archive_id, "019b2e80-7f00-7000-8000-000000000001");
    assert!(!report.includes_secrets);
    assert_eq!(report.streams.len(), 2);
    assert_eq!(report.streams[1].record_count, 2);

    // 2. Corrupted SHA-256 fails.
    let bad_checksum_archive = dir.path().join("bad-sha.tar.zst");
    build_tar_zst(
        &bad_checksum_archive,
        &[
            ("manifest.json", &manifest_bytes),
            ("data/profiles.ndjson", b"{\"profile_id\":\"tampered\"}\n"),
            ("data/library_entries.ndjson", library_ndjson),
        ],
    );
    let err = verify_export_archive(&bad_checksum_archive).expect_err("checksum mismatch");
    assert!(err.to_string().contains("SHA-256 mismatch"));

    // 3. Wrong record_count fails.
    let mut bad_count_manifest = manifest.clone();
    bad_count_manifest["streams"][1]["record_count"] = json!(99);
    let bad_count_bytes = serde_json::to_vec(&bad_count_manifest).expect("json");
    let bad_count_archive = dir.path().join("bad-count.tar.zst");
    build_tar_zst(
        &bad_count_archive,
        &[
            ("manifest.json", &bad_count_bytes),
            ("data/profiles.ndjson", profiles_ndjson),
            ("data/library_entries.ndjson", library_ndjson),
        ],
    );
    let err = verify_export_archive(&bad_count_archive).expect_err("count mismatch");
    assert!(err.to_string().contains("record_count mismatch"));

    // 4. includes_secrets: true fails both schema and explicit guard.
    let mut secret_manifest = manifest.clone();
    secret_manifest["includes_secrets"] = json!(true);
    let secret_bytes = serde_json::to_vec(&secret_manifest).expect("json");
    let secret_archive = dir.path().join("with-secrets.tar.zst");
    build_tar_zst(
        &secret_archive,
        &[
            ("manifest.json", &secret_bytes),
            ("data/profiles.ndjson", profiles_ndjson),
            ("data/library_entries.ndjson", library_ndjson),
        ],
    );
    let err = verify_export_archive(&secret_archive).expect_err("includes_secrets=true rejected");
    assert!(err.to_string().contains("includes_secrets"));

    // 5. Malformed JSON line fails even if checksum matches.
    let bad_ndjson = b"not-valid-json\n";
    let mut malformed_manifest = manifest;
    malformed_manifest["streams"][0]["sha256"] = json!(sha256_hex(bad_ndjson));
    let malformed_manifest_bytes = serde_json::to_vec(&malformed_manifest).expect("json");
    let malformed_archive = dir.path().join("bad-ndjson.tar.zst");
    build_tar_zst(
        &malformed_archive,
        &[
            ("manifest.json", &malformed_manifest_bytes),
            ("data/profiles.ndjson", bad_ndjson),
            ("data/library_entries.ndjson", library_ndjson),
        ],
    );
    let err = verify_export_archive(&malformed_archive).expect_err("invalid ndjson rejected");
    assert!(err.to_string().contains("invalid JSON on line 1"));
}

struct MockOpsService {
    expected_bearer: Option<String>,
}

impl MockOpsService {
    fn open() -> Self {
        Self {
            expected_bearer: None,
        }
    }

    fn requiring_bearer(token: impl Into<String>) -> Self {
        Self {
            expected_bearer: Some(format!("Bearer {}", token.into())),
        }
    }

    fn check_auth(&self, ctx: &RequestContext) -> Result<(), ConnectError> {
        let Some(expected) = &self.expected_bearer else {
            return Ok(());
        };
        let actual = ctx
            .header(http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok());
        if actual == Some(expected.as_str()) {
            Ok(())
        } else {
            Err(ConnectError::unauthenticated(
                "missing or invalid OpsService bearer token",
            ))
        }
    }
}

impl OpsService for MockOpsService {
    async fn get_system_overview<'a>(
        &'a self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, GetSystemOverviewRequest>,
    ) -> ServiceResult<impl Encodable<GetSystemOverviewResponse> + Send + use<'a>> {
        self.check_auth(&ctx)?;
        Ok(Response::new(GetSystemOverviewResponse {
            server_version: "0.1.0".to_owned(),
            contract_version: "v1".to_owned(),
            ha_mode: true,
            overall_health: EnumValue::from(HealthState::HEALTH_STATE_HEALTHY),
            plugins_total: 2,
            plugins_degraded: 0,
            plugins_unhealthy: 0,
            open_sync_conflicts: 1,
            active_playback_sessions: 3,
            active_watch_together_rooms: 1,
            started_at: MessageField::some(Timestamp {
                seconds: 1_800_000_000,
                nanos: 0,
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn list_plugin_statuses<'a>(
        &'a self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, ListPluginStatusesRequest>,
    ) -> ServiceResult<impl Encodable<ListPluginStatusesResponse> + Send + use<'a>> {
        self.check_auth(&ctx)?;
        Ok(Response::new(ListPluginStatusesResponse {
            plugins: vec![PluginStatusRecord {
                manifest: MessageField::some(PluginManifest {
                    id: "metadata_primary".to_owned(),
                    name: "Primary Metadata".to_owned(),
                    version: "0.1.0".to_owned(),
                    contract_version: "v1".to_owned(),
                    license_spdx: "AGPL-3.0-or-later".to_owned(),
                    categories: vec![EnumValue::from(PluginCategory::PLUGIN_CATEGORY_METADATA)],
                    ..Default::default()
                }),
                endpoint: "http://plugin-metadata.suyori.svc:50051".to_owned(),
                health: EnumValue::from(HealthState::HEALTH_STATE_HEALTHY),
                circuit_breaker: EnumValue::from(CircuitBreakerState::CIRCUIT_BREAKER_STATE_CLOSED),
                total_requests: 128,
                total_errors: 0,
                last_checked_at: MessageField::some(Timestamp {
                    seconds: 1_800_000_060,
                    nanos: 0,
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        }))
    }

    async fn get_infrastructure_status<'a>(
        &'a self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, GetInfrastructureStatusRequest>,
    ) -> ServiceResult<impl Encodable<GetInfrastructureStatusResponse> + Send + use<'a>> {
        self.check_auth(&ctx)?;
        Ok(Response::new(GetInfrastructureStatusResponse {
            backends: vec![
                InfrastructureBackendStatus {
                    subsystem: "event_bus".to_owned(),
                    implementation: "postgres".to_owned(),
                    supports_ha: true,
                    state: EnumValue::from(HealthState::HEALTH_STATE_HEALTHY),
                    detail: "LISTEN/NOTIFY active".to_owned(),
                    ..Default::default()
                },
                InfrastructureBackendStatus {
                    subsystem: "distributed_cache".to_owned(),
                    implementation: "valkey".to_owned(),
                    supports_ha: true,
                    state: EnumValue::from(HealthState::HEALTH_STATE_HEALTHY),
                    detail: "connected".to_owned(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }))
    }

    async fn list_sync_statuses<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ListSyncStatusesRequest>,
    ) -> ServiceResult<impl Encodable<ListSyncStatusesResponse> + Send + use<'a>> {
        Ok(Response::new(ListSyncStatusesResponse::default()))
    }

    async fn list_all_sync_conflicts<'a>(
        &'a self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, ListAllSyncConflictsRequest>,
    ) -> ServiceResult<impl Encodable<ListAllSyncConflictsResponse> + Send + use<'a>> {
        self.check_auth(&ctx)?;
        Ok(Response::new(ListAllSyncConflictsResponse {
            conflicts: vec![SyncConflict {
                conflict_id: "conf-001".to_owned(),
                profile_id: "prof-1".to_owned(),
                media: MessageField::some(CanonicalRef {
                    canonical_id: "media-01".to_owned(),
                    domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME),
                    ..Default::default()
                }),
                plugin_id: "library_tracker".to_owned(),
                field_name: "score_normalized".to_owned(),
                local_value: "90".to_owned(),
                remote_value: "80".to_owned(),
                detected_at: MessageField::some(Timestamp {
                    seconds: 1_800_000_100,
                    nanos: 0,
                    ..Default::default()
                }),
                ..Default::default()
            }],
            page: MessageField::some(PageResponse {
                next_page_token: String::new(),
                total_size: Some(1),
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn get_effective_config<'a>(
        &'a self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, GetEffectiveConfigRequest>,
    ) -> ServiceResult<impl Encodable<GetEffectiveConfigResponse> + Send + use<'a>> {
        self.check_auth(&ctx)?;
        Ok(Response::new(GetEffectiveConfigResponse {
            schema_version: "suyori.io/v1".to_owned(),
            config_sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                .to_owned(),
            redacted_yaml:
                "apiVersion: suyori.io/v1\nkind: ServerConfig\nserver:\n  ha_mode: true\n"
                    .to_owned(),
            loaded_at: MessageField::some(Timestamp {
                seconds: 1_800_000_000,
                nanos: 0,
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn list_playback_traces<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ListPlaybackTracesRequest>,
    ) -> ServiceResult<impl Encodable<ListPlaybackTracesResponse> + Send + use<'a>> {
        Ok(Response::new(ListPlaybackTracesResponse::default()))
    }
}

#[tokio::test]
async fn live_loopback_tcp_ops_commands_succeed() {
    let router = OpsServiceExt::register(Arc::new(MockOpsService::open()), Router::new());
    let addr: SocketAddr = "127.0.0.1:0".parse().expect("loopback addr");
    let bound = Server::bind(addr).await.expect("bind loopback");
    let local_addr = bound.local_addr().expect("local addr");
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let server_task = tokio::spawn(async move {
        bound
            .serve_with_graceful_shutdown(router, async move {
                let _ = shutdown_rx.await;
            })
            .await
            .expect("serve ops");
    });

    let ops_url = format!("http://{local_addr}");

    // 1. status (table + JSON)
    let status_text = run(
        Cli::try_parse_from(["suyori", "status", "--ops-url", &ops_url]).expect("parse status"),
    )
    .await
    .expect("run status");
    assert!(status_text.contains("Suyori System Overview"));
    assert!(status_text.contains("event_bus"));
    assert!(status_text.contains("valkey"));

    let status_json_str =
        run(
            Cli::try_parse_from(["suyori", "status", "--ops-url", &ops_url, "--json"])
                .expect("parse status json"),
        )
        .await
        .expect("run status json");
    let status_json: Value = serde_json::from_str(&status_json_str).expect("valid status json");
    assert_eq!(status_json["server_version"], "0.1.0");
    assert_eq!(status_json["ha_mode"], true);
    assert_eq!(
        status_json["backends"].as_array().expect("backends").len(),
        2
    );

    // 2. plugins
    let plugins_json_str =
        run(
            Cli::try_parse_from(["suyori", "plugins", "--ops-url", &ops_url, "--json"])
                .expect("parse plugins"),
        )
        .await
        .expect("run plugins");
    let plugins_json: Value = serde_json::from_str(&plugins_json_str).expect("valid plugins json");
    assert_eq!(plugins_json["plugins"][0]["id"], "metadata_primary");
    assert_eq!(plugins_json["plugins"][0]["circuit_breaker"], "closed");

    // 3. conflicts
    let conflicts_text = run(
        Cli::try_parse_from(["suyori", "conflicts", "--ops-url", &ops_url])
            .expect("parse conflicts"),
    )
    .await
    .expect("run conflicts");
    assert!(conflicts_text.contains("conf-001"));
    assert!(conflicts_text.contains("score_normalized"));

    // 4. config
    let config_text = run(
        Cli::try_parse_from(["suyori", "config", "--ops-url", &ops_url]).expect("parse config"),
    )
    .await
    .expect("run config");
    assert!(config_text.contains("schema_version: suyori.io/v1"));
    assert!(config_text.contains("ha_mode: true"));

    let _ = shutdown_tx.send(());
    server_task.await.expect("server joined");
}

#[tokio::test]
async fn live_loopback_tcp_ops_bearer_token_file_authentication() {
    let expected_token = "suyori-ops-m1-bearer-token-value";
    let router = OpsServiceExt::register(
        Arc::new(MockOpsService::requiring_bearer(expected_token)),
        Router::new(),
    );
    let addr: SocketAddr = "127.0.0.1:0".parse().expect("loopback addr");
    let bound = Server::bind(addr).await.expect("bind loopback");
    let local_addr = bound.local_addr().expect("local addr");
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let server_task = tokio::spawn(async move {
        bound
            .serve_with_graceful_shutdown(router, async move {
                let _ = shutdown_rx.await;
            })
            .await
            .expect("serve authenticated ops");
    });

    let dir = TempDir::new().expect("tempdir");
    let valid_token_file = dir.path().join("valid.token");
    fs::write(&valid_token_file, format!("{expected_token}\n")).expect("write valid token");
    let wrong_token_file = dir.path().join("wrong.token");
    fs::write(&wrong_token_file, "wrong-token\n").expect("write wrong token");

    let ops_url = format!("http://{local_addr}");
    let valid_path = valid_token_file.to_string_lossy().into_owned();
    let wrong_path = wrong_token_file.to_string_lossy().into_owned();

    // 1. Missing bearer token is rejected by OpsService.
    let unauth_err = run(
        Cli::try_parse_from(["suyori", "status", "--ops-url", &ops_url]).expect("parse status"),
    )
    .await
    .expect_err("missing bearer token must fail");
    assert!(
        matches!(unauth_err, CliError::Rpc { .. }),
        "expected RPC error, got {unauth_err:?}"
    );

    // 2. Wrong bearer token is rejected by OpsService.
    let wrong_err = run(Cli::try_parse_from([
        "suyori",
        "status",
        "--ops-url",
        &ops_url,
        "--bearer-token-file",
        &wrong_path,
    ])
    .expect("parse status with wrong token"))
    .await
    .expect_err("wrong bearer token must fail");
    assert!(
        matches!(wrong_err, CliError::Rpc { .. }),
        "expected RPC error, got {wrong_err:?}"
    );

    // 3. Valid --bearer-token-file authenticates status, plugins, conflicts, and config over TCP.
    let status_out = run(Cli::try_parse_from([
        "suyori",
        "status",
        "--ops-url",
        &ops_url,
        "--bearer-token-file",
        &valid_path,
    ])
    .expect("parse authenticated status"))
    .await
    .expect("authenticated status succeeds");
    assert!(status_out.contains("Suyori System Overview"));

    let plugins_out = run(Cli::try_parse_from([
        "suyori",
        "plugins",
        "--ops-url",
        &ops_url,
        "--bearer-token-file",
        &valid_path,
        "--json",
    ])
    .expect("parse authenticated plugins"))
    .await
    .expect("authenticated plugins succeeds");
    assert!(plugins_out.contains("metadata_primary"));

    let conflicts_out = run(Cli::try_parse_from([
        "suyori",
        "conflicts",
        "--ops-url",
        &ops_url,
        "--bearer-token-file",
        &valid_path,
    ])
    .expect("parse authenticated conflicts"))
    .await
    .expect("authenticated conflicts succeeds");
    assert!(conflicts_out.contains("conf-001"));

    let config_out = run(Cli::try_parse_from([
        "suyori",
        "config",
        "--ops-url",
        &ops_url,
        "--bearer-token-file",
        &valid_path,
    ])
    .expect("parse authenticated config"))
    .await
    .expect("authenticated config succeeds");
    assert!(config_out.contains("schema_version: suyori.io/v1"));

    let _ = shutdown_tx.send(());
    server_task.await.expect("server joined");
}
