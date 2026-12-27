//! Checks configuration and host callbacks for the URL policy.

use std::error::Error;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Instant;

use a2ui_rs::catalog::Catalog;
use a2ui_rs::resolution::{DataScope, LocalFunctions};
use a2ui_rs::routing::RoutingSession;
use a2ui_rs::rpc::RpcHandler;
use a2ui_rs::schema::common_types_schema;
use a2ui_rs::url_policy::{UrlContext, UrlPolicy};
use a2ui_rs::validation::MessageProcessor;
use serde_json::json;

#[test]
fn rejects_invalid_options_and_checks_rewrites_again() -> Result<(), Box<dyn Error>> {
    let mut policy = UrlPolicy::allowlist();
    assert!(policy.allow_relative(UrlContext::Embed).is_err());
    for kind in ["image", "image/png;foo", "a/b/c", "audio/", "bad type/x"] {
        assert!(policy.allow_media_data_type(kind).is_err());
    }
    policy.allow_host(UrlContext::Media, "cdn.example.com")?;
    let count = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&count);
    policy.set_rewrite(move |_, _| {
        calls.fetch_add(1, Ordering::Relaxed);
        Some("file:///private".into())
    });
    for input in [
        "https://unlisted.example/a",
        "javascript:x",
        "https://cdn.example.com/a",
    ] {
        assert!(policy.check(UrlContext::Media, input).is_none());
    }
    assert_eq!(count.load(Ordering::Relaxed), 1);
    Ok(())
}

#[test]
fn checks_annotation_targets_and_rejects_unsupported_references() -> Result<(), Box<dyn Error>> {
    let mut schema = json!({"$ref":"#/$defs/Link"});
    UrlContext::Navigation.mark(schema.as_object_mut().ok_or("schema")?);
    let common = common_types_schema();
    let mut catalog = json!({
        "protocolVersion":"1.0", "catalogId":"example",
        "$defs":{"Link":{"type":"string"},"anyComponent":{"oneOf":[{"$ref":"#/components/Card"}]},"anyFunction":{"not":{}}},
        "components":{"Card":{"type":"object","properties":{
            "component":{"const":"Card"},"link":schema
        },"required":["component"]}}
    });
    Catalog::from_json(catalog.clone(), &common)?;
    catalog["$defs"]["Link"]["type"] = json!("object");
    assert!(Catalog::from_json(catalog.clone(), &common).is_err());
    catalog["$defs"]["Link"] = json!({"type":"string","x-a2ui-url-context":"media"});
    Catalog::from_json(catalog.clone(), &common)?;
    for reference in ["#/$defs/Link", "#/components/Card/properties/link"] {
        catalog["components"]["Card"]["not"] = json!({"$ref":reference});
        assert!(Catalog::from_json(catalog.clone(), &common).is_err());
    }
    Ok(())
}

#[test]
fn mounted_warnings_follow_each_blocked_url_until_recovery() -> Result<(), Box<dyn Error>> {
    let count = Arc::new(AtomicUsize::new(0));
    let warnings = Arc::clone(&count);
    let mut policy = UrlPolicy::allowlist();
    policy.allow_host(UrlContext::Media, "cdn.example.com")?;
    policy.on_warning(move |warning| {
        assert_eq!(warning.surface_id, "main");
        assert_eq!(warning.code, "URL_BLOCKED");
        assert_eq!(warning.message, "https://other.example.com");
        warnings.fetch_add(1, Ordering::Relaxed);
    });
    let processor = MessageProcessor::default().with_url_policy(policy);
    let mut session = RoutingSession::new(RpcHandler::new(processor), LocalFunctions::default());
    session.add_catalog(Catalog::from_document(json!({
        "protocolVersion":"1.0", "catalogId":"example",
        "components":{"Gallery":{"type":"object","properties":{
            "component":{"const":"Gallery"},
            "images":{"$ref":"common_types.json#/$defs/DynamicStringList","x-a2ui-url-context":"media"}
        },"required":["component", "images"]}}
    }))?)?;
    let now = Instant::now();
    let blocked = "https://other.example.com/image?size=small";
    let changed = "https://other.example.com/image?size=large";
    let allowed = "https://cdn.example.com/image";
    session.mount_tree("main");
    session.receive(
        serde_json::from_value(json!({"version":"1.0","createSurface":{
            "surfaceId":"main", "catalogId":"example", "dataModel":{"images":[blocked, blocked]},
            "components":[{"id":"root","component":"Gallery","images":{"@path":"/images"}}]
        }}))?,
        now,
    )?;
    for _ in 0..3 {
        assert!(session.advance(now, None).errors.is_empty());
        assert_eq!(count.load(Ordering::Relaxed), 2);
    }
    for (url, total) in [(changed, 3), (allowed, 3), (changed, 4)] {
        session.write_binding("main", &DataScope::default(), "/images/0", json!(url))?;
        assert!(session.advance(now, None).errors.is_empty());
        assert_eq!(count.load(Ordering::Relaxed), total);
        let tree = session.node_tree("main").ok_or("missing tree")?;
        let root = tree
            .node(tree.root().ok_or("missing root")?)
            .ok_or("missing gallery")?;
        let expected = if url == allowed {
            json!([allowed])
        } else {
            json!([])
        };
        assert_eq!(root.properties["images"].value, expected);
    }
    session.unmount_tree("main");
    session.mount_tree("main");
    session.advance(now, None);
    assert_eq!(count.load(Ordering::Relaxed), 6);
    for total in [8, 10] {
        session
            .processor()
            .resolve_components("main", &LocalFunctions::default())?;
        assert_eq!(count.load(Ordering::Relaxed), total);
    }
    Ok(())
}
