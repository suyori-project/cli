//! Verification of portable Suyori `.tar.zst` NDJSON export archives.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use std::{collections::BTreeSet, path::Path};

use crate::{
    CliError, files,
    validate::{EXPORT_MANIFEST_SCHEMA_JSON, validate_against_schema},
};

mod archive;
pub(crate) use archive::MAX_ARCHIVE;
const STREAMS: [&str; 7] = [
    "profiles",
    "canonical_media_refs",
    "library_entries",
    "watched_episodes",
    "playback_progress",
    "custom_lists",
    "playback_preferences",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportManifest {
    #[serde(rename = "apiVersion")]
    _api_version: String,
    #[serde(rename = "kind")]
    _kind: String,
    archive_id: String,
    exported_at: String,
    server_version: String,
    scope: String,
    includes_secrets: bool,
    streams: Vec<ManifestStream>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestStream {
    path: String,
    record_type: String,
    record_count: u64,
    sha256: String,
}

/// Verified metadata for a single NDJSON stream inside a portable export archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerifiedStream {
    /// Archive-relative NDJSON path (e.g. `data/library_entries.ndjson`).
    pub path: String,
    /// Canonical record type declared by the manifest.
    pub record_type: String,
    /// Verified NDJSON record count.
    pub record_count: u64,
    /// Verified lowercase hex SHA-256 digest of the stream bytes.
    pub sha256: String,
}

/// Verification summary returned by [`verify_export_archive`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExportVerificationReport {
    /// Verified archive file path.
    pub path: String,
    /// Manifest archive identifier.
    pub archive_id: String,
    /// RFC 3339 export timestamp from the manifest.
    pub exported_at: String,
    /// Server version recorded in the manifest.
    pub server_version: String,
    /// Export scope (`profile`, `user` or `instance`).
    pub scope: String,
    /// Always `false` for valid portable export archives.
    pub includes_secrets: bool,
    /// Verified streams in manifest declaration order.
    pub streams: Vec<VerifiedStream>,
}

/// Verify a local archive. Older snapshots containing only a subset of the
/// v1 record types can be inspected offline, but cannot be uploaded.
pub fn verify_export_archive(path: &Path) -> Result<ExportVerificationReport, CliError> {
    let bytes = read_archive(path)?;
    verify(path, &bytes, Check::Offline)
}

pub(crate) fn read_archive(path: &Path) -> Result<Vec<u8>, CliError> {
    files::read(
        path,
        MAX_ARCHIVE,
        false,
        "archive must be a readable regular file of at most 34 MiB",
    )
}

