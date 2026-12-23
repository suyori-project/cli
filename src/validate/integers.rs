//! JSON Schema treats 100.0 as an integer. Core deserializes these settings
//! into integer types and rejects floats, including exponent notation.
//! Keep plugin-specific config opaque. Its schema belongs to the plugin.

use serde_json::Value;

pub(super) fn check(doc: &Value, errors: &mut Vec<String>) {
    // The embedded schema already checks required values, types, and bounds.
    // Report only representations or machine limits it cannot express.
    let mut unsigned = |value: &Value, path: &str, max: u64| {
        if value.is_f64() {
            errors.push(format!(
                "semantic: {path} requires integer notation without a decimal point or exponent"
            ));
        } else if value.as_u64().is_some_and(|n| n > max) {
            errors.push(format!("semantic: {path} must not exceed {max}"));
        }
    };
    for pointer in [
        "/database/postgres/max_connections",
        "/infrastructure/client_transport/heartbeat_seconds",
        "/media_relay/ticket_ttl_seconds",
        "/media_relay/revocation/heartbeat_seconds",
        "/media_relay/revocation/staleness_window_seconds",
        "/media_relay/revocation/replay_buffer_size",
        "/identity/session_ttl_seconds",
        "/library_sync/poll_interval_seconds",
        "/metadata/cache_ttl_seconds",
        "/metadata/stale_while_revalidate_seconds",
        "/prewarm_threshold_percent",
    ] {
        if let Some(value) = doc.pointer(pointer) {
            unsigned(value, pointer, u64::MAX);
        }
    }
    if let Some(roles) = doc
        .pointer("/identity/rbac/roles")
        .and_then(Value::as_object)
    {
        for fields in roles.values() {
            unsigned(
                &fields["max_profiles"],
                "identity.rbac.roles[*].max_profiles",
                u64::MAX,
            );
        }
    }
    if let Some(plugins) = doc["plugins"].as_array() {
        for (index, plugin) in plugins.iter().enumerate() {
            for field in ["timeout_ms", "max_concurrency"] {
                unsigned(
                    &plugin[field],
                    &format!("plugins[{index}].{field}"),
                    u64::MAX,
                );
            }
            let breaker = &plugin["circuit_breaker"];
            unsigned(
                &breaker["failure_threshold"],
                &format!("plugins[{index}].circuit_breaker.failure_threshold"),
                u64::from(u32::MAX),
            );
            unsigned(
                &breaker["cooldown_seconds"],
                &format!("plugins[{index}].circuit_breaker.cooldown_seconds"),
                u64::MAX,
            );
        }
    }
    if let Some(policies) = doc["delivery_policies"].as_object() {
        for policy in policies.values() {
            for field in [
                "max_concurrent_transforms",
                "max_video_bitrate_kbps",
                "max_failover_attempts",
                "resolution_deadline_ms",
            ] {
                unsigned(
                    &policy[field],
                    &format!("delivery_policies[*].{field}"),
                    u64::from(u32::MAX),
                );
            }
        }
    }
    if let Some(profiles) = doc["ranking_profiles"].as_object() {
        for profile in profiles.values() {
            for field in [
                "max_size_bytes",
                "min_episode_size_bytes",
                "max_episode_size_bytes",
                "min_bitrate_kbps",
                "max_bitrate_kbps",
                "discovery_cache_ttl_seconds",
            ] {
                unsigned(
                    &profile[field],
                    &format!("ranking_profiles[*].{field}"),
                    u64::MAX,
                );
            }
            if let Some(budgets) = profile["indexer_budgets"].as_object() {
                for budget in budgets.values() {
                    unsigned(
                        &budget["timeout_ms"],
                        "ranking_profiles[*].indexer_budgets[*].timeout_ms",
                        u64::MAX,
                    );
                }
            }
        }
    }
}
