//! Read-only ConnectRPC client and output formatting for `suyori.ops.v1.OpsService`.

use std::fs;
use std::path::{Path, PathBuf};

use http::Uri;
use http::header::{AUTHORIZATION, HeaderValue};
use serde::Serialize;
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use suyori_contracts::connectrpc::client::{
    ClientConfig, ClientTransport, HttpClient, ServiceTransport,
};
use suyori_contracts::connectrpc::{ConnectRpcService, Protocol, Router};
use suyori_contracts::suyori::common::v1::{
    CircuitBreakerState, HealthState, MediaDomain, PageRequest,
};
use suyori_contracts::suyori::ops::v1::{
    GetEffectiveConfigRequest, GetInfrastructureStatusRequest, GetSystemOverviewRequest,
    ListAllSyncConflictsRequest, ListPluginStatusesRequest, OpsServiceClient,
};
use suyori_contracts::suyori::plugin::v1::PluginCategory;
use suyori_plugin_sdk::build_http_client;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::CliError;

/// Read-only `OpsService` client wrapper used by `suyori status|plugins|conflicts|config`.
#[derive(Clone)]
pub struct OpsClient<T> {
    client: OpsServiceClient<T>,
}

/// Read an optional Bearer authentication token from a local file path (or `file://` URI).
///
/// Trims surrounding whitespace and rejects empty files without ever including token contents in
/// error messages.
pub fn read_bearer_token_file(path: &Path) -> Result<String, CliError> {
    let raw_display = path.to_string_lossy();
    let fs_path: PathBuf = match raw_display.strip_prefix("file://") {
        Some(stripped) => PathBuf::from(stripped),
        None => path.to_path_buf(),
    };
    let contents = fs::read_to_string(&fs_path).map_err(|source| CliError::Io {
        path: fs_path.clone(),
        source,
    })?;
    let trimmed = contents.trim();
    if trimmed.is_empty() {
        return Err(CliError::InvalidBearerToken(format!(
            "token file `{}` is empty",
            fs_path.display()
        )));
    }
    Ok(trimmed.to_owned())
}

impl OpsClient<HttpClient> {
    /// Connect to an `http://` or `https://` ConnectRPC `OpsService` endpoint with optional
    /// `Authorization: Bearer <token>` authentication.
    ///
    /// Uses `rustls` backed by `aws-lc-rs` and Mozilla WebPKI roots when connecting over `https://`.
    pub fn connect(ops_url: &str, bearer_token: Option<String>) -> Result<Self, CliError> {
        let base_uri = parse_ops_uri(ops_url)?;
        let transport =
            build_http_client(&base_uri).map_err(|err| CliError::HttpClient(err.to_string()))?;
        let mut config = ClientConfig::new(base_uri).with_protocol(Protocol::Connect);
        if let Some(token) = bearer_token {
            config = attach_bearer_header(config, &token)?;
        }
        Ok(Self {
            client: OpsServiceClient::new(transport, config),
        })
    }

    /// Connect to an unauthenticated HTTP/HTTPS ConnectRPC `OpsService` endpoint.
    ///
    /// Thin wrapper around [`Self::connect`] preserved for compatibility with existing callers.
    pub fn connect_plaintext(ops_url: &str) -> Result<Self, CliError> {
        Self::connect(ops_url, None)
    }
}

fn attach_bearer_header(config: ClientConfig, token: &str) -> Result<ClientConfig, CliError> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err(CliError::InvalidBearerToken(
            "bearer token must not be empty".to_owned(),
        ));
    }
    let mut header = HeaderValue::from_str(&format!("Bearer {trimmed}")).map_err(|_| {
        CliError::InvalidBearerToken(
            "bearer token contains invalid HTTP header characters".to_owned(),
        )
    })?;
    header.set_sensitive(true);
    Ok(config.with_default_header(AUTHORIZATION, header))
}

impl OpsClient<ServiceTransport<ConnectRpcService<Router>>> {
    /// Build an in-memory `OpsClient` directly from a ConnectRPC [`Router`].
    pub fn in_memory(router: Router) -> Result<Self, CliError> {
        let base_uri = parse_ops_uri("http://localhost")?;
        let config = ClientConfig::new(base_uri).with_protocol(Protocol::Connect);
        let transport = ServiceTransport::new(ConnectRpcService::new(router));
        Ok(Self {
            client: OpsServiceClient::new(transport, config),
        })
    }
}

