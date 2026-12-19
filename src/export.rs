//! Verification of portable Suyori `.tar.zst` NDJSON export archives.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::CliError;
use crate::validate::{EXPORT_MANIFEST_SCHEMA_JSON, validate_against_schema};

#[derive(Debug, Deserialize)]
struct ExportManifest {
    archive_id: String,
    exported_at: String,
    server_version: String,
    scope: String,
    includes_secrets: bool,
    streams: Vec<ManifestStream>,
}

#[derive(Debug, Deserialize)]
struct ManifestStream {
    path: String,
    record_type: String,
    record_count: u64,
    sha256: String,
}

#[derive(Debug)]
struct ScannedStream {
    sha256: String,
    record_count: u64,
    parse_error: Option<String>,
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

/// Decompress and verify a Suyori `.tar.zst` export archive.
///
/// Enforces:
/// 1. Archive path safety (no absolute paths, `..` traversal, symlinks, or duplicate entries).
/// 2. Presence of `manifest.json` valid against `export-manifest.schema.json` with
///    `includes_secrets: false`.
/// 3. Exact SHA-256 digest, valid UTF-8 JSON-per-line syntax, and exact record count for every
///    declared NDJSON stream, with no unexpected undeclared regular files.
pub fn verify_export_archive(path: &Path) -> Result<ExportVerificationReport, CliError> {
    let file = File::open(path).map_err(|source| CliError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let decoder = zstd::stream::read::Decoder::new(file).map_err(|source| CliError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut archive = tar::Archive::new(decoder);

    let mut errors = Vec::new();
    let mut manifest_bytes: Option<Vec<u8>> = None;
    let mut seen_entries = BTreeSet::new();
    let mut scanned_streams: BTreeMap<String, ScannedStream> = BTreeMap::new();

    let entries = archive.entries().map_err(|source| CliError::Io {
        path: path.to_path_buf(),
        source,
    })?;

    for entry_result in entries {
        let mut entry = entry_result.map_err(|source| CliError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let entry_path = entry
            .path()
            .map_err(|source| CliError::Io {
                path: path.to_path_buf(),
                source,
            })?
            .into_owned();

        let normalized = match normalize_archive_path(&entry_path) {
            Ok(p) => p,
            Err(msg) => {
                errors.push(msg);
                continue;
            }
        };

        let entry_type = entry.header().entry_type();
        if entry_type.is_dir() {
            continue;
        }
        if !entry_type.is_file() {
            errors.push(format!(
                "unsupported non-regular archive entry '{normalized}' ({entry_type:?})"
            ));
            continue;
        }
        if !seen_entries.insert(normalized.clone()) {
            errors.push(format!("duplicate archive entry '{normalized}'"));
            continue;
        }

        if normalized == "manifest.json" {
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).map_err(|source| CliError::Io {
                path: path.to_path_buf(),
                source,
            })?;
            manifest_bytes = Some(buf);
        } else {
            let scanned =
                scan_ndjson_entry(&normalized, &mut entry).map_err(|source| CliError::Io {
                    path: path.to_path_buf(),
                    source,
                })?;
            scanned_streams.insert(normalized, scanned);
        }
    }

    let Some(raw_manifest) = manifest_bytes else {
        errors.push("missing required 'manifest.json' in archive".to_owned());
        return Err(CliError::ExportVerificationFailed {
            path: path.to_path_buf(),
            errors,
        });
    };

    let manifest_value: Value = match serde_json::from_slice(&raw_manifest) {
        Ok(v) => v,
        Err(err) => {
            errors.push(format!("manifest.json is not valid JSON: {err}"));
            return Err(CliError::ExportVerificationFailed {
                path: path.to_path_buf(),
                errors,
            });
        }
    };

    let schema_errors = validate_against_schema(
        &manifest_value,
        "export-manifest.schema.json",
        EXPORT_MANIFEST_SCHEMA_JSON,
    )?;
    errors.extend(schema_errors);

    let manifest: ExportManifest = match serde_json::from_value(manifest_value) {
        Ok(m) => m,
        Err(err) => {
            errors.push(format!("manifest.json structure mismatch: {err}"));
            return Err(CliError::ExportVerificationFailed {
                path: path.to_path_buf(),
                errors,
            });
        }
    };

    if manifest.includes_secrets {
        errors.push(
            "manifest declares includes_secrets=true; portable exports must exclude secrets"
                .to_owned(),
        );
    }

    let mut declared_paths = BTreeSet::new();
    let mut verified_streams = Vec::with_capacity(manifest.streams.len());

    for stream in &manifest.streams {
        if !declared_paths.insert(stream.path.clone()) {
            errors.push(format!(
                "manifest declares duplicate stream path '{}'",
                stream.path
            ));
            continue;
        }

        let Some(scanned) = scanned_streams.get(&stream.path) else {
            errors.push(format!(
                "manifest stream '{}' is missing from archive",
                stream.path
            ));
            continue;
        };

        if let Some(parse_err) = &scanned.parse_error {
            errors.push(parse_err.clone());
        }
        if scanned.sha256 != stream.sha256 {
            errors.push(format!(
                "SHA-256 mismatch for '{}': manifest={} actual={}",
                stream.path, stream.sha256, scanned.sha256
            ));
        }
        if scanned.record_count != stream.record_count {
            errors.push(format!(
                "record_count mismatch for '{}': manifest={} actual={}",
                stream.path, stream.record_count, scanned.record_count
            ));
        }

        verified_streams.push(VerifiedStream {
            path: stream.path.clone(),
            record_type: stream.record_type.clone(),
            record_count: scanned.record_count,
            sha256: scanned.sha256.clone(),
        });
    }

    for extra_path in scanned_streams.keys() {
        if !declared_paths.contains(extra_path) {
            errors.push(format!(
                "undeclared file present in archive: '{extra_path}'"
            ));
        }
    }

    if !errors.is_empty() {
        return Err(CliError::ExportVerificationFailed {
            path: path.to_path_buf(),
            errors,
        });
    }

    Ok(ExportVerificationReport {
        path: path.display().to_string(),
        archive_id: manifest.archive_id,
        exported_at: manifest.exported_at,
        server_version: manifest.server_version,
        scope: manifest.scope,
        includes_secrets: manifest.includes_secrets,
        streams: verified_streams,
    })
}

fn normalize_archive_path(path: &Path) -> Result<String, String> {
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                let s = seg
                    .to_str()
                    .ok_or_else(|| format!("non-UTF-8 archive path '{}'", path.display()))?;
                parts.push(s);
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "unsafe archive path '{}' (absolute paths and '..' are rejected)",
                    path.display()
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err("empty archive entry path".to_owned());
    }
    Ok(parts.join("/"))
}

struct HashingReader<R> {
    inner: R,
    hasher: Sha256,
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.hasher.update(&buf[..n]);
        }
        Ok(n)
    }
}

