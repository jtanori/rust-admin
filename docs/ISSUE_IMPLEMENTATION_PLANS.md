# Issue implementation plans: behavior decisions and acceptance criteria

> Review date: 2026-12-20. These are concrete proposed implementation contracts prepared from the current source tree and linked audit notes. They are not code changes and are not yet copied into the GitHub issue bodies because GitHub rejected issue-edit permission for this integration. Treat decisions as proposals for maintainer review, especially compatibility-affecting choices.


---

## Issue #97

Follow-up to the architecture review of #96 (implements #73). Declared select values are reflected in the admin UI and typed OpenAPI enum metadata, but generic Axum CRUD does not enforce membership on incoming values. #73 documents the distinction and does not change write behavior.

## Decision / compatibility

Make server enforcement explicitly opt-in per field with a new derive flag such as `#[admin(select = "...", validate_select)]` (exact spelling can follow macro conventions). Existing `select` annotations remain UI/OpenAPI metadata only, so upgrading does not begin rejecting writes. Do not reject or rewrite legacy stored values merely because they are outside the current option list. Validation applies to incoming writes; reads and unchanged legacy values remain valid.

For an opted-in scalar field: a present string must exactly match an option value; an omitted field is governed by the requiredness policy in #100; JSON `null` is accepted only for nullable fields and is not treated as a selected value. For an opted-in string array: every item must match; empty arrays are valid unless separately required/min-length constrained; `null` follows the nullable-field rule. Do not trim, case-fold, or silently coerce values.

## Implementation plan

1. Add validation metadata to the derive-generated `AdminResource` contract, separate from display-only `SelectFieldMeta`; include field key, scalar/array shape, allowed values, and nullable/required policy.
2. Validate create payloads and the fully merged update result in `admin-axum`. For batch create/update routes, validate every member before dispatching any write so a validation failure cannot partially apply the batch; do not imply storage-failure atomicity beyond the existing backend contract.
3. Return a stable client error (422) with field-level errors: field, reason, and rejected value(s), without echoing sensitive payload fields. Reuse the same validator for raw and typed paths rather than relying on serde enum decoding.
4. Update generated OpenAPI: an enum is guaranteed only for fields carrying server validation metadata; display-only select metadata must not be advertised as an enforced request constraint. Document migration for opting in.

## Acceptance criteria

- Tests cover allowed/disallowed scalar values; arrays with zero, one, and mixed valid/invalid values; duplicates; omitted/null; nullable and required combinations; create, partial update, replacement/typed update, and every batch route.
- A legacy out-of-enum value can be read and left unchanged by a partial update, but explicitly replacing it with an invalid value is rejected when opted in.
- The default behavior for existing `select` annotations is unchanged.
- OpenAPI and docs distinguish UI hints from server-enforced constraints; SQLite/Postgres data is not rewritten or rejected on read.

---

## Issue #99

Follow-up to PR #96 review comment https://github.com/jtanori/rust-admin/pull/96#discussion_r4992611290. The derive macro currently classifies type syntax in `crates/admin-macros/src/lib.rs`; a locally shadowed `String`, `Option`, or `Vec` can therefore be documented as a standard-library wire type when it is not one. Keep ordinary prelude spellings working. Bare `RecordId` is already handled by #96.

## Proposed safe design

Rust procedural macros do not receive resolved type identities. Do not claim that inspecting an identifier alone can distinguish a local shadow from the prelude. For recognized syntactic candidates, generate an exact runtime `TypeId` identity check against the corresponding fully qualified standard-library type (including candidate `Option<T>` / `Vec<T>` wrappers). Apply the check recursively: a standard `Option` or `Vec` around a shadowed/custom inner type must not cause that inner type to be classified as a standard wire type. Emit built-in OpenAPI metadata only when the actual field and every classified component match the exact expected identities; otherwise classify it as unknown and omit typed metadata rather than lying about its wire shape. This preserves ordinary bare prelude spellings without treating a shadowed type as `std`.

