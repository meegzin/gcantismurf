#!/usr/bin/env bash
# Builds and tests the Rust crate. Exits non-zero on any failure.
set -euo pipefail

cd "$(dirname "$0")/.."

echo "[gc-check] cargo test"
cargo test

echo "[gc-check] cargo build"
cargo build

echo "[gc-check] OK"
