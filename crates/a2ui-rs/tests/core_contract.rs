//! Checks v1.0 contracts across catalog, processor, and routing boundaries.

use std::error::Error;
use std::time::Instant;

use a2ui_rs::catalog::{AllowedCallers, Catalog, ReturnType};
use a2ui_rs::data_model::DataModel;
use a2ui_rs::protocol::{
    AgentCapabilities, RendererCapabilities, RendererToAgent, RendererToAgentMessage,
};
use a2ui_rs::resolution::{DataScope, LocalFunctions};
use a2ui_rs::routing::{
    ActionDispatchOptions, CallContext, HostArgument, HostCall, RoutingSession,
};
use a2ui_rs::rpc::RpcHandler;
use a2ui_rs::validation::{MessageProcessor, ValidationConfig, ValidationError, ValidationLimits};
use serde_json::{Value, json};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

fn catalog() -> Value {
    json!({"catalogId":"demo","protocolVersion":"1.0","components":{
        "Card":{"type":"object","properties":{
            "component":{"const":"Card"},
            "children":{"$ref":"common_types.json#/$defs/ChildList"},
            "rows":{"type":"array","items":{"type":"object","properties":{
                "name":{"$ref":"common_types.json#/$defs/DynamicString"},
                "tap":{"$ref":"common_types.json#/$defs/Action"}
            }}}
        },"required":["component"]}
    },"functions":{"ping":{
        "type":"object","properties":{"@call":{"const":"ping"}},"required":["@call"],
        "allowedCallers":"rendererOrAgent","returnType":"string"
    }}})
}

fn processor() -> Result<MessageProcessor> {
    let mut processor = MessageProcessor::new(ValidationConfig::STREAMING);
    processor.add_catalog(Catalog::from_document(catalog())?)?;
    Ok(processor)
}

fn create() -> Value {
    json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"demo"}})
}

fn components(list: Value) -> Value {
    let mut message = json!({"version":"1.0","updateComponents":{"surfaceId":"main"}});
    message["updateComponents"]["components"] = list;
    message
}

#[test]
fn catalog_documents_check_versions_discriminators_and_references() -> Result {
    let loaded = Catalog::from_document(catalog())?;
    let function = loaded
        .function_definition("ping")
        .ok_or("missing interface")?;
    assert_eq!(function.allowed_callers, AllowedCallers::RendererOrAgent);
    assert_eq!(function.return_type, ReturnType::String);
    for version in ["1.0", "1.0.0", "v1.0.3", "1.0.2-rc.1+build"] {
        let mut document = catalog();
        document["protocolVersion"] = json!(version);
        Catalog::from_document(document)?;
    }
    for (field, bad) in [
        ("/protocolVersion", json!("1.1")),
        ("/protocolVersion", json!("1.0.01")),
        ("/protocolVersion", json!("1.0.1-01")),
        (
            "/components/Card/properties/component/const",
            json!("Label"),
        ),
        ("/components/Card/required", json!(["rows"])),
        (
            "/components/Card/properties/children/$ref",
            json!("common_types.json#/$defs/Surface"),
        ),
        ("/functions/ping/properties/@call/const", json!("pong")),
        ("/functions/ping/returnType", json!("integer")),
    ] {
        let mut document = catalog();
        *document.pointer_mut(field).ok_or("missing test field")? = bad;
        assert!(Catalog::from_document(document).is_err(), "{field}");
    }
    let mut document = catalog();
    document["functions"]["ping"]
        .as_object_mut()
        .ok_or("no ping")?
        .remove("returnType");
    assert!(Catalog::from_document(document).is_err());
    let mut document = catalog();
    document["$defs"] = json!({"anyComponent":{"oneOf":[{"$ref":"#/components/Card"}]}});
    assert!(Catalog::from_document(document).is_err());
    let mut document = catalog();
    document["extra"] = json!(true);
    assert!(Catalog::from_document(document).is_err());
    let mut document = catalog();
    document["components"]["Card"]["oneOf"] = json!([{}]);
    assert!(Catalog::from_document(document).is_err());
    let mut document = catalog();
    document["components"]["Card"]["properties"]["size"] =
        json!({"oneOf":[{"type":"string"},{"type":"number"}]});
    Catalog::from_document(document)?;
    Ok(())
}

