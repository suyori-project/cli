//! Contracts v1.0.0 schema and policy validation tests.

use serde_json::{Value, json};
use suyori_cli::validate::{ValidateKind, validate_str};

fn base_server_config() -> Value {
    serde_norway::from_str(include_str!("container/server.yaml")).expect("fixture server.yaml")
}

#[test]
fn accepts_v1_ops_auth_required_and_delivery_max_video_bitrate_kbps() {
    let mut doc = base_server_config();
    doc["server"]["ops_auth_required"] = json!(true);
    doc["delivery_policies"] = json!({
        "transcode_cap": {
            "allow_video_transcode": true,
            "preferred_hw_accel": ["vaapi", "none"],
            "max_video_bitrate_kbps": 12000
        }
    });
    doc["library_sync"] = json!({
        "poll_interval_seconds": 900,
        "trackers": [
            {
                "plugin_id": "library_anilist",
                "domains": ["anime"],
                "sync_role": "bidirectional",
                "status_fallback_map": {
                    "paused": "watching"
                }
            }
        ]
    });

    let report = validate_str(&doc.to_string(), ValidateKind::Server)
        .expect("valid v1.0.0 ServerConfig fields must pass");
    assert!(report.valid);
}

#[test]
fn rejects_v1_schema_property_names_unique_items_and_bitrate_bounds() {
    // Invalid identifier keys on ranking_profiles, delivery_policies, and identity.rbac.roles.
    for section in ["ranking_profiles", "delivery_policies"] {
        let mut doc = base_server_config();
        doc[section] = json!({ "Invalid Key!": {} });
        let err = validate_str(&doc.to_string(), ValidateKind::Server)
            .expect_err("invalid map key must fail propertyNames");
        assert!(err.to_string().contains("propertyNames"), "{err}");
    }

    let mut bad_role = base_server_config();
    bad_role["identity"]["rbac"]["roles"] = json!({ "Bad Role": { "ops_read": true } });
    assert!(validate_str(&bad_role.to_string(), ValidateKind::Server).is_err());

    // Invalid WatchStatus key in status_fallback_map.
    let mut bad_status_key = base_server_config();
    bad_status_key["library_sync"] = json!({
        "trackers": [
            {
                "plugin_id": "library_anilist",
                "domains": ["anime"],
                "sync_role": "bidirectional",
                "status_fallback_map": { "on_hold": "paused" }
            }
        ]
    });
    let err = validate_str(&bad_status_key.to_string(), ValidateKind::Server)
        .expect_err("invalid status_fallback_map key must fail propertyNames");
    assert!(err.to_string().contains("propertyNames"), "{err}");

    // Duplicate items in uniqueItems arrays.
    let mut dup_cors = base_server_config();
    dup_cors["server"]["cors_allowed_origins"] =
        json!(["https://app.example.invalid", "https://app.example.invalid"]);
    assert!(validate_str(&dup_cors.to_string(), ValidateKind::Server).is_err());

    // Invalid max_video_bitrate_kbps (0, float, or > u32::MAX).
    for invalid_bitrate in [json!(0), json!(8000.0), json!(4_294_967_296_u64)] {
        let mut doc = base_server_config();
        doc["delivery_policies"] = json!({
            "cap": { "max_video_bitrate_kbps": invalid_bitrate }
        });
        assert!(validate_str(&doc.to_string(), ValidateKind::Server).is_err());
    }
}

#[test]
fn vendored_export_record_schema_compiles_under_draft_2020_12() {
    let raw = include_str!("../schemas/v1/export-record.schema.json");
    let schema: Value = serde_json::from_str(raw).expect("valid JSON");
    let validator = jsonschema::draft202012::options()
        .should_validate_formats(true)
        .build(&schema)
        .expect("export-record.schema.json compiles cleanly");

    let valid_prefs = json!({
        "profile_id": "019b2e80-7f00-7000-8000-000000000010",
        "preferred_audio_languages": ["ja"],
        "preferred_subtitle_languages": ["en"],
        "auto_skip_intro": true,
        "auto_skip_outro": false,
        "prefer_original_audio": true,
        "stream_selection_mode": "always_choose"
    });
    assert!(validator.is_valid(&valid_prefs));

    let invalid_prefs = json!({
        "profile_id": "019b2e80-7f00-7000-8000-000000000010",
        "preferred_audio_languages": ["ja"],
        "preferred_subtitle_languages": ["en"],
        "auto_skip_intro": true,
        "auto_skip_outro": false,
        "prefer_original_audio": true,
        "stream_selection_mode": "invalid_mode"
    });
    assert!(!validator.is_valid(&invalid_prefs));
}
