//! Pure grouped-navigation and breadcrumb resolvers.
//!
//! Everything here is a plain function over metadata so the sidebar's structure,
//! ordering, expansion and breadcrumb text can be unit-tested without a DOM
//! (`admin-ui` has no wasm component-test harness yet, see issue #110). The
//! components in [`crate::app_shell`] and [`crate::Breadcrumbs`] only render what
//! these functions return.
//!
//! Rules that matter:
//!
//! * A group lists its members (`NavGroup::containing`); resources listed by no
//!   group stay at the top level in declaration order, so a host that never
//!   declares groups keeps today's flat sidebar.
//! * Membership lives on the group, so a resource cannot point at a group that
//!   does not exist. Duplicate group keys keep the first declaration, and a
//!   resource listed by several groups renders once, under the first one.
//! * Unknown parents and parent cycles promote the offending group to the root, so
//!   the tree can never loop or silently drop entries.
//! * Groups with nothing visible inside them are pruned.
//! * Ordering: a group's members follow the order it lists them; ungrouped entries
//!   follow declaration order; nested groups come after their parent's members,
//!   sorted by `(order, declaration index)`.
//! * Access decisions filter the tree only; the active route always renders.

use admin_core::{NavAccessMap, NavGroup, ResourceMeta, RouteState, RouteView};
use std::collections::{BTreeMap, BTreeSet};

/// Browser key for the persisted collapse state. The version is in the key so a
/// future format change can ignore old payloads instead of misreading them.
pub const NAV_COLLAPSE_STORAGE_KEY: &str = "ra-nav-collapsed:v1";

/// One node of the sidebar recursion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavItem {
    Resource(ResourceMeta),
    Group {
        group: NavGroup,
        children: Vec<NavItem>,
    },
}

fn resource_visible(meta: &ResourceMeta, access: Option<&NavAccessMap>) -> bool {
    match access {
        None => true,
        Some(map) => map.get(meta.name).is_allowed(),
    }
}

/// Declared groups in declaration order, first declaration of a key wins.
fn group_registry(groups: &[NavGroup]) -> Vec<(usize, NavGroup)> {
    let mut registry: Vec<(usize, NavGroup)> = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        if !registry.iter().any(|(_, kept)| kept.key == group.key) {
            registry.push((index, *group));
        }
    }
    registry
}

/// Effective parent of every declared group: unknown parents and cycles become
/// roots so the tree stays finite.
fn effective_parents(
    registry: &[(usize, NavGroup)],
) -> BTreeMap<&'static str, Option<&'static str>> {
    let find = |key: &str| registry.iter().find(|(_, group)| group.key == key);
    registry
        .iter()
        .map(|(_, group)| {
            let parent = match group.parent {
                Some(parent) if find(parent).is_some() => Some(parent),
                _ => None,
            };
            let parent = parent.and_then(|parent| {
                // Walk up; returning to this group (or exceeding the number of
                // declared groups) means a cycle, which is promoted to the root.
                let mut current = parent;
                for _ in 0..=registry.len() {
                    if current == group.key {
                        return None;
                    }
                    match find(current).and_then(|(_, node)| node.parent) {
                        Some(next) if find(next).is_some() => current = next,
                        _ => return Some(parent),
                    }
                }
                None
            });
            (group.key, parent)
        })
        .collect()
}

/// Resource name → the group that owns it. The first declared group listing a
/// resource wins, so a resource accidentally listed twice renders exactly once.
fn placements(registry: &[(usize, NavGroup)]) -> BTreeMap<&'static str, &'static str> {
    let mut owners = BTreeMap::new();
    for (_, group) in registry {
        for name in group.resources {
            owners.entry(*name).or_insert(group.key);
        }
    }
    owners
}

