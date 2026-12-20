//! Negative cases exercise the same verifier used by all transfer commands.
use clap::Parser as _;
use serde_json::json;
use sha2::{Digest as _, Sha256};
use std::fs;
use std::io::Cursor;
use suyori_cli::{
    Cli, CliError, Commands, MergePolicy, export::verify_export_archive,
    ops::read_bearer_token_file, run,
};

const DATA: &[u8] = b"{\"name\":\"Sample\"}\n";

fn member(builder: &mut tar::Builder<Vec<u8>>, name: &str, data: &[u8]) {
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o600);
    header.set_cksum();
    builder.append_data(&mut header, name, data).unwrap();
}

fn archive(data: &[u8], scope: &str, extra: &str) -> Vec<u8> {
    let manifest = json!({
        "apiVersion":"suyori.io/v1", "kind":"ExportArchiveManifest", "archive_id":"test-archive",
        "exported_at":"2026-01-01T00:00:00Z","server_version":"0.1.0",
        "scope":scope,"includes_secrets":false,
        "streams":[{"path":"data/profiles.ndjson","record_type":"profiles","record_count":1,
        "sha256":format!("{:x}",Sha256::digest(data))}]
    });
    let mut builder = tar::Builder::new(Vec::new());
    member(
        &mut builder,
        "manifest.json",
        &serde_json::to_vec(&manifest).unwrap(),
    );
    member(&mut builder, "data/profiles.ndjson", data);
    match extra {
        "duplicate" => member(&mut builder, "data/profiles.ndjson", data),
        "unknown" => member(&mut builder, "data/unknown.ndjson", data),
        "symlink" => {
            let mut link = tar::Header::new_gnu();
            link.set_entry_type(tar::EntryType::Symlink);
            link.set_size(0);
            link.set_mode(0o600);
            builder
                .append_link(&mut link, "external", "/outside")
                .unwrap();
        }
        _ => {}
    }
    let mut bytes = builder.into_inner().unwrap();
    if extra == "trailing" {
        bytes.extend_from_slice(&[1u8; 512]);
    }
    if extra == "no-terminator" {
        bytes.truncate(bytes.len() - 1024);
    }
    zstd::encode_all(Cursor::new(bytes), 1).unwrap()
}

#[test]
fn rejects_truncated_extra_frames_links_and_bad_records() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test.tar.zst");
    for extra in [
        "duplicate",
        "unknown",
        "symlink",
        "trailing",
        "no-terminator",
    ] {
        fs::write(&file, archive(DATA, "user", extra)).unwrap();
        assert!(verify_export_archive(&file).is_err(), "{extra}");
    }
    let valid = archive(DATA, "user", "");
    fs::write(&file, &valid).unwrap();
    assert!(verify_export_archive(&file).is_ok());
    for invalid in [
        [&valid[..], &valid[..]].concat(),
        valid[..valid.len() - 1].to_vec(),
        archive(b"[]\n", "user", ""),
        archive(b"{}", "user", ""),
        archive(b"\n", "user", ""),
        archive(&vec![b'x'; 256 * 1024 + 5], "user", ""),
    ] {
        fs::write(&file, invalid).unwrap();
        assert!(verify_export_archive(&file).is_err());
    }
    fs::File::create(&file)
        .unwrap()
        .set_len(34 * 1024 * 1024 + 1)
        .unwrap();
    assert!(verify_export_archive(&file).is_err());
}

#[tokio::test]
async fn verifies_before_opening_a_session_and_never_echoes_untrusted_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("input");
    for scope in ["user", "instance", "untrusted-marker"] {
        fs::write(&file, archive(DATA, scope, "")).unwrap();
        let cli = Cli::try_parse_from([
            "suyori",
            "import",
            "--input",
            file.to_str().unwrap(),
            "--api-url",
            "https://example.invalid",
            "--bearer-token-file",
            "file:///missing",
        ])
        .unwrap();
        let error = run(cli).await.unwrap_err();
        assert!(matches!(error, CliError::ExportVerificationFailed { .. }));
        assert!(!error.to_string().contains("untrusted-marker"));
    }
}

#[test]
fn requires_explicit_trigger_direction_profile_and_distinct_public_endpoint() {
    let mut trigger = vec![
        "suyori",
        "sync",
        "trigger",
        "--api-url",
        "https://example.invalid",
        "--bearer-token-file",
        "file:///missing",
    ];
    assert!(Cli::try_parse_from(&trigger).is_err());
    trigger.extend(["--profile-id", "aabb0001-eeee-4000-bbbb-111111111111"]);
    assert!(Cli::try_parse_from(&trigger).is_err());
    trigger.extend(["--direction", "pull"]);
    assert!(Cli::try_parse_from(&trigger).is_ok());
    trigger.extend(["--plugin-id", " "]);
    assert!(Cli::try_parse_from(&trigger).is_err());
    let cli = Cli::try_parse_from([
        "suyori",
        "import",
        "--input",
        "library.tar.zst",
        "--api-url",
        "https://example.invalid",
        "--bearer-token-file",
        "file:///missing",
        "--dry-run",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::Import {
            dry_run: true,
            merge_policy: MergePolicy::FailOnConflict,
            ..
        }
    ));
    for limit in ["0", "101"] {
        assert!(
            Cli::try_parse_from([
                "suyori",
                "traces",
                "--ops-url",
                "https://example.invalid",
                "--limit",
                limit
            ])
            .is_err()
        );
    }
}

#[cfg(unix)]
#[test]
fn rejects_shared_files_symlinks_and_non_local_secret_references() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture");
    let link = dir.path().join("link");
    fs::write(&path, "fixture").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(read_bearer_token_file(&path).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&path, &link).unwrap();
    assert!(read_bearer_token_file(&link).is_err());
    assert!(read_bearer_token_file(dir.path()).is_err());
    assert!(read_bearer_token_file(std::path::Path::new("file://remote/share")).is_err());
    fs::write(&path, vec![b'x'; 8193]).unwrap();
    assert!(read_bearer_token_file(&path).is_err());
}
