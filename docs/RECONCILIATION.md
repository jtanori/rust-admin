# Rust-Admin → React-Admin Community + Enterprise reconciliation

This document maps every proposal in `docs/ADD-01.md … ADD-07.md` onto the actual
repository, and records the decisions taken for the parity program. It is the
single source of truth for both the implementation milestones and the final
`audit/` report.

Legend: **BUILT** = already in the repo and tested · **REAL** = will be built as
specified but with real mechanics · **FIXED** = ADD text has a flaw that must be
corrected before building · **DEFERRED** = not in this pass, reported honestly in
the audit.

## 1. Already built (baseline, 84 tests)

12 crates (`admin-core`, `admin-macros`, `admin-forms`, `admin-query`,
`admin-ui`, `admin-grid`, `admin-leptos`, `admin-rest`, `admin-axum`,
`admin-sqlx`, `admin-dashboard`, `admin-cli`) and three example crates
(`crm-shared`, `crm-server`, `crm-demo`).

Working and tested: virtual grid (100k rows, 18 mounted `<tr>`), inline cell
editing, tree grid, Kanban board, RBAC field masks + row predicates, SSE hub and
single-connection `LiveFeed`, SWR cache, optimistic mutations with snapshot
rollback, undo/redo with compensating updates, session revisions + diffs, smart
query DSL + saved views, bulk actions, RFC 4180 CSV (BOM) / JSON export, command
palette, toasts, audit log (session), `DataLoader` + reference display, upload
zone, wizard/tabbed forms, presence badge, SVG dashboard, CLI scaffolder, Axum
CRUD/batch/SSE router, SQLx query builders.

## 2. Proposals that must not be built as written

The ADD documents were written before the repository audit. Several snippets
simulate behaviour that `ADD-06` and `AUDIT.md` explicitly forbid presenting as
complete. Each is rebuilt for real or reported as missing.

| ADD item | Problem | Decision |
| :--- | :--- | :--- |
| `ConnectionRegistry::test_connection` (URI prefix check, `latency = 1ms`, `record_count = 160_000`) | A syntax check is not a connection; hardcoded metrics are `MOCK` | **REAL**: open a pool, run `SELECT 1`, measure wall-clock latency, count rows |
| `set_active_profile` flipping `is_active` | A flag is not a storage switch | **REAL**: `SwitchableBackend<T>` swaps the live `StorageBackend<T>` used by the router |
| “MongoDB / Firestore adapters” that only emit JSON | A translator is not an adapter | **FIXED**: translators ship as `admin-sqlx` builders; drivers stay `MISSING` |
| Calendar bucketing by `id % 28` | Not a calendar | **REAL**: parse actual date fields, correct month grid, write-back on drop |
| Telemetry HUD hardcoding `60.0 FPS` / `21.4 MB` | Not measured | **REAL**: `requestAnimationFrame` timing, `performance.memory` when available, live cache counters |
| Setup wizard “Test Connection” setting `ping_ok = true` locally | Fake test | **REAL**: calls `POST /api/_admin/connections/:id/test` |
| `get_many_reference` filtering after `get_list` | `ADD-06` calls this incorrect | **FIXED**: `filter.fields` applied by the provider before pagination |
| “AI” = capitalise / punctuate / `pls → please` | `ADD-06`: a string formatter is not an AI implementation | **FIXED**: `AiProvider` trait + local deterministic provider (labelled non-LLM) + server-proxied HTTP contract |
| CSV import via `split(',')` | Breaks the RFC 4180 output we export | **REAL**: quoted-field parser with tests |
| `SystemConfigPanel` hardcoding `zinc-900` | Conflicts with the theme engine | **REAL**: semantic tokens |
| `x-admin-role` header authorises mutations | Client-selected role is not authentication | **REAL**: argon2 password + signed session cookie; role resolved server-side |
| `ADD-05` tables listing `PageMode::Show`, `RecordFieldRow`, 25 inputs, etc. | Target map, not code | Treated as acceptance criteria; built items are listed per milestone, the rest are `MISSING` |

## 3. Proposals merged

