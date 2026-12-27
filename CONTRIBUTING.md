# Contributing

## Setup

Install Git and [mise](https://mise.jdx.dev/).
See `mise.toml` for the minimum mise version.

```sh
mise trust
mise install --locked
git submodule update --init
```

For a new checkout, `git clone --recurse-submodules` initializes the upstream references during the clone.

`mise.toml` pins cargo-deny, actionlint, ShellCheck, Kingfisher, and Hawk.
`mise.lock` records their download URLs and checksums for Linux, macOS, and Windows.
Mise reads the Rust version and components directly from `rust-toolchain.toml`.
Keep the Hawk version compatible with the Rust toolchain.
ShellCheck checks workflow shell commands through actionlint.

Read the [crate map](crates/README.md), [architecture](docs/architecture.md), and [conformance policy](docs/conformance.md) before structural changes.
Use ASD-STE100 for documentation and comments. Read the [writing guide](docs/writing.md).

## Validation

Run the same quality task as CI:

```sh
mise run check
```

The task checks build targets with and without the Basic Catalog feature.
It also runs formatting, Clippy, Rustdoc, actionlint, and cargo-deny.
It compiles test targets without executing tests.
Run tests locally for behavior changes and before a package release:

```sh
mise run test
mise exec -- cargo test --package a2ui-rs --features basic-catalog --test upstream --locked
```

Use `mise exec -- COMMAND` to run a pinned tool without shell activation.
Mise also provides pinned Kingfisher for the required pre-commit scan:

```sh
mise exec -- kingfisher scan . --staged --quiet --redact --no-validate --no-update-check
```

Every pull request and merge group runs [quality](.github/workflows/ci.yml) and [Core conformance](.github/workflows/upstream-conformance.yml) on Linux.
The `core-conformance` job runs `mise run test-release` with the upstream commit from `fixtures/upstream`.
Both `quality` and `core-conformance` must pass before you merge into `main`.
Pushes to `main` also run `quality`.
[Package validation](.github/workflows/package-validation.yml) runs integration and documentation tests on Linux, macOS, and Windows when a `v*` tag is pushed.
[The release workflow](.github/workflows/release.yml) also runs package validation before it publishes the crate.
Use Hawk only for an internal product with a suitable analysis target.

## Tool updates

Update exact tool pins in `mise.toml`, then refresh the lockfile with `mise lock`.
Update Rust in `rust-toolchain.toml`. Review Hawk compatibility when Rust or Hawk changes.
Keep supported platforms in the lockfile and review checksum changes.
Run `mise install --locked` and `mise run check` before submitting an update.
Dependabot maintains Cargo dependencies, CI actions, and the upstream submodule.
Mise tool pins require a reviewed manual update.

## Release validation

Run the release tests locally with the pinned submodule initialized:

```sh
git submodule update --init
mise run test-release
```

Version tags identify SDK releases. They do not identify the A2UI protocol version.

Run the package check after the release tests.

```sh
mise run package-smoke
```

The check compares the README and license in the crate archive with the repository copies.
It runs the quick start and URL policy examples with the default features.
The URL policy example uses the Basic Catalog from the upstream submodule.
The check also builds a consumer with `basic-catalog`.
The consumer builds use the cached dependencies from the release tests.

The archive omits integration tests that use fixtures from the repository.
Create a release tag only when a release is explicitly requested.

Set the GitHub Actions secret `CARGO_REGISTRY_TOKEN` to a crates.io token.
Give the token permission to publish a new crate for the first upload.
Publish a GitHub release with a tag that matches the crate version.
For example, use `v1.2.3` for crate version `1.2.3`.

## Fixtures

Add small, realistic examples under `fixtures/local/`.
Include rejection cases and incremental message sequences when relevant.
Use fictional data and public protocol identifiers.
Tests must exercise production APIs instead of a test-only protocol implementation.

The version tests check protocol selection. Protocol tests check typed envelopes and upstream renderer fixtures.
The common-type runner executes supported upstream cases and reports all remaining cases with reasons.

Upstream references live in a Git submodule. Do not edit its files.
Update the pin only through the process in `docs/conformance.md`.
Do not replace negative expectations with successful examples.

## Dependencies

Keep YAML parsing in dev-dependencies for integration tests.
Prefer maintained stable releases. Disable unnecessary default features.
Commit `Cargo.lock` and review license, source, advisory, and duplicate-version checks.
Use a scoped update when changing a dependency:

```sh
mise exec -- cargo update --package PACKAGE --precise VERSION
```

## Pull requests and releases

Use Conventional Commits for commit and pull request titles.
State the changed behavior, its reason, and the checks performed.
Do not publish packages, tags, or releases without a separate request.