For aliases or custom types with deliberately supported JSON representations, add an explicit user override/adapter contract in a follow-up or make them remain unknown in this change. Do not infer arbitrary custom serde representations. Confirm the `TypeId` approach satisfies the macro's existing `'static` resource bounds; if not, use a compile-time marker/explicit override with the same fail-closed behavior, not syntax-only guessing.

## Implementation / regression plan

- Centralize candidate recognition and expected fully qualified type construction in the derive macro; cover bare, `std::string::String`, `std::option::Option`, `std::vec::Vec`, and nested containers.
- Keep `Option<String>` and `Vec<String>` metadata unchanged for actual standard types, including nullable/array OpenAPI shapes.
- Add compile-and-runtime tests with modules that define their own `String`, `Option<T>`, and `Vec<T>` plus ordinary prelude types in the same test crate. Shadowed types must not receive standard metadata, while ordinary types retain it.
- Test aliases and unsupported custom types fail closed (no false schema), and verify serialization behavior is not changed by metadata generation.

## Acceptance criteria

- Reproducible regression test demonstrates the current false classification and passes with the fix.
- Standard prelude and fully qualified standard types continue to generate the same supported OpenAPI shapes.
- Shadowed lookalike identifiers never generate a standard `FieldType` / enum schema.
- Document the boundary: OpenAPI metadata is based on verified standard identities and known serde contracts only; unknown custom wire types remain unspecified.

---

## Issue #100

Follow-up to PR #96. Today `#[admin(required)]` is used as field metadata/UI guidance, but an `Option<T>` can still be omitted or set to `null` and generic Axum CRUD accepts `None`. The request schema and actual handler contract must not disagree. Coordinate validation behavior with #97 and document importer behavior in #75.

## Decision / compatibility

Keep `#[admin(required)]` as the existing form/schema hint for compatibility; it must not silently become an Axum write rejection. Introduce an explicit server-enforcement marker (proposed `#[admin(validate_required)]`) for new enforcement. OpenAPI request-required and non-null constraints must be derived from the enforced contract, not the form hint alone. This preserves current writes while allowing callers to opt in field by field.

Contract for enforced fields: create requires the field to be present and non-null. On update, omitted fields mean “leave the stored value unchanged” (PATCH/merge semantics); validate the resulting merged record, so an update cannot clear an enforced-required value. Explicit JSON `null` is rejected for enforced-required fields. `Option<T>` without enforcement remains nullable and may be omitted. Replacement-like routes, if any, must state their semantics explicitly and use the same validator.

## Implementation plan

1. Add separate form-hint and server-required metadata to generated field schemas; coordinate a single metadata model with #97 so required, nullable, array, and select rules are composed consistently.
2. In Axum create/update handlers, validate presence before deserialization erases missing-vs-null information, then validate the final merged record for updates. Do not infer presence from `Option<T>` after deserialization.
3. Apply the contract to single and batch writes before storage mutation. Use a stable 422 response with per-field error codes (`missing`, `null_not_allowed`, etc.).
4. Make OpenAPI distinguish create-required fields, nullable values, and partial-update semantics; make #75 importer honor `required` only as a hint unless the explicit enforcement extension is present.
5. Add migration notes and examples showing old `required` annotations and new enforced annotations.

## Acceptance criteria

- For both `String` and `Option<String>`: test create omitted, present, explicit null; update omitted (preserves existing), present valid, explicit null; required value cannot be cleared.
- Test ordinary optional fields, batch behavior, and interactions with `validate_select` from #97.
- Existing annotations and records remain accepted by default; enforcement occurs only after opting in.
- Generated OpenAPI/request contract matches server behavior, including null and update semantics; #75 import/export round trips retain the distinction.

---

## Issue #101

Follow-up to PR #96. `AdminAxumRouter::register_resource` reserves `_admin` route names, while SQL storage uses `T::RESOURCE_NAME` as the resource key in both `admin_records` and `admin_purged_ids`. Renaming a persisted resource to satisfy the route reservation therefore changes the storage namespace and can make rows and purge tombstones appear lost.