- `ColumnInspectorPopover` (ADD-01) and column visibility (ADD-02 #5) are one component.
- Aggregation footer appears in ADD-02 #1 and #5 — built once in `admin-grid`.
- Loading / empty / error states appear in ADD-01, ADD-02 and ADD-03 — one
  implementation in `admin-ui::skeleton` / `admin-ui::states`.
- ADD-04's "AI copilot" and ADD-06's `admin-ai` are one module.

## 4. Decisions

| Question | Decision |
| :--- | :--- |
| Sequencing | Milestones M0–M6, each ending green (fmt, clippy, tests, wasm, browser smoke) |
| Storage | Real `InMemory`, `SQLite`, `PostgreSQL` (Docker-verified) backends; Mongo/Firestore stay translators and are reported `MISSING` |
| Auth | Real local auth: argon2 + signed private cookie + first-run bootstrap; the role header is no longer trusted |
| AI | `AiProvider` trait, local deterministic provider (non-LLM), server-proxied HTTP contract (unverified without a key) |
| Theme | Token system + presets + configurator; shell/primitives migrated, older zinc classes reported `PARTIAL` |
| Audit | 18 files in `audit/` (superset of AUDIT-02's 14) after implementation, statuses from code inspection + tests only |

## 5. Milestone map

| Milestone | Content |
| :--- | :--- |
| M0 | Baseline commit, this document, baseline logs, `sqlx` 0.8 |
| M1 | `admin-core::config`/`trash`/i18n-ready timestamps, `admin-db` (`StorageBackend<T>`, InMemory/SQLite/Postgres, registry), `admin-axum` over backends + `/api/_admin/connections`, `MongoQueryTranslator`/`FirestoreQueryTranslator` |
| M2 | Lifecycle states, first-run wizard, password auth + sessions + bootstrap, settings route |
| M3 | Master-detail, aggregation footer, server-side `get_many_reference`, column controls, density, multi-sort, visual filter builder, RFC 4180 import, relational/array inputs, autosave, lifecycle middleware + RPC, calendar |
| M4 | Theme tokens/configurator, i18n, grouped navigation + breadcrumbs, federated search, tour, measured telemetry |
| M5 | JSON-Schema forms (documented subset), inference + OpenAPI + `cargo admin infer`, Markdown/JSON editors, AI provider contract, relationship helpers |
| M6 | `rust-admin` facade with feature flags, docs, 18-file audit with measured-only performance |

## 6. Status

| Gate | State | Evidence |
| :--- | :--- | :--- |
| M0 | **done** | workspace committed, baseline logs from `scripts/prep_phase0_audit.sh`, `sqlx` 0.8 |
| M1 | **done** | `admin-db` (InMemory/SQLite/Postgres) + registry + real probes; `StorageBackend` router; Postgres round trip passes against the 5435 container (2 tests); Mongo/Firestore translated to query builders, drivers reported `MISSING` |
| M2 | **done** | `admin-auth` (Argon2id, HMAC sessions, user store), `/api/_admin/auth/*`, `/api/_admin/setup`, session-mode guards on `/api/_admin/connections*` and `/api/events/live-stream`, first-run wizard + typed client, `/settings` panel (database connections + workspace preferences on semantic `--ra-*` tokens), `credentials: include` on `RestDataProvider`, `ADMIN_SESSION_SECRET` session-mode launch + real login/bootstrap/logout in `crm-demo`, prior-backend rollback on a failed activation (#3), and `admin-ui::skeleton` & `admin-ui::states` wired into `ResourcePage<T>` and `crm-demo` (#2) |
| M3 | **done** | aggregation, calendar math, `calendar_view`, RFC 4180 import, density, column visibility, footer aggregates, preferences persistence, import dialog, `Order.placed_on` + `calendar` attribute, inline row-detail expansion (RBAC-aware), `VisualFilterBuilder` + quoted `query_dsl` round-trip, `VisualFilterBuilder` & `calendar_view` wired into `ResourcePage<T>` with persisted `ViewMode::Calendar` and DnD rescheduling (#4), `get_many_reference` (raw + typed, `QueryFilter.fields` before pagination across Rest/Memory/admin-db with unit tests), `virtual_data_grid` custom row-expand renderer (`DetailRenderer<T>` via context) with detail-height-aware virtualization, and a `<ReferenceManyField>` orders-under-customer sub-table example in `crm-demo` (#5), multi-sort (Shift+click priority chain over `RestListQuery`/`apply_list_query`/`use_list`, repeated `sort=` wire pairs) and column controls (reorder/resize/pin via `ColumnLayout` in `WorkspacePreferences`, visible-column `colspan`s) (#6). relational/multi-select/array/specialized form inputs (`ReferenceAutocompleteInput`, `MultiTagSelectInput`, `DualListTransfer`, `ArrayFieldIterator`, `ArrayStringInput`, `Switch`, `NullableBooleanInput`, `DatePicker`, `TimePicker`, `DateTimePicker`, `ColorPicker`) plus `ReferenceFieldMeta` / `AdminResource::reference_fields()` and `#[derive(AdminResource)]` `reference` / `reference_label` / `Option<bool>` / `Vec<String>` / typed-input wiring (#7). form autosave and unsaved-changes guard (`FormContext` reactive baseline/`check_valid`/`mark_clean`/`replace_values`, `AutoSaveConfig`/`AutoSaveMode::{Off, Draft, AutoCommit}`/`AutoSaveStatus`, versioned `localStorage` draft helpers, `<AutoSaveIndicator />`, `UnsavedChangesGuard`/`install_beforeunload_guard`/`<UnsavedChangesDialog />`, guarded `<Sheet>` `Escape`, wired into `ResourcePage<T>` and `crm-demo`) (#8). lifecycle middleware (`LifecycleDataProvider` FIFO hooks: `before_create`/`after_read`/`before_update`/`before_delete` with ordering, payload-mutation and short-circuit tests) plus custom RPC actions (`invoke_rpc_raw` + typed `invoke_rpc`, global `POST /api/_rpc` (reserved namespace, mounted only with `AdminAxumRouter::with_rpc_provider`) with signed-session-by-default identity passed into the provider (`invoke_rpc_as`/`RpcCaller`), write-capable-role gate, bounded admission on a persistent executor, `RestDataProvider`/`ResilientDataProvider` forwarding with no local failover) (#9). soft-delete recycle bin (`#[admin(soft_delete)]`, `AdminResource::supports_soft_delete`, `GetListParams::{with_trash, trash_filter}`, `DataError::Conflict`, restore/purge endpoints in `admin-axum` with RBAC + payload-redacted SSE, CAS-guarded `StorageBackend` methods in `InMemoryBackend`/`SqlBackend`, `DataProvider` + `RestDataProvider`/`ResilientDataProvider`/`LifecycleDataProvider` wiring, `<RecycleBinDrawer />` + undo/redo & audit logging in `ResourcePage<T>`, enabled across `crm-shared` resources) (#10) |
| M4 | **in progress** | `admin-core::theme` and `admin-core::i18n` primitives; theme configurator (#11): color mode light/dark/system with live `prefers-color-scheme` tracking, accent, surface presets (`shadcn` default + `material`, pure data — no JS runtime dependency), corner radius, font scale, and theme JSON import/export (`ThemeExport`), all persisted in `WorkspacePreferences` and applied to `document.documentElement` by `admin-ui::theme`; `AppShell`, button, input, label and badge migrated from literal `zinc-*`/`indigo-*`/`rose-*` classes to `var(--ra-*)` tokens with the remaining components reported PARTIAL in `audit/theme-migration.md`. reactive `I18nController`, `<I18nProvider />`, `<LocalesMenuButton />`, `<TranslatableFieldTabs />`, expanded 5-locale `admin-core::i18n` catalog with locale-aware formatting/overrides, and progressive wiring across `AppShell`, `crm-demo`, `settings_panel`, `setup_wizard`, lifecycle states, grids, and `ResourcePage<T>` (#12). server-side/provider-side active-row aggregation (`AggregateQuery`, `AggregateResult`, `compute_aggregate`, `DataProvider::aggregate`, `StorageBackend::aggregate`, `GET /api/{resource}/_meta/aggregate`) and data-driven `admin-dashboard` (`DashboardOverview` / `DashboardData` with empty/loading/error states and non-finite-safe SVG paths) wired into `crm-demo` (resources without a date field display explicit \"No trend\" indicators rather than fabricated series) (#15). Remaining: grouped nav + breadcrumbs (#13), federated search + tour + measured telemetry (#14) |
| M5 | **started** | `admin-core::schema` subset validator and `admin-core::openapi` generator primitives only. Remaining: dynamic JSON-Schema forms (#16), OpenAPI route + inference + `cargo admin infer` (#17), Markdown/JSON editors (#18), `AiProvider` contract (#19), relationship helpers (#20) |
| M6 | **started** | `scripts/measure_perf.sh` benchmark script and initial mdBook pages. Remaining: `rust-admin` facade crate (#21), measured benchmarks + 18-file `audit/` report suite (#22) |

### Honest gaps to carry into the audit

* The demo defaults to development-header mode so the RBAC switcher keeps
  working without accounts. Session auth is wired end-to-end behind
  `ADMIN_SESSION_SECRET`: `crm-server` switches to `secure_auth` + an explicit
  `session_cors` allowlist, and `crm-demo` discovers the mode from
  `GET /api/_admin/auth/status`, shows the real bootstrap/login form, sends
  `credentials: include`, and reconnects SSE after sign-in.
* Mongo and Firestore are query translators only; no driver is implemented.
* `theme`, `schema`, and `openapi` are built as standalone primitives;
  UI/page integration and the remaining M4–M6 items are tracked in GitHub
  issues #11–#22 (`i18n` controller, locale switcher, translatable field tabs,
  and progressive catalog wiring landed in #12).
