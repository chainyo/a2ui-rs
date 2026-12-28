# a2ui-rs

A headless Rust SDK for [A2UI](https://a2ui.org/) v1.0. Use it to validate messages, manage surface state, resolve bindings, and dispatch actions in your app.

> [!NOTE]
> Our goal is a complete, conformant Rust implementation that can earn upstream adoption.
> This is a community project. Google and the A2UI project do not endorse or maintain this repository.

## Quick start

Add the SDK to your Cargo project.

```sh
cargo add a2ui-rs
```

Use typed messages to create a surface and update its data.

```rust
use a2ui_rs::{
    protocol::{AgentToRenderer, AgentToRendererMessage, CreateSurface, UpdateDataModel},
    validation::MessageProcessor,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let surface_id = "contact";
    let mut processor = MessageProcessor::default();
    let create = CreateSurface {
        surface_id: surface_id.into(),
        catalog_id: None,
        send_data_model: None,
        components: None,
        data_model: Some([("name".into(), "Sam".into())].into_iter().collect()),
        metadata: None,
    };
    processor.apply(AgentToRendererMessage::V1(AgentToRenderer::CreateSurface(create)))?;

    let update = UpdateDataModel {
        surface_id: surface_id.into(),
        path: Some("/name".into()),
        value: "Riley".into(),
    };
    processor.apply(AgentToRendererMessage::V1(AgentToRenderer::UpdateDataModel(update)))?;

    let contact = processor.get(surface_id).ok_or("Missing contact surface")?;
    let name = contact.data_model().get("/name")?.and_then(|value| value.as_str());
    assert_eq!(name, Some("Riley"));
    Ok(())
}
```

## Basic Catalog functions

Enable the `basic-catalog` feature to use local validators, formatting functions, and the `openUrl` host callback.

```sh
cargo add a2ui-rs --features basic-catalog
```

Load the Basic Catalog schema. Register the functions your app needs. [Basic Catalog setup](https://github.com/chainyo/a2ui-rs/blob/main/docs/architecture.md#basic-catalog-functions)

## URL policy

The default policy permits all HTTP and HTTPS hosts.
Use an allowlist to restrict the hosts for media, navigation, and embedded content.
The SDK applies the URL policy only to component properties with URL annotations and to the `openUrl` action.

Save the [v1.0 Basic Catalog](https://raw.githubusercontent.com/a2ui-project/a2ui/dcc9f1820f6daacb2b8cd78ef2aa630c7f517651/catalogs/basic/v1/catalog.json) as `catalog.json` in your project root.
Add the JSON parser with `cargo add serde_json`.
Run this example from the project root.

```rust
use a2ui_rs::{
    catalog::Catalog,
    resolution::LocalFunctions,
    url_policy::{UrlContext, UrlPolicy},
    validation::MessageProcessor,
};
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let document = serde_json::from_slice(&std::fs::read("catalog.json")?)?;
    let catalog = Catalog::from_document(document)?;
    let catalog_id = catalog.id().to_owned();

    let mut policy = UrlPolicy::allowlist();
    policy.allow_host(UrlContext::Media, "cdn.example.com:443")?;
    policy.allow_host(UrlContext::Navigation, "shop.example.com:443")?;
    let mut processor = MessageProcessor::default().with_url_policy(policy);
    processor.add_catalog(catalog)?;

    processor.apply_json(&json!({
        "version": "1.0",
        "createSurface": {
            "surfaceId": "product",
            "catalogId": catalog_id,
            "components": [{
                "id": "root", "component": "Image",
                "url": "https://shop.example.com/photo.png"
            }]
        }
    }))?;
    let image = processor
        .resolve_components("product", &LocalFunctions::default())?
        .ok_or("Missing image")?;
    assert!(image.properties["url"].is_null());
    Ok(())
}
```

The policy permits `shop.example.com` for navigation only.
The image URL resolves to `null` because the media list permits only `cdn.example.com` on port 443.
See [URL policy](https://github.com/chainyo/a2ui-rs/blob/main/docs/architecture.md#url-policy) for custom catalogs, warnings, and URL rewrites.

## Upgrade from 0.5.x to 0.6.0

Set the `a2ui-rs` dependency version to `"0.6"` in `Cargo.toml`.
Keep the features that your application uses.
Keep `"version": "1.0"` in A2UI messages.

### Rust API changes

- `RendererCapabilitiesV1::inline_catalogs` now has the type `Option<Vec<InlineCatalog>>`.
  Import `a2ui_rs::protocol::InlineCatalog`.
  Convert each JSON document with `InlineCatalog::try_from(document)?`.
  Use `catalog.as_json()` to read the document.
- Add `actions` and `bindings` to `MountedNode` struct literals.
  The `actions` set contains JSON Pointers to actions.
  The `bindings` map relates JSON Pointers to absolute data paths.
  Use `..` in patterns that omit these fields.
- Add a match arm for `ReceiveError::Batch(_)` to exhaustive matches on `ReceiveError`.

### Custom catalogs

`Catalog::from_document` and `Catalog::from_json` now check the v1.0 catalog declarations.

1. Add `component` to the `required` array of each component schema.
   Set `properties.component.const` to the component name.
   See the [contact form catalog](https://github.com/chainyo/a2ui-rs/blob/main/crates/a2ui-rs/examples/headless_form/catalog.json).
2. Add `@call` to the `required` array of each function schema.
   Set `properties.@call.const` to the function name.
   Specify the `returnType` for each function.
3. If the catalog has `$defs`, include `anyComponent` and `anyFunction` in `$defs`.

Use `Catalog::from_schemas(document, &common_types)` only for trusted local schemas that omit these declarations.

### Actions and function calls

- Use RFC 3339 timestamps for actions, for example `2026-01-01T12:00:00Z`.
  The SDK checks timestamps when it reads, writes, or dispatches actions.
- `RoutingSession` now generates a version 4 UUID for each outbound call.
  Copy the call ID into the reply without changes.
- Use `MessageProcessor::take_responses()` to collect replies to incoming function calls.
  For registered host functions, use [`RoutingSession::receive_batch`](https://github.com/chainyo/a2ui-rs/blob/main/docs/architecture.md#bidirectional-rpc).

## Upgrade from 0.4.x to 0.5.0

The protocol version stays at A2UI v1.0.

1. Set the `a2ui-rs` dependency version to `"0.5"` in `Cargo.toml`. Keep the features your application uses.
2. Replace your local Basic Catalog with the [catalog in the URL policy example](#url-policy).
   Earlier catalogs can load without URL annotations. The SDK cannot check unmarked media properties.
   For custom catalogs, set `x-a2ui-url-context` to `media`, `navigation`, or `embed` on each URL property schema.
3. Use `Catalog::from_document(document)` to load the catalog with the common types schema from the SDK.
   If you use `Catalog::from_json`, supply the matching [common types schema](https://github.com/a2ui-project/a2ui/blob/dcc9f1820f6daacb2b8cd78ef2aa630c7f517651/specification/v1_0/json/common_types.json).
4. Remove `Action.extra` from struct literals. Set `catalog_id` to `None` for the default catalog.
   For other catalogs, use `Some(id)`. Put application data in `context` or `metadata.extensions`.
5. Add a fallback arm (`_ => ...`) to matches on `ValidationError` and `ResolveError`. Both enums are now non-exhaustive.

### Behavior changes

- Actions and v1.0 renderer capabilities reject unknown fields. Agent function names cannot be empty or start with `@`.
- Active surfaces can use new catalogs. Function calls preserve explicit `null` arguments.
- For a failed `@call` check, the rule message overrides the function message. For `@path`, the result message takes precedence.
- With a `ValidationConfig`, the processor rejects component trees that expand to more than 10,000 nodes. Snapshots always apply this limit.
- The Basic Catalog rejects more regular expressions that can cause excessive backtracking.
- The `openUrl` callback receives the permitted URL with its original spelling unless the policy rewrites it.

## Headless examples

Run the contact form example from a repository checkout.

```sh
mise exec -- cargo run --locked --package a2ui-rs --example headless_form
```

The example mounts a tree, writes through a field binding, and prints the action with the updated value. [Example source](https://github.com/chainyo/a2ui-rs/tree/main/crates/a2ui-rs/examples/headless_form)

Run the transport example to see surface updates, an action, and an agent RPC with its reply.
The example forwards renderer errors and advances the clock to an unanswered RPC deadline.

```sh
mise exec -- cargo run --locked --package a2ui-rs --example headless_transport
```

[Transport example source](https://github.com/chainyo/a2ui-rs/tree/main/crates/a2ui-rs/examples/headless_transport)

## Documentation

- [Rust API](https://docs.rs/a2ui-rs/latest/a2ui_rs/)
- [Protocol types](https://github.com/chainyo/a2ui-rs/blob/main/docs/protocol.md)
- [Architecture](https://github.com/chainyo/a2ui-rs/blob/main/docs/architecture.md)
- [Conformance](https://github.com/chainyo/a2ui-rs/blob/main/docs/conformance.md)
- [Contributing](https://github.com/chainyo/a2ui-rs/blob/main/CONTRIBUTING.md)

## License

[Apache License 2.0](https://github.com/chainyo/a2ui-rs/blob/main/LICENSE).
