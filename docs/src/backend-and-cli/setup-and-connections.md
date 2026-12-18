# Setup wizard & database connections

`admin-ui::setup_wizard` is a four-step first-run wizard. Every button calls a
server endpoint; nothing is simulated locally.

For day-to-day operation there is also `admin-ui::settings_panel` — a
two-tab settings view (database connections + workspace preferences) meant to
live on a `/settings` route beyond first-run setup. See
[Settings panel](#settings-panel) below.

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
running, serialized against setup seeding. Before touching any resource the
handler snapshots each one's live backend (`ErasedSwitch::snapshot`); if any
resource fails to switch, each snapshot is restored (`ErasedSwitch::restore`)
and the registry's active-profile flag returns to the profile that was active
before the attempt. A failed switch therefore never leaves a resource on a fresh
in-memory store or drops rows written while the prior backend was live.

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

## Settings panel

`admin_ui::settings_panel(AdminClient::new("http://127.0.0.1:3000/api"))`
renders a full-page settings view, intended for a `/settings` route (the CRM
demo serves it at `/settings`, reachable from the sidebar and the command
palette):

| Tab | What it does |
| :--- | :--- |
| **Database connections** | Lists profiles with status badges, runs `Test` (`POST …/test`) and `Activate` (`POST …/activate` with prior-backend rollback), and registers a new profile (`POST /api/_admin/connections`) with driver, URI, database name and pool size. |
| **Workspace preferences** | The theme configurator — color mode (light / dark / system), accent, surface preset (shadcn/ui default, optional Material), corner radius, font scale, theme JSON import/export — plus grid density, locale, mutation mode, realtime SSE and sound effects. Each change persists to `localStorage` (`rust-admin:preferences:v1`) and applies live through the `--ra-*` tokens. |

> **Version note.** A build older than the theme configurator rewrites
> `rust-admin:preferences:v1` without the `theme_mode`, `theme_preset`,
> `theme_radius_px` and `theme_font_scale_pct` fields — serde drops what
> its struct does not declare, and re-saving cannot recover what an old
> build already dropped. Do not run pre- and post-configurator builds
> against the same workspace concurrently. **Export the theme (Settings →
> theme JSON) before a rollback and import it after upgrading** to
> restore the previous mode, preset, radius and font scale. Export from a
> freshly loaded tab (reload first): the export snapshot shows what that
> page is displaying, so a tab that has been open since before another
> tab's save may show an older painted theme than storage holds. If a
> theme save *failed* (storage rejected the write), the choice lives only
> in this session — export from the current tab **before** reloading,
> because a reload discards it.

The panel is styled entirely with semantic Tailwind tokens mapped to CSS
custom properties (`surface`, `panel`, `muted`, `line`, `ink`, `subtle`,
`accent`, `positive`, `warning`, `danger`, `danger-fg`, `danger-text`,
`positive-text`, `--ra-radius`) rather than literal
`zinc-*` utilities. The demo defines the no-JS fallback in
`examples/crm-demo/input.css` (`:root` and `.dark` blocks) and maps them in
`tailwind.config.js`; `admin-ui::theme` resolves the color mode (including
live `prefers-color-scheme` tracking for `system`), sets the `dark` class and
writes the full token set — accent, radius, font scale and the mode's surface
palette from the selected preset — onto the document root. The public
entry point is `apply_preferences`; it resolves the mode itself and is
what hosts should call (`apply_theme` is crate-internal). Status tokens
(`--ra-danger`,
`--ra-positive` and their `-fg` companions) are **not** written at runtime:
they are stylesheet-owned constants, so a host must ship them — copy the
`:root` / `.dark` blocks from `examples/crm-demo/input.css` — even when
JavaScript applies the theme, or destructive buttons and status text render
with unset colors. See `audit/theme-migration.md` for which components are
fully migrated and which remain PARTIAL.

In session mode the panel shows the server's auth mode and the signed-in role,
and disables `Test` / `Activate` / `Save` until an administrator is signed in
(the server enforces the same guard with `401`/`403`).