#[test]
fn capabilities_and_action_time_are_checked_on_the_wire() -> Result {
    let capabilities = processor()?.renderer_capabilities(true);
    assert_eq!(
        serde_json::from_value::<RendererCapabilities>(serde_json::to_value(&capabilities)?)?,
        capabilities
    );
    let agent: AgentCapabilities = serde_json::from_value(json!({"1.0":{}}))?;
    assert!(!agent.v1_0.accepts_inline_catalogs);
    for inline in [Value::Null, json!([42]), json!([{}])] {
        assert!(
            serde_json::from_value::<RendererCapabilities>(
                json!({"1.0":{"supportedCatalogIds":[],"inlineCatalogs":inline}})
            )
            .is_err()
        );
    }
    let mut event = json!({"version":"1.0","action":{"surfaceId":"main","name":"pick","sourceComponentId":"root","context":{},"timestamp":"yesterday"}});
    assert!(serde_json::from_value::<RendererToAgentMessage>(event.clone()).is_err());
    event["action"]["timestamp"] = json!("2026-02-28T15:40:00+02:00");
    let mut message: RendererToAgentMessage = serde_json::from_value(event)?;
    let RendererToAgentMessage::V1(RendererToAgent::Action(action)) = &mut message else {
        return Err("missing action".into());
    };
    action.timestamp = "2026-02-29T15:40:00Z".into();
    assert!(serde_json::to_value(message).is_err());
    Ok(())
}

fn nest(mut value: Value, levels: usize) -> Value {
    for _ in 0..levels {
        value = Value::Array(vec![value]);
    }
    value
}

#[test]
fn wrapper_depth_is_independent_of_each_message_and_siblings_are_checked() -> Result {
    let mut processor = MessageProcessor::new(ValidationConfig::default());
    processor.apply_json(&Value::Null)?;
    let mut message = json!({"version":"1.0","createSurface":{"surfaceId":"deep","dataModel":{"key":nest(json!(1),47)}}});
    processor.apply_json(&nest(json!({"messages":[null,[message]],"trace":"ok"}), 47))?;
    assert!(processor.get("deep").is_some());
    message["createSurface"]["surfaceId"] = json!("overflow");
    message["createSurface"]["dataModel"]["key"] = nest(json!(1), 48);
    for bad in [
        message,
        nest(json!({"messages":[]}), 49),
        nest(json!([]), 50),
        json!({"messages":[],"path":"bad~2"}),
        json!({"messages":[],"info":{"@path":"/bad~"}}),
        json!({"messages":[],"info":nest(json!(1),50)}),
        json!({"version":"1.0","createSurface":{"surfaceId":"bad","dataModel":{"nested":{"@path":"/bad~2"}}}}),
    ] {
        assert!(processor.apply_json(&bad).is_err());
    }
    assert!(processor.get("overflow").is_none());
    let theme = json!({"version":"1.0","createSurface":{"surfaceId":"theme","theme":{}}});
    assert!(processor.apply_json(&theme).is_err());
    processor.apply_json_with_config(&theme, ValidationConfig::RELAXED)?;
    assert!(processor.get("theme").is_some());
    Ok(())
}

#[test]
fn invalid_nested_bindings_identify_the_field_in_the_operation() -> Result {
    let mut processor = processor()?;
    processor.apply_json(&create())?;
    let update = components(json!([{"id":"root","component":"Card","rows":[
        {"name":"first"}, {"name":{"@path":"/bad~2"}}
    ]}]));
    let Err(a2ui_rs::validation::ProcessError::Validation {
        source: json_error, ..
    }) = processor.apply_json(&update)
    else {
        return Err("expected a rejected JSON binding".into());
    };
    let typed_error = processor
        .apply(serde_json::from_value(update)?)
        .err()
        .ok_or("expected a rejected typed binding")?;
    for error in [json_error, typed_error] {
        let reply = serde_json::to_value(error.renderer_error("main"))?;
        assert_eq!(reply["error"]["path"], "/components/0/rows/1/name/@path");
    }
    Ok(())
}

#[test]
fn data_updates_reach_only_related_subscriptions() -> Result {
    let mut data = DataModel::default();
    data.set("/keep", json!(true))?;
    let root = data.subscribe("/")?;
    let parent = data.subscribe("/item")?;
    let exact = data.subscribe("/item/label")?;
    let second = data.subscribe("/item/label")?;
    assert_eq!(root.values().try_recv()?, Some(json!({"keep":true})));
    for subscriber in [&parent, &exact, &second] {
        assert_eq!(subscriber.values().try_recv()?, None);
    }
    data.apply_initial(serde_json::from_value(
        json!({"item":{"label":"A"},"items":2,"missing":null}),
    )?);
    assert_eq!(root.values().try_iter().count(), 2);
    assert_eq!(data.get("/keep")?, Some(&json!(true)));
    for subscriber in [&exact, &second] {
        assert_eq!(subscriber.values().try_recv()?, Some(json!("A")));
    }
    drop(second);
    data.set("/item/label", json!("B"))?;
    assert!(data.set("/item/label/other", json!(3)).is_err());
    assert_eq!(
        exact.values().try_iter().collect::<Vec<_>>(),
        [Some(json!("B"))]
    );
    assert_eq!(parent.values().try_iter().count(), 2);
    data.set("/item", Value::Null)?;
    assert_eq!(exact.values().try_recv()?, None);
    drop(data);
    assert_eq!(
        exact.values().try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    );
    Ok(())
}

