# Production deployment

## Build the WASM bundle

```bash
cd examples/crm-demo
trunk build --release
```

The workspace release profile is tuned for a fast build of an optimized binary:

```toml
[profile.release]
opt-level = 3
```

`Trunk.toml` sets `release = true`, so `trunk serve` uses the same profile. For a
smaller shipping bundle, add thin LTO and a single codegen unit (build time grows
from a few minutes to roughly half an hour):

```bash
CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
  trunk build --release
```

Trunk runs `wasm-opt` (via `wasm-bindgen` + binaryen) when available. Other
useful knobs:

```bash
# smaller, slightly slower
RUSTFLAGS="-C opt-level=s" trunk build --release

# inspect size
ls -lh dist/
```

Expected output in `dist/` (measured for this demo):

```
index.html                  1.5 KB
crm-demo-<hash>.js          47 KB   (8.1 KB gzip)
crm-demo-<hash>_bg.wasm     5.9 MB  (897 KB gzip / 504 KB brotli)
tailwind-<hash>.css         37 KB   (6.7 KB gzip)
```

Serve the wasm with brotli or gzip — it is the only large asset, and Trunk's
hashed filename makes it immutably cacheable.

Serve `dist/` from any static host. The app is a CSR SPA: every route is a signal,
so a single `index.html` is enough (no server-side rewrite rules required).

## Build the backend

```bash
cargo build --release -p crm-server
./target/release/crm-server
```

Container example (multi-stage):

```dockerfile
FROM rust:1.99 AS build
WORKDIR /app
COPY . .
RUN cargo build --release -p crm-server

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /app/target/release/crm-server /usr/local/bin/crm-server
EXPOSE 3000
CMD ["crm-server"]
```

## Configure the API base URL

The demo hardcodes `http://127.0.0.1:3000/api` in `examples/crm-demo/src/main.rs`.
For deployment, replace it with your origin — ideally same-origin so CORS
disappears:

```rust
const API_BASE: &str = "/api";
```

Then reverse-proxy `/api` to the Axum service:

```nginx
server {
    listen 80;
    root /var/www/rust-admin/dist;

    location /api/ {
        proxy_pass http://127.0.0.1:3000;
        proxy_http_version 1.1;
        proxy_set_header Connection "";
        proxy_buffering off;            # required for SSE
        proxy_cache off;
    }

    location / {
        try_files $uri /index.html;
    }
}
```

`proxy_buffering off` (and `X-Accel-Buffering: no` on some setups) matters: with
buffering enabled the SSE stream will arrive in chunks or not at all.

## Caching

| Asset | Header |
| :--- | :--- |
| `*.wasm` (hashed) | `Cache-Control: public, max-age=31536000, immutable` |
| `*.js`, `*.css` (hashed) | same |
| `index.html` | `Cache-Control: no-cache` |
| `/api/*` | `no-store` |

Trunk hashes filenames, so immutable caching is safe.

## Hardening checklist

1. **Replace the role header.** Derive the role from a verified session:
   ```rust
   async fn role_from_session(headers: &HeaderMap) -> Role { /* JWT / cookie */ }
   ```
   and ignore `x-admin-role` entirely.
2. **Restrict CORS.** `CorsLayer::permissive()` is for the demo; allow only your
   origin.
3. **Remove chaos endpoints** (or gate `x-simulate-error` behind
   `cfg!(debug_assertions)`).
4. **Persist before broadcasting.** Write the row, then emit the delta; a failed
   write must not reach SSE consumers.
5. **Rate-limit mutations** and cap `per_page` (the demo allows 100k rows in one
   response).
6. **Validate on both sides.** The client validator is UX; the server must validate
   again before persisting.
7. **Audit to durable storage.** `AuditController` is in-memory; ship events to a
   table or log sink.
8. **Serve over HTTPS** — SSE and cookies both assume it.

## Observability

* `GET /api/health` returns `{"status":"ok"}` for load balancers.
* SSE reconnects automatically; monitor connection counts and `broadcast` lag.
* The UI's telemetry bar already exposes SWR hits, fetches, rollbacks and SSE state;
  mirror those counters into your metrics backend by wrapping `QueryClient`.
* The demo mounts `<TelemetryHud />` (toggle with `⌘.` / `Ctrl+.`). Every value is
  measured: `requestAnimationFrame` frame time/FPS, `performance.memory` only where
  the browser exposes it (otherwise `N/A`), SWR counters from
  `QueryClient::cache_stats()`, and the shared SSE feed's connected/seq/lagged state.
  Nothing shown by the HUD is hardcoded or synthetic.

## Scaling notes

| Concern | Approach |
| :--- | :--- |
| Multiple API instances | external pub/sub (Redis, NATS) for deltas |
| Large datasets | paginate server-side; the grid virtualizes, it does not fetch less |
| Read replicas | implement `DataProvider::get_list_raw` against a read pool |
| Optimistic conflicts | return `409` + current row; the client rolls back and toasts |

## Upgrading Leptos / Tailwind

* Leptos: the code targets **0.8** (MSRV 1.88). 0.9 is an RC; pin
  `leptos = "0.8"` until you are ready to migrate.
* Tailwind: pinned to **3.4** because the stylesheets use `@tailwind` directives.
  Tailwind 4 changes the CSS entry format and the CLI.
* SQLx: pinned to **0.7** for the `QueryBuilder` API used in `admin-sqlx`.

Run the full gate after any upgrade:

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo check --target wasm32-unknown-unknown -p crm-demo
cd examples/crm-demo && trunk build --release
```

---

Back to [Introduction](../introduction/overview.md)
