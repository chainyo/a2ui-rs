//! Tests JSON batch processing and renderer data model reports.

use std::error::Error;

use a2ui_rs::catalog::Catalog;
use a2ui_rs::validation::{MessageProcessor, ProcessError, ValidationConfig};
use serde_json::json;

#[test]
fn a_json_batch_decodes_before_applying_and_stops_at_the_first_state_error() {
    let mut processor = MessageProcessor::default();
    let create = json!({"version": "1.0", "createSurface": {"surfaceId": "schedule"}});
    let later = json!({"version": "1.0", "createSurface": {"surfaceId": "later"}});
    let malformed = json!({"createSurface": {"surfaceId": "bad"}});
    let result = processor.apply_json(&json!([create, malformed, later]));
    assert!(matches!(
        result,
        Err(ProcessError::Envelope { index: 1, .. })
    ));
    assert!(processor.get("schedule").is_none());

    let result = processor.apply_json(&json!({"messages": [create, create, later]}));
    assert!(matches!(
        result,
        Err(ProcessError::Validation { index: 1, .. })
    ));
    assert!(processor.get("schedule").is_some());
    assert!(processor.get("later").is_none());
}

#[test]
fn renderer_data_model_tracks_active_surfaces_that_request_reporting() -> Result<(), Box<dyn Error>>
{
    let mut processor = MessageProcessor::default();
    assert_eq!(processor.renderer_data_model(), None);
    processor.apply_json(&json!([
        {"version": "1.0", "createSurface": {
            "surfaceId": "schedule", "sendDataModel": true, "dataModel": {"day": "Monday"}
        }},
        {"version": "1.0", "createSurface": {
            "surfaceId": "preview", "dataModel": {"day": "Tuesday"}
        }},
        {"version": "1.0", "updateDataModel": {
            "surfaceId": "schedule", "path": "/day", "value": "Wednesday"
        }}
    ]))?;
    assert_eq!(
        serde_json::to_value(processor.renderer_data_model())?,
        json!({"version":"1.0", "surfaces":{"schedule":{"day":"Wednesday"}}})
    );
    processor.apply_json(&json!({"version": "1.0", "deleteSurface": {"surfaceId": "schedule"}}))?;
    assert_eq!(processor.renderer_data_model(), None);
    Ok(())
}

#[test]
fn a_batch_override_ends_after_success_or_failure() -> Result<(), Box<dyn Error>> {
    let create = |id: &str| {
        json!({"version":"1.0","createSurface":{
            "surfaceId":id,"catalogId":"example:ui","components":[{"id":"root","component":"FutureText"}]
        }})
    };
    let mut strict = MessageProcessor::new(ValidationConfig::default());
    strict.add_catalog(empty_catalog("example:ui")?)?;
    let batch = json!({"messages": [create("first"), create("second")]});
    strict.apply_json_with_config(&batch, ValidationConfig::RELAXED)?;
    assert!(strict.get("first").is_some() && strict.get("second").is_some());
    assert!(strict.apply_json(&create("third")).is_err());

    let mut permissive = MessageProcessor::default();
    permissive.add_catalog(empty_catalog("example:ui")?)?;
    let batch = json!([{"version":"1.0","createSurface":{"surfaceId":"valid"}},
        create("invalid"), create("later")]);
    assert!(matches!(
        permissive.apply_json_with_config(&batch, ValidationConfig::default()),
        Err(ProcessError::Validation { index: 1, .. })
    ));
    assert!(permissive.get("valid").is_some());
    assert!(permissive.get("invalid").is_none() && permissive.get("later").is_none());
    permissive.apply_json(&create("invalid"))?;
    Ok(())
}

#[test]
fn catalog_order_is_independent_of_the_returned_list() -> Result<(), Box<dyn Error>> {
    let mut processor = MessageProcessor::default();
    for id in ["example:z", "example:a"] {
        processor.add_catalog(empty_catalog(id)?)?;
    }
    let mut catalogs = processor.catalogs();
    assert_eq!(
        catalogs
            .iter()
            .map(|catalog| catalog.id())
            .collect::<Vec<_>>(),
        ["example:z", "example:a"]
    );
    catalogs.clear();
    assert_eq!(processor.catalogs().len(), 2);
    Ok(())
}

fn empty_catalog(id: &str) -> Result<Catalog, Box<dyn Error>> {
    let upstream = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/upstream");
    let common = serde_json::from_slice(&std::fs::read(
        upstream.join("specification/v1_0/json/common_types.json"),
    )?)?;
    Ok(Catalog::from_json(
        json!({"protocolVersion":"1.0","catalogId":id}),
        &common,
    )?)
}
