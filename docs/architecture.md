# Architecture

## Reference baseline

Use the pinned upstream Core, Agent, and Framework Adapter blueprints in `fixtures/upstream/blueprints/modules/`.
The Git submodule pointer records their revision. See [conformance](conformance.md) for setup and updates.
The protocol contract starts at v1.0. Legacy adapters are outside scope.

## Dependency direction

```text
Agent helpers ──> a2ui-rs <── Framework adapters
                     ↑
              Application code
```

The upstream Core blueprint defines these responsibilities.

- Protocol models and serialization.
- Catalog schemas and component metadata.
- Surface, component, and data model state.
- Message processing and incremental updates.
- JSON Pointer scopes, reactive bindings, and expression resolution.
- Structural validation, reference checks, and recursion checks.
- Multiple catalogs and v1.0 bidirectional function RPC lifecycle.

Add modules as these responsibilities acquire tested behavior.
Do not add a separate crate for each module without a concrete need.

Core must remain independent of host UI frameworks, network clients, model providers, and async runtimes.
Use explicit caller-owned interfaces when a host service becomes necessary.
Do not select an async runtime before the RPC contract requires an integration boundary.

## SDK layers

Agent helpers are responsible for capability negotiation, prompts, and inference compilation.
They use the core to validate outgoing messages.
Framework adapters map resolved state to native widgets. They also route user events.

## Surface lifecycle

Create a `SurfaceStore` for each renderer. Pass decoded messages to `SurfaceStore::apply`.
Use `SurfaceStore::get` to read a surface by ID.

- `createSurface` stores the configuration and initial data. An active ID causes a duplicate surface error.
- `updateComponents` adds or replaces component definitions by ID. An absent surface ID causes an unknown surface error.
- `updateDataModel` changes the data of the destination surface. An absent ID causes an unknown surface error.
- `deleteSurface` removes the surface. A delete for an absent ID leaves the store unchanged.

Component definitions stay in order of insertion. A replacement keeps its position and uses all fields from the new definition.
A duplicate component ID in one message causes an error. The store keeps its previous state.
After a delete, a create message can use the same surface ID.

## Catalog and topology validation

Use `Catalog::from_document` to load a v1.0 catalog with the common types schema from the SDK.
Use `Catalog::from_json` if you supply the common types schema.
Both methods check the catalog structure, references, discriminators, and function interfaces.
Use `Catalog::from_schemas` only for trusted local schemas that omit wire declarations.
The processor includes only complete catalog documents in `inlineCatalogs`.
Both methods use the URL annotations in the catalog document.
Register each catalog with `MessageProcessor::add_catalog`.

Use `Catalog::as_json` to export the catalog with its original references.
The declared unions select the exported components and functions.
Use `Catalog::validation_schema` to get a schema with local references.
Use `Catalog::derive` to select or replace entries for a new catalog ID.

Active and new surfaces can use each registered v1.0 catalog.
A duplicate catalog ID causes an error. The original catalog stays registered.

Pass decoded messages to `MessageProcessor::apply` to validate them before storage.
The processor uses the catalog ID on the component or function call.
If the ID is absent, the processor uses the surface default.
Schema validation uses only schemas in memory.

A v1.0 component can use a bare `catalogId`, `metadata`, or `accessibility` during the protocol transition.
The processor uses the component schema to distinguish a catalog property from an envelope field.
The processor stores envelope fields with their v1.0 `@` names.

The processor checks component relationships on the graph that would result from the message.
The default processor checks duplicate IDs, catalog references, known schemas, and parent and child rules.
It accepts unknown component and function types.
Components can arrive in any order across messages.
An error leaves the surface unchanged.

Supply a `ValidationConfig` to check missing references, cycles, depth, and reachability from `root`.
The processor rejects an expanded tree with more than 10,000 nodes when you supply this configuration.
Each reference counts separately. A missing child counts as one node.
Snapshots also stop at this limit, including items from collections.
Omitted flags in this configuration default to `false`.
Use `apply_with_config` to set the rules for one message.
The next call to `apply` uses the processor's rules.

Use `ValidationConfig::STREAMING` to check a surface that arrives in parts.
Call `validate_complete` at the end of the stream.
The processor checks roots and references on each surface that has components.
It checks reachability for the components added or replaced since the last successful check.
Use `validate_references` to list missing children without changing the boundary.
If the host accepts an incomplete stream, call `acknowledge_changes` for that surface.
The next check still verifies its root and all child references.
Use `with_limits` to set the validation root, depth limit, and permitted operations.

