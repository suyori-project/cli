//! Release selection settings must agree with the plugins declared in ServerConfig.
use serde_json::{Value, json};
use std::fs;
use std::process::{Command, Output};
use suyori_cli::CliError;
use suyori_cli::validate::{ValidateKind, validate_str};

fn config(profile: Value) -> Value {
    let mut doc: Value = serde_norway::from_str(include_str!("container/server.yaml")).unwrap();
    doc["plugins"].as_array_mut().unwrap().push(json!({
        "id": "lookup",
        "endpoint": "http://lookup:50051",
        "categories": ["metadata", "indexer"],
        "timeout_ms": 1000
    }));
    // Unbound profiles must also be safe to select later.
    doc["ranking_profiles"] = json!({"standard": {}, "custom": profile});
    doc
}

fn validate_binary(doc: &Value) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yaml");
    fs::write(&path, serde_norway::to_string(doc).unwrap()).unwrap();
    Command::new(env!("CARGO_BIN_EXE_suyori"))
        .arg("validate")
        .arg(path)
        .args(["--kind", "server", "--json"])
        .output()
        .unwrap()
}

fn rejection(profile: Value) -> String {
    let doc = config(profile);
    let err = validate_str(&doc.to_string(), ValidateKind::Auto).unwrap_err();
    assert!(matches!(err, CliError::ValidationFailed { .. }));
    err.to_string()
}

#[test]
fn cli_accepts_release_settings_and_boundary_values() {
    let mut doc = config(json!({
        "exclude_tags": ["cam", "ts", "hardsub", "dv_only"],
        "preferred_audio_languages": ["ja", "en-US"],
        "preferred_subtitle_languages": ["zh-Hant", "fr"],
        "preferred_groups": ["North", "West Studio"],
        "blocked_groups": ["West Studio"],
        "min_episode_size_bytes": 1,
        "max_episode_size_bytes": u64::MAX,
        "min_bitrate_kbps": 1,
        "max_bitrate_kbps": u32::MAX,
        "discovery_cache_ttl_seconds": 0,
        "indexer_budgets": {"lookup": {"timeout_ms": 120000}}
    }));
    let output = validate_binary(&doc);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["kind"], "ServerConfig");
    assert_eq!(report["valid"], true);

    // A disabled indexer is still configured. The whole-release cap and the
    // per-episode bounds have separate roles, and equal endpoints are legal.
    doc["plugins"][1]["enabled"] = json!(false);
    doc["ranking_profiles"]["custom"] = json!({
        "min_bitrate_kbps": 4000, "max_bitrate_kbps": 4000,
        "min_episode_size_bytes": 500, "max_episode_size_bytes": 500,
        "max_size_bytes": 400,
        "discovery_cache_ttl_seconds": 3600,
        "indexer_budgets": {"lookup": {"timeout_ms": 100}}
    });
    doc["ranking_profiles"]["standard"] = json!({
        "min_episode_size_bytes": 1, "max_bitrate_kbps": 1
    });
    validate_str(&doc.to_string(), ValidateKind::Auto).unwrap();
}

#[test]
fn cli_reports_both_inverted_ranges_with_their_fields() {
    let output = validate_binary(&config(json!({
        "min_episode_size_bytes": u64::MAX,
        "max_episode_size_bytes": u64::MAX - 1,
        "min_bitrate_kbps": 5000,
        "max_bitrate_kbps": 4999
    })));
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let errors = String::from_utf8(output.stderr).unwrap();
    for field in ["episode_size_bytes", "bitrate_kbps"] {
        assert!(errors.contains(&format!("ranking_profiles[*].min_{field}")));
        assert!(errors.contains(&format!("max_{field}")));
    }
}

#[test]
fn budgets_require_a_configured_indexer_and_a_bounded_deadline() {
    for id in ["unknown", "library_anilist"] {
        let err = rejection(json!({"indexer_budgets": { (id): {"timeout_ms": 200} }}));
        assert!(err.contains("ranking_profiles[*].indexer_budgets[*]"));
    }
    for invalid in [
        json!({}),
        json!({"timeout_ms": 99}),
        json!({"timeout_ms": 120001}),
        json!({"timeout_ms": 100, "retries": 1}),
        json!(1500),
    ] {
        let err = rejection(json!({"indexer_budgets": {"lookup": invalid}}));
        assert!(err.contains("schema[/ranking_profiles/*/indexer_budgets/*"));
    }
}