#[derive(Clone, Copy)]
pub(crate) enum Check<'a> {
    Offline,
    Export(Option<&'a str>),
    Import(Option<&'a str>),
}

pub(crate) fn verify(
    path: &Path,
    bytes: &[u8],
    check: Check<'_>,
) -> Result<ExportVerificationReport, CliError> {
    let invalid = |message: &str| CliError::ExportVerificationFailed {
        path: path.to_owned(),
        errors: vec![message.to_owned()],
    };
    let plain = archive::decompress(bytes).map_err(invalid)?;
    let mut members = archive::members(&plain).map_err(invalid)?;
    let raw = members
        .remove("manifest.json")
        .ok_or_else(|| invalid("missing manifest.json"))?;
    // Deserialize from the original bytes so duplicate required fields are detected.
    let manifest: ExportManifest =
        serde_json::from_slice(raw).map_err(|_| invalid("invalid manifest.json"))?;
    if manifest.includes_secrets {
        return Err(invalid("includes_secrets must be false"));
    }
    let doc: Value = serde_json::from_slice(raw).map_err(|_| invalid("invalid manifest.json"))?;
    let errors = validate_against_schema(
        &doc,
        "export-manifest.schema.json",
        EXPORT_MANIFEST_SCHEMA_JSON,
    )?;
    if !errors.is_empty()
        || !safe_label(&manifest.archive_id)
        || manifest.archive_id.contains('+')
        || !safe_label(&manifest.server_version)
    {
        return Err(invalid("manifest does not match the v1 export schema"));
    }
    if !matches!(check, Check::Offline)
        && (manifest.streams.len() != STREAMS.len() || manifest.scope == "instance")
    {
        return Err(invalid(
            "transfers require all seven streams in a user or profile archive",
        ));
    }
    let expected_profile = match check {
        Check::Export(Some(_)) | Check::Import(Some(_)) => Some(true),
        Check::Export(None) => Some(false),
        _ => None,
    };
    if expected_profile.is_some_and(|profile| profile != (manifest.scope == "profile")) {
        return Err(invalid(
            "archive scope does not match the requested operation",
        ));
    }

    let mut streams = Vec::new();
    let mut budget = 150_000usize;
    let mut profiles = BTreeSet::new();
    let mut references = BTreeSet::new();
    for stream in manifest.streams {
        if stream.path != format!("data/{}.ndjson", stream.record_type) {
            return Err(invalid("record type does not match stream path"));
        }
        let raw = members
            .remove(&stream.path)
            .ok_or_else(|| invalid("missing or duplicate stream"))?;
        let sha256 = format!("{:x}", Sha256::digest(raw));
        if sha256 != stream.sha256 {
            return Err(invalid("SHA-256 mismatch"));
        }
        let mut count = 0;
        for line in raw.split_inclusive(|b| *b == b'\n') {
            budget = budget
                .checked_sub(1)
                .ok_or_else(|| invalid("more than 150,000 records"))?;
            if !line.ends_with(b"\n") || line.len() > 256 * 1024 + 1 {
                return Err(invalid("unterminated or oversized NDJSON line"));
            }
            count += 1;
            let row: Value = serde_json::from_slice(line)
                .map_err(|_| invalid(&format!("invalid JSON on line {count}")))?;
            if !row.is_object() {
                return Err(invalid("expected one JSON object per record"));
            }
            if !matches!(check, Check::Offline) && stream.record_type != "canonical_media_refs" {
                let id = row
                    .get("profile_id")
                    .and_then(Value::as_str)
                    .and_then(|s| uuid::Uuid::parse_str(s).ok())
                    .filter(|id| !id.is_nil())
                    .ok_or_else(|| invalid("missing or invalid profile reference"))?;
                if stream.record_type == "profiles" {
                    if !profiles.insert(id) {
                        return Err(invalid("duplicate profile"));
                    }
                } else {
                    references.insert(id);
                }
            }
        }
        if stream.record_count != count {
            return Err(invalid("record_count mismatch"));
        }
        streams.push(VerifiedStream {
            path: stream.path,
            record_type: stream.record_type,
            record_count: count,
            sha256,
        });
    }
    if !members.is_empty() {
        return Err(invalid("undeclared file present in archive"));
    }
    if !matches!(check, Check::Offline) {
        if !references.is_subset(&profiles) || (manifest.scope == "profile" && profiles.len() != 1)
        {
            return Err(invalid("profile references do not match archive scope"));
        }
        if let Check::Export(Some(id)) = check
            && !profiles.iter().any(|p| p.to_string() == id)
        {
            return Err(invalid("server returned the wrong profile"));
        }
    }
    Ok(ExportVerificationReport {
        path: path.display().to_string(),
        archive_id: manifest.archive_id,
        exported_at: manifest.exported_at,
        server_version: manifest.server_version,
        scope: manifest.scope,
        includes_secrets: false,
        streams,
    })
}

fn safe_label(label: &str) -> bool {
    label.len() <= 128
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
}

/// Render a human-readable export verification summary.
pub fn format_export_verification_human(report: &ExportVerificationReport) -> String {
    let mut lines = vec![
        format!("Export Archive Verified: {}", report.path),
        format!("  Archive ID:       {}", report.archive_id),
        format!("  Exported At:      {}", report.exported_at),
        format!("  Server Version:   {}", report.server_version),
        format!("  Scope:            {}", report.scope),
        format!("  Includes Secrets: {}", report.includes_secrets),
        String::new(),
        format!(
            "  {:<36} {:<22} {:>10}  {}",
            "PATH", "RECORD TYPE", "RECORDS", "SHA-256"
        ),
        format!("  {}", "-".repeat(100)),
    ];

    for stream in &report.streams {
        lines.push(format!(
            "  {:<36} {:<22} {:>10}  {}",
            stream.path, stream.record_type, stream.record_count, stream.sha256
        ));
    }

    lines.join("\n")
}