/// Combined output of `OpsService.GetSystemOverview` and `OpsService.GetInfrastructureStatus`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatusOutput {
    /// Server binary version.
    pub server_version: String,
    /// Contract major version (`v1`).
    pub contract_version: String,
    /// Whether HA fail-fast mode is enabled.
    pub ha_mode: bool,
    /// Aggregate instance health state.
    pub overall_health: String,
    /// Total configured plugins.
    pub plugins_total: u32,
    /// Number of degraded plugins.
    pub plugins_degraded: u32,
    /// Number of unhealthy plugins.
    pub plugins_unhealthy: u32,
    /// Open library sync conflicts across profiles.
    pub open_sync_conflicts: u64,
    /// Active playback sessions.
    pub active_playback_sessions: u64,
    /// Active Watch Together rooms.
    pub active_watch_together_rooms: u64,
    /// Server start time formatted as RFC 3339 (when populated).
    pub started_at: Option<String>,
    /// Infrastructure subsystem backend statuses.
    pub backends: Vec<BackendStatusItem>,
}

/// Single infrastructure backend row in [`StatusOutput`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackendStatusItem {
    /// Subsystem name (e.g. `event_bus`, `distributed_cache`).
    pub subsystem: String,
    /// Active implementation (e.g. `postgres`, `valkey`, `in_memory`).
    pub implementation: String,
    /// Whether the backend supports multi-replica HA deployments.
    pub supports_ha: bool,
    /// Health state string.
    pub state: String,
    /// Concise backend diagnostic detail.
    pub detail: String,
}

/// Output of `OpsService.ListPluginStatuses`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PluginsOutput {
    /// Registered plugin status records.
    pub plugins: Vec<PluginStatusItem>,
}

/// Single plugin record in [`PluginsOutput`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PluginStatusItem {
    /// Plugin identifier from its manifest.
    pub id: String,
    /// Human-readable plugin name.
    pub name: String,
    /// SemVer version reported by the plugin.
    pub version: String,
    /// Declared plugin categories.
    pub categories: Vec<String>,
    /// Configured plugin endpoint URI.
    pub endpoint: String,
    /// Current health state.
    pub health: String,
    /// Circuit breaker state.
    pub circuit_breaker: String,
    /// Total dispatched RPC requests.
    pub total_requests: u64,
    /// Total failed RPC requests.
    pub total_errors: u64,
    /// Last health-check timestamp (RFC 3339).
    pub last_checked_at: Option<String>,
    /// Most recent error message (if any).
    pub last_error: String,
}

/// Output of `OpsService.ListAllSyncConflicts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConflictsOutput {
    /// Open sync conflicts in the requested page.
    pub conflicts: Vec<SyncConflictItem>,
    /// Continuation token for the next page (empty when complete).
    pub next_page_token: String,
    /// Optional total conflict count.
    pub total_size: Option<u64>,
}

/// Single sync conflict record in [`ConflictsOutput`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncConflictItem {
    /// Conflict identifier.
    pub conflict_id: String,
    /// Affected profile identifier.
    pub profile_id: String,
    /// Canonical media identifier.
    pub canonical_media_id: String,
    /// Media domain (`anime`, `show`, `movie`).
    pub domain: String,
    /// Library tracker plugin identifier.
    pub plugin_id: String,
    /// Conflicting field name.
    pub field_name: String,
    /// Local canonical value.
    pub local_value: String,
    /// Remote tracker value.
    pub remote_value: String,
    /// Detection timestamp (RFC 3339).
    pub detected_at: Option<String>,
}

/// Output of `OpsService.GetEffectiveConfig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EffectiveConfigOutput {
    /// Declarative schema version (`suyori.io/v1`).
    pub schema_version: String,
    /// SHA-256 digest of the loaded configuration.
    pub config_sha256: String,
    /// Timestamp when the active configuration was loaded (RFC 3339).
    pub loaded_at: Option<String>,
    /// Active declarative YAML with all secret references redacted.
    pub redacted_yaml: String,
}

