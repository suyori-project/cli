//! Validation against trusted, embedded schemas.

use jsonschema::error::{ValidationError, ValidationErrorKind};
use serde_json::Value;

use crate::CliError;

/// Compile and run a Draft 2020-12 JSON Schema validator against `doc`.
pub(crate) fn validate_against_schema(
    doc: &Value,
    schema_name: &'static str,
    schema_raw: &'static str,
) -> Result<Vec<String>, CliError> {
    let schema_value: Value =
        serde_json::from_str(schema_raw).map_err(|err| CliError::SchemaCompile {
            schema: schema_name,
            message: err.to_string(),
        })?;

    let validator = jsonschema::draft202012::options()
        .should_validate_formats(true)
        .build(&schema_value)
        .map_err(|err| CliError::SchemaCompile {
            schema: schema_name,
            message: err.to_string(),
        })?;

    let mut errors: Vec<_> = validator.iter_errors(doc).map(diagnostic).collect();
    errors.sort();
    Ok(errors)
}

fn diagnostic(err: ValidationError<'_>) -> String {
    // Instance paths can include arbitrary map keys. Follow the embedded
    // schema's evaluation path instead, retaining fields across references.
    let mut path = String::new();
    let mut parts = err.evaluation_path().as_str().split('/').peekable();
    while let Some(part) = parts.next() {
        match part {
            "properties" => {
                if let Some(field) = parts.next() {
                    path.push('/');
                    path.push_str(field);
                }
            }
            "additionalProperties" | "items" if parts.peek().is_some() => path.push_str("/*"),
            _ => {}
        }
    }
    // The missing property comes from the schema's required list.
    if let ValidationErrorKind::Required {
        property: Value::String(field),
    } = err.kind()
    {
        path.push('/');
        path.push_str(field);
    }
    if path.is_empty() {
        path.push_str("<root>");
    }
    let rule = err.kind().keyword();
    let detail = match err.kind() {
        ValidationErrorKind::Minimum { limit } | ValidationErrorKind::Maximum { limit } => {
            format!("{rule} {limit}")
        }
        ValidationErrorKind::MinItems { limit }
        | ValidationErrorKind::MaxItems { limit }
        | ValidationErrorKind::MinLength { limit }
        | ValidationErrorKind::MaxLength { limit } => format!("{rule} {limit}"),
        ValidationErrorKind::Format { format } => format!("{rule} {format}"),
        ValidationErrorKind::AdditionalProperties { .. } => {
            "unexpected property (additionalProperties)".to_owned()
        }
        ValidationErrorKind::PropertyNames { .. } => {
            "invalid property name (propertyNames)".to_owned()
        }
        _ => rule.to_owned(),
    };
    format!("schema[{path}]: {detail}")
}
