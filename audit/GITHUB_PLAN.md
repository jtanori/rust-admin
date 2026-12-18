# GitHub Plan Snapshot (Milestones & Issues)

> Active planning source of truth captured from GitHub.
> Raw `docs/**/ADD-*.md` files are intentionally ignored (see `audit/PLANNING_SOURCES.md`).

- **Milestones**: 7 total
- **Issues**: 43 total (31 open, 12 closed)
- **Warning**: Older `gh` CLI detected (no `--slurp`); milestones are capped at the first 100.

## Milestone #3: M2: Lifecycle States, Auth & Setup [OPEN]
- Due: `none` | Open: 0 | Closed: 2 | https://github.com/jtanori/rust-admin/milestone/3
- Description: Auth/sessions/bootstrap, first-run setup wizard, UI lifecycle states (skeleton/empty/error/offline/confirm), settings route, and auth/wizard hardening.

- [CLOSED] #2: Add UI lifecycle state components (admin-ui::skeleton and admin-ui::states) [`enhancement`]
- [CLOSED] #3: Add workspace settings route, session-auth demo wiring, and real rollback on DB switch failure [`enhancement`, `security`]

## Milestone #4: M3: Grid, Filtering, Forms & Calendar [OPEN]
- Due: `none` | Open: 0 | Closed: 8 | https://github.com/jtanori/rust-admin/milestone/4
- Description: Stabilize WIP 7a55dd3, wire CalendarView & VisualFilterBuilder, master-detail & get_many_reference, multi-sort, relational/array inputs, autosave, lifecycle middleware + RPC, and soft-delete recycle bin.

- [CLOSED] #1: Stabilize WIP commit 7a55dd3, setup wizard client, control-plane auth, and docs [`bug`, `documentation`, `security`, `ci`]
- [CLOSED] #4: Wire VisualFilterBuilder and CalendarView into ResourcePage (plus DnD reschedule) [`enhancement`]
- [CLOSED] #5: Implement DataProvider::get_many_reference and master-detail child sub-tables [`enhancement`]
- [CLOSED] #6: Add multi-column sorting and advanced grid column controls [`enhancement`]
- [CLOSED] #7: Add relational, multi-select, and repeatable array form inputs [`enhancement`]
- [CLOSED] #8: Add form autosave and unsaved-changes guard [`enhancement`]
- [CLOSED] #9: Add DataProvider lifecycle middleware and custom RPC actions [`enhancement`]
- [CLOSED] #10: Wire soft-delete recycle bin UI and restore/purge endpoints [`enhancement`]

## Milestone #5: M4: Theming, i18n, Navigation & Telemetry [OPEN]
- Due: `none` | Open: 4 | Closed: 1 | https://github.com/jtanori/rust-admin/milestone/5
- Description: Theme token configurator & CSS variable migration, reactive i18n & switcher, grouped navigation & breadcrumbs, federated search, guided tour, measured telemetry HUD, and real dashboard series.

- [OPEN] #11: Build theme configurator and migrate UI primitives to --ra-* CSS tokens [`enhancement`]
- [OPEN] #13: Add grouped navigation, breadcrumbs, and permission-aware sidebar [`enhancement`]
- [OPEN] #14: Add global federated search, guided onboarding tour, and measured telemetry HUD [`enhancement`, `performance`]
- [OPEN] #15: Replace hardcoded illustrative chart series in admin-dashboard with real aggregates [`enhancement`]
- [CLOSED] #12: Add reactive I18nController, locale switcher, and TranslatableFieldTabs [`enhancement`]

## Milestone #6: M5: Schemas, OpenAPI, Editors & AI [OPEN]
- Due: `none` | Open: 5 | Closed: 0 | https://github.com/jtanori/rust-admin/milestone/6
- Description: Dynamic JSON-Schema forms, OpenAPI route & inference + cargo admin infer, Markdown/JSON editors, AiProvider contract, and relationship helpers.