impl<T> OpsClient<T>
where
    T: ClientTransport,
    <T::ResponseBody as suyori_contracts::connectrpc::http_body::Body>::Error:
        Into<Box<dyn std::error::Error + Send + Sync>>,
{
    /// Query `OpsService.GetSystemOverview` and `OpsService.GetInfrastructureStatus`.
    pub async fn get_status(&self) -> Result<StatusOutput, CliError> {
        let overview = self
            .client
            .get_system_overview(GetSystemOverviewRequest::default())
            .await
            .map_err(|err| CliError::Rpc {
                method: "GetSystemOverview",
                message: err.to_string(),
            })?
            .into_owned();

        let infra = self
            .client
            .get_infrastructure_status(GetInfrastructureStatusRequest::default())
            .await
            .map_err(|err| CliError::Rpc {
                method: "GetInfrastructureStatus",
                message: err.to_string(),
            })?
            .into_owned();

        let backends = infra
            .backends
            .into_iter()
            .map(|b| BackendStatusItem {
                subsystem: b.subsystem,
                implementation: b.implementation,
                supports_ha: b.supports_ha,
                state: health_state_label(b.state).to_owned(),
                detail: b.detail,
            })
            .collect();

        Ok(StatusOutput {
            server_version: overview.server_version,
            contract_version: overview.contract_version,
            ha_mode: overview.ha_mode,
            overall_health: health_state_label(overview.overall_health).to_owned(),
            plugins_total: overview.plugins_total,
            plugins_degraded: overview.plugins_degraded,
            plugins_unhealthy: overview.plugins_unhealthy,
            open_sync_conflicts: overview.open_sync_conflicts,
            active_playback_sessions: overview.active_playback_sessions,
            active_watch_together_rooms: overview.active_watch_together_rooms,
            started_at: overview.started_at.as_option().and_then(format_timestamp),
            backends,
        })
    }

    /// Query `OpsService.ListPluginStatuses`.
    pub async fn list_plugins(&self) -> Result<PluginsOutput, CliError> {
        let resp = self
            .client
            .list_plugin_statuses(ListPluginStatusesRequest::default())
            .await
            .map_err(|err| CliError::Rpc {
                method: "ListPluginStatuses",
                message: err.to_string(),
            })?
            .into_owned();

        let plugins = resp
            .plugins
            .into_iter()
            .map(|rec| {
                let manifest = rec.manifest.into_option();
                let (id, name, version, categories) = match manifest {
                    Some(m) => (
                        m.id,
                        m.name,
                        m.version,
                        m.categories
                            .into_iter()
                            .map(|c| plugin_category_label(c).to_owned())
                            .collect(),
                    ),
                    None => (
                        "<unknown>".to_owned(),
                        "<unknown>".to_owned(),
                        String::new(),
                        Vec::new(),
                    ),
                };
                PluginStatusItem {
                    id,
                    name,
                    version,
                    categories,
                    endpoint: rec.endpoint,
                    health: health_state_label(rec.health).to_owned(),
                    circuit_breaker: circuit_breaker_label(rec.circuit_breaker).to_owned(),
                    total_requests: rec.total_requests,
                    total_errors: rec.total_errors,
                    last_checked_at: rec.last_checked_at.as_option().and_then(format_timestamp),
                    last_error: rec.last_error,
                }
            })
            .collect();

        Ok(PluginsOutput { plugins })
    }

    /// Query `OpsService.ListAllSyncConflicts`.
    pub async fn list_conflicts(
        &self,
        page_size: Option<u32>,
        page_token: Option<String>,
    ) -> Result<ConflictsOutput, CliError> {
        let page = if page_size.is_some() || page_token.is_some() {
            MessageField::some(PageRequest {
                page_size: page_size.unwrap_or(50),
                page_token: page_token.unwrap_or_default(),
                ..Default::default()
            })
        } else {
            MessageField::none()
        };

        let resp = self
            .client
            .list_all_sync_conflicts(ListAllSyncConflictsRequest {
                page,
                ..Default::default()
            })
            .await
            .map_err(|err| CliError::Rpc {
                method: "ListAllSyncConflicts",
                message: err.to_string(),
            })?
            .into_owned();

        let conflicts = resp
            .conflicts
            .into_iter()
            .map(|c| {
                let (canonical_media_id, domain) = match c.media.into_option() {
                    Some(m) => (m.canonical_id, media_domain_label(m.domain).to_owned()),
                    None => (String::new(), "unspecified".to_owned()),
                };
                SyncConflictItem {
                    conflict_id: c.conflict_id,
                    profile_id: c.profile_id,
                    canonical_media_id,
                    domain,
                    plugin_id: c.plugin_id,
                    field_name: c.field_name,
                    local_value: c.local_value,
                    remote_value: c.remote_value,
                    detected_at: c.detected_at.as_option().and_then(format_timestamp),
                }
            })
            .collect();

        let (next_page_token, total_size) = match resp.page.into_option() {
            Some(p) => (p.next_page_token, p.total_size),
            None => (String::new(), None),
        };

        Ok(ConflictsOutput {
            conflicts,
            next_page_token,
            total_size,
        })
    }

    /// Query `OpsService.GetEffectiveConfig`.
    pub async fn get_effective_config(&self) -> Result<EffectiveConfigOutput, CliError> {
        let resp = self
            .client
            .get_effective_config(GetEffectiveConfigRequest::default())
            .await
            .map_err(|err| CliError::Rpc {
                method: "GetEffectiveConfig",
                message: err.to_string(),
            })?
            .into_owned();

        Ok(EffectiveConfigOutput {
            schema_version: resp.schema_version,
            config_sha256: resp.config_sha256,
            loaded_at: resp.loaded_at.as_option().and_then(format_timestamp),
            redacted_yaml: resp.redacted_yaml,
        })
    }
}

