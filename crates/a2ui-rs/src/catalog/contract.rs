use super::{CatalogError, entries, invalid};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The return type that a catalog function declares.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ReturnType {
    /// A string.
    String,
    /// A number.
    Number,
    /// A Boolean value.
    Boolean,
    /// A list of values.
    Array,
    /// A JSON object.
    Object,
    /// The result of a validation check.
    ValidationResult,
    /// Any JSON value.
    Any,
    /// No result.
    Void,
}

/// The roles that can call a catalog function.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AllowedCallers {
    /// Only the renderer can call the function.
    #[default]
    RendererOnly,
    /// Only the agent can call the function.
    AgentOnly,
    /// Either role can call the function.
    RendererOrAgent,
}

/// The declared interface of a catalog function.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FunctionDefinition {
    /// The result type.
    pub return_type: ReturnType,
    /// The roles that can call the function.
    #[serde(default)]
    pub allowed_callers: AllowedCallers,
    /// The function requires a user gesture.
    #[serde(default)]
    pub requires_user_activation: bool,
    /// The remaining schema and annotations.
    #[serde(flatten)]
    pub schema: serde_json::Map<String, Value>,
}

pub(super) fn compatible(version: &Value) -> bool {
    let Some(value) = version.as_str() else {
        return false;
    };
    let value = value.strip_prefix('v').unwrap_or(value);
    let valid_suffix = |suffix: &str, prerelease: bool| {
        suffix.split('.').all(|part| {
            !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !(prerelease
                    && part.len() > 1
                    && part.starts_with('0')
                    && part.bytes().all(|b| b.is_ascii_digit()))
        })
    };
    let (value, build) = value
        .split_once('+')
        .map_or((value, None), |(v, b)| (v, Some(b)));
    let (value, pre) = value
        .split_once('-')
        .map_or((value, None), |(v, p)| (v, Some(p)));
    if build.is_some_and(|s| !valid_suffix(s, false)) || pre.is_some_and(|s| !valid_suffix(s, true))
    {
        return false;
    }
    value == "1.0"
        || value.strip_prefix("1.0.").is_some_and(|patch| {
            !patch.is_empty()
                && (patch == "0" || !patch.starts_with('0'))
                && patch.bytes().all(|b| b.is_ascii_digit())
        })
}

fn allowed_reference(reference: &str) -> bool {
    matches!(
        reference.strip_prefix("common_types.json#/$defs/"),
        Some(
            "ComponentId"
                | "Child"
                | "ChildList"
                | "DynamicString"
                | "DynamicNumber"
                | "DynamicBoolean"
                | "DynamicStringList"
                | "DynamicValue"
                | "AccessibilityAttributes"
                | "CheckRule"
                | "Checkable"
                | "Action"
                | "DataBinding"
                | "FunctionCall"
        )
    )
}

pub(super) fn validate(document: &Value) -> Result<(), CatalogError> {
    for (name, value) in document
        .as_object()
        .ok_or_else(|| invalid("Invalid catalog"))?
    {
        match name.as_str() {
            "components" | "functions" | "$defs" | "metadata" => (),
            "$schema" | "$id" | "protocolVersion" | "title" | "description" | "catalogId"
            | "instructions"
                if value.is_string() => {}
            _ => return Err(invalid(format!("Invalid catalog field '{name}'"))),
        }
    }
    if let Some(defs) = document.get("$defs")
        && (defs.get("anyComponent").is_none() || defs.get("anyFunction").is_none())
    {
        return Err(invalid(
            "Catalog $defs must include anyComponent and anyFunction",
        ));
    }
    references(document)?;
    components(document)?;
    functions(document)
}

fn references(document: &Value) -> Result<(), CatalogError> {
    for group in ["components", "functions", "$defs"] {
        for (name, entry) in entries(document, group)? {
            for node in super::schema_nodes(entry) {
                if group == "$defs" && node["properties"]["component"].get("const").is_some() {
                    return Err(invalid(format!("Invalid leaf definition '{name}'")));
                }
                for key in ["$ref", "$dynamicRef"] {
                    if let Some(reference) = node[key].as_str() {
                        let local = match (group, name.as_str()) {
                            ("$defs", "anyComponent") => reference.starts_with("#/components/"),
                            ("$defs", "anyFunction") => reference.starts_with("#/functions/"),
                            _ => reference.strip_prefix("#/$defs/").is_some_and(|target| {
                                !matches!(target, "anyComponent" | "anyFunction")
                                    && !target.contains('/')
                            }),
                        };
                        if !local && !allowed_reference(reference) {
                            return Err(invalid(format!("Unsupported {key}: {reference}")));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn components(document: &Value) -> Result<(), CatalogError> {
    for (name, component) in entries(document, "components")? {
        if name == "Surface" {
            return Err(invalid("Surface is reserved"));
        }
        let mut body = component;
        if let Some(parts) = component["allOf"].as_array() {
            let is_trait = |s: &Value| {
                s["$ref"] == "common_types.json#/$defs/Checkable"
                    && s.as_object().is_some_and(|fields| fields.len() == 1)
            };
            match parts.as_slice() {
                [check] if is_trait(check) => (),
                [check, fields] if is_trait(check) && component.get("properties").is_none() => {
                    body = fields;
                }
                [fields, check] if is_trait(check) && component.get("properties").is_none() => {
                    body = fields;
                }
                _ => return Err(invalid(format!("Invalid allOf for component '{name}'"))),
            }
        }
        if [component, body]
            .iter()
            .any(|part| part.get("oneOf").is_some() || part.get("anyOf").is_some())
            || (!std::ptr::eq(body, component) && body.get("allOf").is_some())
            || body["type"] != "object"
            || body["properties"]["component"]["const"] != name.as_str()
            || !body["required"]
                .as_array()
                .is_some_and(|keys| keys.iter().any(|v| v == "component"))
        {
            return Err(invalid(format!(
                "Invalid component definition for '{name}'"
            )));
        }
    }
    Ok(())
}

fn functions(document: &Value) -> Result<(), CatalogError> {
    for (name, function) in entries(document, "functions")? {
        serde_json::from_value::<FunctionDefinition>(function.clone())
            .map_err(|error| invalid(format!("Invalid function '{name}': {error}")))?;
        if function.get("allOf").is_some()
            || function["type"] != "object"
            || function["properties"]["@call"]["const"] != name.as_str()
            || !function["required"]
                .as_array()
                .is_some_and(|keys| keys.iter().any(|v| v == "@call"))
            || function["properties"].as_object().is_some_and(|keys| {
                keys.keys()
                    .any(|key| !matches!(key.as_str(), "args" | "@call"))
            })
        {
            return Err(invalid(format!(
                "Invalid function discriminator for '{name}'"
            )));
        }
    }
    Ok(())
}