#[test]
fn a_stream_boundary_checks_replacements_and_preserves_detached_history() -> Result {
    let mut processor = processor()?;
    processor.apply_json(&create())?;
    processor.validate_complete()?;
    let leaf = json!({"id":"leaf","component":"Card"});
    processor.apply_json(&components(json!([leaf])))?;
    assert!(matches!(
        processor.validate_complete(),
        Err(ValidationError::MissingRoot)
    ));
    let root = |children: Value| json!({"id":"root","component":"Card","children":children});
    processor.apply_json(&components(json!([root(json!(["future", "leaf"]))])))?;
    assert_eq!(
        processor.validate_references("main"),
        [("root".into(), "future".into())]
    );
    assert!(matches!(
        processor.validate_complete(),
        Err(ValidationError::DanglingReference { .. })
    ));
    processor.apply_json(&components(json!([{"id":"future","component":"Card"}])))?;
    processor.validate_complete()?;
    processor.apply_json(&components(json!([root(json!(["future"]))])))?;
    processor.validate_complete()?;
    processor.apply_json(&components(json!([leaf])))?;
    for _ in 0..2 {
        assert!(
            matches!(processor.validate_complete(),Err(ValidationError::Orphan(id)) if id=="leaf")
        );
    }
    processor.acknowledge_changes("main");
    processor.validate_complete()?;
    processor.apply_json(&json!({"version":"1.0","deleteSurface":{"surfaceId":"main"}}))?;
    processor.validate_complete()?;
    Ok(())
}

#[test]
fn limits_apply_before_mutation() -> Result {
    let mut processor = processor()?.with_limits(ValidationLimits {
        root_id: "start".into(),
        max_depth: 0,
        allowed_messages: Some(["createSurface".to_owned(), "updateComponents".to_owned()].into()),
    });
    processor.apply_json(&create())?;
    processor.apply_json(&components(json!([{"id":"start","component":"Card"}])))?;
    processor.validate_complete()?;
    assert_eq!(
        processor
            .resolve_components("main", &LocalFunctions::default())?
            .ok_or("missing snapshot")?
            .id,
        "start"
    );
    assert!(processor.apply_json(&components(json!([{"id":"start","component":"Card","children":["child"]},{"id":"child","component":"Card"}]))).is_err());
    assert!(
        processor
            .apply_json(&json!({"version":"1.0","deleteSurface":{"surfaceId":"main"}}))
            .is_err()
    );
    assert_eq!(
        processor
            .get("main")
            .ok_or("lost surface")?
            .components()
            .len(),
        1
    );
    Ok(())
}
#[test]
fn nested_handles_follow_reordered_rows() -> Result {
    let mut session = RoutingSession::new(RpcHandler::new(processor()?), LocalFunctions::default());
    let now = Instant::now();
    let row =
        |name: &str| json!({"name":{"@path":format!("/{name}")},"tap":{"event":{"name":name}}});
    let card = |a, b| components(json!([{"id":"root","component":"Card","rows":[row(a),row(b)]}]));
    session.mount_tree("main");
    session.receive_batch(&json!([create(), card("first", "second")]), now, |_| {})?;
    session.advance(now, None);
    let id = session
        .node_tree("main")
        .and_then(a2ui_rs::routing::NodeTree::root)
        .ok_or("no root")?;
    session.write_node_property("main", id, "/rows/0/name", json!("one"))?;
    session.receive_batch(&card("second", "first"), now, |_| {})?;
    session.write_node_property("main", id, "/rows/0/name", json!("two"))?;
    assert!(
        session
            .write_node_property("main", id, "/rows/0/tap", Value::Null)
            .is_err()
    );
    session.dispatch_node_action(
        "main",
        id,
        "/rows/0/tap",
        ActionDispatchOptions {
            timestamp: "2026-03-01T10:00:00Z".into(),
            user_activated: true,
            metadata: None,
        },
    )?;
    let mut out = Vec::new();
    let update = session.advance(
        now,
        Some(&mut |m| {
            out.push(m);
            Ok(())
        }),
    );
    assert!(update.errors.is_empty(), "{:?}", update.errors);
    assert_eq!(serde_json::to_value(&out)?[0]["action"]["name"], "second");
    let node = session
        .node_tree("main")
        .and_then(|tree| tree.node(id))
        .ok_or("missing node")?;
    assert!(node.actions.contains("/rows/0/tap"));
    assert_eq!(node.bindings["/rows/0/name"], "/second");
    assert_eq!(node.properties["rows"].value[0]["name"], "two");
    assert_eq!(node.properties["rows"].value[1]["name"], "one");
    Ok(())
}