fn build_scope(
    scope: Option<&NavGroup>,
    resources: &[ResourceMeta],
    registry: &[(usize, NavGroup)],
    parents: &BTreeMap<&'static str, Option<&'static str>>,
    owners: &BTreeMap<&'static str, &'static str>,
    access: Option<&NavAccessMap>,
) -> Vec<NavItem> {
    let visible: Vec<ResourceMeta> = resources
        .iter()
        .filter(|meta| resource_visible(meta, access))
        .copied()
        .collect();

    let mut items: Vec<NavItem> = match scope {
        // Members render in the order the group lists them.
        Some(group) => group
            .resources
            .iter()
            .filter(|name| owners.get(*name).copied() == Some(group.key))
            .filter_map(|name| visible.iter().find(|meta| meta.name == *name).copied())
            .map(NavItem::Resource)
            .collect(),
        // Top level: ungrouped resources first, in declaration order.
        None => visible
            .iter()
            .filter(|meta| !owners.contains_key(meta.name))
            .map(|meta| NavItem::Resource(*meta))
            .collect(),
    };

    // Nested groups follow their parent's members, ordered by (order, declaration).
    let mut children: Vec<(i32, usize, NavItem)> = Vec::new();
    for (index, group) in registry {
        if parents.get(group.key).copied().flatten() != scope.map(|group| group.key) {
            continue;
        }
        let nested = build_scope(Some(group), resources, registry, parents, owners, access);
        if nested.is_empty() {
            continue;
        }
        children.push((
            group.order,
            *index,
            NavItem::Group {
                group: *group,
                children: nested,
            },
        ));
    }
    children.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    items.extend(children.into_iter().map(|(_, _, item)| item));
    items
}

/// Builds the sidebar hierarchy.
///
/// `access` is `None` when the host exposes no policy layer (everything is
/// shown); with a map, only `NavAccess::Allowed` resources appear, which is what
/// keeps unresolved or denied routes from flashing into view.
pub fn build_tree(
    resources: &[ResourceMeta],
    groups: &[NavGroup],
    access: Option<&NavAccessMap>,
) -> Vec<NavItem> {
    let registry = group_registry(groups);
    let parents = effective_parents(&registry);
    let owners = placements(&registry);
    build_scope(None, resources, &registry, &parents, &owners, access)
}

/// Group keys on the path to `active`, root first. Empty when the active
/// resource is ungrouped or unknown.
pub fn active_group_path(tree: &[NavItem], active: &str) -> Vec<String> {
    fn walk(items: &[NavItem], active: &str, path: &mut Vec<String>) -> bool {
        for item in items {
            match item {
                NavItem::Resource(meta) => {
                    if meta.name == active {
                        return true;
                    }
                }
                NavItem::Group { group, children } => {
                    path.push(group.key.to_string());
                    if walk(children, active, path) {
                        return true;
                    }
                    path.pop();
                }
            }
        }
        false
    }

    let mut path = Vec::new();
    if walk(tree, active, &mut path) {
        path
    } else {
        Vec::new()
    }
}

/// Groups containing `resource`, root first.
pub fn group_chain(
    resources: &[ResourceMeta],
    groups: &[NavGroup],
    resource: &str,
) -> Vec<NavGroup> {
    fn walk(items: &[NavItem], resource: &str, path: &mut Vec<NavGroup>) -> bool {
        for item in items {
            match item {
                NavItem::Resource(meta) => {
                    if meta.name == resource {
                        return true;
                    }
                }
                NavItem::Group { group, children } => {
                    path.push(*group);
                    if walk(children, resource, path) {
                        return true;
                    }
                    path.pop();
                }
            }
        }
        false
    }

    let tree = build_tree(resources, groups, None);
    let mut path = Vec::new();
    if walk(&tree, resource, &mut path) {
        path
    } else {
        Vec::new()
    }
}

/// A rendered sidebar row. Groups render a disclosure control, resources render a
/// navigation button indented by `depth`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarRow {
    Group {
        group: NavGroup,
        depth: usize,
        expanded: bool,
    },
    Resource {
        meta: ResourceMeta,
        depth: usize,
        active: bool,
    },
}

/// Flattens the tree into rows, honouring collapse state.
///
/// A group is open when it is not collapsible, when it sits on the active
/// resource's path, or when the user has not collapsed it. Collapsing therefore
/// never hides the current page.
pub fn sidebar_rows(
    tree: &[NavItem],
    collapsed: &BTreeSet<String>,
    active: &str,
) -> Vec<SidebarRow> {
    let active_path = active_group_path(tree, active);

    fn walk(
        items: &[NavItem],
        depth: usize,
        collapsed: &BTreeSet<String>,
        active_path: &[String],
        active: &str,
        rows: &mut Vec<SidebarRow>,
    ) {
        for item in items {
            match item {
                NavItem::Resource(meta) => rows.push(SidebarRow::Resource {
                    meta: *meta,
                    depth,
                    active: meta.name == active,
                }),
                NavItem::Group { group, children } => {
                    let open_path = active_path.iter().any(|key| key == group.key);
                    let expanded =
                        !group.collapsible || open_path || !collapsed.contains(group.key);
                    rows.push(SidebarRow::Group {
                        group: *group,
                        depth,
                        expanded,
                    });
                    if expanded {
                        walk(children, depth + 1, collapsed, active_path, active, rows);
                    }
                }
            }
        }
    }

    let mut rows = Vec::new();
    walk(tree, 0, collapsed, &active_path, active, &mut rows);
    rows
}

