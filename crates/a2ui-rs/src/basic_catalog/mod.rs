//! Local functions for the A2UI v1.0 Basic Catalog.

use serde_json::{Value, json};
use url::Url;

use crate::protocol::JsonObject;
use crate::resolution::{LocalFunctions, to_boolean};

mod formatting;
mod regex;

pub use formatting::{FormattingOptions, FormattingOptionsError, register_formatting_functions};

/// Registers the `openUrl` action for a loaded v1.0 Basic Catalog.
///
/// The callback receives a parsed, absolute HTTP, HTTPS, mailto, or tel URL.
/// Call `RoutingSession::advance` during the user gesture to run the callback.
/// Return an error from the callback if the host cannot open the URL.
pub fn register_open_url<'a>(
    functions: &mut LocalFunctions<'a>,
    catalog_id: &str,
    open: impl Fn(&str) -> Result<(), String> + 'a,
) {
    functions.insert_action(catalog_id, "openUrl", move |args, _| {
        let input = args
            .get("url")
            .and_then(Value::as_str)
            .ok_or("openUrl requires a URL")?;
        let url = Url::parse(input).map_err(|error| format!("Invalid openUrl URL: {error}"))?;
        if !matches!(url.scheme(), "http" | "https" | "mailto" | "tel") {
            return Err("openUrl does not allow this URL scheme".into());
        }
        open(url.as_str())?;
        Ok(Value::Null)
    });
}

/// Registers the Basic Catalog validators and boolean functions.
///
/// Supply the ID of the loaded v1.0 Basic Catalog.
pub fn register_validation_functions(functions: &mut LocalFunctions<'_>, catalog_id: &str) {
    functions.insert(catalog_id, "required", |args| {
        let valid = match args.get("value") {
            None | Some(Value::Null) => false,
            Some(Value::String(value)) => !value.is_empty(),
            Some(Value::Array(items)) => !items.is_empty(),
            Some(_) => true,
        };
        Ok(json!({"valid": valid}))
    });
    functions.insert(catalog_id, "email", |args| {
        let value = args["value"].as_str().ok_or("Expected an email string")?;
        Ok(if is_email(value) {
            json!({"valid": true})
        } else {
            json!({
                "valid": false,
                "code": "INVALID_EMAIL",
                "severity": "error",
                "message": "Please enter a valid email address (e.g. user@example.com).",
            })
        })
    });
    functions.insert_numeric(catalog_id, "numeric", |args| {
        let valid = args["value"]
            .as_f64()
            .is_some_and(|value| within_bounds(value, args));
        Ok(json!({"valid": valid}))
    });
    functions.insert(catalog_id, "length", |args| {
        let count = match args.get("value") {
            Some(Value::String(value)) => value.chars().count(),
            Some(Value::Array(items)) => items.len(),
            _ => return Err("Expected a string or array".to_owned()),
        };
        #[expect(
            clippy::cast_precision_loss,
            reason = "The item count for an array or string fits in the exact integer range on supported systems"
        )]
        let length = count as f64;
        Ok(json!({"valid": within_bounds(length, args)}))
    });
    functions.insert(catalog_id, "regex", |args| {
        let value = args["value"].as_str().ok_or("Expected a string")?;
        let pattern = args["pattern"].as_str().ok_or("Expected a regex pattern")?;
        let valid = regex::matches(pattern, value).map_err(|error| error.to_string())?;
        Ok(json!({"valid": valid}))
    });
    functions.insert(catalog_id, "and", |args| {
        Ok(Value::Bool(boolean_values(args)?.iter().all(to_boolean)))
    });
    functions.insert(catalog_id, "or", |args| {
        Ok(Value::Bool(boolean_values(args)?.iter().any(to_boolean)))
    });
    functions.insert(catalog_id, "not", |args| {
        let value = args.get("value").ok_or("Expected a boolean value")?;
        Ok(Value::Bool(!to_boolean(value)))
    });
}

fn within_bounds(value: f64, args: &JsonObject) -> bool {
    args.get("min")
        .and_then(Value::as_f64)
        .is_none_or(|min| value >= min)
        && args
            .get("max")
            .and_then(Value::as_f64)
            .is_none_or(|max| value <= max)
}

fn boolean_values(args: &JsonObject) -> Result<&[Value], String> {
    args["values"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "Expected a list of boolean values".to_owned())
}

fn is_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    let Some((host, suffix)) = domain.rsplit_once('.') else {
        return false;
    };
    !local.is_empty()
        && !host.is_empty()
        && suffix.len() >= 2
        && local
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._%+-".contains(&byte))
        && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte))
        && suffix.bytes().all(|byte| byte.is_ascii_alphabetic())
}
