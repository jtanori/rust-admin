# Grouped navigation & breadcrumbs

The shell's sidebar is flat by default. Declaring groups turns it into a
collapsible tree without changing any route: the resource key stays the canonical
deep-link identity, and grouping is layout metadata owned by the group — never by
the resource.

## Declaring groups

```rust
use admin_core::{NavGroup, ResourceMeta};

fn nav_groups() -> Vec<NavGroup> {
    vec![
        NavGroup::new("sales", "Sales")
            .ordered(10)
            .containing(&["customers", "orders"]),
        NavGroup::new("catalog", "Catalog")
            .ordered(20)
            .containing(&["products", "categories"]),
        // Nested groups point at another declared key and list their own members.
        NavGroup::new("online", "Online")
            .nested_under("sales")
            .always_open()
            .containing(&["web-orders"]),
    ]
}

let resources = vec![
    ResourceMeta::new("dashboard", "Dashboard", "⊞"), // listed by no group → top level
    Customer::meta(),
    Order::meta(),
    Product::meta(),
    Category::meta(),
];
```

| Builder | Meaning |
| :--- | :--- |
| `NavGroup::new(key, label)` | declare a collapsible group |
| `.containing(&["customers", "orders"])` | the group's members, **in display order** |
| `.nested_under("sales")` | nest under another group |
| `.ordered(10)` | sibling order among groups |
| `.always_open()` | no disclosure control; children are always visible |
| `ResourceMeta::new(name, label, icon)` | unchanged three-field resource identity |

Membership lives on the group, so a resource can never point at a group that does
not exist, and `ResourceMeta` stays a plain identity. Ordering works out as:

* a group's members follow the order the group lists them;
* ungrouped resources come first at the top level, in `resources` declaration
  order;
* nested groups come after their parent's members, sorted by
  `(order, declaration index)`.

A resource listed by two groups renders once, under the first declaration;
duplicate group keys keep the first; a group listing an unknown resource is pruned
when nothing else is inside it; unknown parents and parent cycles are promoted to
the root, so the tree can never loop. Groups with nothing visible inside are
pruned.

Because grouping is declared beside the shell rather than on each resource,
`cargo admin`'s sidebar patch (which appends `X::meta()` to the resource list)
keeps working: a scaffolded resource simply lands at the top level until you add
it to a group.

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

`groups` (like `resources`) is static for the lifetime of the shell; only
`nav_access`, `route` and `active_resource` are reactive. A role- or
tenant-dependent *structure* means remounting the shell, not swapping groups at
runtime.

## Localizing group labels

`NavGroup::label` is either a literal or an i18n key. The shell resolves it
through the active locale catalog and falls back to the literal, so both of these
work:

```rust
NavGroup::new("sales", "Sales")                  // literal, shown as written
NavGroup::new("sales", "nav.group.sales")        // key, translated when registered
```

Hosts register their own keys without touching framework catalogs:

```rust
let mut overrides = TranslationOverrides::new();
overrides.insert(
    Locale::DeDe,
    HashMap::from([("nav.group.sales".to_string(), "Vertrieb".to_string())]),
);
let i18n = I18nController::from_preferences().with_overrides(overrides);
```

A key that is registered nowhere is displayed verbatim, so prefer a readable
literal over a key you have not translated.

## Expansion follows the URL

Group expansion is derived, not stored: a group is open when it is not
collapsible, when it sits on the active resource's path, or when the user has not
collapsed it. Loading `/orders` directly therefore opens `Sales` even if the user
collapsed it earlier, and collapsing a group containing the current page is a
no-op until the user navigates away. Manual collapse state is persisted per
browser in `localStorage` under `ra-nav-collapsed:v1` (best effort: private
windows and disabled storage degrade to session-only, and the first failed save
raises a toast instead of failing silently). Active-path expansion is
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
* The record crumb renders whatever label *you* pass in `RecordRef::labeled` —
  normally read from the record itself, e.g.
  `RecordRef::labeled(id.to_string(), record.field_value("name"))`. When the label
  is missing or blank it falls back to `#id`, never to a URL segment.
* Crumbs that have a navigation target are links (the resource crumb on
  show/create/edit routes); `Workspace` and group crumbs are labels because no
  route is defined for them. The last crumb is always text with
  `aria-current="page"`.
* With `href_for_resource` set, those crumbs render as real anchors
  (middle-click and copy-link work). Without it they are buttons that call
  `on_select_resource`. Anchors assume your server serves the SPA shell for deep
  paths; otherwise an ancestor click is a full page load.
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

"Hidden when unlisted" means the map must cover every resource you want to offer:
derive it from your resource list rather than hand-writing names, otherwise a
newly added resource disappears from the sidebar. The demo does this in
`nav_access_for(&resource_names, user)`.

The map is reactive: switching roles recomputes visibility and breadcrumbs in the
same pass. Breadcrumbs are deliberately not filtered — a direct URL still renders
the page.

This is a **convenience only** and never a substitute for enforcement. The REST
router authorizes *operations* (role-based read/write/delete, soft-deleted
records, masked fields), so the API rejects what a role may not do; a purely
client-side page such as Settings has no server-side gate at all, which is exactly
why hiding it is not security. See
[`EnterprisePolicy`](../enterprise/rbac-and-abac-policies.md), and issue #57 for
the policy engine that will produce this map automatically.

## Keyboard and screen readers

* Group headers are native `<button>`s carrying `aria-expanded`, so they are
  tabbable and toggled with `Enter`/`Space`; `always_open` groups render a static
  label instead (nothing to toggle).
* The active resource carries `aria-current="page"`; the current crumb does too.
* `aria-controls` is omitted on disclosure rows: the list is rendered flattened, so
  there is no child container to point at.
* Small screens get a drawer: a hamburger in the header (with
  `aria-controls`/`aria-expanded`) opens the sidebar over the content; the backdrop,
  `Esc` and choosing a resource all close it. While closed the drawer is
  `invisible` below `md`, so it is out of the tab order and the accessibility tree
  instead of being focusable off-screen. Pass `sidebar_id` if two shells can
  render on one page.
* Focus rings use the shared `focus-visible:ring-focus` treatment.

## Testing grouped navigation

Tree building, ordering, pruning, cycle handling, access filtering, active-path
expansion and breadcrumb text are pure functions in `admin_ui::navigation`, so they
are unit-tested without a DOM:

```sh
cargo test -p admin-ui --lib navigation
cargo test -p admin-core --lib navigation
```
