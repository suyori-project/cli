//! Declarative YAML/JSON validation against embedded Suyori v1 Draft 2020-12 JSON Schemas
//! plus HA topology and semantic fail-fast checks.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use clap::ValueEnum;
use serde::Serialize;
use serde_json::Value;

use crate::CliError;

const CONFIG_SCHEMA_JSON: &str = include_str!("../schemas/v1/config.schema.json");
const CATALOG_BUNDLE_SCHEMA_JSON: &str = include_str!("../schemas/v1/catalog-bundle.schema.json");
const SMART_VIEW_BUNDLE_SCHEMA_JSON: &str =
    include_str!("../schemas/v1/smart-view-bundle.schema.json");
const SHELF_BUNDLE_SCHEMA_JSON: &str = include_str!("../schemas/v1/shelf-bundle.schema.json");
pub(crate) const EXPORT_MANIFEST_SCHEMA_JSON: &str =
    include_str!("../schemas/v1/export-manifest.schema.json");

const HA_CHECKED_SUBSYSTEMS: &[&str] = &[
    "event_bus",
    "distributed_cache",
    "presence_store",
    "lease_coordinator",
];

const ENDPOINT_CHECKED_SUBSYSTEMS: &[&str] = &[
    "event_bus",
    "distributed_cache",
    "presence_store",
    "lease_coordinator",
    "outbox_queue",
];

const EXTERNAL_ENDPOINT_BACKENDS: &[&str] = &["valkey", "redis", "nats"];

/// CLI `--kind` selector for `suyori validate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum ValidateKind {
    /// Detect schema automatically from the top-level `kind` field.
    #[default]
    Auto,
    /// `ServerConfig` (`config.schema.json`) plus HA topology fail-fast checks.
    Server,
    /// `CatalogBundle` (`catalog-bundle.schema.json`).
    Catalog,
    /// `SmartViewBundle` (`smart-view-bundle.schema.json`).
    #[value(name = "smart-view")]
    SmartView,
    /// `ShelfBundle` (`shelf-bundle.schema.json`).
    Shelf,
}

/// Resolved Suyori declarative document kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum DocumentKind {
    /// Declarative server configuration (`ServerConfig`).
    ServerConfig,
    /// Declarative catalog bundle (`CatalogBundle`).
    CatalogBundle,
    /// Declarative SmartView bundle (`SmartViewBundle`).
    SmartViewBundle,
    /// Declarative presentation shelf bundle (`ShelfBundle`).
    ShelfBundle,
}

impl DocumentKind {
    /// Return the canonical `kind` string defined by Suyori v1 contracts.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ServerConfig => "ServerConfig",
            Self::CatalogBundle => "CatalogBundle",
            Self::SmartViewBundle => "SmartViewBundle",
            Self::ShelfBundle => "ShelfBundle",
        }
    }

    /// Return the embedded schema filename and raw JSON schema contents.
    pub const fn embedded_schema(self) -> (&'static str, &'static str) {
        match self {
            Self::ServerConfig => ("config.schema.json", CONFIG_SCHEMA_JSON),
            Self::CatalogBundle => ("catalog-bundle.schema.json", CATALOG_BUNDLE_SCHEMA_JSON),
            Self::SmartViewBundle => (
                "smart-view-bundle.schema.json",
                SMART_VIEW_BUNDLE_SCHEMA_JSON,
            ),
            Self::ShelfBundle => ("shelf-bundle.schema.json", SHELF_BUNDLE_SCHEMA_JSON),
        }
    }
}

/// Structured output emitted after successfully validating a declarative file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationReport {
    /// Input file path (or `<memory>` for in-memory string validation).
    pub path: String,
    /// Canonical document kind validated.
    pub kind: DocumentKind,
    /// Embedded schema filename used.
    pub schema: String,
    /// Always `true` when returned in `Ok(...)`.
    pub valid: bool,
    /// Non-empty summary line for human output.
    pub summary: String,
}

