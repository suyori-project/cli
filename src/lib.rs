//! Suyori operator CLI library (`suyori-cli`).
//!
//! Provides offline declarative configuration validation, read-only `OpsService` inspection, and
//! authenticated profile transfers and tracker synchronization.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

pub mod error;
pub mod export;
mod files;
pub mod ops;
mod public;
mod transport;
pub mod validate;

pub use error::CliError;
pub use public::{Direction, MergePolicy};
pub use validate::ValidateKind;

/// Top-level command-line interface for the `suyori` binary.
#[derive(Debug, Parser)]
#[command(
    name = "suyori",
    version,
    about = "Validate configuration, inspect operations and transfer personal libraries"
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
    #[arg(long, hide_env_values = true, env = "SUYORI_OPS_URL")]
    pub ops_url: String,

    /// Optional path to a file containing a Bearer token for authenticated `OpsService` endpoints.
    #[arg(long, hide_env_values = true, env = "SUYORI_OPS_BEARER_TOKEN_FILE")]
    pub bearer_token_file: Option<PathBuf>,

    /// Trust this local PEM root bundle instead of the default TLS roots.
    #[arg(long, hide_env_values = true, env = "SUYORI_OPS_CA_FILE")]
    pub ca_file: Option<PathBuf>,

    /// Emit machine-readable JSON output instead of human-readable tables.
    #[arg(long)]
    pub json: bool,
}

/// Authenticated Public API options. Never accept a raw bearer value.
#[derive(Debug, Args)]
pub struct PublicArgs {
    /// Public API HTTPS origin.
    #[arg(long, hide_env_values = true, env = "SUYORI_API_URL")]
    pub api_url: String,
    /// Private file containing a session credential. A local file:// URI is accepted.
    #[arg(long, hide_env_values = true, env = "SUYORI_BEARER_TOKEN_FILE")]
    pub bearer_token_file: PathBuf,
    /// Trust this local PEM root bundle instead of the default TLS roots.
    #[arg(long, hide_env_values = true, env = "SUYORI_CA_FILE")]
    pub ca_file: Option<PathBuf>,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

fn profile(raw: &str) -> Result<String, &'static str> {
    uuid::Uuid::parse_str(raw)
        .ok()
        .filter(|id| !id.is_nil() && raw.len() == 36)
        .map(|id| id.to_string())
        .ok_or("expected a nonempty profile UUID")
}

fn plugin(raw: &str) -> Result<String, &'static str> {
    if raw.is_empty() || raw.trim() != raw || raw.chars().any(char::is_control) {
        return Err("expected a nonempty plugin ID");
    }
    Ok(raw.to_owned())
}

/// Explicit owner action, separate from the default read-only status.
#[derive(Debug, Subcommand)]
pub enum SyncAction {
    /// Run a tracker sync through the authenticated Public API.
    Trigger {
        /// Public API connection.
        #[command(flatten)]
        public: PublicArgs,
        /// Profile owned by the signed-in user.
        #[arg(long, value_parser = profile)]
        profile_id: String,
        /// Limit synchronization to one linked plugin (default all linked trackers).
        #[arg(long, value_parser = plugin)]
        plugin_id: Option<String>,
        /// Explicitly choose the direction of changes.
        #[arg(long, value_enum)]
        direction: Direction,
    },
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

    /// Download all owned profiles or a single profile to a new private archive.
    Export {
        /// Public API connection.
        #[command(flatten)]
        public: PublicArgs,
        /// Restrict the export to one owned profile.
        #[arg(long, value_parser = profile)]
        profile_id: Option<String>,
        /// New .tar.zst archive, never overwritten.
        #[arg(long)]
        output: PathBuf,
    },

    /// Verify and import a user or profile archive.
    Import {
        /// Public API connection.
        #[command(flatten)]
        public: PublicArgs,
        /// Existing portable .tar.zst archive.
        #[arg(long)]
        input: PathBuf,
        /// Target an existing owned profile for a single-profile import.
        #[arg(long, value_parser = profile)]
        profile_id: Option<String>,
        /// Preview projected counts without applying changes.
        #[arg(long)]
        dry_run: bool,
        /// Resolve differences between existing and archived records.
        #[arg(long, value_enum, default_value_t = MergePolicy::FailOnConflict)]
        merge_policy: MergePolicy,
    },

    /// Read tracker queues via Ops, or use the explicit trigger subcommand.
    #[command(subcommand_negates_reqs = true, args_conflicts_with_subcommands = true)]
    Sync {
        /// Read-only tracker status options.
        #[command(flatten)]
        ops: Option<OpsArgs>,
        /// User-scoped synchronization.
        #[command(subcommand)]
        action: Option<SyncAction>,
    },

    /// Inspect the latest playback traces via Ops.
    Traces {
        /// Ops endpoint and formatting.
        #[command(flatten)]
        ops: OpsArgs,
        /// Number of recent traces (1 to 100).
        #[arg(long,alias="page-size",default_value_t=50,value_parser=clap::value_parser!(u32).range(1..=100))]
        limit: u32,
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
        Commands::Export {
            public,
            profile_id,
            output,
        } => {
            let report = public::export(&public, profile_id, &output).await?;
            render(
                public.json,
                &report,
                export::format_export_verification_human,
            )
        }
        Commands::Import {
            public,
            input,
            profile_id,
            dry_run,
            merge_policy,
        } => public::import(&public, &input, profile_id, dry_run, merge_policy).await,
        Commands::Sync {
            action:
                Some(SyncAction::Trigger {
                    public,
                    profile_id,
                    plugin_id,
                    direction,
                }),
            ..
        } => public::trigger(&public, profile_id, plugin_id, direction).await,
        Commands::Sync { action: None, ops } => {
            let ops = ops.ok_or_else(|| {
                CliError::InvalidUri("provide --ops-url for tracker status".to_owned())
            })?;
            let queues = connect_ops(&ops)?.queues().await?;
            render(ops.json, &queues, ops::format_queues)
        }
        Commands::Traces { ops, limit } => {
            let traces = connect_ops(&ops)?.traces(limit).await?;
            render(ops.json, &traces, ops::format_traces)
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
    ops::OpsClient::with_ca(
        &ops.ops_url,
        bearer_token.as_deref(),
        ops.ca_file.as_deref(),
    )
}

fn render<T: serde::Serialize>(
    json: bool,
    value: &T,
    human: fn(&T) -> String,
) -> Result<String, CliError> {
    if json {
        Ok(serde_json::to_string_pretty(value)?)
    } else {
        Ok(human(value))
    }
}