/// Resolves a host label that may be an i18n key.
///
/// `render` is the locale lookup; when it cannot translate `label` (an unknown key
/// comes back unchanged) the literal is used, so both `"Sales"` and
/// `"nav.group.sales"` work. The sidebar and the breadcrumbs share this rule so a
/// key-style label can never translate in one place and leak in the other.
pub fn translated_label(render: &dyn Fn(&str) -> String, label: &str) -> String {
    let translated = render(label);
    if translated == label {
        label.to_string()
    } else {
        translated
    }
}

/// One resolved breadcrumb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crumb {
    /// Display text, already localized by the resolver's inputs.
    pub label: String,
    /// Resource key this crumb navigates to; `None` renders plain text.
    pub target: Option<String>,
    /// The current page: rendered as text with `aria-current="page"`.
    pub current: bool,
}

/// Resolves the breadcrumb trail for a route.
///
/// `resource_label` localizes resource labels (the shell passes its built-in
/// label mapping), and `t` resolves the built-in keys. Record crumbs use
/// `RecordRef::display_label`, so a missing label falls back to `#id` rather than
/// to a URL segment — hosts pass the label they read from the record, which is
/// why no label-field metadata lives on `ResourceMeta`. Crumbs that carry a target
/// are linkable; the last crumb never is.
pub fn resolve_breadcrumbs(
    route: &RouteState,
    resources: &[ResourceMeta],
    groups: &[NavGroup],
    resource_label: &dyn Fn(&ResourceMeta) -> String,
    t: &dyn Fn(&str) -> String,
) -> Vec<Crumb> {
    let mut crumbs = vec![Crumb {
        label: t("nav.workspace"),
        target: None,
        current: false,
    }];

    for group in group_chain(resources, groups, &route.resource) {
        crumbs.push(Crumb {
            label: translated_label(t, group.label),
            target: None,
            current: false,
        });
    }

    let label = resources
        .iter()
        .find(|meta| meta.name == route.resource)
        .map_or_else(|| route.resource.clone(), resource_label);
    let is_list = matches!(route.view, RouteView::List);
    crumbs.push(Crumb {
        label,
        target: (!is_list).then(|| route.resource.clone()),
        current: is_list,
    });

    match &route.view {
        RouteView::List => {}
        RouteView::Create => crumbs.push(Crumb {
            label: t("breadcrumb.create"),
            target: None,
            current: true,
        }),
        RouteView::Show(record) => {
            crumbs.push(Crumb {
                label: t("breadcrumb.show"),
                target: None,
                current: false,
            });
            crumbs.push(Crumb {
                label: record.display_label(),
                target: None,
                current: true,
            });
        }
        RouteView::Edit(record) => {
            crumbs.push(Crumb {
                label: t("breadcrumb.edit"),
                target: None,
                current: false,
            });
            crumbs.push(Crumb {
                label: record.display_label(),
                target: None,
                current: true,
            });
        }
    }

    crumbs
}

/// Serializes collapse state for `localStorage`.
pub fn encode_collapsed(collapsed: &BTreeSet<String>) -> String {
    serde_json::to_string(&collapsed.iter().collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into())
}

/// Parses collapse state, ignoring anything unreadable so navigation always
/// works even after a corrupt or foreign payload.
pub fn decode_collapsed(raw: &str) -> BTreeSet<String> {
    serde_json::from_str::<Vec<String>>(raw)
        .map(|keys| keys.into_iter().filter(|key| !key.is_empty()).collect())
        .unwrap_or_default()
}