Use `ValidationError::renderer_error` to build an error envelope for a rejected surface message.
Supply the surface ID from the rejected message.
Duplicate surface or component IDs give `INTEGRITY_ERROR`.
Unknown surfaces, dangling child references, and orphaned components also give `INTEGRITY_ERROR`.
Component cycles give `RECURSION_LIMIT_EXCEEDED`.
Missing and unknown catalogs give `CATALOG_NOT_FOUND`.
An invalid data pointer gives `VALIDATION_FAILED` at `/path`.
An invalid component field gives `VALIDATION_FAILED` at that field in the incoming batch.
Composition failures give `UNALLOWED_PARENT` or `UNALLOWED_CHILD`.
When the rejected batch includes only one side of a relationship, the path points to that side.
Other data model write errors give `DATA_ERROR`.

## JSON message batches and renderer metadata

Use `MessageProcessor::apply_json` for one message, an array, or a `messages` wrapper.
The processor accepts nested batches and ignores null items.
Each array adds one level. Each wrapper and its array add two levels.
The processor checks the depth of each message separately. The limit is 50.
A wrapper can include other fields. The processor checks their depth and path syntax.
Only `ValidationConfig::RELAXED` discards the obsolete `createSurface.theme` field.
Use `apply_json_with_config` to set the validation rules for each message in one batch.
The next call to `apply_json` uses the processor's rules.
The processor decodes the full input before it applies any message.
It applies decoded messages in order and stops at the first validation error.
Earlier successful messages stay applied.

Use `MessageProcessor::catalogs` to read the catalogs in registration order.
Use `MessageProcessor::renderer_capabilities` to get registered catalog IDs.
Include inline catalogs when the agent accepts them.
Use `MessageProcessor::renderer_data_model` to get data from active surfaces with `sendDataModel` enabled.

## Data model

Each surface has one `DataModel`.
The store applies each initial key before it adds the components.
Use `DataModel::subscribe` to receive the current value and subsequent changes.
The receiver gets updates for the path, its ancestors, and its descendants.
Drop the subscription to stop the updates. A copy of the model has no subscribers.
If an update omits the path, the store passes `/` to `DataModel::set`.

