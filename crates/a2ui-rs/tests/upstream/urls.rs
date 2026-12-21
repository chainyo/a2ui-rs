use a2ui_rs::basic_catalog::register_open_url;
use a2ui_rs::resolution::LocalFunctions;
use a2ui_rs::routing::{ActionDispatchOptions, EvaluationState, MountedNode, RoutingSession};
use a2ui_rs::rpc::RpcHandler;
use a2ui_rs::validation::MessageProcessor;
use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::{Case, TestError};
use a2ui_rs::catalog::Catalog;
use a2ui_rs::url_policy::{UrlContext, UrlPolicy, redact};
use serde_json::{Value, json};

fn text(value: &Value) -> Result<&str, TestError> {
    value
        .as_str()
        .ok_or_else(|| format!("expected string, got {value}").into())
}

const ENCODE: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

fn policy(spec: &Value) -> Result<UrlPolicy, TestError> {
    let mut policy = match text(&spec["type"])? {
        "allowlist" => UrlPolicy::allowlist(),
        "permissive" => UrlPolicy::default(),
        other => return Err(format!("unknown policy {other}").into()),
    };
    for (name, mode) in [
        ("media", UrlContext::Media),
        ("navigation", UrlContext::Navigation),
        ("embed", UrlContext::Embed),
    ] {
        for host in spec[name].as_array().into_iter().flatten() {
            policy.allow_host(mode, text(host)?)?;
        }
    }
    for context in spec["allowHttp"].as_array().into_iter().flatten() {
        policy.allow_http(serde_json::from_value(context.clone())?);
    }
    for context in spec["allowRelative"].as_array().into_iter().flatten() {
        policy.allow_relative(serde_json::from_value(context.clone())?)?;
    }
    for kind in spec["allowedMediaDataTypes"]
        .as_array()
        .into_iter()
        .flatten()
    {
        policy.allow_media_data_type(text(kind)?)?;
    }
    if let Some(rewrite) = spec.get("rewrite") {
        let mut prefixes = std::collections::BTreeMap::new();
        for (name, config) in rewrite.as_object().ok_or("missing rewrites")? {
            prefixes.insert(
                serde_json::from_value::<UrlContext>(json!(name))?,
                text(&config["prefix"])?.to_owned(),
            );
        }
        policy.set_rewrite(move |mode, input| {
            let Some(prefix) = prefixes.get(&mode).filter(|_| {
                input.split_once(':').is_some_and(|(scheme, _)| {
                    scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
                })
            }) else {
                return Some(input.to_owned());
            };
            Some(format!(
                "{prefix}{}",
                percent_encoding::utf8_percent_encode(input, ENCODE)
            ))
        });
    }
    Ok(policy)
}

pub(super) fn execute(upstream: &Path, case: &Case) -> Result<(), TestError> {
    let common = serde_json::from_slice(&fs::read(
        upstream.join("specification/v1_0/json/common_types.json"),
    )?)?;
    if case.action == "url_policy_resolution" {
        return resolution(upstream, case, &common);
    }
    let rules = case
        .policy
        .as_object()
        .map(|_| policy(&case.policy))
        .transpose()?;
    if case.steps.is_empty() {
        return Err("no URL checks".into());
    }
    for (index, step) in case.steps.iter().enumerate() {
        let (actual, expected) = match case.action.as_str() {
            "url_policy_check" => (
                json!(rules.as_ref().ok_or("missing policy")?.check(
                    serde_json::from_value(step["context"].clone())?,
                    text(&step["url"])?
                )),
                "expect",
            ),
            "url_redact" => (json!(redact(text(&step["url"])?)), "expect"),
            "url_policy_entries" => (
                json!(
                    UrlPolicy::allowlist()
                        .allow_host(UrlContext::Media, text(&step["entry"])?)
                        .is_ok()
                ),
                "valid",
            ),
            "url_policy_catalog" => (
                json!(Catalog::from_json(step["catalog"].clone(), &common).is_ok()),
                "valid",
            ),
            action => return Err(format!("unsupported URL action {action}").into()),
        };
        if step.get(expected) != Some(&actual) {
            return Err(format!("step {index}: expected {}, got {actual}", step[expected]).into());
        }
    }
    Ok(())
}

