use std::collections::BTreeSet;

use jsonschema::paths::Location;
use percent_encoding::percent_decode_str;
use serde_json::Value;

use super::{Catalog, CatalogError, invalid};
use crate::url_policy::{UrlContext, UrlPolicy};

const MARK: &str = "x-a2ui-url-context";

fn context(schema: &Value) -> Result<Option<UrlContext>, CatalogError> {
    match schema.get(MARK).map(Value::as_str) {
        None | Some(Some("none")) => Ok(None),
        Some(Some("media")) => Ok(Some(UrlContext::Media)),
        Some(Some("navigation")) => Ok(Some(UrlContext::Navigation)),
        Some(Some("embed")) => Ok(Some(UrlContext::Embed)),
        _ => Err(invalid("Invalid URL context")),
    }
}

fn reference<'a>(document: &'a Value, schema: &Value) -> Option<(&'a Value, bool)> {
    let raw = schema.get("$ref")?.as_str()?.strip_prefix('#')?;
    let path = percent_decode_str(raw).decode_utf8().ok()?;
    Some((document.pointer(&path)?, path.starts_with("/$defs/")))
}

fn valid_kind(kind: &Value, allow_array: bool) -> bool {
    let valid = |v: &Value| v == "string" || (allow_array && v == "array");
    valid(kind) || kind.as_array().is_some_and(|kinds| kinds.iter().any(valid))
}

fn check_kind(document: &Value, schema: &Value, allow_array: bool) -> Result<(), CatalogError> {
    let mut node = schema;
    let mut visited = BTreeSet::new();
    while visited.insert(std::ptr::from_ref(node)) {
        if node
            .get("type")
            .is_some_and(|kind| !valid_kind(kind, allow_array))
        {
            return Err(invalid(
                "URL context requires a string or an array of strings",
            ));
        }
        if allow_array && let Some(item) = node.get("items") {
            check_kind(document, item, false)?;
        }
        let Some((target, _)) = reference(document, node) else {
            break;
        };
        node = target;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Component,
    Union,
    Property,
    Unsupported,
}

pub(super) fn validate(document: &Value) -> Result<bool, CatalogError> {
    let mut pending = Vec::new();
    for (key, value) in document.as_object().into_iter().flatten() {
        match key.as_str() {
            "components" | "$defs" | "functions" => {
                for (name, node) in value.as_object().into_iter().flatten() {
                    let place = match key.as_str() {
                        "components" => Place::Component,
                        "$defs" if matches!(name.as_str(), "anyComponent" | "anyFunction") => {
                            Place::Union
                        }
                        "$defs" => Place::Property,
                        _ => Place::Unsupported,
                    };
                    pending.push((node, place));
                }
            }
            MARK => return Err(invalid("A catalog cannot have a URL context")),
            _ => pending.push((value, Place::Unsupported)),
        }
    }
    let mut seen = BTreeSet::new();
    let mut marked = false;
    while let Some((schema, place)) = pending.pop() {
        if !seen.insert((std::ptr::from_ref(schema), place)) {
            continue;
        }
        if let Some(items) = schema.as_array() {
            pending.extend(items.iter().map(|item| (item, place)));
            continue;
        }
        let Some(fields) = schema.as_object() else {
            continue;
        };
        if context(schema)?.is_some() {
            if place != Place::Property {
                return Err(invalid("Unsupported URL context location"));
            }
            check_kind(document, schema, true)?;
            marked = true;
        }
        let supported = matches!(place, Place::Component | Place::Property);
        if let Some((target, local)) = reference(document, schema) {
            if local && supported {
                pending.push((target, place));
            } else if place != Place::Union || local {
                // The catalog unions list entries that the loader checks separately.
                pending.push((target, Place::Unsupported));
            }
        }
        for (key, child) in fields {
            match key.as_str() {
                "properties" if supported => {
                    pending.extend(
                        child
                            .as_object()
                            .into_iter()
                            .flatten()
                            .map(|(_, v)| (v, Place::Property)),
                    );
                }
                "allOf" | "anyOf" | "oneOf" => pending.push((child, place)),
                "items" | "additionalProperties" if supported => {
                    pending.push((child, Place::Property));
                }
                _ => pending.push((child, Place::Unsupported)),
            }
        }
    }
    Ok(marked)
}

type Schemas<'a> = Vec<&'a Value>;

fn expand<'a>(doc: &'a Value, mut pending: Schemas<'a>) -> Schemas<'a> {
    let mut seen = BTreeSet::new();
    let mut nodes = Vec::new();
    while let Some(node) = pending.pop() {
        if !seen.insert(std::ptr::from_ref(node)) {
            continue;
        }
        nodes.push(node);
        if let Some((target, true)) = reference(doc, node) {
            pending.push(target);
        }
        for key in ["allOf", "anyOf", "oneOf"] {
            pending.extend(node[key].as_array().into_iter().flatten());
        }
    }
    nodes
}

fn fields<'a>(nodes: &[&'a Value], name: &str) -> Schemas<'a> {
    nodes
        .iter()
        .filter_map(|schema| {
            schema["properties"]
                .get(name)
                .or_else(|| schema.get("additionalProperties").filter(|v| v.is_object()))
        })
        .collect()
}

impl Catalog {
    pub(crate) fn filter_urls(
        &self,
        policy: &UrlPolicy,
        surface: &str,
        component: &str,
        name: &str,
        value: &mut Value,
        report: &mut dyn FnMut(u64) -> bool,
    ) {
        if !self.has_urls {
            return;
        }
        let root = expand(&self.document, vec![self.component_schema(component)]);
        let schemas = fields(&root, name);
        Filter {
            doc: &self.document,
            policy,
            surface,
            report,
        }
        .apply(
            schemas,
            value,
            None,
            policy.has_warning_handler().then(Location::new).as_ref(),
        );
    }
}

struct Filter<'a> {
    doc: &'a Value,
    policy: &'a UrlPolicy,
    surface: &'a str,
    report: &'a mut dyn FnMut(u64) -> bool,
}

impl Filter<'_> {
    fn apply(
        &mut self,
        schemas: Schemas<'_>,
        value: &mut Value,
        parent: Option<UrlContext>,
        path: Option<&Location>,
    ) -> bool {
        if schemas.is_empty() && parent.is_none() {
            return true;
        }
        let nodes = expand(self.doc, schemas);
        let mark = nodes
            .iter()
            .filter_map(|schema| context(schema).ok().flatten())
            .max();
        match value {
            Value::String(input) => {
                if let Some(mode) = mark.max(parent) {
                    if let Some(output) = self.policy.property(
                        self.surface,
                        mode,
                        input,
                        path.map_or("", Location::as_str),
                        self.report,
                    ) {
                        *input = output;
                    } else {
                        *value = Value::Null;
                        return false;
                    }
                }
            }
            Value::Array(values) => {
                let items: Vec<_> = nodes
                    .iter()
                    .filter_map(|schema| schema.get("items"))
                    .collect();
                let mut index = 0;
                values.retain_mut(|item| {
                    let keep = self.apply(
                        items.clone(),
                        item,
                        mark,
                        path.map(|p| p.join(index)).as_ref(),
                    );
                    index += 1;
                    keep
                });
            }
            Value::Object(object) => {
                for (name, item) in object {
                    self.apply(
                        fields(&nodes, name),
                        item,
                        None,
                        path.map(|p| p.join(name.as_str())).as_ref(),
                    );
                }
            }
            _ => {}
        }
        true
    }
}