## Concrete scenario

A legacy version previously persisted a resource under `#[admin(resource = "_admin/users")]`; the current router now rejects that reserved route at registration, so the operator renames it to `users`. In SQLite/Postgres the old rows and tombstones remain keyed by `_admin/users`, while the new backend reads/writes `users`; old purged IDs may no longer prevent seed resurrection. Treat this as an identity migration, not a cosmetic rename.

## Decision

Prefer separate route identity and storage identity over automatic data migration. Route names are transport namespaces; storage identity is durable data identity. Preserve current behavior for existing resources by defaulting storage identity to the current resource name, and require an explicit storage identity when a route name is changed. Do not silently rewrite SQL rows/tombstones at startup. The route reservation still fails fast.

## Implementation plan

1. Add `AdminResource::STORAGE_NAME` (defaulting to `RESOURCE_NAME`) and derive/config support for an explicit stable storage name; use route identity only for HTTP paths/OpenAPI route display and storage identity for all backend record/tombstone operations.
2. Verify every SQL operation, seed, switchable backend, purge, restore, and tombstone query consistently uses storage identity. Document custom `StorageBackend` expectations.
3. Provide an explicit offline migration utility/SQL recipe for users who want to migrate existing storage identity. If a future migration tool is added, require a dry run, collision detection, transaction, backup guidance, and rollback procedure; it must move `admin_records` and `admin_purged_ids` together.
4. Do not provide an implicit rollback that can merge or overwrite namespaces. Document rollback as restoring the backup or reversing the exact transaction only when destination keys are conflict-free.

## Acceptance criteria

- Regression fixture with old `_admin/users` records and purged IDs, then route `users` + storage `_admin/users`, proves both data and tombstone behavior survive without copying or accidental resurrection.
- SQLite and Postgres tests verify create/read/update/delete/restore/purge/batch operations use storage identity while requests and OpenAPI use route identity.
- Default `STORAGE_NAME = RESOURCE_NAME` preserves existing resource behavior and storage.
- Migration/rollback documentation includes the concrete example, collision handling, backup, and no-data-loss verification steps.

---

## Issue #102

Follow-up to PR #96. `GET /api/_admin/openapi.json` follows the router auth policy. In development-header mode the router has no session store and `AuthGuard::role` accepts the request (defaulting to Admin), so the catalog is reachable without a session. Session mode already requires a valid signed session. The catalog contains registered resource/schema metadata, not rows or credentials.

## Policy decision

Require an explicit development-only opt-in to publish the catalog without a session (proposed `allow_openapi_in_development()`). Default development routers should return 401 for the catalog; session-mode behavior remains unchanged and requires a valid session. Do not add a separate client-controlled role-header gate: the header is not authentication and catalog access does not need role-based mutation privileges.

## Compatibility / migration

This changes the current default for development-header mode. Existing local tools that fetch the catalog must add the opt-in when constructing the router. Document that the method is only for local/test development and must not be mistaken for a production security switch. Session-mode applications need no change. Do not silently change CRUD, other `/api/_admin` endpoint policies, or the catalog contents in this issue.

## Implementation plan

- Add a dedicated builder flag, default false, and check it only when auth mode is development-header. In session mode always require the verified session regardless of the flag.
- Return the same no-store 401 response for denied requests without leaking whether resources are registered.
- Add handler tests for default dev deny, opted-in dev allow, session unauthenticated deny, and session authenticated allow; test builder call order (before/after resource registration and auth configuration).
- Update API docs and examples that request OpenAPI in development; state exactly which metadata is exposed and that this is not row/credential access.

## Acceptance criteria

- Dev catalog is unreachable by default and available only after explicit opt-in.
- Opt-in has no effect in session mode, which remains authenticated.
- No unrelated route policy changes; migration note and tests cover the breaking dev-only behavior.

---

## Issue #13

Per `docs/RECONCILIATION.md` (M4), `docs/ADD-06.md` §7, and enterprise coverage note in #62. Extend the existing `AppShell`/resource metadata and route behavior; do not introduce a parallel router.