- [OPEN] #16: Render dynamic forms from admin-core::schema JSON Schema subset [`enhancement`]
- [OPEN] #17: Expose OpenAPI route, runtime schema inference, and cargo admin infer [`enhancement`]
- [OPEN] #18: Add Markdown/rich-text and JSON/code editors [`enhancement`]
- [OPEN] #19: Add AiProvider trait, local deterministic provider, and server-proxied HTTP contract [`enhancement`]
- [OPEN] #20: Add relationship helpers (1:1, 1:N, N:M join-table sync) [`enhancement`]

## Milestone #7: M6: Facade, Docs & Final Audit [OPEN]
- Due: `none` | Open: 2 | Closed: 0 | https://github.com/jtanori/rust-admin/milestone/7
- Description: Unified rust-admin facade crate with feature flags, documentation updates, measured performance benchmarks, and the 18-file audit/ report suite (docs/AUDIT.md).

- [OPEN] #21: Create unified rust-admin facade crate with feature flags [`enhancement`]
- [OPEN] #22: Run measured performance benchmarks and produce the 18-file audit/ report suite [`documentation`, `audit`, `performance`]

## Milestone #1: M0: Baseline & Tooling [CLOSED]
- Due: `none` | Open: 0 | Closed: 0 | https://github.com/jtanori/rust-admin/milestone/1
- Description: Baseline commit, docs/RECONCILIATION.md, audit/ENVIRONMENT.md baseline logs, and sqlx 0.8 upgrade.

_No issues fetched in this milestone._

## Milestone #2: M1: Storage Backends & Control Plane [CLOSED]
- Due: `none` | Open: 0 | Closed: 0 | https://github.com/jtanori/rust-admin/milestone/2
- Description: admin-core config/trash/querying, admin-db (InMemory/SQLite/PostgreSQL + registry), admin-axum over StorageBackend + /api/_admin/connections, and Mongo/Firestore query translators.

_No issues fetched in this milestone._

## No Milestone

- [OPEN] #34: Follow-up: mutation concurrency, cache rollback, and store-boundary hardening (from #32)
- [OPEN] #36: Follow-ups from PR #35 (relational, multi-select, and array inputs)
- [OPEN] #37: Enforce ColumnDef::readonly in DataGrid and transactional SQL batch updates
- [OPEN] #38: Follow-up polish from PR #35 round-4 review (reference picker & ID variant boundaries)
- [OPEN] #43: Harden autosave: partial PATCH/concurrency and persistent cross-store draft isolation
- [OPEN] #44: Distinguish in-flight AutoCommit writes in unsaved-changes discard prompts
- [OPEN] #46: Harden resource-page concurrency & multi-tab drafts: remount reservations, targeted rollback, draft write IDs
- [OPEN] #49: Harden soft-delete storage, seed isolation, and SSE/lifecycle boundaries (from PR #47)
- [OPEN] #50: Add pagination and search to RecycleBinDrawer beyond 1,000 rows (from PR #47)
- [OPEN] #51: Distinguish uncertain network audit outcomes and definite pre-write batch undo rejections (from PR #47)
- [OPEN] #54: Complete ra-audit-log parity with persistent events and record timelines
- [OPEN] #55: Complete ra-calendar week/day views, resizing, and interval filtering
- [OPEN] #56: Add grouped and pivoted datagrid modes with correct server/client aggregation
- [OPEN] #57: Add deny-first rule-based RBAC engine and access-gated UI
- [OPEN] #58: Complete ra-realtime pub/sub and collaborative lock lifecycle
- [OPEN] #59: Complete form-layout parity with accordion and edit-dialog APIs
- [OPEN] #60: Add tree drag-and-drop reparenting, ordering, and lazy loading
- [OPEN] #61: Complete editable datagrid keyboard, editor, and validation semantics
- [OPEN] #62: Enterprise coverage audit and implementation notes for existing gaps
- [OPEN] #63: Atomic cross-resource profile activation, router-scoped SSE invalidation, and generation-guarded writes
- [CLOSED] #24: Follow-up: setup wizard rollback refresh, LiveFeed reconnect, and SwitchableBackend write-drain