/// Format [`StatusOutput`] as a concise human-readable table.
pub fn format_status_human(status: &StatusOutput) -> String {
    let mut lines = vec![
        "Suyori System Overview".to_owned(),
        format!("  Server Version:    {}", status.server_version),
        format!("  Contract Version:  {}", status.contract_version),
        format!("  Overall Health:    {}", status.overall_health),
        format!("  HA Mode:           {}", status.ha_mode),
        format!(
            "  Plugins:           {} total ({} degraded, {} unhealthy)",
            status.plugins_total, status.plugins_degraded, status.plugins_unhealthy
        ),
        format!("  Open Conflicts:    {}", status.open_sync_conflicts),
        format!("  Active Playback:   {}", status.active_playback_sessions),
        format!(
            "  Watch Together:    {}",
            status.active_watch_together_rooms
        ),
        format!(
            "  Started At:        {}",
            status.started_at.as_deref().unwrap_or("-")
        ),
    ];

    if !status.backends.is_empty() {
        lines.push(String::new());
        lines.push("Infrastructure Backends".to_owned());
        lines.push(format!(
            "  {:<20} {:<16} {:<6} {:<10} {}",
            "SUBSYSTEM", "IMPLEMENTATION", "HA", "STATE", "DETAIL"
        ));
        lines.push(format!("  {}", "-".repeat(76)));
        for backend in &status.backends {
            lines.push(format!(
                "  {:<20} {:<16} {:<6} {:<10} {}",
                backend.subsystem,
                backend.implementation,
                if backend.supports_ha { "yes" } else { "no" },
                backend.state,
                backend.detail
            ));
        }
    }

    lines.join("\n")
}

/// Format [`PluginsOutput`] as a concise human-readable table.
pub fn format_plugins_human(output: &PluginsOutput) -> String {
    if output.plugins.is_empty() {
        return "No plugins registered.".to_owned();
    }
    let mut lines = vec![
        format!(
            "{:<22} {:<10} {:<10} {:<11} {:>8} {:>8}  {}",
            "PLUGIN ID", "VERSION", "HEALTH", "CIRCUIT", "REQUESTS", "ERRORS", "ENDPOINT"
        ),
        "-".repeat(96),
    ];
    for p in &output.plugins {
        let suffix = if p.last_error.is_empty() {
            String::new()
        } else {
            format!("  [last_error: {}]", p.last_error)
        };
        lines.push(format!(
            "{:<22} {:<10} {:<10} {:<11} {:>8} {:>8}  {}{}",
            p.id,
            p.version,
            p.health,
            p.circuit_breaker,
            p.total_requests,
            p.total_errors,
            p.endpoint,
            suffix
        ));
    }
    lines.join("\n")
}

/// Format [`ConflictsOutput`] as a concise human-readable table.
pub fn format_conflicts_human(output: &ConflictsOutput) -> String {
    if output.conflicts.is_empty() {
        return "No open sync conflicts.".to_owned();
    }
    let mut lines = vec![
        format!(
            "{:<18} {:<14} {:<16} {:<18} {:<12} {:<14} {}",
            "CONFLICT ID", "PROFILE", "MEDIA", "PLUGIN", "FIELD", "LOCAL", "REMOTE"
        ),
        "-".repeat(104),
    ];
    for c in &output.conflicts {
        lines.push(format!(
            "{:<18} {:<14} {:<16} {:<18} {:<12} {:<14} {}",
            c.conflict_id,
            c.profile_id,
            c.canonical_media_id,
            c.plugin_id,
            c.field_name,
            c.local_value,
            c.remote_value
        ));
    }
    if !output.next_page_token.is_empty() {
        lines.push(format!("next_page_token: {}", output.next_page_token));
    }
    lines.join("\n")
}