fn resolution(upstream: &Path, case: &Case, common: &Value) -> Result<(), TestError> {
    let opened = RefCell::new(Vec::new());
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&warnings);
    let mut rules = policy(&case.policy)?;
    rules.on_warning(move |warning| {
        if let Ok(mut warnings) = sink.lock() {
            warnings.push(json!(warning));
        }
    });
    let mut processor = MessageProcessor::default().with_url_policy(rules);
    let mut functions = LocalFunctions::default();
    let mut documents: Vec<Value> = case
        .catalogs
        .as_ref()
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for path in &case.catalog_paths {
        documents.push(serde_json::from_slice(&fs::read(upstream.join(path))?)?);
    }
    for document in documents {
        let catalog = Catalog::from_json(document, common)?;
        register_open_url(&mut functions, catalog.id(), |url| {
            opened.borrow_mut().push(url.to_owned());
            Ok(())
        });
        processor.add_catalog(catalog)?;
    }
    let mut session = RoutingSession::new(RpcHandler::new(processor), functions);
    session.mount_tree("main");
    let now = Instant::now();
    let first = json!({"messages":case.messages,"expect":case.expect});
    for step in std::iter::once(&first).chain(&case.steps) {
        let expected = &step["expect"];
        if let Some(action) = step.get("dispatchAction") {
            dispatch(&mut session, action, expected, now, &opened)?;
        } else {
            for message in step["messages"].as_array().ok_or("missing messages")? {
                if session
                    .receive(serde_json::from_value(message.clone())?, now)?
                    .is_some()
                {
                    return Err("unexpected response".into());
                }
            }
            let update = session.advance(now, None);
            if !update.errors.is_empty() {
                return Err(format!("unexpected URL resolution error {:?}", update.errors).into());
            }
        }
        let observed = std::mem::take(&mut *warnings.lock().map_err(|_| "warning channel failed")?);
        if let Some(wanted) = expected.get("warnings") {
            diagnostics(wanted, observed)?;
        }
        if let Some(components) = expected["components"].as_object() {
            let snapshot = session
                .processor()
                .resolve_components("main", &LocalFunctions::default())?
                .ok_or("no snapshot")?;
            let mut snapshots = std::collections::BTreeMap::new();
            let mut pending = vec![&snapshot];
            while let Some(item) = pending.pop() {
                snapshots.insert(&item.id, item);
                pending.extend(&item.children);
            }
            for (id, props) in components {
                let mounted = node(&session, "main", id)?;
                let saved = snapshots.get(id).ok_or("missing snapshot component")?;
                for (key, wanted) in props.as_object().ok_or("invalid expected props")? {
                    let actual = mounted.properties.get(key).map(|property| &property.value);
                    if actual != Some(wanted) || saved.properties.get(key) != Some(wanted) {
                        return Err(format!("unexpected {id}.{key}: mounted {actual:?}, snapshot {:?}, expected {wanted}",saved.properties.get(key)).into());
                    }
                }
            }
            warnings
                .lock()
                .map_err(|_| "warning channel failed")?
                .clear();
        }
    }
    Ok(())
}

fn dispatch(
    session: &mut RoutingSession<'_>,
    action: &Value,
    expected: &Value,
    now: Instant,
    opened: &RefCell<Vec<String>>,
) -> Result<(), TestError> {
    let surface = text(&action["surfaceId"])?;
    let id = node(session, surface, text(&action["componentId"])?)?.id;
    let evaluation = session.dispatch_node_action(
        surface,
        id,
        "action",
        ActionDispatchOptions {
            timestamp: "2026-01-01T00:00:00Z".into(),
            metadata: None,
            user_activated: action["userActivation"].as_bool().unwrap_or(true),
        },
    )?;
    let update = session.advance(now, None);
    let errors = match session.status(evaluation) {
        Some(EvaluationState::Failed(error)) => {
            if update.errors.len() != 1 {
                return Err("missing action error".into());
            }
            let wire = serde_json::to_value(&update.errors[0])?;
            if error.code == "URL_BLOCKED"
                && (wire["error"]["code"] != "EXECUTION_ERROR"
                    || wire["error"]["message"] != error.message)
            {
                return Err("invalid wire error for blocked URL".into());
            }
            vec![
                json!({"surfaceId":wire["error"]["surfaceId"],"code":error.code,"message":error.message}),
            ]
        }
        Some(EvaluationState::Ready(_)) if update.errors.is_empty() => Vec::new(),
        state => return Err(format!("unexpected dispatch result {state:?}").into()),
    };
    diagnostics(expected.get("errors").unwrap_or(&json!([])), errors)?;
    let actual = json!(opened.take());
    if expected.get("openedUrls").unwrap_or(&json!([])) != &actual {
        return Err(format!("unexpected opened URLs {actual}").into());
    }
    Ok(())
}

fn node<'a>(
    session: &'a RoutingSession<'_>,
    surface: &str,
    id: &str,
) -> Result<&'a MountedNode, TestError> {
    let tree = session.node_tree(surface).ok_or("missing tree")?;
    let mut pending = vec![tree.root().ok_or("missing root")?];
    while let Some(next) = pending.pop() {
        let node = tree.node(next).ok_or("missing node")?;
        if node.component_id == id {
            return Ok(node);
        }
        pending.extend(node.children.iter().map(|child| child.id));
    }
    Err(format!("missing component {id}").into())
}

fn diagnostics(expected: &Value, mut observed: Vec<Value>) -> Result<(), TestError> {
    for wanted in expected.as_array().ok_or("invalid diagnostics")? {
        let pattern = wanted
            .get("message")
            .map(|v| fancy_regex::Regex::new(v.as_str().unwrap_or_default()))
            .transpose()?;
        let index = observed
            .iter()
            .position(|event| {
                ["surfaceId", "code"]
                    .iter()
                    .all(|key| wanted.get(key).is_none_or(|v| v == &event[key]))
                    && pattern.as_ref().is_none_or(|re| {
                        event["message"]
                            .as_str()
                            .is_some_and(|message| re.is_match(message).unwrap_or(false))
                    })
            })
            .ok_or_else(|| format!("missing {wanted} in {observed:?}"))?;
        observed.swap_remove(index);
    }
    if !observed.is_empty() {
        return Err(format!("unexpected diagnostics {observed:?}").into());
    }
    Ok(())
}
