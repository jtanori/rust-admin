# Quickstart

## Prerequisites

* Rust **1.99+** (pinned by `rust-toolchain.toml`)
* `wasm32-unknown-unknown` target
* Trunk (the Rust WASM bundler)
* Node 20+ (only for the Tailwind CSS build step)

```bash
rustup target add wasm32-unknown-unknown
cargo install --locked trunk
```

## 1. Install the CSS toolchain

```bash
cd examples/crm-demo
npm install
```

This installs a pinned Tailwind 3.4. Trunk runs `npx tailwindcss` as a
`pre_build` hook (see `Trunk.toml`) and writes `tailwind.css`, which `index.html`
loads with `data-trunk rel="css"`.

## 2. Start the backend

```bash
cargo run --release -p crm-server
```

```
🚀 RustAdmin Axum backend listening on http://localhost:3000
   ├─ /api/customers   100,000 rows
   ├─ /api/products     10,000 SKUs
   ├─ /api/orders       50,000 records
   ├─ /api/categories   hierarchical tree
   ├─ /api/events/live-stream   SSE deltas
   └─ /api/health
```

Sanity check:

```bash
curl -s 'localhost:3000/api/customers?page=1&per_page=3&search=Wayne&sort_field=id&sort_order=Desc'
```

> **🔐 Session mode:** start the backend with a 32+ byte secret to require real
> sign-in instead of trusting `x-admin-role`:
>
> ```bash
> ADMIN_SESSION_SECRET='correct horse battery staple 42 bytes!!' cargo run --release -p crm-server
> ```
>
> The frontend discovers the mode from `GET /api/_admin/auth/status`, shows a
> real bootstrap/login form, sends `credentials: include`, hides the RBAC
> switcher and opens SSE only after sign-in. `ADMIN_CORS_ORIGINS` overrides the
> allowed demo origins (`http://127.0.0.1:8080`, `http://localhost:8080`). See
> [Authentication & sessions](../enterprise/authentication.md).

## 3. Start the frontend

```bash
cd examples/crm-demo
trunk serve --open
```

Trunk compiles the crate to WASM, runs the Tailwind hook, and serves
`http://127.0.0.1:8080`.

> **⚡ Performance note:** `Trunk.toml` sets `release = true`, so `trunk serve`
> builds an optimized WASM bundle (the same profile as `cargo build --release`).
> The first compile takes a few minutes; the demo parses a 100k-row JSON payload
> in the browser and a debug build takes close to a minute to render the first
> rows. While the dataset loads, the grid shows a "Loading records from the data
> provider…" state and the header a "Loading rows…" badge.

> **💡 Offline mode:** the demo does not require the backend. The first request
> failure switches `ResilientDataProvider` to its in-memory dataset and the
> telemetry bar reports `In-memory fallback`. Press **Reconnect** after starting
> the server.

## 4. Try the workflows

| Action | Result |
| :--- | :--- |
| `⌘K` / `Ctrl+K` | Command palette: navigate, switch role, toggle chaos |
| `⌘.` / `Ctrl+.` | Toggle the measured Telemetry HUD (rAF FPS/frame time, memory when exposed else `N/A`, SWR cache counters, SSE state) |
| Double-click a cell | Inline edit; `Enter` commits, `Escape` cancels |
| Select rows | Floating bulk toolbar (bulk status, export, delete) |
| `status:Active amount:>5000` in the filter | Structured DSL filtering |
| Quick Edit | Slide-over form, live validation, History tab |
| `⌘Z` / `⌘⇧Z` | Undo / redo with compensating backend calls |
| Tick "Simulate HTTP 500" | Optimistic change rolls back atomically |

## 5. Build for release

```bash
cd examples/crm-demo
trunk build --release
```

The default release profile uses `opt-level = 3` with Cargo's default codegen
units and no LTO, which keeps rebuilds fast enough for `trunk serve`. For a
shipping bundle, add thin LTO and a single codegen unit:

```bash
CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
  trunk build --release
```

See [Production deployment](../recipes/production-deployment.md).

## 6. Run the tests

Two helper scripts wrap the common flows:

```bash
./scripts/dev.sh      # backend + trunk serve, with cleanup on Ctrl-C
./scripts/verify.sh   # fmt + clippy + tests + wasm check + mdbook build
```

Or run them individually:


```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo check --target wasm32-unknown-unknown -p crm-demo
```

## Troubleshooting

| Symptom | Cause | Fix |
| :--- | :--- | :--- |
| `tailwindcss: not found` | npm dependencies missing | `npm install` inside `examples/crm-demo` |
| Blank page, console shows CORS | backend not running or wrong port | start `crm-server`; the fallback should still render |
| `error: toolchain '1.99.1' is not installed` | rustup only has `stable` | `rustup toolchain install 1.99.1` |
| SSE never says "SSE live" | backend offline or `/api/events/live-stream` blocked | check `curl -N localhost:3000/api/events/live-stream` |

---

Next: [Architecture →](architecture.md)
