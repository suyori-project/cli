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

    /// YAML/JSON parsing error.
    #[error("YAML parse error: {0}")]
    Yaml(#[from] serde_norway::Error),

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
    #[error("invalid ops endpoint URL: {0}")]
    InvalidUri(String),

    /// Failed configuring the HTTP/HTTPS ConnectRPC transport client.
    #[error("failed initializing ops HTTP/TLS client: {0}")]
    HttpClient(String),

    /// Bearer token file was empty or contained invalid HTTP header characters.
    #[error("invalid ops bearer token: {0}")]
    InvalidBearerToken(String),

    /// ConnectRPC call against `OpsService` failed.
    #[error("OpsService RPC '{method}' failed: {message}")]
    Rpc {
        /// RPC method name.
        method: &'static str,
        /// Error detail returned by ConnectRPC.
        message: String,
    },
}
