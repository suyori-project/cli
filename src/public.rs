//! Authenticated, bounded ConnectRPC calls on the Public listener.
use crate::{
    CliError, PublicArgs,
    export::{self, Check, ExportVerificationReport, MAX_ARCHIVE},
    files,
    ops::format_timestamp,
    render,
    transport::{self, rpc},
};
use clap::ValueEnum;
use serde::Serialize;
use std::path::Path;
use suyori_contracts::{
    buffa::EnumValue,
    connectrpc::{
        client::{ClientConfig, HttpClient},
        stream_iter,
    },
    suyori::api::v1::{
        DataPortabilityServiceClient, ExportUserDataRequest, ExportUserDataResponse,
        ImportMergePolicy, ImportUserDataOptions, ImportUserDataRequest, LibraryServiceClient,
        TriggerLibrarySyncRequest, import_user_data_request::Payload,
    },
};

const CHUNK: usize = 64 * 1024;

/// Conflict handling for the entire atomic import.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum MergePolicy {
    /// Abort on differences. Matching rows are skipped.
    FailOnConflict,
    /// Only insert missing records.
    KeepExisting,
    /// Use the archive’s values on matching records.
    PreferArchive,
}

impl From<MergePolicy> for ImportMergePolicy {
    fn from(value: MergePolicy) -> Self {
        match value {
            MergePolicy::FailOnConflict => Self::IMPORT_MERGE_POLICY_FAIL_ON_CONFLICT,
            MergePolicy::KeepExisting => Self::IMPORT_MERGE_POLICY_KEEP_EXISTING,
            MergePolicy::PreferArchive => Self::IMPORT_MERGE_POLICY_PREFER_ARCHIVE,
        }
    }
}

/// Explicit tracker synchronization intent.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Direction {
    /// Read remote changes into the profile.
    Pull,
    /// Send local changes to the tracker.
    Push,
    /// Both directions.
    Both,
}

fn connection(args: &PublicArgs) -> Result<(HttpClient, ClientConfig), CliError> {
    let token = transport::read_bearer_token_file(&args.bearer_token_file)?;
    transport::connect(&args.api_url, Some(&token), args.ca_file.as_deref())
}

fn client(args: &PublicArgs) -> Result<DataPortabilityServiceClient<HttpClient>, CliError> {
    let (transport, config) = connection(args)?;
    Ok(DataPortabilityServiceClient::new(
        transport,
        config.with_default_max_message_size(CHUNK * 2),
    ))
}

pub(crate) async fn export(
    args: &PublicArgs,
    profile_id: Option<String>,
    output: &Path,
) -> Result<ExportVerificationReport, CliError> {
    files::require_new(output)?;
    let request = ExportUserDataRequest {
        profile_id: profile_id.clone(),
        ..Default::default()
    };
    let mut response = client(args)?
        .export_user_data(request)
        .await
        .map_err(rpc("ExportUserData"))?;
    let mut bytes = Vec::new();
    let mut chunks = 0;
    while let Some(message) = response
        .message::<ExportUserDataResponse>()
        .await
        .map_err(rpc("ExportUserData"))?
    {
        let part = message.to_owned_message().archive_chunk;
        chunks += 1;
        if chunks > 4096
            || part.is_empty()
            || part.len() > CHUNK
            || bytes.len() + part.len() > MAX_ARCHIVE
        {
            return Err(CliError::Transfer(
                "invalid export chunk or archive too large",
            ));
        }
        bytes.extend_from_slice(&part);
    }
    let report = export::verify(output, &bytes, Check::Export(profile_id.as_deref()))?;
    files::publish(output, &bytes)?;
    Ok(report)
}

fn payload(data: Payload) -> ImportUserDataRequest {
    ImportUserDataRequest {
        payload: Some(data),
        ..Default::default()
    }
}

#[derive(Serialize)]
struct ImportReport {
    archive_id: String,
    dry_run: bool,
    inserted_records: u64,
    updated_records: u64,
    skipped_records: u64,
}

pub(crate) async fn import(
    args: &PublicArgs,
    input: &Path,
    profile_id: Option<String>,
    dry_run: bool,
    policy: MergePolicy,
) -> Result<String, CliError> {
    // Bind validation to the exact immutable bytes sent to the server. A file
    // replacement after verification cannot change the uploaded records.
    let bytes = export::read_archive(input)?;
    let report = export::verify(input, &bytes, Check::Import(profile_id.as_deref()))?;
    let options = ImportUserDataOptions {
        profile_id,
        dry_run,
        merge_policy: EnumValue::from(ImportMergePolicy::from(policy)),
        ..Default::default()
    };
    let first = payload(Payload::Options(Box::new(options)));
    let parts = (0..bytes.len()).step_by(CHUNK).map(move |start| {
        let end = (start + CHUNK).min(bytes.len());
        payload(Payload::ArchiveChunk(bytes[start..end].to_vec()))
    });
    let requests = stream_iter(std::iter::once(first).chain(parts));
    let result = client(args)?
        .import_user_data(requests)
        .await
        .map_err(rpc("ImportUserData"))?
        .into_owned();
    let total: u64 = report.streams.iter().map(|s| s.record_count).sum();
    let counted = result
        .inserted_records
        .checked_add(result.updated_records)
        .and_then(|v| v.checked_add(result.skipped_records));
    if result.archive_id != report.archive_id || result.dry_run != dry_run || counted != Some(total)
    {
        return Err(CliError::Transfer(
            "inconsistent import receipt, verify destination state",
        ));
    }
    let summary = ImportReport {
        archive_id: result.archive_id,
        dry_run,
        inserted_records: result.inserted_records,
        updated_records: result.updated_records,
        skipped_records: result.skipped_records,
    };
    render(args.json, &summary, |r| {
        format!(
            "{} {}  inserted={}  updated={}  skipped={}",
            if r.dry_run { "Preview" } else { "Imported" },
            r.archive_id,
            r.inserted_records,
            r.updated_records,
            r.skipped_records
        )
    })
}

#[derive(Serialize)]
struct SyncReport {
    imported_entries: u32,
    updated_entries: u32,
    deleted_entries: u32,
    pushed_entries: u32,
    open_conflicts: u32,
    synced_at: Option<String>,
}

pub(crate) async fn trigger(
    args: &PublicArgs,
    profile_id: String,
    plugin_id: Option<String>,
    direction: Direction,
) -> Result<String, CliError> {
    let (transport, config) = connection(args)?;
    let request = TriggerLibrarySyncRequest {
        profile_id,
        plugin_id,
        pull_remote: matches!(direction, Direction::Pull | Direction::Both),
        push_local: matches!(direction, Direction::Push | Direction::Both),
        ..Default::default()
    };
    let data = LibraryServiceClient::new(transport, config)
        .trigger_library_sync(request)
        .await
        .map_err(rpc("TriggerLibrarySync"))?
        .into_owned();
    let summary = SyncReport {
        imported_entries: data.imported_entries,
        updated_entries: data.updated_entries,
        deleted_entries: data.deleted_entries,
        pushed_entries: data.pushed_entries,
        open_conflicts: data.open_conflicts,
        synced_at: data.synced_at.as_option().and_then(format_timestamp),
    };
    render(args.json, &summary, |r| {
        format!(
            "Sync  imported={}  updated={}  deleted={}  pushed={}  conflicts={}",
            r.imported_entries,
            r.updated_entries,
            r.deleted_entries,
            r.pushed_entries,
            r.open_conflicts
        )
    })
}
