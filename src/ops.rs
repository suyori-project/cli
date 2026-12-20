//! Read-only ConnectRPC client and output formatting for `suyori.ops.v1.OpsService`.

use std::path::Path;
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
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

pub use crate::transport::read_bearer_token_file;
use crate::{
    CliError,
    transport::{self, rpc},
};
mod diagnostics;
mod output;
#[cfg(test)]
mod tests;
pub use diagnostics::*;
pub use output::*;

/// Read-only `OpsService` client wrapper used by `suyori status|plugins|conflicts|config`.
#[derive(Clone)]
pub struct OpsClient<T> {
    client: OpsServiceClient<T>,
}

impl OpsClient<HttpClient> {
    /// Connect to Ops. Bearer authentication requires HTTPS.
    pub fn connect(ops_url: &str, bearer_token: Option<String>) -> Result<Self, CliError> {
        Self::with_ca(ops_url, bearer_token.as_deref(), None)
    }

    /// Use a private trust bundle instead of the default root certificates.
    pub fn with_ca(url: &str, token: Option<&str>, ca: Option<&Path>) -> Result<Self, CliError> {
        let (transport, config) = transport::connect(url, token, ca)?;
        Ok(Self {
            client: OpsServiceClient::new(transport, config),
        })
    }

    /// Connect without credentials.
    pub fn connect_plaintext(ops_url: &str) -> Result<Self, CliError> {
        Self::connect(ops_url, None)
    }
}

impl OpsClient<ServiceTransport<ConnectRpcService<Router>>> {
    /// Build an in-memory `OpsClient` directly from a ConnectRPC [`Router`].
    pub fn in_memory(router: Router) -> Result<Self, CliError> {
        let base_uri = transport::endpoint("http://localhost")?;
        let config = ClientConfig::new(base_uri).with_protocol(Protocol::Connect);
        let transport = ServiceTransport::new(ConnectRpcService::new(router));
        Ok(Self {
            client: OpsServiceClient::new(transport, config),
        })
    }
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
            .map_err(rpc("GetSystemOverview"))?
            .into_owned();

        let infra = self
            .client
            .get_infrastructure_status(GetInfrastructureStatusRequest::default())
            .await
            .map_err(rpc("GetInfrastructureStatus"))?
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
            .map_err(rpc("ListPluginStatuses"))?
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
            .map_err(rpc("ListAllSyncConflicts"))?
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
            .map_err(rpc("GetEffectiveConfig"))?
            .into_owned();

        Ok(EffectiveConfigOutput {
            schema_version: resp.schema_version,
            config_sha256: resp.config_sha256,
            loaded_at: resp.loaded_at.as_option().and_then(format_timestamp),
            redacted_yaml: resp.redacted_yaml,
        })
    }
}

pub(crate) fn format_timestamp(ts: &Timestamp) -> Option<String> {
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
