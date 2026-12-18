use std::fs;
use std::net::SocketAddr;
use std::sync::Arc;

use clap::Parser as _;
use serde_json::Value;
use suyori_cli::{Cli, CliError, run};
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use suyori_contracts::connectrpc::{
    ConnectError, Encodable, RequestContext, Response, Router, Server, ServiceRequest,
    ServiceResult,
};
use suyori_contracts::suyori::api::v1::SyncConflict;
use suyori_contracts::suyori::common::v1::{
    CanonicalRef, CircuitBreakerState, HealthState, MediaDomain, PageResponse,
};
use suyori_contracts::suyori::ops::v1::{
    GetEffectiveConfigRequest, GetEffectiveConfigResponse, GetInfrastructureStatusRequest,
    GetInfrastructureStatusResponse, GetSystemOverviewRequest, GetSystemOverviewResponse,
    InfrastructureBackendStatus, ListAllSyncConflictsRequest, ListAllSyncConflictsResponse,
    ListPlaybackTracesRequest, ListPlaybackTracesResponse, ListPluginStatusesRequest,
    ListPluginStatusesResponse, ListSyncStatusesRequest, ListSyncStatusesResponse, OpsService,
    OpsServiceExt, PluginStatusRecord,
};
use suyori_contracts::suyori::plugin::v1::{PluginCategory, PluginManifest};
use tempfile::TempDir;
use tokio::sync::oneshot;

struct MockOpsService {
    expected_bearer: Option<String>,
}

impl MockOpsService {
    fn open() -> Self {
        Self {
            expected_bearer: None,
        }
    }

    fn requiring_bearer(token: impl Into<String>) -> Self {
        Self {
            expected_bearer: Some(format!("Bearer {}", token.into())),
        }
    }

    fn check_auth(&self, ctx: &RequestContext) -> Result<(), ConnectError> {
        let Some(expected) = &self.expected_bearer else {
            return Ok(());
        };
        let actual = ctx
            .header(http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok());
        if actual == Some(expected.as_str()) {
            Ok(())
        } else {
            Err(ConnectError::unauthenticated(
                "missing or invalid OpsService bearer token",
            ))
        }
    }
}

