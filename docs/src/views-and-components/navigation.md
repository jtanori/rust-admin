# Grouped navigation & breadcrumbs

The shell's sidebar is flat by default. Declaring groups turns it into a
collapsible tree without changing any route: the resource key stays the canonical
deep-link identity, and the group structure is metadata only.

## Declaring groups

```rust
use admin_core::{NavGroup, ResourceMeta};

fn nav_groups() -> Vec<NavGroup> {
    vec![
        NavGroup::new("sales", "Sales").ordered(10),
        NavGroup::new("catalog", "Catalog").ordered(20),
        // Nested groups point at another declared key.
        NavGroup::new("online", "Online").nested_under("sales").always_open(),
    ]
}

let resources = vec![
    ResourceMeta::new("dashboard", "Dashboard", "⊞"),          // top level
    Customer::meta().in_group("sales").labeled_by("name"),
    Order::meta().in_group("sales"),
    Product::meta().in_group("catalog"),
    ResourceMeta::new("setup", "Setup", "⚙").in_group("catalog"),
];
```

| Builder | Meaning |
| :--- | :--- |
| `ResourceMeta::new(name, label, icon)` | unchanged: top-level entry, `order = 0` |
| `.in_group("sales")` | place inside a declared group |
| `.ordered(10)` | sibling order, lower first (ties keep declaration order) |
| `.labeled_by("name")` | field used for the record crumb |
| `NavGroup::new(key, label)` | declare a collapsible group |
| `.nested_under("sales")` | nest under another group |
| `.ordered(n)` | sibling order for groups |
| `.always_open()` | no disclosure control; children are always visible |

Ordering is `(order, declaration index)`, so adding `order` to one entry never
reshuffles the rest. Entries without group metadata keep today's flat placement,
and a resource that names a group nobody declared falls back to the top level
instead of disappearing. Unknown parents and parent cycles are promoted to the
root, so the tree can never loop; groups with nothing visible inside are pruned.

## Wire it into the shell

```rust
<AppShell
    resources=resources
    groups=nav_groups()
    route=Signal::derive(move || RouteState::list(active_resource.get()))
    nav_access=Signal::derive(move || nav_access_for(auth.user.get().as_ref()))
    active_resource=Signal::derive(move || active_resource.get())
    on_select_resource=Callback::new(move |resource| navigate.run(resource))
    /* title, user, audit callbacks, … */
/>
```

Every new prop is optional, so existing calls compile and render unchanged.

## Expansion follows the URL

Group expansion is derived, not stored: a group is open when it is not
collapsible, when it sits on the active resource's path, or when the user has not
collapsed it. Loading `/orders` directly therefore opens `Sales` even if the user
collapsed it earlier, and collapsing a group containing the current page is a
no-op until the user navigates away. Manual collapse state is persisted per
browser in `localStorage` under `ra-nav-collapsed:v1` (best effort: private
windows and disabled storage degrade to session-only). Active-path expansion is
authoritative and always wins.

Collapse state is not written into the shared preferences store (#65): it is
per-browser UI state, not a user profile setting.

## Breadcrumbs

Breadcrumbs are resolved from route state rather than parsed from the URL:

```rust
RouteState::list("customers")                            // Workspace / Sales / Customers
RouteState::show("customers", RecordRef::labeled("7", "Ada")) // … / View / Ada
RouteState::create("customers")                          // … / Create
RouteState::edit("customers", RecordRef::new("7"))       // … / Edit / #7
```

* Resource labels come from `ResourceMeta::label` (the three built-in keys still
  translate through `nav.dashboard` / `nav.setup` / `nav.settings`).
* The record crumb uses the label you pass in `RecordRef::labeled` — normally read
  from the resource's `record_label_field`. When the label is missing or blank it
  falls back to `#id`, never to a URL segment.
* Crumbs that have a navigation target are links (the resource crumb on
  show/create/edit routes); `Workspace` and group crumbs are labels because no
  route is defined for them. The last crumb is always text with
  `aria-current="page"`.
* With `href_for_resource` set, ancestors render as real anchors (middle-click and
  copy-link work). Without it they are buttons that call `on_select_resource`.
* Without `route`, the header keeps the compact `Workspace / <resource>` line.

`<Breadcrumbs>` can also be used on its own:

```rust
<Breadcrumbs
    crumbs=Signal::derive(move || resolve_crumbs())
    link=BreadcrumbLink::Navigate(Callback::new(move |resource| navigate.run(resource)))
/>
```

## Permission-aware sidebar

The sidebar consumes decisions; it never evaluates policy:

```rust
let mut access = NavAccessMap::new();
access.set("customers", NavAccess::Allowed);
access.set("settings", NavAccess::Denied);      // Admin only, for example
let nav_access = Signal::derive(move || access.clone());
```

| Decision | Sidebar |
| :--- | :--- |
| `NavAccess::Allowed` | shown |
| `NavAccess::Denied` | hidden |
| `NavAccess::Unresolved` (or no entry) | hidden — avoids flashing routes the user may not reach |
| no `nav_access` signal at all | everything shown (pre-policy behaviour) |

The map is reactive: switching roles recomputes visibility and breadcrumbs in the
same pass. This is a **convenience only** — the backend remains authoritative for
every request. A user who types a hidden URL is still rendered the page; the API
rejects the request. The filtering exists to avoid dead ends, not to enforce
access. Use [`EnterprisePolicy`](../enterprise/rbac-and-abac-policies.md) for
enforcement, and issue #57 for the policy engine that will produce this map
automatically.

## Keyboard and screen readers

* Group headers are native `<button>`s carrying `aria-expanded`, so they are
  tabbable and toggled with `Enter`/`Space`; `always_open` groups render a static
  label instead (nothing to toggle).
* The active resource carries `aria-current="page"`; the current crumb does too.
* `aria-controls` is omitted: the list is rendered flattened, so there is no child
  container to point at.
* Small screens get a drawer: a hamburger button in the header (with
  `aria-controls`/`aria-expanded`) opens the sidebar over the content; the backdrop
  and `Esc` close it, as does choosing a resource.
* Focus rings use the shared `focus-visible:ring-focus` treatment.

## Testing grouped navigation

Tree building, ordering, pruning, cycle handling, access filtering, active-path
expansion and breadcrumb text are pure functions in `admin_ui::navigation`, so they
are unit-tested without a DOM:

```sh
cargo test -p admin-ui --lib navigation
cargo test -p admin-core --lib navigation
```