Use `DataModel::get` to read values at absolute A2UI JSON Pointers.
The data model accepts the `~0` and `~1` escapes from [RFC 6901](https://www.rfc-editor.org/rfc/rfc6901.html).
An empty path or a path with only slashes selects the root.
The data model ignores empty path segments.

A write creates missing objects and arrays. Missing array positions hold JSON null.
The maximum array index for a write is 10,000.
A null write removes an object field or sets an array position to null.
A null write to the root replaces the data with an empty object.
A null write to a missing path leaves the data unchanged.

## Binding and expression resolution

Use `DataScope::default` for the root data scope.
Use `DataScope::collection` to get one scope per array item.
An absolute path starts at the root. A relative path starts at the current scope.
Use `MessageProcessor::write_binding` to write data from a renderer input.

Use `MessageProcessor::resolve_value` to evaluate a binding or expression in one scope.
Use `MessageProcessor::resolve_components` to get a snapshot of the component tree.
The snapshot expands collection templates and keeps actions for event dispatch.
Read a new snapshot after the surface data changes.

Register renderer function handlers with `LocalFunctions::insert`.
Use the catalog ID and function name for each registration.
The processor checks calls against the catalog schemas before it invokes handlers.
The SDK evaluates `formatString` and the collection function `@index`.
Calls in a `formatString` template use its catalog. The system function `@index` uses the nearest collection scope.

## Basic Catalog functions

Enable the `basic-catalog` feature to use the `a2ui_rs::basic_catalog` module.
Load the v1.0 Basic Catalog schema in Core before you register its functions.
Use `basic_catalog::register_validation_functions` to register validators and boolean functions.
It registers `required`, `email`, `numeric`, `length`, `regex`, `and`, `or`, and `not`.
`numeric` compares the resolved `DynamicNumber` with inclusive bounds.
The protocol converts an invalid numeric binding to zero.
`length` counts Unicode code points in a string or items in an array.
`regex` checks the A2UI dialect and safety rules before it matches a value.

Use `basic_catalog::register_formatting_functions` for `formatNumber`, `formatCurrency`, `formatDate`, and `pluralize`.
Set a BCP 47 locale and an IANA time zone with `FormattingOptions::new`.
The locale controls the number and currency formats, date names, and plural rules.
`formatCurrency` uses two decimal places when the call omits `decimals`.
`formatDate` uses the configured time zone for epoch values and date strings without an offset.
If a date string has an offset, `formatDate` uses that offset.
The `ISO` format gives the timestamp in UTC with three fractional digits.

## Bidirectional RPC

Use `RoutingSession::receive_batch` for batches with surface messages, function calls, and responses.
The session sends each reply to the supplied callback.
The session generates a version 4 UUID for each outbound call.
Use `RoutingSession::call` with `HostArgument::Number` to check a number before JSON conversion.

A standalone processor can send a call with `MessageProcessor::call_agent_function`.
Call `take_responses` to collect the replies to incoming calls.
Use a routing session for registered host functions.

Create one `RpcHandler` for each transport session.
Send incoming messages through `RpcHandler::receive` or `RpcHandler::receive_json`.
Send each returned renderer message on the transport.
Use `ReceiveError::renderer_error` to report malformed renderer calls and a missing `deleteSurface.surfaceId`.
The missing surface ID gives `VALIDATION_FAILED` at `/surfaceId`. Its envelope has an empty surface ID.
Use `ReceiveError::renderer_error_for_surface` to report supported surface validation errors.

Use `RpcHandler::call_agent_function` for a renderer-initiated call.
Supply a function call ID that the session has never used.
Supply an outbound callback to send the request. Report transport failures through this callback.
The returned `PendingCall` completes when the handler receives the matching response.
Cancel a pending call explicitly or drop its handle.

Use `RpcHandler::next_deadline` to schedule a timer. Call `RpcHandler::expire` when the timer expires.
Use the same monotonic clock for incoming messages and deadlines.
The default timeout is 30 seconds.
Surface deletion cancels pending calls for that surface.
Disposal cancels all pending calls, releases the surfaces, and closes the session.

The handler resolves arguments in the named surface. A renderer call without a surface uses an empty data model.
The handler checks catalog permissions before it calls a renderer function.
It checks static nested calls before it evaluates the arguments.
It also checks calls in templates during evaluation.
Nested calls use the agent's caller permissions for the full request.
An agent cannot invoke a function that requires user activation.
Use `CallOptions` to mark a renderer-initiated call that comes from an active user gesture.

## Agent routing

Use `RoutingSession` to evaluate bindings, checks, and actions that can call the agent.
Mount a component property with `mount_property`.
Use `mount_binding` for a standalone expression. Use `mount_check` for a standalone check condition.
Use `mount_check_rule` for a component's `@checks` entry. Supply its zero-based index.
Use `validation_result` to read the rule result, including its message, severity, and additional fields.
For a function condition, the rule message overrides the function message.
For a path condition, the rule supplies a message only if the result has none.
Use `ValidationResult::is_blocking` to find failures that prevent submission.
Use `run_action` for a function action. Use `dispatch_event` for an event with ordered context entries.
Use `unmount` when the renderer discards a binding, check, or completed action.

Pass inbound messages to `receive`. Call `advance` after a message, data change, or deadline.
Supply the outbound transport callback to `advance`.
Use its result to update the changed evaluations and send renderer errors.
A pending check passes until the call completes. An agent error makes the check fail.

The session uses the local implementation when the catalog has one.
If no local implementation exists, the session sends the validated call to the agent.
Bindings and checks share identical requests on the same surface and can use cached answers.
An action sends a new request for each invocation.
Use `LocalFunctions::insert_action` to register a local function that changes surface data.
The action context reads and writes paths in the action's scope.
The session applies a successful function's writes before it runs the next step.
If a function fails, the action stops. The session keeps the writes from earlier successful functions.
Event context entries resolve in order. An error stops the event before dispatch.

## URL policy

Use `MessageProcessor::with_url_policy` to set one policy for all surfaces.
The default policy checks URL syntax and schemes. It permits all hosts.
Use `UrlPolicy::allowlist` to restrict destinations. Add hosts separately for media, navigation, and embedded content.
An empty list blocks HTTP and HTTPS for that context. Listed hosts require HTTPS unless you enable HTTP.

Use `UrlContext::mark` to set `x-a2ui-url-context` on a property schema.
The loader rejects invalid contexts and unsupported locations.
The resolver checks the final value after it evaluates bindings and calls.
It sets a blocked property to null and removes blocked strings from arrays.
Use `UrlPolicy::on_warning` to receive local warnings with a redacted URL.
A mounted property gives one warning for each blocked URL at each location.
It gives a new warning if the URL changes or the block ends and starts again.
Each snapshot reports its own warnings.
Use `UrlPolicy::set_rewrite` to change a permitted URL. The baseline checks the replacement before use.

Use `basic_catalog::register_open_url` to give the Basic Catalog a host callback.
After user activation, the SDK checks the URL for navigation.
The callback receives the permitted URL. A successful call completes without a value or an agent action event.
Blocked navigation gives a local `URL_BLOCKED` error. The wire code is `EXECUTION_ERROR`.
Call `advance` during the user gesture to run the callback.
User activation expires after the first call to `advance` that evaluates the action.

## Reactive node trees

Call `RoutingSession::mount_tree` to track a surface.
Call `advance` after each message to publish node changes in message order.
Read the current root and nodes with `node_tree`.
Each node gives the IDs and field paths of its children.

A node keeps its ID across property changes and explicit sibling reordering.
A collection template mounts one node per array item.
A template node keeps its ID while its array index stays present.
A nested template resolves its path in the parent node's scope.
Use `write_node_property` to write a value through a node's data binding.
The session resolves a relative binding path in that node's scope.
An update reports each change type once for a node.
Removing a node also removes its descendants and their property evaluations.
Use `unmount_tree` to stop tracking a surface.

Each surface has a default budget of 10,000 mounted nodes.
Use `mount_tree_with_budget` to set a different budget for a surface.
The budget counts the root, placeholders, and all descendants.
The session mounts nodes in depth-first order until it reaches the budget.
If more nodes are available, `advance` reports `MOUNTED_NODE_BUDGET_EXCEEDED` for that surface.
Use `NodeTree::is_over_budget` to read the current state.

The error appears once for each period above the same budget.
The session checks the tree again when the surface data, layout, or budget changes.
When the tree fits again, the session mounts the remaining nodes and clears the over-budget state.

Read the component's `@metadata` envelope from `MountedNode::metadata`.
`NodeChangeKind::MetadataUpdated` reports a change to this envelope.
An update that omits `@metadata` clears the node's metadata.
A catalog property named `metadata` stays in the node's properties.

The session evaluates `@checks` in each mounted node's data scope.
Read `isValid`, `validationErrors`, and `validationResults` from the node's properties.
Error results make the node invalid. Warning and info results remain in `validationResults`.
The session reports a validation change as a property update.

Read the resolved `@accessibility` envelope from the node's properties.
The session resolves its label, description, and hidden values in the node's data scope.
The envelope also supplies the live announcement policy.
An accessibility change uses the same property update as other node changes.
A catalog property named `accessibility` stays in the node's properties.

Use `MountedProperty::is_action` to find action properties.
Call `dispatch_node_action` with the node ID and property name.
Use `MountedNode::actions` and `MountedNode::bindings` to find nested properties.
Pass their JSON Pointers to `dispatch_node_action` or `write_node_property`.
For example, `/rows/0/tap` selects the action in the first row.
The session resolves arguments in the node's scope when it runs the action.
Set the timestamp and optional metadata in `ActionDispatchOptions` for an event.
Function actions use the function routing path.

## Public API checks

Integration tests exercise the public crate during local validation and package-release validation.
Rustdoc checks public documentation. Clippy checks all targets.
The upstream integration test uses Git and a YAML parser.
The YAML parser is a dev-dependency.
See [Protocol types](protocol.md) for the message types.

Run Hawk only for an internal product with a suitable analysis target.
Keep the public SDK available to callers outside the workspace.

## Repository precedent

The workspace follows [rudolint](https://github.com/kubeply/rudolint) at revision `bb153e24b9b0398f7bddf0631e7b2641444c3e46`.
It uses `crates/`, `.cargo/`, `docs/`, realistic fixtures, a pinned toolchain, Clippy, cargo-deny, and Hawk.
Mise installs pinned repository tools for local development and CI.
The SDK adapts the application visibility policy to an external library boundary.
