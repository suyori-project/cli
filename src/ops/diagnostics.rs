//! Read-only tracker queues and playback negotiation decisions.
use super::{CliError, OpsClient, format_timestamp, rpc};
use serde::Serialize;
use suyori_contracts::{
    buffa::MessageField,
    connectrpc::{client::ClientTransport, http_body::Body},
    suyori::{
        common::v1::{DeliveryMode, PageRequest},
        ops::v1::{ListPlaybackTracesRequest, ListSyncStatusesRequest},
    },
};

/// Tracker outbox and conflict counts.
#[derive(Serialize)]
pub struct Queues {
    /// One entry per configured tracker.
    pub trackers: Vec<Queue>,
}

/// Queue counters for a single tracker.
#[derive(Serialize)]
pub struct Queue {
    /// Configured tracker ID.
    pub plugin_id: String,
    /// Outstanding deliveries, including claimed rows.
    pub pending_outbox_items: u64,
    /// Dead letters.
    pub failed_outbox_items: u64,
    /// Unresolved conflicts.
    pub open_conflicts: u64,
    /// Most recent successful synchronization.
    pub last_successful_sync_at: Option<String>,
}

/// Most recent playback negotiation results.
#[derive(Serialize)]
pub struct Traces {
    /// Traces ordered by the server.
    pub traces: Vec<Trace>,
}

/// A selected delivery mode and all recorded fallback steps.
#[derive(Serialize)]
pub struct Trace {
    /// Opaque trace identifier.
    pub trace_id: String,
    /// Selected delivery mode.
    pub selected_mode: String,
    /// Chosen source.
    pub selected_source_plugin_id: String,
    /// Chosen transform worker, empty for direct play.
    pub transform_worker_plugin_id: String,
    /// Evaluation timestamp.
    pub evaluated_at: Option<String>,
    /// Ordered steps, including rejected candidates.
    pub decisions: Vec<Decision>,
}

/// Individual fallback decision.
#[derive(Serialize)]
pub struct Decision {
    /// Negotiation step.
    pub step: String,
    /// Source or worker.
    pub candidate_id: String,
    /// Result of this step.
    pub outcome: String,
    /// Reported reason.
    pub reason: String,
}

impl<T: ClientTransport> OpsClient<T>
where
    <T::ResponseBody as Body>::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    /// List configured tracker queues without triggering any synchronization.
    pub async fn queues(&self) -> Result<Queues, CliError> {
        let data = self
            .client
            .list_sync_statuses(ListSyncStatusesRequest::default())
            .await
            .map_err(rpc("ListSyncStatuses"))?
            .into_owned();
        let trackers = data
            .trackers
            .into_iter()
            .map(|t| Queue {
                plugin_id: t.plugin_id,
                pending_outbox_items: t.pending_outbox_items,
                failed_outbox_items: t.failed_outbox_items,
                open_conflicts: t.open_conflicts,
                last_successful_sync_at: t
                    .last_successful_sync_at
                    .as_option()
                    .and_then(format_timestamp),
            })
            .collect();
        Ok(Queues { trackers })
    }

    /// List at most 100 recent playback traces.
    pub async fn traces(&self, limit: u32) -> Result<Traces, CliError> {
        if !(1..=100).contains(&limit) {
            return Err(CliError::File("trace limit must be 1 to 100"));
        }
        let data = self
            .client
            .list_playback_traces(ListPlaybackTracesRequest {
                page: MessageField::some(PageRequest {
                    page_size: limit,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .await
            .map_err(rpc("ListPlaybackTraces"))?
            .into_owned();
        let traces = data
            .traces
            .into_iter()
            .take(limit as usize)
            .map(|trace| Trace {
                trace_id: trace.trace_id,
                selected_mode: match trace.selected_mode.as_known() {
                    Some(DeliveryMode::DirectRedirect) => "direct_redirect",
                    Some(DeliveryMode::DirectStream) => "direct_stream",
                    Some(DeliveryMode::LosslessRemux) => "lossless_remux",
                    Some(DeliveryMode::AudioTranscode) => "audio_transcode",
                    Some(DeliveryMode::VideoTranscode) => "video_transcode",
                    _ => "unspecified",
                }
                .to_owned(),
                selected_source_plugin_id: trace.selected_source_plugin_id,
                transform_worker_plugin_id: trace.transform_worker_plugin_id,
                evaluated_at: trace.evaluated_at.as_option().and_then(format_timestamp),
                decisions: trace
                    .decisions
                    .into_iter()
                    .map(|d| Decision {
                        step: d.step,
                        candidate_id: d.candidate_id,
                        outcome: d.outcome,
                        reason: d.reason,
                    })
                    .collect(),
            })
            .collect();
        Ok(Traces { traces })
    }
}

fn printable(value: &str) -> String {
    value.chars().filter(|c| !c.is_control()).collect()
}

/// Format tracker status for a terminal.
pub fn format_queues(output: &Queues) -> String {
    if output.trackers.is_empty() {
        return "No configured library trackers.".to_owned();
    }
    output
        .trackers
        .iter()
        .map(|t| {
            format!(
                "{}  pending={}  failed={}  conflicts={}  last sync={}",
                printable(&t.plugin_id),
                t.pending_outbox_items,
                t.failed_outbox_items,
                t.open_conflicts,
                t.last_successful_sync_at
                    .as_deref()
                    .unwrap_or("not reported")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Format playback traces with their decision history.
pub fn format_traces(output: &Traces) -> String {
    if output.traces.is_empty() {
        return "No playback traces recorded.".to_owned();
    }
    let mut lines = Vec::new();
    for trace in &output.traces {
        lines.push(format!(
            "{}  {}  {}  source={}  worker={}",
            printable(&trace.trace_id),
            trace.evaluated_at.as_deref().unwrap_or("-"),
            trace.selected_mode,
            printable(&trace.selected_source_plugin_id),
            printable(&trace.transform_worker_plugin_id)
        ));
        for decision in &trace.decisions {
            lines.push(format!(
                "  {}  {}  {}  {}",
                printable(&decision.step),
                printable(&decision.candidate_id),
                printable(&decision.outcome),
                printable(&decision.reason)
            ));
        }
    }
    lines.join("\n")
}