#[test]
fn schema_rejects_malformed_traits_languages_groups_and_numeric_limits() {
    for (key, value) in [
        ("exclude_tags", json!(["CAM"])),
        ("exclude_tags", json!(["ts", "ts"])),
        ("preferred_audio_languages", json!(["ja_JP"])),
        ("preferred_subtitle_languages", json!(["en", "en"])),
        ("preferred_groups", json!([" leading space"])),
        ("blocked_groups", json!(["line\nbreak"])),
        ("min_episode_size_bytes", json!(0)),
        ("max_episode_size_bytes", json!(-1)),
        ("min_bitrate_kbps", json!(0)),
        ("max_bitrate_kbps", json!(4294967296_u64)),
        ("discovery_cache_ttl_seconds", json!(-1)),
        ("discovery_cache_ttl_seconds", json!(3601)),
    ] {
        let err = rejection(json!({(key): value}));
        assert!(err.contains(&format!("schema[/ranking_profiles/*/{key}")));
    }
}

#[test]
fn cli_resolves_both_role_bindings_even_without_profile_overrides() {
    let mut doc = config(json!({}));
    doc["delivery_policies"] = json!({"direct": {}});
    doc["identity"]["rbac"]["roles"]["member"] =
        json!({"ranking_profile": "custom", "delivery_policy": "direct"});
    assert!(validate_binary(&doc).status.success());
    for field in ["ranking_profile", "delivery_policy"] {
        let mut invalid = doc.clone();
        invalid["identity"]["rbac"]["roles"]["member"][field] = json!("absent");
        let output = validate_binary(&invalid);
        assert!(!output.status.success() && output.stdout.is_empty());
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(message.contains("identity.rbac.roles[*]") && message.contains(field));
    }
}

#[test]
fn cli_rejects_integer_valued_floats_and_unrepresentable_policy_limits() {
    for invalid in [
        json!({"min_bitrate_kbps": 901.0, "max_bitrate_kbps": 900}),
        json!({"max_episode_size_bytes": 4000.0}),
        json!({"max_size_bytes": 4000.0}),
        json!({"discovery_cache_ttl_seconds": 0.0}),
        json!({"indexer_budgets": {"lookup": {"timeout_ms": 300.0}}}),
        json!({"signal_weights": {"sample": 1.0}}),
        json!({"signal_weights": {"sample": 2_147_483_648_i64}}),
        json!({"signal_weights": {"sample": -2_147_483_649_i64}}),
    ] {
        let output = validate_binary(&config(invalid));
        assert!(!output.status.success() && output.stdout.is_empty());
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("ranking_profiles[*]")
        );
    }

    let mut doc = config(json!({"signal_weights": {"a": i32::MIN, "b": i32::MAX}}));
    doc["delivery_policies"] = json!({"direct": {"max_concurrent_transforms": u32::MAX}});
    doc["plugins"][1]["circuit_breaker"] = json!({"failure_threshold": u32::MAX});
    doc["plugins"][1]["config"] = json!({"timeout_ms": 100.0, "score": 0.25});
    doc["prewarm_threshold_percent"] = json!(75);
    assert!(validate_binary(&doc).status.success());
    for (path, value) in [
        ("/plugins/1/timeout_ms", json!(500.0)),
        (
            "/plugins/1/circuit_breaker/failure_threshold",
            json!(4_294_967_296_u64),
        ),
        (
            "/delivery_policies/direct/max_concurrent_transforms",
            json!(4_294_967_296_u64),
        ),
        ("/prewarm_threshold_percent", json!(75.0)),
        ("/library_sync/poll_interval_seconds", json!(3600.0)),
    ] {
        let mut invalid = doc.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(
            !validate_binary(&invalid).status.success(),
            "accepted {path}"
        );
    }
}

#[test]
fn cli_reports_locations_without_echoing_rejected_values() {
    let marker = "validation-marker-no-value";
    let mut doc = config(json!({"preferred_groups": [format!(" {marker}")]}));
    doc["security"]["session_signing_key_file"] = json!(marker);
    let output = validate_binary(&doc);
    assert!(!output.status.success() && output.stdout.is_empty());
    let errors = String::from_utf8(output.stderr).unwrap();
    assert!(errors.contains("/security/session_signing_key_file"));
    assert!(errors.contains("/ranking_profiles/*/preferred_groups"));
    assert!(!errors.contains(marker));
}
