#!/usr/bin/env bash
# Captures the audit baseline: environment facts plus verification logs.
# Never fails the caller: each command's exit code is recorded next to the log.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

mkdir -p audit/logs

{
  echo "# Baseline Verification Environment"
  echo
  echo "- Date (UTC): $(date -u +"%Y-%m-%d %H:%M:%SZ")"
  echo "- Git commit: $(git rev-parse HEAD 2>/dev/null || echo 'not a git repository')"
  echo "- Working tree changes: $(git status --porcelain | wc -l | tr -d ' ')"
  echo "- OS / arch: $(uname -s) $(uname -r) $(uname -m)"
  echo "- Rustc: $(rustc --version 2>/dev/null || echo 'rustc not found')"
  echo "- Cargo: $(cargo --version 2>/dev/null || echo 'cargo not found')"
  echo "- wasm32 target: $(rustup target list --installed 2>/dev/null | grep -c wasm32-unknown-unknown || echo 0) installed"
  echo "- Trunk: $(trunk --version 2>/dev/null || echo 'trunk not found')"
  echo "- Node: $(node --version 2>/dev/null || echo 'node not found')"
  echo "- Docker: $(docker --version 2>/dev/null || echo 'docker not found')"
  echo "- CPUs: $(sysctl -n hw.ncpu 2>/dev/null || nproc 2>/dev/null || echo unknown)"
  echo "- Memory: $(sysctl -n hw.memsize 2>/dev/null | awk '{printf "%.0f GB", $1/1073741824}' 2>/dev/null || echo unknown)"
} > audit/ENVIRONMENT.md

run() {
  local name="$1"
  shift
  local log="audit/logs/${name}.log"
  {
    echo "\$ $*"
    echo
  } > "$log"
  "$@" >> "$log" 2>&1
  local code=$?
  local summary
  summary="$(tail -n 1 "$log" | tr -d '\r')"
  echo "exit=${code} | ${summary}" > "audit/logs/${name}.status"
  echo "[${name}] exit=${code} | ${summary}"
}

run fmt cargo fmt --all -- --check
run check cargo check --workspace --all-targets
run clippy cargo clippy --workspace --all-targets -- -D warnings
run test cargo test --workspace
run wasm_check cargo check -p crm-demo --target wasm32-unknown-unknown

echo "Baseline logs written to ./audit/logs"