impl OpsService for MockOpsService {
    async fn get_system_overview<'a>(
        &'a self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, GetSystemOverviewRequest>,
    ) -> ServiceResult<impl Encodable<GetSystemOverviewResponse> + Send + use<'a>> {
        self.check_auth(&ctx)?;
        Ok(Response::new(GetSystemOverviewResponse {
            server_version: "0.1.0".to_owned(),
            contract_version: "v1".to_owned(),
            ha_mode: true,
            overall_health: EnumValue::from(HealthState::HEALTH_STATE_HEALTHY),
            plugins_total: 2,
            plugins_degraded: 0,
            plugins_unhealthy: 0,
            open_sync_conflicts: 1,
            active_playback_sessions: 3,
            active_watch_together_rooms: 1,
            started_at: MessageField::some(Timestamp {
                seconds: 1_800_000_000,
                nanos: 0,
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn list_plugin_statuses<'a>(
        &'a self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, ListPluginStatusesRequest>,
    ) -> ServiceResult<impl Encodable<ListPluginStatusesResponse> + Send + use<'a>> {
        self.check_auth(&ctx)?;
        Ok(Response::new(ListPluginStatusesResponse {
            plugins: vec![PluginStatusRecord {
                manifest: MessageField::some(PluginManifest {
                    id: "metadata_primary".to_owned(),
                    name: "Primary Metadata".to_owned(),
                    version: "0.1.0".to_owned(),
                    contract_version: "v1".to_owned(),
                    license_spdx: "AGPL-3.0-or-later".to_owned(),
                    categories: vec![EnumValue::from(PluginCategory::PLUGIN_CATEGORY_METADATA)],
                    ..Default::default()
                }),
                endpoint: "http://plugin-metadata.suyori.svc:50051".to_owned(),
                health: EnumValue::from(HealthState::HEALTH_STATE_HEALTHY),
                circuit_breaker: EnumValue::from(CircuitBreakerState::CIRCUIT_BREAKER_STATE_CLOSED),
                total_requests: 128,
                total_errors: 0,
                last_checked_at: MessageField::some(Timestamp {
                    seconds: 1_800_000_060,
                    nanos: 0,
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        }))
    }

    async fn get_infrastructure_status<'a>(
        &'a self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, GetInfrastructureStatusRequest>,
    ) -> ServiceResult<impl Encodable<GetInfrastructureStatusResponse> + Send + use<'a>> {
        self.check_auth(&ctx)?;
        Ok(Response::new(GetInfrastructureStatusResponse {
            backends: vec![
                InfrastructureBackendStatus {
                    subsystem: "event_bus".to_owned(),
                    implementation: "postgres".to_owned(),
                    supports_ha: true,
                    state: EnumValue::from(HealthState::HEALTH_STATE_HEALTHY),
                    detail: "LISTEN/NOTIFY active".to_owned(),
                    ..Default::default()
                },
                InfrastructureBackendStatus {
                    subsystem: "distributed_cache".to_owned(),
                    implementation: "valkey".to_owned(),
                    supports_ha: true,
                    state: EnumValue::from(HealthState::HEALTH_STATE_HEALTHY),
                    detail: "connected".to_owned(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }))
    }

    async fn list_sync_statuses<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ListSyncStatusesRequest>,
    ) -> ServiceResult<impl Encodable<ListSyncStatusesResponse> + Send + use<'a>> {
        Ok(Response::new(ListSyncStatusesResponse::default()))
    }

    async fn list_all_sync_conflicts<'a>(
        &'a self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, ListAllSyncConflictsRequest>,
    ) -> ServiceResult<impl Encodable<ListAllSyncConflictsResponse> + Send + use<'a>> {
        self.check_auth(&ctx)?;
        Ok(Response::new(ListAllSyncConflictsResponse {
            conflicts: vec![SyncConflict {
                conflict_id: "conf-001".to_owned(),
                profile_id: "prof-1".to_owned(),
                media: MessageField::some(CanonicalRef {
                    canonical_id: "media-01".to_owned(),
                    domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME),
                    ..Default::default()
                }),
                plugin_id: "library_tracker".to_owned(),
                field_name: "score_normalized".to_owned(),
                local_value: "90".to_owned(),
                remote_value: "80".to_owned(),
                detected_at: MessageField::some(Timestamp {
                    seconds: 1_800_000_100,
                    nanos: 0,
                    ..Default::default()
                }),
                ..Default::default()
            }],
            page: MessageField::some(PageResponse {
                next_page_token: String::new(),
                total_size: Some(1),
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn get_effective_config<'a>(
        &'a self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, GetEffectiveConfigRequest>,
    ) -> ServiceResult<impl Encodable<GetEffectiveConfigResponse> + Send + use<'a>> {
        self.check_auth(&ctx)?;
        Ok(Response::new(GetEffectiveConfigResponse {
            schema_version: "suyori.io/v1".to_owned(),
            config_sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                .to_owned(),
            redacted_yaml:
                "apiVersion: suyori.io/v1\nkind: ServerConfig\nserver:\n  ha_mode: true\n"
                    .to_owned(),
            loaded_at: MessageField::some(Timestamp {
                seconds: 1_800_000_000,
                nanos: 0,
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn list_playback_traces<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ListPlaybackTracesRequest>,
    ) -> ServiceResult<impl Encodable<ListPlaybackTracesResponse> + Send + use<'a>> {
        Ok(Response::new(ListPlaybackTracesResponse::default()))
    }
}

#[tokio::test]
async fn live_loopback_tcp_ops_commands_succeed() {
    let router = OpsServiceExt::register(Arc::new(MockOpsService::open()), Router::new());
    let addr: SocketAddr = "127.0.0.1:0".parse().expect("loopback addr");
    let bound = Server::bind(addr).await.expect("bind loopback");
    let local_addr = bound.local_addr().expect("local addr");
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let server_task = tokio::spawn(async move {
        bound
            .serve_with_graceful_shutdown(router, async move {
                let _ = shutdown_rx.await;
            })
            .await
            .expect("serve ops");
    });

    let ops_url = format!("http://{local_addr}");

    // 1. status (table + JSON)
    let status_text = run(
        Cli::try_parse_from(["suyori", "status", "--ops-url", &ops_url]).expect("parse status"),
    )
    .await
    .expect("run status");
    assert!(status_text.contains("Suyori System Overview"));
    assert!(status_text.contains("event_bus"));
    assert!(status_text.contains("valkey"));

    let status_json_str =
        run(
            Cli::try_parse_from(["suyori", "status", "--ops-url", &ops_url, "--json"])
                .expect("parse status json"),
        )
        .await
        .expect("run status json");
    let status_json: Value = serde_json::from_str(&status_json_str).expect("valid status json");
    assert_eq!(status_json["server_version"], "0.1.0");
    assert_eq!(status_json["ha_mode"], true);
    assert_eq!(
        status_json["backends"].as_array().expect("backends").len(),
        2
    );

    // 2. plugins
    let plugins_json_str =
        run(
            Cli::try_parse_from(["suyori", "plugins", "--ops-url", &ops_url, "--json"])
                .expect("parse plugins"),
        )
        .await
        .expect("run plugins");
    let plugins_json: Value = serde_json::from_str(&plugins_json_str).expect("valid plugins json");
    assert_eq!(plugins_json["plugins"][0]["id"], "metadata_primary");
    assert_eq!(plugins_json["plugins"][0]["circuit_breaker"], "closed");

    // 3. conflicts
    let conflicts_text = run(
        Cli::try_parse_from(["suyori", "conflicts", "--ops-url", &ops_url])
            .expect("parse conflicts"),
    )
    .await
    .expect("run conflicts");
    assert!(conflicts_text.contains("conf-001"));
    assert!(conflicts_text.contains("score_normalized"));

    // 4. config
    let config_text = run(
        Cli::try_parse_from(["suyori", "config", "--ops-url", &ops_url]).expect("parse config"),
    )
    .await
    .expect("run config");
    assert!(config_text.contains("schema_version: suyori.io/v1"));
    assert!(config_text.contains("ha_mode: true"));

    let _ = shutdown_tx.send(());
    server_task.await.expect("server joined");
}

#[tokio::test]
async fn live_loopback_tcp_ops_bearer_token_file_authentication() {
    let expected_token = "suyori-ops-m1-bearer-token-value";
    let router = OpsServiceExt::register(
        Arc::new(MockOpsService::requiring_bearer(expected_token)),
        Router::new(),
    );
    let addr: SocketAddr = "127.0.0.1:0".parse().expect("loopback addr");
    let bound = Server::bind(addr).await.expect("bind loopback");
    let local_addr = bound.local_addr().expect("local addr");
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let server_task = tokio::spawn(async move {
        bound
            .serve_with_graceful_shutdown(router, async move {
                let _ = shutdown_rx.await;
            })
            .await
            .expect("serve authenticated ops");
    });

    let dir = TempDir::new().expect("tempdir");
    let valid_token_file = dir.path().join("valid.token");
    fs::write(&valid_token_file, format!("{expected_token}\n")).expect("write valid token");
    let wrong_token_file = dir.path().join("wrong.token");
    fs::write(&wrong_token_file, "wrong-token\n").expect("write wrong token");

    let ops_url = format!("http://{local_addr}");
    let valid_path = valid_token_file.to_string_lossy().into_owned();
    let wrong_path = wrong_token_file.to_string_lossy().into_owned();

    // 1. Missing bearer token is rejected by OpsService.
    let unauth_err = run(
        Cli::try_parse_from(["suyori", "status", "--ops-url", &ops_url]).expect("parse status"),
    )
    .await
    .expect_err("missing bearer token must fail");
    assert!(
        matches!(unauth_err, CliError::Rpc { .. }),
        "expected RPC error, got {unauth_err:?}"
    );

    // 2. Wrong bearer token is rejected by OpsService.
    let wrong_err = run(Cli::try_parse_from([
        "suyori",
        "status",
        "--ops-url",
        &ops_url,
        "--bearer-token-file",
        &wrong_path,
    ])
    .expect("parse status with wrong token"))
    .await
    .expect_err("wrong bearer token must fail");
    assert!(
        matches!(wrong_err, CliError::Rpc { .. }),
        "expected RPC error, got {wrong_err:?}"
    );

    // 3. Valid --bearer-token-file authenticates status, plugins, conflicts, and config over TCP.
    let status_out = run(Cli::try_parse_from([
        "suyori",
        "status",
        "--ops-url",
        &ops_url,
        "--bearer-token-file",
        &valid_path,
    ])
    .expect("parse authenticated status"))
    .await
    .expect("authenticated status succeeds");
    assert!(status_out.contains("Suyori System Overview"));

    let plugins_out = run(Cli::try_parse_from([
        "suyori",
        "plugins",
        "--ops-url",
        &ops_url,
        "--bearer-token-file",
        &valid_path,
        "--json",
    ])
    .expect("parse authenticated plugins"))
    .await
    .expect("authenticated plugins succeeds");
    assert!(plugins_out.contains("metadata_primary"));

    let conflicts_out = run(Cli::try_parse_from([
        "suyori",
        "conflicts",
        "--ops-url",
        &ops_url,
        "--bearer-token-file",
        &valid_path,
    ])
    .expect("parse authenticated conflicts"))
    .await
    .expect("authenticated conflicts succeeds");
    assert!(conflicts_out.contains("conf-001"));

    let config_out = run(Cli::try_parse_from([
        "suyori",
        "config",
        "--ops-url",
        &ops_url,
        "--bearer-token-file",
        &valid_path,
    ])
    .expect("parse authenticated config"))
    .await
    .expect("authenticated config succeeds");
    assert!(config_out.contains("schema_version: suyori.io/v1"));

    let _ = shutdown_tx.send(());
    server_task.await.expect("server joined");
}
