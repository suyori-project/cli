use std::fs;
use suyori_cli::CliError;
use suyori_cli::validate::{DocumentKind, ValidateKind, validate_file, validate_str};
use tempfile::TempDir;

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
fn recognizes_smart_view_builtins_and_rejects_misspellings() {
    let bundle = |builtin: &str| {
        VALID_SMART_VIEW_BUNDLE_YAML
            .replace("builtin: missed_sequels", &format!("builtin: {builtin}"))
    };
    for builtin in [
        "next_up",
        "missed_sequels",
        "sequels_missed",
        "sequels_you_missed",
        "plan_to_watch",
    ] {
        let report = validate_str(&bundle(builtin), ValidateKind::Auto).expect("known builtin");
        assert_eq!(report.kind, DocumentKind::SmartViewBundle);
    }
    for unknown in ["plan_to_wach", "sequels_you_miss", "airing_schedule"] {
        assert!(validate_str(&bundle(unknown), ValidateKind::SmartView).is_err());
    }
}

#[test]
fn schedule_filters_use_declared_episode_predicates() {
    let views = VALID_SMART_VIEW_BUNDLE_YAML.replace(
        "builtin: continue_watching",
        r#"builtin: next_up
    filter:
      all:
        - {field: library.has_unwatched_aired_episodes, op: eq, value: true}
        - {field: media.has_unaired_episodes, op: eq, value: true}"#,
    );
    validate_str(&views, ValidateKind::Auto).expect("ongoing series with aired episodes");
    let unknown = views.replace("media.has_unaired_episodes", "media.airing_schedule");
    assert!(validate_str(&unknown, ValidateKind::SmartView).is_err());
}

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

#[test]
fn checks_variant_ids_policy_references_and_prewarm_bounds() {
    let config = format!(
        r#"{VALID_SERVER_CONFIG_YAML}
ranking_profiles:
  archival: {{}}
delivery_policies:
  direct: {{}}
client_variants:
  - id: web
    match: {{platform: browser}}
    delivery_policy: direct
  - id: tv
    match: {{player_engine: mpv}}
    ranking_profile: archival
profile_policy_overrides:
  019b2e80-7f00-7000-8000-000000000010:
    ranking_profile: archival
prewarm_threshold_percent: 90
"#
    );
    validate_str(&config, ValidateKind::Server).expect("valid policy bindings");
    for invalid in [
        config.replace("id: tv", "id: web"),
        config.replace("delivery_policy: direct", "delivery_policy: typo"),
        config.replace("ranking_profile: archival", "ranking_profile: typo"),
        config.replace("019b2e80-7f00-7000-8000-000000000010", "unknown"),
        config.replace("percent: 90", "percent: 101"),
    ] {
        assert!(validate_str(&invalid, ValidateKind::Auto).is_err());
    }
}
