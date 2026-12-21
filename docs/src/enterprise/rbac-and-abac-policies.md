# RBAC & ABAC policies

Rust-Admin enforces permissions twice: in the browser (hide/disable) and in the
Axum handlers (reject). The client is a convenience; the server is the boundary.

## Roles

```rust
pub enum Role { Admin, Editor, Viewer }

impl Role {
    fn can_read(&self)   -> bool { true }
    fn can_create(&self) -> bool { matches!(self, Admin | Editor) }
    fn can_edit(&self)   -> bool { matches!(self, Admin | Editor) }
    fn can_delete(&self) -> bool { matches!(self, Admin) }
    fn can_audit(&self)  -> bool { matches!(self, Admin) }
}
```

| Capability | Admin | Editor | Viewer |
| :--- | :---: | :---: | :---: |
| Read | ✅ | ✅ | ✅ |
| Create / Edit | ✅ | ✅ | ❌ |
| Bulk edit | ✅ | ✅ | ❌ |
| Delete / bulk delete | ✅ | ❌ | ❌ |
| Audit log | ✅ | ✅ | ✅ (read) |

## Session controller

```rust
let auth = AuthController::new(Some(UserIdentity::demo_admin()));
provide_context(auth);

auth.login(UserIdentity::demo_editor());
auth.switch_role(Role::Viewer);
auth.logout();
```

`auth.role` is a `ReadSignal<Role>` and is handed to the REST provider, so every
request carries the current role:

```rust
let provider = RestDataProvider::new(API_BASE)
    .with_role_signal(auth.role);
```

The server reads `x-admin-role` and rejects mutations for `Viewer` with `403`:

```rust
let role = role_from(&headers);
if !role.can_edit() {
    return Err((StatusCode::FORBIDDEN, format!("RBAC denied: {role}")));
}
```

A forged role header is therefore the *only* thing between a viewer and a write —
which is why the demo's login screen is a persona switcher, not a real auth
system. Production deployments should resolve the role from a verified session
and ignore the header (see [Production deployment](../recipes/production-deployment.md)).

## Federated search authorization

Global search (`GET /api/_admin/search`) follows the same server-first rule.
The palette only filters for display convenience; the endpoint is the security
boundary:

* Session mode requires a valid signed session (`401` otherwise) and derives
  `SearchCaller { role, subject }` from the verified session user — never from
  query parameters or `x-admin-role`.
* Development-header mode resolves the role through `AuthGuard::role`, matching
  the rest of the router.
* Every provider result is filtered through `SearchAccessPolicy` before leaving
  the server: `can_list_resource` checks resource-level read access and
  `can_show_record` checks the concrete `(resource, RecordId)`. The default
  `RoleSearchPolicy` mirrors `Role::can_read` (all roles may read) and lets the
  host deny specific resources/records per role; implement `SearchAccessPolicy`
  for dynamic or attribute-based checks.

```rust
use admin_core::{RecordId, Role, RoleSearchPolicy};
use std::sync::Arc;

let policy = Arc::new(
    RoleSearchPolicy::new()
        .deny_resource(Role::Viewer, "billing")
        .deny_record(Role::Viewer, "customers", RecordId::Number(42)),
);

let app = AdminAxumRouter::new()
    .with_search_provider(provider)
    .with_search_policy(policy)
    .into_router();
```

## Field-level permissions

```rust
pub enum FieldPermission { ReadWrite, ReadOnly, Masked, Hidden }
```

The default `EnterprisePolicy<T>` implementation:

* **Admin** — `ReadWrite` everywhere.
* **Editor** — `ReadOnly` for `id`, `created_at`, `updated_at`; `ReadWrite` otherwise.
* **Viewer** — `Masked` for keys containing `email`, `salary`, `margin`, `ssn`,
  `phone`, `address`; `ReadOnly` otherwise.

Masking keeps the domain and one character:

