//! Validate the public error and the operator-facing command with harmless, identifiable input.

use serde_json::{Value, json};
use std::error::Error;
use std::fs;
use std::process::Command;
use suyori_cli::validate::{ValidateKind, validate_str};

const MARKER: &str = "validation_marker";

fn rejected(raw: &str, expected: &[&str]) {
    assert!(raw.contains(MARKER));
    let error = validate_str(raw, ValidateKind::Auto).unwrap_err();
    assert!(error.source().is_none());
    assert!(!format!("{error:?}").contains(MARKER));
    assert!(!error.to_string().contains(MARKER));

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("document.yaml");
    fs::write(&path, raw).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_suyori"))
        .arg("validate")
        .arg(path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stderr.contains(MARKER));
    for part in expected {
        assert!(stderr.contains(part), "missing diagnostic for {part}");
        assert!(error.to_string().contains(part));
    }
}

fn server() -> Value {
    serde_norway::from_str(include_str!("container/server.yaml")).unwrap()
}

#[test]
fn malformed_yaml_and_unknown_kinds_do_not_expose_input() {
    rejected(
        &format!("kind: ServerConfig\n{MARKER}: [one, two\n"),
        &["YAML parse error", "line ", "column "],
    );
    rejected(
        &format!("kind: ServerConfig\n{MARKER}: *{MARKER}\n"),
        &["YAML parse error", "line 2", "column "],
    );

    // A parser failure inside a mapping can include the parent key in the error path.
    rejected(
        &format!("kind: ServerConfig\n{MARKER}:\n  ? [not, a, string]\n  : value\n"),
        &["YAML parse error", "line 3", "column "],
    );
    rejected(&format!("kind: {MARKER}"), &["unsupported document kind"]);
}

#[test]
fn schema_fields_and_rules_survive_nested_values_dynamic_keys_and_missing_properties() {
    let mut doc = server();
    doc[MARKER] = json!(true);
    doc["plugins"][0]["categories"] = json!([MARKER]);
    doc["ranking_profiles"] = json!({
        (MARKER): {
            "indexer_budgets": { (MARKER): {} },
            "preferred_groups": [format!(" {MARKER}")],
            "min_bitrate_kbps": 0
        }
    });
    rejected(
        &doc.to_string(),
        &[
            "schema[<root>]: unexpected property",
            "schema[/plugins/*/categories/*]: enum",
            "schema[/ranking_profiles/*/indexer_budgets/*/timeout_ms]: required",
            "schema[/ranking_profiles/*/preferred_groups/*]: pattern",
            "schema[/ranking_profiles/*/min_bitrate_kbps]: minimum 1",
        ],
    );
}

#[test]
fn role_and_policy_checks_report_sections_and_numeric_positions_only() {
    let mut doc = server();
    doc["identity"]["rbac"]["roles"] = json!({
        (MARKER): { "ranking_profile": MARKER, "max_profiles": 1.0 }
    });
    doc["profile_policy_overrides"] = json!({
        (MARKER): { "delivery_policy": MARKER }
    });
    doc["client_variants"] = json!([
        {"id": MARKER, "match": {"platform": "browser"}, "delivery_policy": MARKER},
        {"id": MARKER, "match": {"platform": "tv"}}
    ]);
    doc["plugins"][0]["id"] = json!(MARKER);
    let plugin = doc["plugins"][0].clone();
    doc["plugins"].as_array_mut().unwrap().push(plugin);
    rejected(
        &doc.to_string(),
        &[
            "identity.rbac.roles[*] references unknown ranking_profile",
            "identity.rbac.roles[*].max_profiles",
            "profile_policy_overrides[*] references unknown delivery_policy",
            "schema[/profile_policy_overrides]: invalid property name",
            "client_variants[0] references unknown delivery_policy",
            "client_variants[1].id has a duplicate client variant id",
            "plugins[1].id has a duplicate plugin id",
        ],
    );
}

#[test]
fn map_bindings_and_limits_hide_ids_even_outside_schema_checks() {
    let mut doc = server();
    doc["ranking_profiles"] = json!({
        (MARKER): {
            "indexer_budgets": {(MARKER): {"timeout_ms": 200.0}},
            "min_bitrate_kbps": 5, "max_bitrate_kbps": 3,
            "signal_weights": {(MARKER): 1.0}
        }
    });
    doc["delivery_policies"] = json!({ (MARKER): {"max_concurrent_transforms": 1.0} });
    rejected(
        &doc.to_string(),
        &[
            "ranking_profiles[*].indexer_budgets[*] must refer to a configured indexer",
            "ranking_profiles[*].indexer_budgets[*].timeout_ms",
            "ranking_profiles[*].min_bitrate_kbps must not exceed max_bitrate_kbps",
            "ranking_profiles[*].signal_weights",
            "delivery_policies[*].max_concurrent_transforms",
        ],
    );
}

#[test]
fn presentation_diagnostics_omit_ids_placements_and_unknown_fields() {
    for (kind, field, label) in [
        ("CatalogBundle", "catalogs", "catalog"),
        ("SmartViewBundle", "views", "smart view"),
    ] {
        let doc = json!({
            "apiVersion": "suyori.io/v1", "kind": kind,
            (field): [{"id": MARKER}, {"id": MARKER, (MARKER): true}]
        });
        rejected(
            &doc.to_string(),
            &[
                &format!("{field}[1].id has a duplicate {label} id"),
                &format!("schema[/{field}/*]: unexpected property"),
            ],
        );
    }
    let doc = json!({
        "apiVersion": "suyori.io/v1", "kind": "ShelfBundle",
        "policy": {"allow_profile_overrides": false},
        "layouts": [
            {"placement": MARKER, "shelves": [{"id": MARKER}, {"id": MARKER}]},
            {"placement": MARKER, "shelves": [{"id": MARKER, (MARKER): true}]}
        ]
    });
    rejected(
        &doc.to_string(),
        &[
            "layouts[0].shelves[1].id has a duplicate shelf id",
            "layouts[1].placement has a duplicate shelf layout placement",
            "schema[/layouts/*/shelves/*]: unexpected property",
        ],
    );
}
