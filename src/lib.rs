//! Suyori operator CLI library (`suyori-cli`).
//!
//! Provides offline declarative configuration validation, read-only `OpsService` inspection, and
//! portable `.tar.zst` export archive integrity verification.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

pub mod error;
pub mod export;
pub mod ops;
pub mod validate;

pub use error::CliError;
pub use validate::ValidateKind;

/// Top-level command-line interface for the `suyori` binary.
#[derive(Debug, Parser)]
#[command(
    name = "suyori",
    version,
    about = "Suyori operator CLI: validate configs, inspect read-only OpsService, and verify export archives"
)]
pub struct Cli {
    /// Subcommand to execute.
    #[command(subcommand)]
    pub command: Commands,
}

/// Shared connection arguments for read-only `OpsService` commands.
#[derive(Debug, Args)]
pub struct OpsArgs {
    /// Read-only OpsService ConnectRPC endpoint URL (`http://` or `https://`).
    #[arg(long, env = "SUYORI_OPS_URL")]
    pub ops_url: String,

    /// Optional path to a file containing a Bearer token for authenticated `OpsService` endpoints.
    #[arg(long, env = "SUYORI_OPS_BEARER_TOKEN_FILE")]
    pub bearer_token_file: Option<PathBuf>,

    /// Emit machine-readable JSON output instead of human-readable tables.
    #[arg(long)]
    pub json: bool,
}

/// Supported `suyori` subcommands.
#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Validate a declarative YAML/JSON file against embedded Draft 2020-12 JSON Schemas and HA rules.
    Validate {
        /// Path to the declarative YAML or JSON file.
        path: PathBuf,

        /// Expected document kind (`auto` infers from top-level `kind` field).
        #[arg(long, value_enum, default_value_t = ValidateKind::Auto)]
        kind: ValidateKind,

        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },

    /// Query read-only `OpsService.GetSystemOverview` and `GetInfrastructureStatus`.
    Status {
        /// Ops endpoint and output formatting options.
        #[command(flatten)]
        ops: OpsArgs,
    },

    /// Query read-only `OpsService.ListPluginStatuses`.
    Plugins {
        /// Ops endpoint and output formatting options.
        #[command(flatten)]
        ops: OpsArgs,
    },

    /// Query read-only `OpsService.ListAllSyncConflicts`.
    Conflicts {
        /// Ops endpoint and output formatting options.
        #[command(flatten)]
        ops: OpsArgs,

        /// Optional maximum page size to request.
        #[arg(long)]
        page_size: Option<u32>,

        /// Optional pagination continuation token.
        #[arg(long)]
        page_token: Option<String>,
    },

    /// Print the secret-redacted active configuration from `OpsService.GetEffectiveConfig`.
    Config {
        /// Ops endpoint and output formatting options.
        #[command(flatten)]
        ops: OpsArgs,
    },

    /// Decompress and verify a portable `.tar.zst` export archive (manifest, SHA-256, and NDJSON record counts).
    #[command(name = "verify-export")]
    VerifyExport {
        /// Path to the `.tar.zst` export archive.
        archive: PathBuf,

        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
}

/// Execute a parsed [`Cli`] command and return the formatted stdout text.
pub async fn run(cli: Cli) -> Result<String, CliError> {
    match cli.command {
        Commands::Validate { path, kind, json } => {
            let report = validate::validate_file(&path, kind)?;
            if json {
                Ok(serde_json::to_string_pretty(&report)?)
            } else {
                Ok(validate::format_validation_human(&report))
            }
        }
        Commands::Status { ops } => {
            let client = connect_ops(&ops)?;
            let status = client.get_status().await?;
            if ops.json {
                Ok(serde_json::to_string_pretty(&status)?)
            } else {
                Ok(ops::format_status_human(&status))
            }
        }
        Commands::Plugins { ops } => {
            let client = connect_ops(&ops)?;
            let plugins = client.list_plugins().await?;
            if ops.json {
                Ok(serde_json::to_string_pretty(&plugins)?)
            } else {
                Ok(ops::format_plugins_human(&plugins))
            }
        }
        Commands::Conflicts {
            ops,
            page_size,
            page_token,
        } => {
            let client = connect_ops(&ops)?;
            let conflicts = client.list_conflicts(page_size, page_token).await?;
            if ops.json {
                Ok(serde_json::to_string_pretty(&conflicts)?)
            } else {
                Ok(ops::format_conflicts_human(&conflicts))
            }
        }
        Commands::Config { ops } => {
            let client = connect_ops(&ops)?;
            let config = client.get_effective_config().await?;
            if ops.json {
                Ok(serde_json::to_string_pretty(&config)?)
            } else {
                Ok(ops::format_effective_config_human(&config))
            }
        }
        Commands::VerifyExport { archive, json } => {
            let report = export::verify_export_archive(&archive)?;
            if json {
                Ok(serde_json::to_string_pretty(&report)?)
            } else {
                Ok(export::format_export_verification_human(&report))
            }
        }
    }
}

fn connect_ops(
    ops: &OpsArgs,
) -> Result<ops::OpsClient<suyori_contracts::connectrpc::client::HttpClient>, CliError> {
    let bearer_token = ops
        .bearer_token_file
        .as_deref()
        .map(ops::read_bearer_token_file)
        .transpose()?;
    ops::OpsClient::connect(&ops.ops_url, bearer_token)
}
