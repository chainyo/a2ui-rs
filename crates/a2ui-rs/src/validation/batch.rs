use super::{
    AgentToRendererMessage, MAX_PAYLOAD_DEPTH, ProcessError, ValidationConfig, ValidationError,
    validate_nesting, validate_path,
};
use jsonschema::paths::Location;
use serde_json::Value;

pub(super) fn decode(
    input: &Value,
    config: Option<ValidationConfig>,
) -> Result<Vec<AgentToRendererMessage>, ProcessError> {
    let mut messages = Vec::new();
    extract(input, 0, config, &mut messages)?;
    Ok(messages)
}

fn extract(
    value: &Value,
    depth: usize,
    config: Option<ValidationConfig>,
    messages: &mut Vec<AgentToRendererMessage>,
) -> Result<(), ProcessError> {
    let index = messages.len();
    let rejected = |source| ProcessError::Validation { index, source };
    if depth > MAX_PAYLOAD_DEPTH {
        return Err(rejected(ValidationError::PayloadDepth));
    }
    match value {
        Value::Null => (),
        Value::Array(values) => {
            if depth == MAX_PAYLOAD_DEPTH {
                return Err(rejected(ValidationError::PayloadDepth));
            }
            for item in values {
                extract(item, depth + 1, config, messages)?;
            }
        }
        Value::Object(object) if object.contains_key("messages") => {
            for (key, sibling) in object {
                if key != "messages" {
                    let field = Location::new().join(key.as_str());
                    validate_path(key, sibling, &field).map_err(rejected)?;
                    validate_nesting(sibling, field, depth + 1, ValidationError::PayloadDepth)
                        .map_err(rejected)?;
                }
            }
            let items = &object["messages"];
            if !items.is_array() {
                return Err(ProcessError::InvalidBatch);
            }
            extract(items, depth + 1, config, messages)?;
        }
        _ => {
            // Check the depth before cloning the input for Serde.
            // Error paths start at the operation body.
            if let Some(envelope) = value.as_object() {
                for body in envelope.values() {
                    validate_nesting(body, Location::new(), 1, ValidationError::PayloadDepth)
                        .map_err(rejected)?;
                }
            }
            let mut input = value.clone();
            if config == Some(ValidationConfig::RELAXED)
                && let Some(create) = input
                    .get_mut("createSurface")
                    .and_then(Value::as_object_mut)
            {
                create.remove("theme");
            }
            messages.push(
                serde_json::from_value(input)
                    .map_err(|source| ProcessError::Envelope { index, source })?,
            );
        }
    }
    Ok(())
}