## Scope and decisions

- Add stable navigation metadata: optional group key/label/order, optional parent group, and collapsible behavior. Resource entries without group metadata retain today's flat/default placement. Resource route identity remains the canonical deep-link key.
- Support recursive grouped sidebar sections and a collapsible/accordion presentation; preserve localization, active-route indication, keyboard operation, and mobile/small-screen behavior.
- Expansion follows deep links: every ancestor group of the active resource/view opens on navigation. User collapse state may persist per user/browser, but must never hide the active route; choose URL-derived active expansion as authoritative and persist only other preferences.
- Breadcrumbs derive from the current route state (resource, list/show/create/edit view, record). Resource labels use metadata/i18n; record crumb uses a configured label field, then a safe ID fallback. Links lead to resource list and parent views; the current crumb is not a link.
- Sidebar permission filtering is a convenience only. Resolve against the shared RBAC context; while permission state is unresolved, keep entries hidden or non-actionable to avoid flashing restricted routes, then hide definitively denied entries. Backend authorization remains authoritative.

### Refinement (2026-12-21, from the current tree)

#13 has no child issues; it is one issue with one PR. The proposal above predates
the shipped shell, so these are the concrete contracts it needs. They resolve the
two open questions: how #57 plugs in without duplicating policy, and how a
view/record route state exists at all in a codebase whose only route key is the
resource.

**Where things live**

| Concern | Module | Notes |
| :--- | :--- | :--- |
| `NavGroup` (with `containing` membership), `RouteState`/`RouteView`/`RecordRef`, `NavAccess`/`NavAccessMap` | `admin-core::navigation` | shared by hosts, shell, and #57's engine; exported from `admin_core::prelude` |
| `ResourceMeta` | `admin-core::resource` | stays a three-field identity (`Copy` added); grouping/order never lands here |
| tree building, ordering, active-ancestor expansion, access filtering, breadcrumb resolution | `admin-ui::navigation` (`build_tree`, `resolve_breadcrumbs`, …) | pure functions, unit-tested without a DOM |
| `<Breadcrumbs>` | `admin-ui::breadcrumbs` | renders resolved crumbs |
| grouped sidebar, collapse state, mobile drawer, header | `admin-ui::app_shell` | all new props optional |

**Decisions (final)**

- **Grouping is navigation layout, not resource metadata.** `NavGroup::containing`
  lists a group's members in display order; `ResourceMeta` keeps exactly its three
  original fields. That removes the "resource points at a group nobody declared"
  failure mode by construction, keeps the public resource contract stable (the
  only change is an additive `Copy`), and means `cargo admin`'s sidebar patch —
  which appends `X::meta()` to the resource list — keeps producing visible,
  top-level entries.
- **Ordering rules:** a group's members follow the order it lists them; ungrouped
  resources come first at the top level in declaration order; nested groups follow
  their parent's members sorted by `(order, declaration index)`. Groups with no
  visible descendants are pruned, duplicate group keys keep the first declaration,
  a resource listed twice renders once, and unknown parents or cycles promote the
  offending group to the root.
- **Group labels are literal-or-key.** The shell resolves `NavGroup::label` through
  the locale catalog and falls back to the literal, so `"Sales"` renders as written
  and `"nav.group.sales"` translates when the host registers that key
  (`I18nController::with_overrides`). The demo does exactly this in five locales.
- **Record labels are the host's input.** `RecordRef::labeled(id, label)` carries
  the label the host read from the record (records expose `field_value`); a blank or
  absent label renders `#id`. No label-field metadata exists on `ResourceMeta`,
  because nothing in the framework could read it generically from an untyped
  record.
