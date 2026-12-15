# Setup wizard & database connections

`admin-ui::setup_wizard` is a four-step first-run wizard. Every button calls a
server endpoint; nothing is simulated locally.

```rust,ignore
use admin_ui::{setup_wizard, AdminClient};

view! {
    {setup_wizard(
        AdminClient::new("http://127.0.0.1:3000/api"),
        Callback::new(move |_| go_to_dashboard()),
    )}
}
```

## Control plane

| Method | Path | Purpose |
| :--- | :--- | :--- |
| `GET` | `/api/_admin/setup` | mode, setup state, connection profiles, resource row counts |
| `POST` | `/api/_admin/setup/seed` | rebuild resources from the host's seed data |
| `GET` | `/api/_admin/connections` | list profiles (URIs redacted) |
| `POST` | `/api/_admin/connections` | register a new connection profile |
| `POST` | `/api/_admin/connections/{id}/test` | open a pool, run a real query |
| `POST` | `/api/_admin/connections/{id}/activate` | swap the live storage backend |

These routes are mounted automatically by `AdminAxumRouter::into_router` via
`admin_axum::setup::setup_router` and `admin_axum::connections::connections_router`.
In session mode, `GET /api/_admin/setup` remains readable before sign-in for
first-run discovery; `POST /api/_admin/setup/seed` and all
`/api/_admin/connections*` routes require `Admin`.

## Step 1 — administrator

The wizard reads `setup_required` first, before offering protected database
actions. In session mode with no users it shows the bootstrap form; the server
enforces the password rule and the one-time bootstrap. Once an administrator
exists, sign in from the login screen if you are not already authenticated. In
development-header mode it explains that there is no user store, rather than
collecting credentials that cannot be used.

## Step 2 — database

In session mode, `Test` and `Activate` stay disabled until you are signed in as
an `Admin` (and the server enforces the same guard with `401`/`403`).

`Test` calls `StorageBackend::probe`: it opens a pool, executes a trivial query,
measures wall-clock latency, and counts rows with a real `SELECT COUNT(*)`.
`Activate` swaps the backend used by every CRUD handler while the process keeps
running, serialized against setup seeding. If a swap fails mid-way, every
resource is currently rolled back to a fresh in-memory backend and the
registry's active-profile flag is reset to the in-memory profile (restoring the
prior backend is tracked in issue #3).

A driver without an adapter (`MongoDB`, `Firestore`) reports a `400` with the
reason. The translator crates build query documents; they do not pretend to be
drivers.

> The `test` endpoint returns the refreshed profile itself, including
> `ConnectionStatus::Connected { latency_ms, record_count }` — numbers measured
> on this machine, not constants.

## Step 3 — roles

The table is generated from `Role::can_read/can_create/can_edit/can_delete/can_audit`.
These are the same predicates the request guards call.

## Step 4 — seed data

`POST /api/_admin/setup/seed` takes `{ "keep": N, "resources": [...] }` and rebuilds the
in-memory store from the host's seed functions, clamping `keep` to what the host
actually supplied. It only runs while every resource and the active profile use
the in-memory backend; if SQLite or PostgreSQL is active, the server rejects the
request with `409 Conflict` (serialized against backend activation) instead of
detaching the live SQL backend. The response reports the resulting row count per
resource, which is what the wizard displays. `keep: 0` produces a blank
workspace.

```bash
curl -s -X POST http://127.0.0.1:3000/api/_admin/setup/seed \
  -H 'content-type: application/json' -d '{"keep":1000}'
# {"seeded":[{"name":"customers","rows":1000,"seed_capacity":1000}, ...]}
```

## Postgres

The repository's own Postgres target is a Docker container on port **5435**:

```bash
docker run -d --name rust-admin-pg -p 5435:5432 \
  -e POSTGRES_PASSWORD=postgres -e POSTGRES_DB=rust_admin postgres:16

TEST_POSTGRES_URL=postgres://postgres:postgres@localhost:5435/rust_admin \
  cargo test -p admin-db --test postgres_roundtrip
```

The round-trip test creates the table, writes, filters, sorts, pages, soft-deletes
and restores through the real backend. Two tests pass against the container.