/// Format [`EffectiveConfigOutput`] for human output.
pub fn format_effective_config_human(output: &EffectiveConfigOutput) -> String {
    let loaded_at = output.loaded_at.as_deref().unwrap_or("-");
    format!(
        "# schema_version: {}\n# config_sha256: {}\n# loaded_at: {}\n{}",
        output.schema_version,
        output.config_sha256,
        loaded_at,
        output.redacted_yaml.trim_end()
    )
}

fn parse_ops_uri(ops_url: &str) -> Result<Uri, CliError> {
    let trimmed = ops_url.trim().trim_end_matches('/');
    let uri: Uri = trimmed
        .parse()
        .map_err(|err| CliError::InvalidUri(format!("{err}")))?;
    if uri.scheme().is_none() || uri.authority().is_none() {
        return Err(CliError::InvalidUri(
            "URL must include scheme and host (e.g. http://127.0.0.1:9090)".to_owned(),
        ));
    }
    Ok(uri)
}

fn format_timestamp(ts: &Timestamp) -> Option<String> {
    if !(0..1_000_000_000).contains(&ts.nanos) {
        return None;
    }
    let total_nanos = i128::from(ts.seconds)
        .checked_mul(1_000_000_000)?
        .checked_add(i128::from(ts.nanos))?;
    let dt = OffsetDateTime::from_unix_timestamp_nanos(total_nanos).ok()?;
    dt.format(&Rfc3339).ok()
}

fn health_state_label(value: EnumValue<HealthState>) -> &'static str {
    match value.as_known() {
        Some(HealthState::HEALTH_STATE_HEALTHY) => "healthy",
        Some(HealthState::HEALTH_STATE_DEGRADED) => "degraded",
        Some(HealthState::HEALTH_STATE_UNHEALTHY) => "unhealthy",
        _ => "unspecified",
    }
}

fn circuit_breaker_label(value: EnumValue<CircuitBreakerState>) -> &'static str {
    match value.as_known() {
        Some(CircuitBreakerState::CIRCUIT_BREAKER_STATE_CLOSED) => "closed",
        Some(CircuitBreakerState::CIRCUIT_BREAKER_STATE_HALF_OPEN) => "half_open",
        Some(CircuitBreakerState::CIRCUIT_BREAKER_STATE_OPEN) => "open",
        _ => "unspecified",
    }
}

fn media_domain_label(value: EnumValue<MediaDomain>) -> &'static str {
    match value.as_known() {
        Some(MediaDomain::MEDIA_DOMAIN_ANIME) => "anime",
        Some(MediaDomain::MEDIA_DOMAIN_SHOW) => "show",
        Some(MediaDomain::MEDIA_DOMAIN_MOVIE) => "movie",
        _ => "unspecified",
    }
}

fn plugin_category_label(value: EnumValue<PluginCategory>) -> &'static str {
    match value.as_known() {
        Some(PluginCategory::PLUGIN_CATEGORY_IDENTITY) => "identity",
        Some(PluginCategory::PLUGIN_CATEGORY_LIBRARY) => "library",
        Some(PluginCategory::PLUGIN_CATEGORY_METADATA) => "metadata",
        Some(PluginCategory::PLUGIN_CATEGORY_MAPPING) => "mapping",
        Some(PluginCategory::PLUGIN_CATEGORY_CATALOG) => "catalog",
        Some(PluginCategory::PLUGIN_CATEGORY_RECOMMENDATION) => "recommendation",
        Some(PluginCategory::PLUGIN_CATEGORY_INDEXER) => "indexer",
        Some(PluginCategory::PLUGIN_CATEGORY_RELEASE_INTELLIGENCE) => "release_intelligence",
        Some(PluginCategory::PLUGIN_CATEGORY_SOURCE) => "source",
        Some(PluginCategory::PLUGIN_CATEGORY_STORAGE) => "storage",
        Some(PluginCategory::PLUGIN_CATEGORY_SUBTITLES) => "subtitles",
        Some(PluginCategory::PLUGIN_CATEGORY_PLAYBACK_ENRICHMENT) => "playback_enrichment",
        Some(PluginCategory::PLUGIN_CATEGORY_PLAYBACK_TRANSFORM) => "playback_transform",
        Some(PluginCategory::PLUGIN_CATEGORY_NOTIFICATIONS) => "notifications",
        Some(PluginCategory::PLUGIN_CATEGORY_PRESENCE) => "presence",
        Some(PluginCategory::PLUGIN_CATEGORY_IMPORT_EXPORT) => "import_export",
        _ => "unspecified",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
