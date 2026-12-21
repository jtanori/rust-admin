#!/usr/bin/env bash
# The full acceptance gate. Run before opening a PR.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "▶ cargo fmt"
cargo fmt --all --check

echo "▶ cargo clippy"
cargo clippy --workspace --all-targets -- -D warnings

echo "▶ cargo test"
cargo test --workspace

echo "▶ wasm32 check"
cargo check --target wasm32-unknown-unknown -p crm-demo

echo "▶ shell scripts"
./scripts/check_scripts.sh

if command -v mdbook >/dev/null 2>&1; then
  echo "▶ mdbook build docs"
  mdbook build docs
else
  echo "▶ mdbook build docs — skipped (mdbook not on PATH)"
fi

echo "✓ all checks passed"