fn local_storage() -> Option<web_sys::Storage> {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()?.local_storage().ok().flatten()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

/// Best-effort load of the persisted collapse state.
pub fn load_collapsed(storage_key: &str) -> BTreeSet<String> {
    let Some(storage) = local_storage() else {
        return BTreeSet::new();
    };
    match storage.get_item(storage_key) {
        Ok(Some(raw)) => decode_collapsed(&raw),
        _ => BTreeSet::new(),
    }
}

/// Best-effort save of the collapse state. Returns `false` when storage is
/// unavailable, which the shell treats as "session-only".
pub fn save_collapsed(storage_key: &str, collapsed: &BTreeSet<String>) -> bool {
    let Some(storage) = local_storage() else {
        return false;
    };
    storage
        .set_item(storage_key, &encode_collapsed(collapsed))
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::NavAccess;

    fn meta(name: &'static str) -> ResourceMeta {
        ResourceMeta::new(name, name, "•")
    }

    fn resource_keys(items: &[NavItem]) -> Vec<&'static str> {
        let mut keys = Vec::new();
        for item in items {
            match item {
                NavItem::Resource(meta) => keys.push(meta.name),
                NavItem::Group { children, .. } => keys.extend(resource_keys(children)),
            }
        }
        keys
    }

    fn names(rows: &[SidebarRow]) -> Vec<&'static str> {
        rows.iter()
            .map(|row| match row {
                SidebarRow::Group { group, .. } => group.key,
                SidebarRow::Resource { meta, .. } => meta.name,
            })
            .collect()
    }

    fn depths(rows: &[SidebarRow]) -> Vec<usize> {
        rows.iter()
            .map(|row| match row {
                SidebarRow::Group { depth, .. } | SidebarRow::Resource { depth, .. } => *depth,
            })
            .collect()
    }

    fn collapsed(keys: &[&str]) -> BTreeSet<String> {
        keys.iter().map(|key| (*key).to_string()).collect()
    }

    /// Mirrors `I18nController::t`: known keys translate, unknown keys come back
    /// unchanged. The key-or-literal rule depends on that pass-through.
    fn fake_i18n(key: &str) -> String {
        match key {
            "nav.workspace" => "<nav.workspace>".into(),
            "breadcrumb.create" => "<breadcrumb.create>".into(),
            "breadcrumb.edit" => "<breadcrumb.edit>".into(),
            "breadcrumb.show" => "<breadcrumb.show>".into(),
            "nav.group.sales" => "Vertrieb".into(),
            other => other.to_string(),
        }
    }

    #[test]
    fn without_groups_the_tree_matches_todays_flat_sidebar() {
        let resources = [meta("dashboard"), meta("orders"), meta("settings")];
        let tree = build_tree(&resources, &[], None);
        assert_eq!(resource_keys(&tree), ["dashboard", "orders", "settings"]);
        let rows = sidebar_rows(&tree, &BTreeSet::new(), "orders");
        assert_eq!(names(&rows), ["dashboard", "orders", "settings"]);
        assert_eq!(
            rows[1],
            SidebarRow::Resource {
                meta: resources[1],
                depth: 0,
                active: true
            }
        );
    }

    #[test]
    fn groups_list_their_members_in_the_order_they_are_listed() {
        let resources = [meta("dashboard"), meta("orders"), meta("customers")];
        let groups = [NavGroup::new("sales", "Sales").containing(&["customers", "orders"])];
        let tree = build_tree(&resources, &groups, None);
        // Ungrouped entries first (declaration order), then the group with its
        // members in list order — not in `resources` order.
        assert_eq!(
            names(&sidebar_rows(&tree, &BTreeSet::new(), "dashboard")),
            ["dashboard", "sales", "customers", "orders"]
        );
        assert_eq!(
            depths(&sidebar_rows(&tree, &BTreeSet::new(), "")),
            [0, 0, 1, 1]
        );
    }

    #[test]
    fn nested_groups_follow_their_parents_members() {
        let resources = [
            meta("dashboard"),
            meta("customers"),
            meta("web-orders"),
            meta("products"),
        ];
        let groups = [
            NavGroup::new("sales", "Sales").containing(&["customers"]),
            NavGroup::new("catalog", "Catalog")
                .ordered(5)
                .containing(&["products"]),
            NavGroup::new("online", "Online")
                .nested_under("sales")
                .containing(&["web-orders"]),
        ];
        let tree = build_tree(&resources, &groups, None);
        let rows = sidebar_rows(&tree, &BTreeSet::new(), "dashboard");
        assert_eq!(
            names(&rows),
            [
                "dashboard",
                "sales",
                "customers",
                "online",
                "web-orders",
                "catalog",
                "products"
            ]
        );
        assert_eq!(depths(&rows), [0, 0, 1, 1, 2, 0, 1]);
    }

    #[test]
    fn sibling_groups_sort_by_order_then_declaration() {
        let resources = [meta("z"), meta("a"), meta("first"), meta("y"), meta("x")];
        let groups = [
            NavGroup::new("late", "Late").ordered(20).containing(&["z"]),
            NavGroup::new("early", "Early")
                .ordered(10)
                .containing(&["a"]),
            NavGroup::new("tie", "Tie")
                .ordered(10)
                .containing(&["y", "x"]),
        ];
        let tree = build_tree(&resources, &groups, None);
        assert_eq!(
            names(&sidebar_rows(&tree, &BTreeSet::new(), "")),
            ["first", "early", "a", "tie", "y", "x", "late", "z"]
        );
    }

    #[test]
    fn empty_groups_are_pruned() {
        let groups = [
            NavGroup::new("empty", "Empty"),
            NavGroup::new("full", "Full").containing(&["customers"]),
        ];
        let resources = [meta("customers")];
        let tree = build_tree(&resources, &groups, None);
        assert_eq!(
            names(&sidebar_rows(&tree, &BTreeSet::new(), "")),
            ["full", "customers"]
        );
    }

    #[test]
    fn a_group_listing_an_unknown_resource_still_prunes_when_empty() {
        let groups = [NavGroup::new("ghost", "Ghost").containing(&["missing"])];
        let tree = build_tree(&[meta("dashboard")], &groups, None);
        assert_eq!(resource_keys(&tree), ["dashboard"]);
    }

    #[test]
    fn a_resource_listed_by_two_groups_renders_once() {
        let resources = [meta("customers"), meta("products")];
        let groups = [
            NavGroup::new("sales", "Sales").containing(&["customers"]),
            NavGroup::new("catalog", "Catalog").containing(&["customers", "products"]),
        ];
        let tree = build_tree(&resources, &groups, None);
        let rows = sidebar_rows(&tree, &BTreeSet::new(), "");
        assert_eq!(names(&rows), ["sales", "customers", "catalog", "products"]);
        assert_eq!(
            rows.iter()
                .filter(|row| matches!(row, SidebarRow::Resource { meta, .. } if meta.name == "customers"))
                .count(),
            1
        );
    }

    #[test]
    fn duplicate_group_keys_keep_the_first_label_and_position() {
        let groups = [
            NavGroup::new("sales", "Sales").containing(&["customers"]),
            NavGroup::new("sales", "Duplicated").ordered(-100),
        ];
        let tree = build_tree(&[meta("customers")], &groups, None);
        match &tree[0] {
            NavItem::Group { group, .. } => assert_eq!(group.label, "Sales"),
            other => panic!("expected a group, found {other:?}"),
        }
    }

    #[test]
    fn unknown_parents_promote_the_group_to_the_root() {
        let groups = [NavGroup::new("orphan", "Orphan")
            .nested_under("missing")
            .containing(&["customers"])];
        let tree = build_tree(&[meta("customers")], &groups, None);
        assert_eq!(
            names(&sidebar_rows(&tree, &BTreeSet::new(), "")),
            ["orphan", "customers"]
        );
    }

    #[test]
    fn parent_cycles_promote_and_terminate() {
        let groups = [
            NavGroup::new("a", "A")
                .nested_under("b")
                .containing(&["in-a"]),
            NavGroup::new("b", "B")
                .nested_under("a")
                .containing(&["in-b"]),
            NavGroup::new("self", "Self")
                .nested_under("self")
                .containing(&["in-self"]),
        ];
        let resources = [meta("in-a"), meta("in-b"), meta("in-self")];
        let tree = build_tree(&resources, &groups, None);
        // A cycle has no valid root, so both members are promoted; rendering
        // terminates and no entry is lost.
        assert_eq!(
            names(&sidebar_rows(&tree, &BTreeSet::new(), "")),
            ["a", "in-a", "b", "in-b", "self", "in-self"]
        );
    }

    #[test]
    fn access_filters_resources_and_prunes_groups_left_empty() {
        let groups = [
            NavGroup::new("sales", "Sales").containing(&["customers"]),
            NavGroup::new("ops", "Ops").containing(&["settings"]),
        ];
        let resources = [meta("dashboard"), meta("customers"), meta("settings")];
        let access = NavAccessMap::new()
            .with("customers", NavAccess::Allowed)
            .with("dashboard", NavAccess::Denied)
            .with("settings", NavAccess::Unresolved);

        let tree = build_tree(&resources, &groups, Some(&access));
        assert_eq!(
            names(&sidebar_rows(&tree, &BTreeSet::new(), "")),
            ["sales", "customers"]
        );
    }

    #[test]
    fn absent_and_allowing_maps_differ() {
        let resources = [meta("customers"), meta("settings")];
        let allowing = NavAccessMap::new()
            .with("customers", NavAccess::Allowed)
            .with("settings", NavAccess::Allowed);
        assert_eq!(
            resource_keys(&build_tree(&resources, &[], Some(&allowing))),
            ["customers", "settings"]
        );
        assert_eq!(
            resource_keys(&build_tree(&resources, &[], Some(&NavAccessMap::new()))),
            Vec::<&'static str>::new()
        );
        assert_eq!(
            resource_keys(&build_tree(&resources, &[], None)),
            ["customers", "settings"]
        );
    }

    #[test]
    fn role_change_rebuilds_visibility() {
        let resources = [meta("customers"), meta("settings")];
        let admin = NavAccessMap::new()
            .with("customers", NavAccess::Allowed)
            .with("settings", NavAccess::Allowed);
        let viewer = NavAccessMap::new()
            .with("customers", NavAccess::Allowed)
            .with("settings", NavAccess::Denied);
        assert_eq!(
            resource_keys(&build_tree(&resources, &[], Some(&admin))),
            ["customers", "settings"]
        );
        assert_eq!(
            resource_keys(&build_tree(&resources, &[], Some(&viewer))),
            ["customers"]
        );
    }

    #[test]
    fn collapsing_hides_children_but_never_the_active_route() {
        let groups = [NavGroup::new("sales", "Sales").containing(&["customers", "orders"])];
        let resources = [meta("customers"), meta("orders")];
        let tree = build_tree(&resources, &groups, None);
        let stored = collapsed(&["sales"]);

        let idle = sidebar_rows(&tree, &stored, "dashboard");
        assert_eq!(names(&idle), ["sales"]);
        match &idle[0] {
            SidebarRow::Group {
                expanded, depth, ..
            } => {
                assert!(!*expanded);
                assert_eq!(*depth, 0);
            }
            other => panic!("expected a group, found {other:?}"),
        }

        let deep_link = sidebar_rows(&tree, &stored, "orders");
        assert_eq!(names(&deep_link), ["sales", "customers", "orders"]);
        assert!(matches!(
            deep_link[0],
            SidebarRow::Group { expanded: true, .. }
        ));
        assert_eq!(
            deep_link[2],
            SidebarRow::Resource {
                meta: meta("orders"),
                depth: 1,
                active: true
            }
        );
    }

    #[test]
    fn always_open_groups_ignore_collapse_state() {
        let groups = [NavGroup::new("sales", "Sales")
            .always_open()
            .containing(&["customers"])];
        let tree = build_tree(&[meta("customers")], &groups, None);
        assert_eq!(
            names(&sidebar_rows(&tree, &collapsed(&["sales"]), "dashboard")),
            ["sales", "customers"]
        );
    }

    #[test]
    fn active_group_path_reports_the_ancestor_chain() {
        let groups = [
            NavGroup::new("sales", "Sales").containing(&[]),
            NavGroup::new("online", "Online")
                .nested_under("sales")
                .containing(&["web-orders"]),
        ];
        let resources = [meta("web-orders"), meta("loose")];
        let tree = build_tree(&resources, &groups, None);
        assert_eq!(active_group_path(&tree, "web-orders"), ["sales", "online"]);
        assert!(active_group_path(&tree, "loose").is_empty());
        assert!(active_group_path(&tree, "missing").is_empty());
    }

    #[test]
    fn breadcrumbs_cover_every_view() {
        let groups = [NavGroup::new("sales", "Sales").containing(&["customers"])];
        let resources = [meta("customers")];
        let label = |meta: &ResourceMeta| format!("{} (label)", meta.label);
        let t = fake_i18n;

        let list = resolve_breadcrumbs(
            &RouteState::list("customers"),
            &resources,
            &groups,
            &label,
            &t,
        );
        assert_eq!(
            list,
            vec![
                Crumb {
                    label: "<nav.workspace>".into(),
                    target: None,
                    current: false
                },
                Crumb {
                    label: "Sales".into(),
                    target: None,
                    current: false
                },
                Crumb {
                    label: "customers (label)".into(),
                    target: None,
                    current: true
                },
            ]
        );

        let create = resolve_breadcrumbs(
            &RouteState::create("customers"),
            &resources,
            &groups,
            &label,
            &t,
        );
        assert_eq!(create.len(), 4);
        assert_eq!(create[2].target.as_deref(), Some("customers"));
        assert!(!create[2].current);
        assert_eq!(create[3].label, "<breadcrumb.create>");
        assert!(create[3].current);

        let show = resolve_breadcrumbs(
            &RouteState::show("customers", admin_core::RecordRef::labeled("7", "Ada")),
            &resources,
            &groups,
            &label,
            &t,
        );
        assert_eq!(show[3].label, "<breadcrumb.show>");
        assert_eq!(show[4].label, "Ada");
        assert!(show[4].current);

        let edit = resolve_breadcrumbs(
            &RouteState::edit("customers", admin_core::RecordRef::new("7")),
            &resources,
            &groups,
            &label,
            &t,
        );
        assert_eq!(edit[3].label, "<breadcrumb.edit>");
        assert_eq!(edit[4].label, "#7");
        assert!(edit[4].current);
    }

    #[test]
    fn breadcrumbs_translate_key_style_group_labels_like_the_sidebar() {
        let groups = [NavGroup::new("sales", "nav.group.sales").containing(&["customers"])];
        let resources = [meta("customers")];
        let label = |meta: &ResourceMeta| meta.label.to_string();
        let t = fake_i18n;
        let crumbs = resolve_breadcrumbs(
            &RouteState::list("customers"),
            &resources,
            &groups,
            &label,
            &t,
        );
        assert_eq!(crumbs[1].label, "Vertrieb");

        // A literal that no catalog knows stays exactly as written.
        let literal_groups = [NavGroup::new("sales", "Sales").containing(&["customers"])];
        let crumbs = resolve_breadcrumbs(
            &RouteState::list("customers"),
            &resources,
            &literal_groups,
            &label,
            &t,
        );
        assert_eq!(crumbs[1].label, "Sales");
        assert_eq!(translated_label(&t, "nav.group.sales"), "Vertrieb");
        assert_eq!(translated_label(&t, "Sales"), "Sales");
    }

    #[test]
    fn breadcrumbs_fall_back_for_unknown_resources_and_have_one_current_crumb() {
        let t = fake_i18n;
        let label = |meta: &ResourceMeta| meta.label.to_string();
        let crumbs = resolve_breadcrumbs(&RouteState::list("ghost"), &[], &[], &label, &t);
        assert_eq!(crumbs.len(), 2);
        assert_eq!(crumbs[1].label, "ghost");
        assert!(crumbs[1].current);
        for (index, crumb) in crumbs.iter().enumerate() {
            assert_eq!(crumb.current, index == crumbs.len() - 1);
        }
    }

    #[test]
    fn collapse_state_round_trips_and_tolerates_junk() {
        let stored = collapsed(&["sales", "online"]);
        let encoded = encode_collapsed(&stored);
        assert_eq!(decode_collapsed(&encoded), stored);
        assert!(decode_collapsed("not json").is_empty());
        assert!(decode_collapsed("{}").is_empty());
        assert_eq!(
            decode_collapsed(r#"["a","a",""]"#),
            ["a".to_string()].into_iter().collect()
        );
    }

    #[test]
    fn storage_helpers_are_best_effort_off_wasm() {
        assert!(load_collapsed(NAV_COLLAPSE_STORAGE_KEY).is_empty());
        assert!(!save_collapsed(
            NAV_COLLAPSE_STORAGE_KEY,
            &collapsed(&["sales"])
        ));
    }
}
