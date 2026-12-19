//! Cross-reference checks for the server's declarative playback policy selectors.

use serde_json::Value;

pub(super) fn check_bindings(doc: &Value, errors: &mut Vec<String>) {
    if let Some(variants) = doc.get("client_variants").and_then(Value::as_array) {
        for (index, item) in variants.iter().enumerate() {
            check_policy(doc, item, &format!("client_variants[{index}]"), errors);
        }
    }
    if let Some(profiles) = doc
        .get("profile_policy_overrides")
        .and_then(Value::as_object)
    {
        for (id, item) in profiles {
            check_policy(
                doc,
                item,
                &format!("profile_policy_overrides[{id}]"),
                errors,
            );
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
            errors.push(format!(
                "semantic: {path} references unknown {field} '{name}'"
            ));
        }
    }
}