```rust
mask_sensitive_value("jane@acme.io") == "j•••@acme.io"
mask_sensitive_value("1234")          == "••••••••"
```

The grid consults this per cell; CSV export uses the same columns, so masked values
are never exported to a Viewer.

## Row-level predicates

```rust
fn can_mutate_row(role: &Role, record: &T) -> Result<(), String>
```

Defaults:

* **Admin** — always allowed.
* **Editor** — blocked when `status == "Locked"`, or when a numeric field
  (`amount`, `total_amount`, `price`) exceeds **100,000**.
* **Viewer** — always blocked.

The grid checks this before entering edit mode; the form checks it before submit;
and `resource_page` maps a `403` to `AuditStatus::Denied` + rollback.

## Overriding the policy

The blanket impl covers every resource, so override by implementing the trait for
a concrete type instead of relying on the default:

```rust
pub struct DealPolicy;

impl EnterprisePolicy<Deal> for DealPolicy {
    fn field_permission(role: &Role, key: &str) -> FieldPermission {
        match (role, key) {
            (Role::Viewer, "margin") => FieldPermission::Hidden,
            (Role::Editor, "amount") => FieldPermission::ReadOnly,
            _ => FieldPermission::ReadWrite,
        }
    }

    fn can_mutate_row(role: &Role, deal: &Deal) -> Result<(), String> {
        match role {
            Role::Admin => Ok(()),
            Role::Editor if deal.stage == "Closed Won" => {
                Err("Closed-won deals are immutable for Editors.".into())
            }
            Role::Editor => Ok(()),
            Role::Viewer => Err("Read-only.".into()),
        }
    }
}
```

> **⚠️ Note:** a manual impl for `T` conflicts with the blanket impl in the same
> crate graph. Keep a manual policy in the crate that owns the resource, or wrap the
> resource in a newtype and implement the policy for the wrapper.

## Navigation visibility (display only)

The sidebar can consume role decisions so restricted resources are not offered:

```rust
let nav_access = Signal::derive(move || {
    let mut access = NavAccessMap::new();
    access.set("customers", NavAccess::Allowed);
    access.set(
        "settings",
        if user.role == Role::Admin { NavAccess::Allowed } else { NavAccess::Denied },
    );
    access
});
```

`NavAccess::Unresolved` (or no entry) is hidden, which keeps routes from flashing
before policy resolves; omitting `nav_access` entirely shows everything.

> [!IMPORTANT]
> Hiding a route is **not** enforcement. The router authorizes *operations* (role
> checks on read/write/delete, soft-deleted records, masked fields), but a page
> that lives entirely in the client — a settings panel, say — has no server-side
> gate at all. A user who navigates directly to a hidden route still receives its
> page shell; only the API calls behind it are rejected. Treat the map as a
> convenience that removes dead ends, and keep server-side policy as the single
> source of truth. See
> [Grouped navigation & breadcrumbs](../views-and-components/navigation.md).

## Auditing

Every mutation path logs to `AuditController`:

```rust
audit.log(
    &actor,
    AuditAction::Update,
    "customers",
    id.to_string(),
    format!("Saved Customer #{id}"),
    AuditStatus::Committed,
);
```

| Status | Meaning |
| :--- | :--- |
| `Committed` | server accepted |
| `RolledBack` | server failed (4xx/5xx) and the UI was restored |
| `Denied` | 403 — role lacked the capability |

`AuditDrawer` renders the ledger newest-first with actor, role, timestamp, resource
and target. Events are capped at 500 in memory.

## Checklist

1. **Server first.** Add the RBAC guard before the handler body — the client checks
   are UX only.
2. **Mask exports too.** If a column is `Masked` for a role, exclude it from CSV.
3. **Audit denials.** A 403 without an audit entry hides an attack signal.
4. **Do not trust `x-admin-role` in production.** Map it from your session
   extractor.

---

Next: [Revision history & diffs →](revision-history-and-diffs.md)
