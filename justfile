# Daily Stock Analysis - command runner.
#
# Everything day-to-day is `just <task>` over cargo + nsh; no Python or Node
# runtime is required for development or verification. `just` itself is the
# only extra global tool; install it with `cargo install --locked just`.

set shell := ["bash", "-euo", "pipefail", "-c"]

toolchain := "1.97.1"
jobs := env_var_or_default("CARGO_BUILD_JOBS", "2")

# `full` feature needs protoc; only the tasks that build it set PROTOC.
protoc := env_var_or_default("PROTOC", "/tmp/protoc/bin/protoc")

default:
    @just --list --unsorted

# Print the upstream baseline gap report and write docs/acceptance/report.json
audit:
    CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} run -q -p xtask -- audit

# Same as `audit`, but exit non-zero when any gap remains
audit-strict:
    CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} run -q -p xtask -- audit --strict

# Regenerate docs/baseline/*.json from an upstream checkout
export-baseline upstream="":
    CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} run -q -p xtask -- export-baseline "{{upstream}}" docs/baseline

# Regenerate the llm-* provider crates from the Rust provider table
gen-llm-providers:
    CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} run -q -p xtask -- gen-llm-providers

# Rust unit + contract tests (workspace; default feature set)
test-rust:
    CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} test --workspace

# Runtime contract gates only (fast feedback while filling gaps)
test-contracts:
    CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} test -p dsa-server --test route_inventory --test catalog_inventory
    CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} test -p dsa-service-storage --test table_inventory

# NSH extension tests (Rust side of the bridge)
test-native:
    CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} test --manifest-path ext/dsa-native/Cargo.toml

# TSX static checks + component tests
test-ui:
    nsh check
    CARGO_BUILD_JOBS={{jobs}} nsh test

# Everything the acceptance workflow runs
verify: test-rust test-native test-ui
    @echo "verify: all automated gates passed"

# Release server binary (default `standard` feature set)
build-server:
    CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} build --release -p dsa-server

# Trimmed release server binary (`lite`: tencent + ollama + local-cli only)
build-server-lite:
    CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} build --release -p dsa-server --no-default-features --features lite

# Full 16-source server; requires protoc (set PROTOC to the binary path)
build-server-full:
    PROTOC={{protoc}} CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} build --release -p dsa-server --features full

# Full feature test pass (includes Longbridge/Baostock/Pytdx/Futu)
test-rust-full:
    PROTOC={{protoc}} CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} test --workspace --features dsa-server/full

# Clippy over the workspace at the pinned toolchain
clippy:
    CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} clippy --workspace --all-targets -- -D warnings

# Formatting check
fmt-check:
    cargo +{{toolchain}} fmt --all -- --check

# Re-freeze golden fixtures from the upstream Python oracle (rare; needs python3)
upstream-golden kind:
    CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} run -q -p xtask -- upstream-golden {{kind}}

# Web bundle
build-web:
    nsh build

# Deployable static web site (index.html + content-hashed assets in .nsh/out)
package-web:
    nsh package --target web

# Docker image for a feature tier: `just docker-build lite|standard|full`
docker-build features="standard":
    docker build --build-arg DSA_FEATURES={{features}} -t dsa-server:{{features}} .

# API server + nginx static bundle; run `just package-web` first
docker-up:
    docker compose up --build

# Run the API server locally
server:
    CARGO_BUILD_JOBS={{jobs}} cargo +{{toolchain}} run -p dsa-server

# Run the TSX workspace against a local API (DSA_API_BASE overrides the URL)
web:
    nsh run App.tsx --target web
