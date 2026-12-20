//! Stable JSON output types and human-readable Ops summaries.
use serde::Serialize;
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
