#!/usr/bin/env bash
# Measures the running system. Writes raw numbers to audit/logs/ and never
# invents a value: if a measurement cannot be taken it records the failure.
#
# Usage:
#   cargo build --release -p crm-server
#   ./scripts/measure_perf.sh            # starts its own server on :3311
#
# Measurements:
#   * server cold start → first successful /api/health
#   * HTTP latency (min / median / p95) for health, list, deep page, search,
#     filtered list and the connections control plane
#   * response byte sizes
#   * release and debug binary sizes, wasm bundle sizes from dist/
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PORT="${PERF_PORT:-3311}"
BIN="$ROOT/target/release/crm-server"
OUT="$ROOT/audit/logs"
mkdir -p "$OUT"

if [[ ! -x "$BIN" ]]; then
  echo "error: $BIN is missing; run cargo build --release -p crm-server first" >&2
  exit 1
fi

if ! command -v python3 >/dev/null; then
  echo "error: python3 is required for percentiles" >&2
  exit 1
fi

# The bundled server reads PORT if present; otherwise it binds 3000. Exporting
# PORT keeps this measurement off the developer's running demo.
PORT="$PORT" "$BIN" > "$OUT/perf-server.log" 2>&1 &
SERVER_PID=$!
cleanup() { kill "$SERVER_PID" 2>/dev/null; wait "$SERVER_PID" 2>/dev/null; }
trap cleanup EXIT

START_MS=$(python3 - <<'PY'
import time
print(int(time.time() * 1000))
PY
)

READY=0
for _ in $(seq 1 120); do
  if curl -sf --max-time 1 "http://127.0.0.1:$PORT/api/health" > /dev/null; then
    READY=1
    break
  fi
  sleep 0.1
done
END_MS=$(python3 - <<'PY'
import time
print(int(time.time() * 1000))
PY
)

if [[ "$READY" != "1" ]]; then
  echo "server never became healthy; see $OUT/perf-server.log" >&2
  exit 1
fi

echo "cold start: $((END_MS - START_MS)) ms" | tee "$OUT/perf-startup.txt"

measure() {
  local name="$1"
  local url="$2"
  python3 - "$name" "$url" "$OUT" <<'PY'
import json
import statistics
import subprocess
import sys
import time

name, url, out_dir = sys.argv[1], sys.argv[2], sys.argv[3]
ITERATIONS = 20
latencies = []
sizes = []
status_codes = {}
# Wall-clock timing includes curl subprocess spawn overhead (~few ms).
for _ in range(ITERATIONS):
    start = time.perf_counter()
    result = subprocess.run(
        ["curl", "-sS", "-o", "/dev/null", "-w", "%{http_code}\n%{size_download}", url],
        capture_output=True,
        text=True,
    )
    elapsed_ms = (time.perf_counter() - start) * 1000
    if result.returncode != 0:
        status_codes["curl_error"] = status_codes.get("curl_error", 0) + 1
        continue
    lines = result.stdout.splitlines()
    code_str = lines[0] if lines else "000"
    size_str = lines[1] if len(lines) > 1 else "0"
    status_codes[code_str] = status_codes.get(code_str, 0) + 1
    if code_str.isdigit() and 200 <= int(code_str) < 300:
        latencies.append(elapsed_ms)
        sizes.append(int(size_str or 0))

clean = sorted(latencies)
def p95(values):
    if not values:
        return None
    index = max(0, min(len(values) - 1, int(round(0.95 * (len(values) - 1)))))
    return round(values[index], 2)

summary = {
    "endpoint": name,
    "url": url,
    "iterations": ITERATIONS,
    "successes": len(clean),
    "failures": ITERATIONS - len(clean),
    "status_codes": status_codes,
    "min_ms": round(min(clean), 2) if clean else None,
    "median_ms": round(statistics.median(clean), 2) if clean else None,
    "p95_ms": p95(clean),
    "max_ms": round(max(clean), 2) if clean else None,
    "response_bytes": max(sizes) if sizes else None,
}
print(json.dumps(summary))
with open(f"{out_dir}/perf-{name}.json", "w") as handle:
    json.dump(summary, handle, indent=2)
    handle.write("\n")
PY
}

measure health "http://127.0.0.1:$PORT/api/health"
measure customers_page_50 "http://127.0.0.1:$PORT/api/customers?per_page=50"
measure customers_page_1000 "http://127.0.0.1:$PORT/api/customers?per_page=1000"
measure customers_search_wayne "http://127.0.0.1:$PORT/api/customers?per_page=50&search=Wayne"
measure customers_filter_status "http://127.0.0.1:$PORT/api/customers?per_page=50&f_status=Active"
measure orders_page_50 "http://127.0.0.1:$PORT/api/orders?per_page=50"
measure customers_deep_page "http://127.0.0.1:$PORT/api/customers?per_page=50&page=1000"
measure connections "http://127.0.0.1:$PORT/api/_admin/connections"

{
  echo "# Binary and bundle sizes"
  echo
  echo "- crm-server release: $(stat -f '%z' "$BIN" 2>/dev/null || stat -c '%s' "$BIN") bytes"
  if [[ -f "$ROOT/target/debug/crm-server" ]]; then
    echo "- crm-server debug: $(stat -f '%z' "$ROOT/target/debug/crm-server" 2>/dev/null || stat -c '%s' "$ROOT/target/debug/crm-server") bytes"
  fi
  for file in "$ROOT"/examples/crm-demo/dist/*.wasm "$ROOT"/examples/crm-demo/dist/*.js; do
    [[ -f "$file" ]] || continue
    echo "- dist/$(basename "$file"): $(stat -f '%z' "$file" 2>/dev/null || stat -c '%s' "$file") bytes"
  done
} > "$OUT/perf-sizes.md"
cat "$OUT/perf-sizes.md"

echo "measurements written to $OUT/perf-*.json"
