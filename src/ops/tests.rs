use super::*;
use crate::transport::endpoint as parse_ops_uri;
use std::path::PathBuf;

#[test]
fn parses_valid_ops_uris_and_rejects_missing_scheme() {
    let uri = parse_ops_uri("http://127.0.0.1:9090/").expect("valid uri");
    assert_eq!(uri.to_string(), "http://127.0.0.1:9090/");

    let https_uri = parse_ops_uri("https://ops.example.invalid:9090/").expect("valid https");
    assert_eq!(https_uri.scheme_str(), Some("https"));

    assert!(parse_ops_uri("127.0.0.1:9090").is_err());
    assert!(parse_ops_uri("").is_err());
}

#[test]
fn ops_client_connect_supports_https_and_validates_bearer_tokens() {
    OpsClient::connect(
        "https://ops.example.invalid:9090",
        Some("test-token-value".to_owned()),
    )
    .expect("https client with bearer token should initialize");

    let bad_scheme = OpsClient::connect("ftp://ops.example.invalid:9090", None);
    assert!(matches!(bad_scheme, Err(CliError::HttpClient(_))));

    let empty_token = OpsClient::connect("http://127.0.0.1:9090", Some("   \n".to_owned()));
    assert!(matches!(empty_token, Err(CliError::InvalidBearerToken(_))));

    let secret_sentinel = "super-secret-value\ninjected";
    let bad_header_err =
        match OpsClient::connect("http://127.0.0.1:9090", Some(secret_sentinel.to_owned())) {
            Ok(_) => panic!("control chars in bearer token must fail"),
            Err(err) => err,
        };
    assert!(matches!(bad_header_err, CliError::InvalidBearerToken(_)));
    assert!(!bad_header_err.to_string().contains("super-secret-value"));
}

#[test]
fn read_bearer_token_file_supports_plain_and_file_uri_and_rejects_empty() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let tok_path = dir.path().join("ops.token");
    std::fs::write(&tok_path, "  my-ops-bearer-token \n").expect("write token");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tok_path, std::fs::Permissions::from_mode(0o600))
            .expect("private file");
    }
    assert_eq!(
        read_bearer_token_file(&tok_path).expect("plain path"),
        "my-ops-bearer-token"
    );
    let file_uri_path = PathBuf::from(format!("file://{}", tok_path.display()));
    assert_eq!(
        read_bearer_token_file(&file_uri_path).expect("file uri path"),
        "my-ops-bearer-token"
    );

    let empty_path = dir.path().join("empty.token");
    std::fs::write(&empty_path, "  \n").expect("write empty");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&empty_path, std::fs::Permissions::from_mode(0o600))
            .expect("private file");
    }
    assert!(matches!(
        read_bearer_token_file(&empty_path),
        Err(CliError::InvalidBearerToken(_))
    ));
}

#[test]
fn formats_protobuf_timestamp_to_rfc3339() {
    let ts = Timestamp {
        seconds: 1_800_000_000,
        nanos: 0,
        ..Default::default()
    };
    assert_eq!(
        format_timestamp(&ts).as_deref(),
        Some("2027-01-15T08:00:00Z")
    );

    let bad = Timestamp {
        seconds: 0,
        nanos: -1,
        ..Default::default()
    };
    assert!(format_timestamp(&bad).is_none());
}
