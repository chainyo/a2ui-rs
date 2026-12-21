//! Checks configuration and host callbacks for the URL policy.

use std::error::Error;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use a2ui_rs::catalog::Catalog;
use a2ui_rs::schema::common_types_schema;
use a2ui_rs::url_policy::{UrlContext, UrlPolicy};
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
        "$defs":{"Link":{"type":"string"}},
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
