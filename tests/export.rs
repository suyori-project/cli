use serde_json::json;
use sha2::{Digest as _, Sha256};
use std::fs::File;
use std::io::Write as _;
use std::path::Path;
use suyori_cli::export::verify_export_archive;
use tempfile::TempDir;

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

#[test]
fn verifies_user_archive_with_playback_progress() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("user.tar.zst");
    let progress = b"{\"profile_id\":\"profile-1\",\"position_seconds\":45.25}\n";
    let manifest = serde_json::to_vec(&json!({
        "apiVersion":"suyori.io/v1", "kind":"ExportArchiveManifest",
        "archive_id":"019b2e80-7f00-7000-8000-000000000001",
        "exported_at":"2026-12-17T21:00:00Z","server_version":"0.1.0",
        "scope":"user","includes_secrets":false,
        "streams":[{"path":"data/playback_progress.ndjson","record_type":"playback_progress",
        "record_count":1,"sha256":sha256_hex(progress)}]
    }))
    .unwrap();
    build_tar_zst(
        &path,
        &[
            ("manifest.json", &manifest),
            ("data/playback_progress.ndjson", progress),
        ],
    );
    let report = verify_export_archive(&path).unwrap();
    assert_eq!(report.scope, "user");
    assert_eq!(report.streams[0].record_count, 1);
}