/// Validate a YAML or JSON declarative file on disk.
pub fn validate_file(
    path: &Path,
    requested_kind: ValidateKind,
) -> Result<ValidationReport, CliError> {
    let raw = fs::read_to_string(path).map_err(|source| CliError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut report = validate_str(&raw, requested_kind)?;
    report.path = path.display().to_string();
    Ok(report)
}

/// Validate a YAML or JSON declarative document from an in-memory string.
pub fn validate_str(raw: &str, requested_kind: ValidateKind) -> Result<ValidationReport, CliError> {
    let doc: Value = serde_norway::from_str(raw)?;
    let kind = resolve_document_kind(&doc, requested_kind)?;
    let (schema_name, schema_raw) = kind.embedded_schema();

    let mut errors = validate_against_schema(&doc, schema_name, schema_raw)?;
    match kind {
        DocumentKind::ServerConfig => run_server_config_checks(&doc, &mut errors),
        DocumentKind::CatalogBundle => {
            check_unique_item_ids(&doc, "catalogs", "catalog", &mut errors)
        }
        DocumentKind::SmartViewBundle => {
            check_unique_item_ids(&doc, "views", "smart view", &mut errors)
        }
        DocumentKind::ShelfBundle => check_shelf_bundle_uniqueness(&doc, &mut errors),
    }

    if !errors.is_empty() {
        return Err(CliError::ValidationFailed {
            kind: kind.as_str().to_owned(),
            errors,
        });
    }

    let summary = build_summary(&doc, kind);
    Ok(ValidationReport {
        path: "<memory>".to_owned(),
        kind,
        schema: schema_name.to_owned(),
        valid: true,
        summary,
    })
}

/// Compile and run a Draft 2020-12 JSON Schema validator against `doc`.
pub(crate) fn validate_against_schema(
    doc: &Value,
    schema_name: &'static str,
    schema_raw: &str,
) -> Result<Vec<String>, CliError> {
    let schema_value: Value =
        serde_json::from_str(schema_raw).map_err(|err| CliError::SchemaCompile {
            schema: schema_name,
            message: err.to_string(),
        })?;

    let validator = jsonschema::draft202012::options()
        .should_validate_formats(true)
        .build(&schema_value)
        .map_err(|err| CliError::SchemaCompile {
            schema: schema_name,
            message: err.to_string(),
        })?;

    let mut errors: Vec<String> = validator
        .iter_errors(doc)
        .map(|err| {
            let loc = err.instance_path().to_string();
            let loc_display = if loc.is_empty() { "<root>" } else { &loc };
            format!("schema[{loc_display}]: {err}")
        })
        .collect();
    errors.sort();
    Ok(errors)
}

fn resolve_document_kind(doc: &Value, requested: ValidateKind) -> Result<DocumentKind, CliError> {
    match requested {
        ValidateKind::Server => Ok(DocumentKind::ServerConfig),
        ValidateKind::Catalog => Ok(DocumentKind::CatalogBundle),
        ValidateKind::SmartView => Ok(DocumentKind::SmartViewBundle),
        ValidateKind::Shelf => Ok(DocumentKind::ShelfBundle),
        ValidateKind::Auto => {
            let kind_str = doc.get("kind").and_then(Value::as_str).ok_or_else(|| {
                CliError::UnknownDocumentKind(
                    "cannot infer document kind: missing top-level string field 'kind' (pass --kind explicitly)"
                        .to_owned(),
                )
            })?;
            match kind_str {
                "ServerConfig" => Ok(DocumentKind::ServerConfig),
                "CatalogBundle" => Ok(DocumentKind::CatalogBundle),
                "SmartViewBundle" => Ok(DocumentKind::SmartViewBundle),
                "ShelfBundle" => Ok(DocumentKind::ShelfBundle),
                other => Err(CliError::UnknownDocumentKind(format!(
                    "unsupported document kind '{other}' (expected ServerConfig, CatalogBundle, SmartViewBundle, or ShelfBundle)"
                ))),
            }
        }
    }
}

fn run_server_config_checks(doc: &Value, errors: &mut Vec<String>) {
    // 1. Reject duplicate plugin IDs.
    check_unique_item_ids(doc, "plugins", "plugin", errors);

    // 2. HA topology fail-fast checks.
    let ha_mode = doc
        .pointer("/server/ha_mode")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    if let Some(infra) = doc.get("infrastructure").and_then(Value::as_object) {
        if ha_mode {
            for subsystem in HA_CHECKED_SUBSYSTEMS {
                if let Some(backend) = infra
                    .get(*subsystem)
                    .and_then(|v| v.get("backend"))
                    .and_then(Value::as_str)
                    && backend == "in_memory"
                {
                    errors.push(format!(
                        "ha-topology: server.ha_mode=true rejects 'in_memory' backend for infrastructure.{subsystem}"
                    ));
                }
            }
        }

        // 3. External infrastructure backends (valkey, redis, nats) require a non-empty endpoint.
        for subsystem in ENDPOINT_CHECKED_SUBSYSTEMS {
            if let Some(cfg) = infra.get(*subsystem).and_then(Value::as_object)
                && let Some(backend) = cfg.get("backend").and_then(Value::as_str)
                && EXTERNAL_ENDPOINT_BACKENDS.contains(&backend)
            {
                let has_endpoint = cfg
                    .get("endpoint")
                    .and_then(Value::as_str)
                    .is_some_and(|ep| !ep.trim().is_empty());
                if !has_endpoint {
                    errors.push(format!(
                        "ha-topology: infrastructure.{subsystem} backend '{backend}' requires a non-empty 'endpoint'"
                    ));
                }
            }
        }
    }
}

fn check_unique_item_ids(doc: &Value, array_field: &str, label: &str, errors: &mut Vec<String>) {
    let Some(items) = doc.get(array_field).and_then(Value::as_array) else {
        return;
    };
    let mut seen = BTreeSet::new();
    for item in items {
        if let Some(id) = item.get("id").and_then(Value::as_str)
            && !seen.insert(id)
        {
            errors.push(format!("semantic: duplicate {label} id '{id}'"));
        }
    }
}

fn check_shelf_bundle_uniqueness(doc: &Value, errors: &mut Vec<String>) {
    let Some(layouts) = doc.get("layouts").and_then(Value::as_array) else {
        return;
    };
    let mut seen_placements = BTreeSet::new();
    for layout in layouts {
        let placement = layout
            .get("placement")
            .and_then(Value::as_str)
            .unwrap_or("<unknown>");
        if !seen_placements.insert(placement) {
            errors.push(format!(
                "semantic: duplicate shelf layout placement '{placement}'"
            ));
        }
        if let Some(shelves) = layout.get("shelves").and_then(Value::as_array) {
            let mut seen_shelves = BTreeSet::new();
            for shelf in shelves {
                if let Some(id) = shelf.get("id").and_then(Value::as_str)
                    && !seen_shelves.insert(id)
                {
                    errors.push(format!(
                        "semantic: duplicate shelf id '{id}' in placement '{placement}'"
                    ));
                }
            }
        }
    }
}

fn build_summary(doc: &Value, kind: DocumentKind) -> String {
    match kind {
        DocumentKind::ServerConfig => {
            let ha_mode = doc
                .pointer("/server/ha_mode")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let plugins = doc
                .get("plugins")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            format!("valid ServerConfig (ha_mode={ha_mode}, plugins={plugins})")
        }
        DocumentKind::CatalogBundle => {
            let count = doc
                .get("catalogs")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            format!("valid CatalogBundle (catalogs={count})")
        }
        DocumentKind::SmartViewBundle => {
            let count = doc
                .get("views")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            format!("valid SmartViewBundle (views={count})")
        }
        DocumentKind::ShelfBundle => {
            let layouts = doc
                .get("layouts")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            format!("valid ShelfBundle (layouts={layouts})")
        }
    }
}

/// Render a human-readable validation report.
pub fn format_validation_human(report: &ValidationReport) -> String {
    format!(
        "OK  {}  kind={}  schema={}  {}",
        report.path,
        report.kind.as_str(),
        report.schema,
        report.summary
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_or_missing_kind_in_auto_mode() {
        let missing = "apiVersion: suyori.io/v1\n";
        assert!(matches!(
            validate_str(missing, ValidateKind::Auto),
            Err(CliError::UnknownDocumentKind(_))
        ));

        let unknown = "apiVersion: suyori.io/v1\nkind: MysteryKind\n";
        assert!(matches!(
            validate_str(unknown, ValidateKind::Auto),
            Err(CliError::UnknownDocumentKind(_))
        ));
    }

    #[test]
    fn rejects_duplicate_smart_view_and_shelf_ids() {
        let dup_views = r#"
apiVersion: suyori.io/v1
kind: SmartViewBundle
views:
  - id: dup_view
    title: "First"
    domain: anime
    uses: [home]
  - id: dup_view
    title: "Second"
    domain: anime
    uses: [discovery]
"#;
        let err = validate_str(dup_views, ValidateKind::SmartView)
            .expect_err("duplicate smart view id rejected");
        assert!(
            err.to_string()
                .contains("duplicate smart view id 'dup_view'")
        );

        let dup_shelves = r#"
apiVersion: suyori.io/v1
kind: ShelfBundle
policy:
  allow_profile_overrides: false
layouts:
  - placement: home
    shelves:
      - id: same_shelf
        title: "One"
        source:
          smart_view_ref: view_a
      - id: same_shelf
        title: "Two"
        source:
          catalog_ref: cat_a
"#;
        let err = validate_str(dup_shelves, ValidateKind::Shelf)
            .expect_err("duplicate shelf id rejected");
        assert!(err.to_string().contains("duplicate shelf id 'same_shelf'"));
    }
}
