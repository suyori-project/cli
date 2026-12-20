//! Shared Connect transport. Keep credentials out of request URLs and errors.
use crate::{CliError, files};
use http::{
    Uri,
    header::{AUTHORIZATION, HeaderValue},
};
use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, pem::PemObject},
};
use std::{path::Path, sync::Arc, time::Duration};
use suyori_contracts::connectrpc::{
    ConnectError, Protocol,
    client::{ClientConfig, HttpClient},
};
use suyori_plugin_sdk::build_http_client;

/// Read a protected local bearer file (path or absolute `file://` URI).
pub fn read_bearer_token_file(path: &Path) -> Result<String, CliError> {
    let bytes = files::read(
        files::local(path)?,
        8192,
        true,
        "cannot read private bearer file (maximum 8 KiB)",
    )?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| invalid_token())?
        .trim();
    check_token(text)?;
    Ok(text.to_owned())
}

fn invalid_token() -> CliError {
    CliError::InvalidBearerToken("expected one nonempty bearer value".to_owned())
}

fn check_token(token: &str) -> Result<(), CliError> {
    if token.is_empty() || token.len() > 8192 || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(invalid_token());
    }
    Ok(())
}

fn trusted_client(path: &Path) -> Result<HttpClient, CliError> {
    let pem = files::read(
        files::local(path)?,
        1024 * 1024,
        false,
        "cannot read CA file (maximum 1 MiB)",
    )?;
    let bad_ca = || CliError::File("invalid CA file, expected PEM certificates");
    let mut roots = RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(&pem) {
        roots
            .add(cert.map_err(|_| bad_ca())?)
            .map_err(|_| bad_ca())?;
    }
    if roots.is_empty() {
        return Err(bad_ca());
    }
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| bad_ca())?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(HttpClient::with_tls(Arc::new(config)))
}

pub(crate) fn endpoint(url: &str) -> Result<Uri, CliError> {
    let invalid = || {
        CliError::InvalidUri("use a server URL without credentials, query or fragment".to_owned())
    };
    let url = url.trim();
    let uri: Uri = url.parse().map_err(|_| invalid())?;
    if uri.host().is_none_or(str::is_empty)
        || uri.scheme_str().is_none()
        || url.contains(['@', '#', '?', '\\'])
        || uri.authority().is_some_and(|a| a.as_str().contains('%'))
    {
        return Err(invalid());
    }
    Ok(uri)
}

pub(crate) fn connect(
    url: &str,
    token: Option<&str>,
    ca: Option<&Path>,
) -> Result<(HttpClient, ClientConfig), CliError> {
    let uri = endpoint(url)?;
    if let Some(value) = token {
        check_token(value)?;
    }
    if (token.is_some() || ca.is_some()) && uri.scheme_str() != Some("https") {
        return Err(CliError::HttpClient(
            "credentials and CA files require HTTPS".to_owned(),
        ));
    }
    let client = match ca {
        Some(path) => trusted_client(path)?,
        None => build_http_client(&uri)
            .map_err(|_| CliError::HttpClient("expected HTTP or HTTPS".to_owned()))?,
    };
    let mut config = ClientConfig::new(uri)
        .with_protocol(Protocol::Connect)
        .with_default_timeout(Duration::from_secs(120))
        .with_default_max_message_size(4 * 1024 * 1024);
    if let Some(value) = token {
        let mut header =
            HeaderValue::from_str(&format!("Bearer {value}")).map_err(|_| invalid_token())?;
        header.set_sensitive(true);
        config = config.with_default_header(AUTHORIZATION, header);
    }
    Ok((client, config))
}

pub(crate) fn rpc(method: &'static str) -> impl FnOnce(ConnectError) -> CliError {
    move |err| CliError::Rpc {
        method,
        message: err.code.as_str().to_owned(),
    }
}