fn scan_ndjson_entry<R: Read>(stream_path: &str, reader: R) -> std::io::Result<ScannedStream> {
    let hashing = HashingReader {
        inner: reader,
        hasher: Sha256::new(),
    };
    let mut buf_reader = BufReader::new(hashing);
    let mut line_buf = Vec::new();
    let mut record_count: u64 = 0;
    let mut line_number: u64 = 0;
    let mut parse_error: Option<String> = None;

    loop {
        line_buf.clear();
        let bytes_read = buf_reader.read_until(b'\n', &mut line_buf)?;
        if bytes_read == 0 {
            break;
        }
        line_number += 1;

        // Strip trailing \n and optional \r.
        if line_buf.ends_with(b"\n") {
            line_buf.pop();
            if line_buf.ends_with(b"\r") {
                line_buf.pop();
            }
        }

        if line_buf.is_empty() {
            if parse_error.is_none() {
                parse_error = Some(format!(
                    "stream '{stream_path}' contains blank line at line {line_number}"
                ));
            }
            continue;
        }

        match std::str::from_utf8(&line_buf) {
            Ok(line_str) => match serde_json::from_str::<Value>(line_str) {
                Ok(_) => {
                    record_count += 1;
                }
                Err(err) => {
                    if parse_error.is_none() {
                        parse_error = Some(format!(
                            "stream '{stream_path}' invalid JSON on line {line_number}: {err}"
                        ));
                    }
                }
            },
            Err(err) => {
                if parse_error.is_none() {
                    parse_error = Some(format!(
                        "stream '{stream_path}' invalid UTF-8 on line {line_number}: {err}"
                    ));
                }
            }
        }
    }

    let digest = buf_reader.into_inner().hasher.finalize();
    let sha256 = encode_hex_lower(&digest);

    Ok(ScannedStream {
        sha256,
        record_count,
        parse_error,
    })
}

fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_relative_archive_paths_and_rejects_traversal() {
        assert_eq!(
            normalize_archive_path(Path::new("./manifest.json")).expect("relative ok"),
            "manifest.json"
        );
        assert_eq!(
            normalize_archive_path(Path::new("./data/profiles.ndjson")).expect("nested ok"),
            "data/profiles.ndjson"
        );
        assert!(normalize_archive_path(Path::new("../escape.ndjson")).is_err());
        assert!(normalize_archive_path(Path::new("/etc/passwd")).is_err());
        assert!(normalize_archive_path(Path::new("data/../secret.ndjson")).is_err());
    }

    #[test]
    fn scans_empty_and_multiline_ndjson_streams_accurately() {
        let empty = scan_ndjson_entry("data/empty.ndjson", &b""[..]).expect("scan empty");
        assert_eq!(empty.record_count, 0);
        assert_eq!(
            empty.sha256,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert!(empty.parse_error.is_none());

        let with_blank = scan_ndjson_entry("data/blank.ndjson", &b"{\"a\":1}\n\n{\"a\":2}\n"[..])
            .expect("scan blank");
        assert!(with_blank.parse_error.is_some());
    }
}
