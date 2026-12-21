//! Error types for `suyori-cli`.

use std::path::PathBuf;

use thiserror::Error;

/// Unified error type returned by `suyori-cli` commands.
#[derive(Debug, Error)]
pub enum CliError {
    /// Filesystem or stream I/O failure.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// File path associated with the I/O failure.
        path: PathBuf,
        /// Underlying OS I/O error.
        #[source]
        source: std::io::Error,
    },

    /// YAML/JSON parsing failed. Only the numeric position is retained.
    #[error("YAML parse error{0}")]
    Yaml(String),

    /// JSON parsing or formatting error.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// Embedded schema failed to compile (indicates corrupted build asset).
    #[error("failed to compile embedded JSON schema '{schema}': {message}")]
    SchemaCompile {
        /// Embedded schema filename.
        schema: &'static str,
        /// Compiler error detail.
        message: String,
    },

    /// Could not infer document kind from input document.
    #[error("{0}")]
    UnknownDocumentKind(String),

    /// Declarative YAML/JSON document failed schema or HA/topology validation.
    #[error("{kind} validation failed with {count} error(s):\n{details}", count = errors.len(), details = errors.iter().map(|e| format!("  - {e}")).collect::<Vec<_>>().join("\n"))]
    ValidationFailed {
        /// Canonical document kind name.
        kind: String,
        /// Ordered list of schema and semantic validation errors.
        errors: Vec<String>,
    },

    /// Portable export archive failed manifest, checksum, or NDJSON verification.
    #[error("export verification failed for {path} ({count} error(s)):\n{details}", path = path.display(), count = errors.len(), details = errors.iter().map(|e| format!("  - {e}")).collect::<Vec<_>>().join("\n"))]
    ExportVerificationFailed {
        /// Archive file path.
        path: PathBuf,
        /// Detailed integrity errors found in the archive.
        errors: Vec<String>,
    },

    /// OpsService endpoint URI is invalid or missing scheme/host.
    #[error("invalid endpoint URL: {0}")]
    InvalidUri(String),

    /// Failed configuring the HTTP/HTTPS ConnectRPC transport client.
    #[error("failed initializing HTTP/TLS client: {0}")]
    HttpClient(String),

    /// Bearer token file was empty or contained invalid HTTP header characters.
    #[error("invalid bearer token: {0}")]
    InvalidBearerToken(String),

    /// A local file is unsafe, unreadable or too large.
    #[error("{0}")]
    File(&'static str),

    /// A transfer violated the v1 protocol or the archive does not match the request.
    #[error("transfer failed: {0}")]
    Transfer(&'static str),

    /// An error reported by a ConnectRPC endpoint. Do not echo the remote message.
    #[error("RPC '{method}' failed: {message}")]
    Rpc {
        /// RPC method name.
        method: &'static str,
        /// Public ConnectRPC status code.
        message: String,
    },
}

impl From<serde_norway::Error> for CliError {
    fn from(err: serde_norway::Error) -> Self {
        // A parser message or source chain can include keys and values from the document.
        let position = err
            .location()
            .map(|loc| format!(" at line {}, column {}", loc.line(), loc.column()));
        Self::Yaml(position.unwrap_or_default())
    }
}