fn ping() -> Value {
    json!({"version":"1.0","callRendererFunction":{"surfaceId":"main","functionCallId":"incoming","callFunction":{"@call":"ping","catalogId":"demo"}}})
}

#[test]
fn mixed_batches_use_session_functions_and_correlate_replies() -> Result {
    let mut processor = processor()?;
    processor.apply_json(&json!([create(), ping()]))?;
    let replies = serde_json::to_value(processor.take_responses())?;
    assert_eq!(
        replies[0]["rendererFunctionResponse"]["functionCallId"],
        "incoming"
    );
    assert!(replies[0]["rendererFunctionResponse"]["error"].is_object());
    let mut functions = LocalFunctions::default();
    functions.insert("demo", "ping", |_| Ok(json!("pong")));
    let mut session = RoutingSession::new(RpcHandler::new(processor), functions);
    let now = Instant::now();
    let mut replies = Vec::new();
    session.receive_batch(&json!({"messages":[[ping()],{"version":"1.0","deleteSurface":{"surfaceId":"main"}},ping()]}),now,|m|replies.push(m))?;
    let replies = serde_json::to_value(replies)?;
    assert_eq!(replies[0]["rendererFunctionResponse"]["value"], "pong");
    assert!(replies[1]["rendererFunctionResponse"]["error"].is_object());
    Ok(())
}

#[test]
fn late_answers_cannot_settle_a_new_sessions_call() -> Result {
    let now = Instant::now();
    let mut previous = String::new();
    for _ in 0..2 {
        let mut session =
            RoutingSession::new(RpcHandler::new(processor()?), LocalFunctions::default());
        session.receive_batch(&create(), now, |_| {})?;
        let id = session.call(
            "main",
            DataScope::default(),
            HostCall {
                name: "quote".into(),
                catalog_id: None,
                args: [("amount".to_owned(), HostArgument::Number(12.5))].into(),
            },
            CallContext::Binding,
        );
        let mut sent = Vec::new();
        let update = session.advance(
            now,
            Some(&mut |message| {
                sent.push(message);
                Ok(())
            }),
        );
        assert!(update.errors.is_empty(), "{:?}", update.errors);
        let wire = serde_json::to_value(&sent)?;
        let call = &wire[0]["callAgentFunction"];
        assert_eq!(call["callFunction"]["args"]["amount"], 12.5);
        let current = call["functionCallId"].as_str().ok_or("no call ID")?;
        assert_eq!(uuid::Uuid::parse_str(current)?.get_version_num(), 4);
        assert_ne!(current, previous);
        let answer = |key: &str| json!({"version":"1.0","agentFunctionResponse":{"functionCallId":key,"value":"done"}});
        if !previous.is_empty() {
            session.receive_batch(&json!([answer(&previous), ping()]), now, |_| {})?;
            session.advance(now, None);
            assert_eq!(session.value(id), Some(Value::Null));
            session.receive_batch(&json!([ping(), answer(current)]), now, |_| {})?;
            session.advance(now, None);
            assert_eq!(session.value(id), Some(json!("done")));
        }
        session.dispose();
        assert!(session.processor().get("main").is_none());
        session.receive_batch(&answer(current), now, |_| {})?;
        previous = current.to_owned();
    }
    Ok(())
}
#[test]
fn processor_settles_and_cancels_pending_calls_in_batch_order() -> Result {
    let mut processor = processor()?;
    processor.apply_json(&create())?;
    let request = |id: &str| {
        serde_json::from_value(
            json!({"surfaceId":"main","functionCallId":id,"callFunction":{"@call":"quote"}}),
        )
    };
    let now = Instant::now();
    let local = LocalFunctions::default();
    let mut first = processor.call_agent_function(
        request("first")?,
        a2ui_rs::rpc::CallOptions::default(),
        now,
        &local,
        Some(&mut |_| Ok(())),
    )?;
    let mut second = processor.call_agent_function(
        request("second")?,
        a2ui_rs::rpc::CallOptions::default(),
        now,
        &local,
        Some(&mut |_| Ok(())),
    )?;
    processor.apply_json(&json!([
        {"version":"1.0","agentFunctionResponse":{"functionCallId":"first","value":12}},
        {"version":"1.0","deleteSurface":{"surfaceId":"main"}},
        {"version":"1.0","agentFunctionResponse":{"functionCallId":"second","value":23}}
    ]))?;
    assert_eq!(
        first.try_result().ok_or("missing first result")??,
        json!(12)
    );
    assert!(matches!(
        second.try_result(),
        Some(Err(a2ui_rs::rpc::RpcError::Cancelled))
    ));
    assert!(processor.next_deadline().is_none());
    processor.dispose();
    assert!(processor.apply_json(&create()).is_err());
    Ok(())
}
