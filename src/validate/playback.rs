//! Semantic checks across playback policies and their plugin and client bindings.

use serde_json::Value;
use std::collections::BTreeSet;

pub(super) fn check_bindings(doc: &Value, errors: &mut Vec<String>) {
    check_ranking_profiles(doc, errors);
    if let Some(roles) = doc
        .pointer("/identity/rbac/roles")
        .and_then(Value::as_object)
    {
        for role in roles.values() {
            check_policy(doc, role, "identity.rbac.roles[*]", errors);
        }
    }
    if let Some(variants) = doc.get("client_variants").and_then(Value::as_array) {
        for (index, item) in variants.iter().enumerate() {
            check_policy(doc, item, &format!("client_variants[{index}]"), errors);
        }
    }
    if let Some(profiles) = doc
        .get("profile_policy_overrides")
        .and_then(Value::as_object)
    {
        for item in profiles.values() {
            check_policy(doc, item, "profile_policy_overrides[*]", errors);
        }
    }
}

fn indexer_id(plugin: &Value) -> Option<&str> {
    let categories = plugin.get("categories")?.as_array()?;
    if categories.iter().any(|category| category == "indexer") {
        plugin.get("id")?.as_str()
    } else {
        None
    }
}

fn check_ranking_profiles(doc: &Value, errors: &mut Vec<String>) {
    let Some(profiles) = doc.get("ranking_profiles").and_then(Value::as_object) else {
        return;
    };
    let indexers: BTreeSet<_> = doc
        .get("plugins")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(indexer_id)
        .collect();
    for profile in profiles.values() {
        for (min, max) in [
            ("min_episode_size_bytes", "max_episode_size_bytes"),
            ("min_bitrate_kbps", "max_bitrate_kbps"),
        ] {
            if let (Some(lower), Some(upper)) = (
                profile.get(min).and_then(Value::as_u64),
                profile.get(max).and_then(Value::as_u64),
            ) && lower > upper
            {
                errors.push(format!(
                    "semantic: ranking_profiles[*].{min} must not exceed {max}"
                ));
            }
        }
        if let Some(weights) = profile.get("signal_weights").and_then(Value::as_object)
            && weights
                .values()
                .any(|v| v.is_number() && v.as_i64().and_then(|n| i32::try_from(n).ok()).is_none())
        {
            errors.push(
                "semantic: ranking_profiles[*].signal_weights requires signed 32-bit integers"
                    .to_owned(),
            );
        }
        if let Some(budgets) = profile.get("indexer_budgets").and_then(Value::as_object) {
            for id in budgets.keys() {
                if !indexers.contains(id.as_str()) {
                    errors.push("semantic: ranking_profiles[*].indexer_budgets[*] must refer to a configured indexer".to_owned());
                }
            }
        }
    }
}

fn check_policy(doc: &Value, item: &Value, path: &str, errors: &mut Vec<String>) {
    for (field, definitions) in [
        ("ranking_profile", "ranking_profiles"),
        ("delivery_policy", "delivery_policies"),
    ] {
        if let Some(name) = item.get(field).and_then(Value::as_str)
            && doc
                .get(definitions)
                .and_then(|policies| policies.get(name))
                .is_none()
        {
            errors.push(format!("semantic: {path} references unknown {field}"));
        }
    }
}
