#!/usr/bin/env bash
# Builds the Rust crate, tests it, and generates the JS glue for the extension.
# Exits non-zero on any failure.
set -euo pipefail

cd "$(dirname "$0")/.."

echo "[gc-check] cargo test"
cargo test

echo "[gc-check] cargo build (native)"
cargo build

echo "[gc-check] cargo build (wasm32)"
cargo build --target wasm32-unknown-unknown

echo "[gc-check] wasm-bindgen -> extension/pkg"
wasm-bindgen --target web --out-dir extension/pkg \
  target/wasm32-unknown-unknown/debug/gc_check.wasm

echo "[gc-check] OK"
