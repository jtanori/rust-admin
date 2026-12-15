#!/usr/bin/env bash
# Starts the Axum backend and the Trunk dev server, and cleans both up on exit.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if ! command -v trunk >/dev/null 2>&1 && [ ! -x "$HOME/.cargo/bin/trunk" ]; then
  echo "trunk is required: cargo install --locked trunk" >&2
  exit 1
fi

TRUNK_BIN="$(command -v trunk || echo "$HOME/.cargo/bin/trunk")"

echo "▶ starting crm-server on :3000 (release build: the first run compiles for a few minutes)"
cargo run --release -p crm-server &
SERVER_PID=$!

cleanup() {
  echo
  echo "■ stopping crm-server"
  # cargo spawns the server binary as a child; stop the child first so the
  # port is released even if cargo itself ignores the signal.
  pkill -P "$SERVER_PID" 2>/dev/null || true
  kill "$SERVER_PID" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

# Give the server a moment to bind before Trunk opens the page.
sleep 2

echo "▶ starting trunk serve on :8080"
cd "$ROOT/examples/crm-demo"
"$TRUNK_BIN" serve
