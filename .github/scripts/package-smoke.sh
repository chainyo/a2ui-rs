#!/usr/bin/env bash
set -euo pipefail

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT

cargo package --package a2ui-rs --all-features --locked --offline --no-verify --target-dir "$scratch"
shopt -s nullglob
archives=("$scratch"/package/a2ui-rs-*.crate)
if [[ ${#archives[@]} -ne 1 ]]; then
  printf '%s\n' 'Expected one a2ui-rs .crate archive.' >&2
  exit 1
fi

archive=${archives[0]}
package_name=$(basename "$archive" .crate)
tar -xzf "$archive" -C "$scratch"
package="$scratch/$package_name"
for file in README.md LICENSE; do
  if [[ ! -s "$package/$file" ]] || ! cmp -s "$file" "$package/$file"; then
    printf 'The crate archive must contain the current %s.\n' "$file" >&2
    exit 1
  fi
done

consumer="$scratch/consumer"
mkdir -p "$consumer/src"
cat > "$consumer/Cargo.toml" <<EOF_MANIFEST
[package]
name = "a2ui-package-consumer"
version = "0.0.0"
edition = "2024"

[dependencies]
a2ui-rs = { path = "../$package_name" }
EOF_MANIFEST
cp "$package/Cargo.lock" "$consumer/Cargo.lock"

extract_readme_example() {
  awk -v heading="## $1" '
    $0 == heading { section = 1; next }
    /^## / && section { exit }
    section && /^```rust$/ { rust = 1; next }
    rust && /^```$/ { exit }
    rust { print }
  ' "$package/README.md" > "$consumer/src/main.rs"
  if [[ ! -s "$consumer/src/main.rs" ]]; then
    printf 'Missing Rust example in the packaged README section "%s".\n' "$1" >&2
    exit 1
  fi
}

cp fixtures/upstream/catalogs/basic/v1/catalog.json "$consumer/catalog.json"
cd "$consumer"
extract_readme_example 'Quick start'
cargo run --offline

extract_readme_example 'URL policy'
printf 'serde_json = "1"\n' >> Cargo.toml
cargo run --offline

cat > src/main.rs <<'EOF_RUST'
use a2ui_rs::{basic_catalog::register_validation_functions, resolution::LocalFunctions};

fn main() {
    let mut functions = LocalFunctions::default();
    register_validation_functions(&mut functions, "example:catalog");
}
EOF_RUST
cargo build --offline --features a2ui-rs/basic-catalog