- Rendering keeps a recursive tree model but renders *flattened rows*. Leptos
  cannot recurse through `impl IntoView` without boxing every level, and `admin-ui`
  has no wasm component-test harness (#110), so the recursion lives in tested pure
  functions and the DOM stays simple. Disclosure buttons carry `aria-expanded`; the
  active resource carries `aria-current="page"`; `aria-controls` is omitted because
  the flattened list has no child container to point at.
- Expansion is URL-derived first: every ancestor group of the active resource is
  open regardless of stored collapse state. Manual collapse state persists
  best-effort under a versioned `localStorage` key, never in the shared preferences
  machinery (#65), and the first failed save surfaces a toast instead of failing
  silently.
- Breadcrumbs need route state the framework does not have: hosts pass
  `RouteState { resource, view }`. Ancestors that have a target are links (anchors
  when the host supplies `href_for_resource`, otherwise buttons); the current crumb
  is text with `aria-current="page"`. Without `route` the header keeps today's
  `Workspace / <resource>` line.
- Permission filtering consumes decisions, it never evaluates roles: hosts pass
  `Signal<NavAccessMap>`; `Unresolved` is hidden (no flash), `Denied` is hidden,
  `Allowed` is shown, and an absent map means "show everything". The map is
  reactive so role switches recompute the tree. Breadcrumbs are not filtered
  because the backend is authoritative — and because a client-only page has no
  server-side gate at all, hiding is documented as a convenience, not enforcement.
- New i18n keys (`nav.menu`, `nav.breadcrumb`, `breadcrumb.create/edit/show`) are
  added to all five catalogs, with tests that every locale resolves them.

**Test matrix** (pure functions, plus a scripted real-browser run)

nested groups · member order · sibling order and stable ties · empty-group pruning
· a resource listed by two groups · duplicate group keys · unknown parent · parent
cycle · access filtering (`Allowed`/`Denied`/`Unresolved`/absent map) · role change
rebuild · active ancestor path on deep link and after navigation · collapsed group
hides children unless active · non-collapsible group always open ·
persisted-collapse encode/decode and version/corruption fallback · breadcrumbs for
list/show/create/edit, unknown resource, missing/blank record label and the `#id`
fallback · current crumb not a link · i18n keys present in all locales · a
scaffolded resource stays visible.

**Non-goals for this PR:** router replacement (the issue forbids it), record-route
implementation inside the demo, server-side navigation policy, persisting group
order per user, and a reusable browser harness (the ad-hoc Chromium recipe is
documented in #115; the wasm harness is #110).

## Implementation plan

1. Extend existing route/resource metadata with optional group hierarchy/order and breadcrumb label information using defaults that preserve current resources.
2. Implement recursive grouped menu components in `AppShell`, including accessible expand/collapse buttons, `aria-expanded`, focus/keyboard tests, and active ancestor expansion.
3. Add a route-state breadcrumb resolver with explicit handling for nested resources, views, and record labels; avoid parsing arbitrary URL segments as labels.
4. Integrate permission state from #57 without duplicating policy logic. Recompute menu visibility and breadcrumbs when role/permissions change.
5. Coordinate registration/navigation API with #21's `AdminApp` builder so facade registration does not establish a competing metadata format.

## Acceptance criteria

- Existing ungrouped sidebar appearance/links remain unchanged.
- Tests cover nested groups, order, collapsed groups, active deep-link expansion, direct URL load, navigation between records, missing record labels, localization, and permission changes.
- Keyboard-only and screen-reader semantics are verified for collapsible groups; mobile navigation remains usable.
- Denied routes are hidden from navigation but direct requests remain protected by backend RBAC; this limitation is documented.

---

## Issue #20

Per `docs/RECONCILIATION.md` (M5), `docs/ADD-06.md` §11, #36, and the audit note in #62. Existing `ReferenceAutocompleteInput`, `DualListTransfer`, `ArrayFieldIterator`, `DataLoader`, `get_many_reference`, and master-detail example are foundations, not a join-table contract.

## Contract decisions

- Model relationship metadata separately from scalar `reference` metadata: source field, target resource/key, cardinality (1:1, 1:N, N:M), ownership side, optional join resource/table and its two key fields, and delete policy. Avoid inferring schema or ownership from UI widget choice.
- A relationship has one declared owner. The owning side is authoritative for writes; inverse views are derived/read-only unless they explicitly opt into owning writes. N:M synchronization computes a set diff (insert additions, remove deletions), deduplicates IDs, and never deletes unrelated join rows.
- Sync all relationship changes in the same transaction as the parent mutation where the backend supports it. If a backend cannot provide atomic sync, reject the operation before mutation rather than leave a partially synchronized relationship.
- Authorization is checked on the parent and every affected child/join record; filtering UI choices is not authorization. Carry source/backend epoch through relationship writes to reject stale backend changes. Never trust client-supplied resource/table names.

## Implementation plan

1. Define typed relationship metadata and validation in `admin-core`; keep existing `ReferenceFieldMeta` source-compatible and coordinate with #36.
2. Add provider-level read/query and mutation contract for references and relationship sync, with transaction boundary and explicit unsupported-capability error. Provider must filter target choices before pagination.
3. Implement backend sync for 1:1 (replace/clear), 1:N (reassign/detach under ownership policy), and N:M join diff in SQLite/Postgres transactions; define FK/unique constraints and deterministic lock ordering for concurrent updates.
4. Reuse reference autocomplete, dual-list, and array inputs in UI; surface permission, conflict, and failure states without optimistic state becoming authoritative.
5. Add examples and docs defining cascade/restrict/detach behavior and the owning side.

## Acceptance criteria

- SQLite and Postgres round trips cover create/update/clear, duplicates, unknown IDs, ownership/inverse direction, rollback on any constraint/provider failure, and concurrent edits.
- Concurrent sync cannot duplicate a join pair or lose unrelated relationships; transaction isolation/unique constraints are tested.
- Unauthorized child/join changes and stale source epochs are rejected server-side.
- Tests demonstrate no partial parent/relationship commit on supported backends; unsupported backends fail closed before writing.

---

## Issue #21

Per `docs/RECONCILIATION.md` (M6), `docs/ADD-06.md` §12–13, and #62. Create a developer-facing facade; do not re-export aspirational modules that do not exist or introduce a facade-to-component circular dependency.

## Public contract decisions

- `rust-admin` is the public facade package; existing internal crates remain usable independently. Default features should be lightweight and avoid pulling in server/database drivers or browser UI unnecessarily.
- Feature groups: `ui` (Leptos app shell/forms), `grid`, `query`, `rest`, `axum`, `auth`, `db`, `sqlite`, `postgres`, `dashboard`, `macros`, plus explicit `full`/`enterprise` bundles. `sqlite`/`postgres` imply the required backend features; database drivers are native-only. `full` means all currently supported, non-conflicting capabilities, not future placeholders.
- Re-export stable public contracts and derive macros under clear namespaces; never re-export private implementation details. Document each optional dependency and target support.
- `AdminApp` is a registration/configuration builder over `AdminResource` metadata and provider/router boundaries, not an implicit global singleton. Define how resources are registered exactly once, how duplicate route/resource names fail, and how client-only vs server-only apps are assembled. Keep `AdminAxumRouter` usable without the facade.

## Implementation plan

1. Inventory public items from each current crate and define a checked-in feature/target matrix before creating facade exports.
2. Add `crates/rust-admin`, workspace membership, and optional path dependencies. Keep default feature set minimal and verify feature implication/forwarding.
3. Design `AdminApp` with typed builder methods for resources, provider, and UI/server assembly; avoid requiring applications to modify upstream framework crates or leak SQL-specific types into UI-only builds.
4. Add rustdoc/quickstart showing minimal UI-only, REST client, Axum + in-memory, SQLite, and Postgres use cases, including session auth setup.
5. Add consumer compile tests and CI feature checks; document semver/source-compatibility expectations for facade exports.

## Verification matrix / acceptance criteria

- `cargo check -p rust-admin` default on native; UI target/WASM with `ui`; native Axum with `axum`; SQLite-only, Postgres-only, and both SQL features; `full`/`enterprise` native; `cargo check --workspace --all-features`.
- Compile tests verify public re-exports, derive macro usability, resource registration, duplicate handling, and no accidental DB/Axum dependency in UI-only builds.
- Unsupported target/feature combinations produce a clear compile-time error or are not exposed; do not advertise fake support.
- README/quickstart API compiles as doctests or fixture crates; existing direct-crate applications continue to build unchanged.

---

## Issue #54

## Current gap

At the architecture audit, the repo had in-memory `AuditController`, `AuditEvent`, `AuditDrawer`, and revision diffs, but no durable `ra-audit-log` resource/provider contract, generic mutation wrapper, before/after event persistence, day-grouped timeline, or per-record timeline. Re-check current tree before implementation so existing work is reused rather than duplicated.

## Contract decisions

- Event model: immutable `id`, UTC timestamp, actor subject/display snapshot, resource storage identity, action, optional record ID, outcome, and redacted before/after JSON. List filters are server-side by actor/resource/record/action/time and paginated with stable `(timestamp,id)` ordering.
- Capture only server-confirmed outcomes. Never label an uncertain transport result as committed or failed without evidence. Payload redaction/allowlist is configured server-side; secrets/passwords/tokens are never stored by default.
- Durability policy: audited mutations are supported only through a transaction-aware audit-capable provider/backend. Mutation and event append commit atomically for supported SQL backends; providers without that capability must fail before mutation when audit is required. Do not claim a generic decorator can atomically audit arbitrary providers. If the architecture later supports a durable outbox, expose pending/reconciliation states explicitly.
- Audit event storage is append-only through normal APIs; only an authorized audit reader may list events, and no generic update/delete/purge endpoint is mounted for the log.

## Implementation plan

1. Define audit event, actor, outcome, redaction, query, and provider contracts in `admin-core`; preserve existing UI audit types through adapters rather than breaking them.
2. Add transaction-aware hooks to supported `admin-db` implementations and write mutation + audit row in the same SQLite/Postgres transaction. Include batch writes and epoch-guarded writes exactly once.
3. Add an Axum audit read endpoint with session/RBAC enforcement and no unauthenticated development exposure by default. Ensure audit writes cannot recursively audit themselves.
4. Add `Timeline` and `RecordTimeline` Leptos components with day grouping in UTC, loading/empty/error states, pagination, and accurate before/after diff rendering.
5. Define handling for non-transactional providers: audit-required writes fail closed before mutation; no success response may be returned with an unrecorded mutation. Add failure injection tests at mutation and event persistence boundaries.

## Acceptance criteria

- Create/update/delete and batch/epoch-guarded mutations produce one durable event per committed logical mutation; rolled-back mutations produce none.
- Mutation and audit event are atomic in SQLite/Postgres; injected event-write failure leaves record unchanged. Unsupported providers reject before mutation.
- Actor, outcome, timestamps, resource storage identity, and redacted before/after payload survive restart; query filtering happens before pagination.
- Authorization and append-only semantics are tested; timeline and record timeline show actual old/new values and handle pagination/errors.
- Tests cover retries/idempotency, uncertain transport outcome representation, secret redaction, and no recursive audit event.

---

## Issue #55

## Current gap

`crates/admin-leptos/src/calendar_view.rs` provides a month grid and drag-to-reschedule, but no day/week views, resize lifecycle, time-zone-aware scheduling contract, or provider interval filtering. Re-check current tree before implementation and preserve the existing `CivilDate`, `month_grid`, `reschedule_value`, and `resolve_drop_value` foundations.

## Scheduling contract decisions

- Query windows are half-open `[start, end)` and represent instants in UTC for timestamped events. A resource declares a configured IANA display time zone; all-day/date-only values remain calendar dates and are not converted as midnight UTC.
- A calendar resource declares start field and optional end field. Start is required; end is exclusive for all-day ranges and must not precede start. Single-date events use the start only. Invalid/missing dates appear in an explicit undated/invalid bucket rather than disappearing.
- Interval filtering must execute in the provider/backend before pagination and compose with existing filters, sorting, and page cursors. The query's visible interval is not a client-side post-filter.
- Reschedule/resize is a pair update with stale-record/epoch checks. Readonly fields or denied writes cannot be dragged; failures restore the prior display state.

## Implementation plan

1. Add `CalendarInterval` query representation and date/time field metadata; make REST/Axum encode/decode the interval without overwriting existing filters.
2. Add Day/Week/Month navigation and layout using the declared display zone; define week-start locale behavior and exact visible interval for each mode (including leading/trailing grid days if rendered).
3. Implement create/edit, drag reschedule, and resize for start/end fields as one mutation; use optimistic UI with rollback and stale response protection.
4. Add backend filtering before pagination for InMemory/SQLite/Postgres; define indexes/SQL predicates and prove exact boundaries.
5. Document timezone database/source and DST behavior. Date-only events remain unchanged over DST; timestamp events convert by instant and render in configured local zone.

## Acceptance criteria

- Tests cover month/year boundaries, leap days, locale week start, DST spring/fall transitions, half-open boundaries, all-day vs timestamp values, and invalid/undated records.
- Day/week/month request precisely the visible interval; server totals and pagination include only matching events while retaining other query options.
- Drag and resize write expected start/end together; readonly, unauthorized, stale-epoch, and failed writes are rejected/rolled back.
- SQLite/Postgres and in-memory parity is tested; browser tests cover keyboard-accessible alternatives to dragging.

---

## Issue #58

## Current gap

The repository has SSE `EntityDelta`, `LiveFeed`, and a `RecordLock` data structure, but not the full realtime provider contract or lock lease lifecycle. Re-check existing SSE/auth hardening before implementation; this feature must not weaken #49.

## Lock policy decisions

- Version one locks are advisory presence/editing signals, not a substitute for authorization or a write-time concurrency check. CRUD remains governed by RBAC and existing revision/epoch/conflict checks. UI must clearly disclose that another editor may still write concurrently.
- Lease owner is a verified stable session subject plus display name. Client-supplied role/header is not identity. In development-header mode, lock acquisition is disabled unless the host supplies a trusted stable identity provider.
- Acquisition is atomic compare-and-set per `(resource, record)` with opaque lease token, owner, acquired/expiry timestamps, and bounded TTL. Only the holder's valid token renews/releases. Expired leases can be replaced atomically. Server time is authoritative.
- Topic/resource authorization is checked on subscribe, publish, and lock operations; do not expose user/session secrets in presence messages. Reconnect re-queries authoritative lock state; client memory is not authoritative.

## Implementation plan

1. Define an object-safe realtime contract for subscribe/unsubscribe/publish/lock/unlock/get_lock/get_locks with typed errors and explicit cancellation/ownership semantics.
2. Add a server-side lock store interface and atomic lease operations; implement an in-memory backend for tests/demo and a durable/shared backend where multi-process deployment is supported. Avoid claiming cross-process exclusivity from process-local memory.
3. Add client hooks for acquire-on-mount/call, heartbeat renewal, cleanup, expiry countdown, reconnect refresh, and stale response versioning. Network errors show unknown/conflict state; they never imply successful acquisition.
4. Integrate lock events with SSE only after authorization; provide holder, expiry, and read-only/conflict messaging. Keep write path behavior advisory in v1.
5. Document TTL/heartbeat defaults, server-clock semantics, deployment requirements, and the advisory limitation.

## Acceptance criteria

- All seven provider operations have tests; competing acquisitions have one winner, token mismatch cannot renew/release, renewal extends the lease, expiry permits takeover, and disconnect/reconnect restores authoritative state.
- Topics and lock records are inaccessible to unauthorized users; session identity is used, and dev mode fails closed without trusted identity.
- Hooks release on unmount where possible, tolerate failed cleanup via expiry, and discard stale responses after reconnect/unmount.
- UI accurately presents another holder and makes advisory semantics clear; existing RBAC and CRUD writes remain independently enforced.
- Multi-instance behavior is tested for the selected shared backend or explicitly documented as unsupported for in-memory storage.
