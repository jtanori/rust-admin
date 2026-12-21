//! Pure grouped-navigation and breadcrumb resolvers.
//!
//! Everything here is a plain function over metadata so the sidebar's structure,
//! ordering, expansion and breadcrumb text can be unit-tested without a DOM
//! (`admin-ui` has no wasm component-test harness yet, see issue #110). The
//! components in [`crate::app_shell`] and [`crate::breadcrumbs`] only render what
//! these functions return.
//!
//! Rules that matter:
//!
//! * Resources without a declared group stay at the top level, so a host that
//!   never declares groups keeps today's flat sidebar.
//! * A resource naming an undeclared group falls back to the top level instead of
//!   disappearing; duplicate group keys keep the first declaration.
//! * Unknown parents and parent cycles promote the offending group to the root, so
//!   the tree can never loop or silently drop entries.
//! * Groups with nothing visible inside them are pruned.
//! * Ordering is `(order, declaration index)`: ties keep declaration order, so
//!   adding `order` to one entry never reshuffles the rest.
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

fn build_scope(
    scope: Option<&'static str>,
    resources: &[ResourceMeta],
    registry: &[(usize, NavGroup)],
    parents: &BTreeMap<&'static str, Option<&'static str>>,
    access: Option<&NavAccessMap>,
) -> Vec<NavItem> {
    let declared = |key: &str| registry.iter().any(|(_, group)| group.key == key);
    let mut entries: Vec<(i32, usize, NavItem)> = Vec::new();

    for (index, meta) in resources.iter().enumerate() {
        if !resource_visible(meta, access) {
            continue;
        }
        let placement = meta.group.filter(|key| declared(key));
        if placement == scope {
            entries.push((meta.order, index, NavItem::Resource(*meta)));
        }
    }

    for (index, group) in registry {
        if parents.get(group.key).copied().flatten() != scope {
            continue;
        }
        let children = build_scope(Some(group.key), resources, registry, parents, access);
        if children.is_empty() {
            continue;
        }
        entries.push((
            group.order,
            *index,
            NavItem::Group {
                group: *group,
                children,
            },
        ));
    }

    entries.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    entries.into_iter().map(|(_, _, item)| item).collect()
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
    build_scope(None, resources, &registry, &parents, access)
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
/// to a URL segment. Ancestors are linkable, the last crumb is not.
pub fn breadcrumbs(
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
            label: group.label.to_string(),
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
    fn groups_nest_and_keep_declaration_order_among_ties() {
        let groups = [
            NavGroup::new("sales", "Sales"),
            NavGroup::new("catalog", "Catalog"),
            NavGroup::new("online", "Online").nested_under("sales"),
        ];
        let resources = [
            meta("dashboard"),
            meta("customers").in_group("sales"),
            meta("orders").in_group("sales"),
            meta("products").in_group("catalog"),
            meta("web-orders").in_group("online"),
        ];
        let tree = build_tree(&resources, &groups, None);
        assert_eq!(
            names(&sidebar_rows(&tree, &BTreeSet::new(), "dashboard")),
            [
                "dashboard",
                "sales",
                "customers",
                "orders",
                "online",
                "web-orders",
                "catalog",
                "products"
            ]
        );

        let rows = sidebar_rows(&tree, &BTreeSet::new(), "dashboard");
        let depths: Vec<(usize, usize)> = rows
            .iter()
            .map(|row| match row {
                SidebarRow::Group { depth, .. } | SidebarRow::Resource { depth, .. } => (*depth, 0),
            })
            .collect();
        assert_eq!(
            depths.iter().map(|(depth, _)| *depth).collect::<Vec<_>>(),
            [0, 0, 1, 1, 1, 2, 0, 1]
        );
    }

    #[test]
    fn order_beats_declaration_and_ties_keep_it() {
        let groups = [
            NavGroup::new("late", "Late").ordered(20),
            NavGroup::new("early", "Early").ordered(10),
        ];
        let resources = [
            meta("b").in_group("early"),
            meta("a").in_group("early").ordered(-1),
            meta("first").ordered(5),
            meta("later").in_group("late"),
        ];
        let tree = build_tree(&resources, &groups, None);
        assert_eq!(
            names(&sidebar_rows(&tree, &BTreeSet::new(), "nope")),
            ["first", "early", "a", "b", "late", "later"]
        );
    }

    #[test]
    fn empty_groups_are_pruned() {
        let groups = [
            NavGroup::new("empty", "Empty"),
            NavGroup::new("full", "Full"),
        ];
        let resources = [meta("customers").in_group("full")];
        let tree = build_tree(&resources, &groups, None);
        assert_eq!(
            names(&sidebar_rows(&tree, &BTreeSet::new(), "")),
            ["full", "customers"]
        );
    }

    #[test]
    fn undeclared_group_falls_back_to_the_top_level() {
        let resources = [meta("customers").in_group("ghost")];
        let tree = build_tree(&resources, &[], None);
        assert_eq!(tree, vec![NavItem::Resource(resources[0])]);
    }

    #[test]
    fn duplicate_group_keys_keep_the_first_label_and_position() {
        let groups = [
            NavGroup::new("sales", "Sales"),
            NavGroup::new("sales", "Duplicated").ordered(-100),
        ];
        let resources = [meta("customers").in_group("sales")];
        let tree = build_tree(&resources, &groups, None);
        match &tree[0] {
            NavItem::Group { group, .. } => assert_eq!(group.label, "Sales"),
            other => panic!("expected a group, found {other:?}"),
        }
    }

    #[test]
    fn unknown_parents_promote_the_group_to_the_root() {
        let groups = [NavGroup::new("orphan", "Orphan").nested_under("missing")];
        let resources = [meta("customers").in_group("orphan")];
        let tree = build_tree(&resources, &groups, None);
        assert_eq!(
            names(&sidebar_rows(&tree, &BTreeSet::new(), "")),
            ["orphan", "customers"]
        );
    }

    #[test]
    fn parent_cycles_promote_and_terminate() {
        let groups = [
            NavGroup::new("a", "A").nested_under("b"),
            NavGroup::new("b", "B").nested_under("a"),
            NavGroup::new("self", "Self").nested_under("self"),
        ];
        let resources = [
            meta("in-a").in_group("a"),
            meta("in-b").in_group("b"),
            meta("in-self").in_group("self"),
        ];
        let tree = build_tree(&resources, &groups, None);
        let keys = names(&sidebar_rows(&tree, &BTreeSet::new(), ""));
        // A cycle has no valid root, so both members are promoted; rendering
        // terminates and no entry is lost.
        assert_eq!(keys, ["a", "in-a", "b", "in-b", "self", "in-self"]);
    }

    #[test]
    fn access_filters_resources_and_prunes_groups_left_empty() {
        let groups = [NavGroup::new("sales", "Sales"), NavGroup::new("ops", "Ops")];
        let resources = [
            meta("dashboard"),
            meta("customers").in_group("sales"),
            meta("settings").in_group("ops"),
        ];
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
        let groups = [NavGroup::new("sales", "Sales")];
        let resources = [
            meta("customers").in_group("sales"),
            meta("orders").in_group("sales"),
        ];
        let tree = build_tree(&resources, &groups, None);
        let collapsed: BTreeSet<String> = ["sales".to_string()].into_iter().collect();

        let idle = sidebar_rows(&tree, &collapsed, "dashboard");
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

        let deep_link = sidebar_rows(&tree, &collapsed, "orders");
        assert_eq!(names(&deep_link), ["sales", "customers", "orders"]);
        assert!(matches!(
            deep_link[0],
            SidebarRow::Group { expanded: true, .. }
        ));
        assert_eq!(
            deep_link[2],
            SidebarRow::Resource {
                meta: resources[1],
                depth: 1,
                active: true
            }
        );
    }

    #[test]
    fn always_open_groups_ignore_collapse_state() {
        let groups = [NavGroup::new("sales", "Sales").always_open()];
        let resources = [meta("customers").in_group("sales")];
        let tree = build_tree(&resources, &groups, None);
        let collapsed: BTreeSet<String> = ["sales".to_string()].into_iter().collect();
        assert_eq!(
            names(&sidebar_rows(&tree, &collapsed, "dashboard")),
            ["sales", "customers"]
        );
    }

    #[test]
    fn active_group_path_reports_the_ancestor_chain() {
        let groups = [
            NavGroup::new("sales", "Sales"),
            NavGroup::new("online", "Online").nested_under("sales"),
        ];
        let resources = [meta("web-orders").in_group("online"), meta("loose")];
        let tree = build_tree(&resources, &groups, None);
        assert_eq!(active_group_path(&tree, "web-orders"), ["sales", "online"]);
        assert!(active_group_path(&tree, "loose").is_empty());
        assert!(active_group_path(&tree, "missing").is_empty());
    }

    #[test]
    fn breadcrumbs_cover_every_view() {
        let groups = [NavGroup::new("sales", "Sales")];
        let resources = [meta("customers").in_group("sales").labeled_by("name")];
        let label = |meta: &ResourceMeta| format!("{} (label)", meta.label);
        let t = |key: &str| format!("<{key}>");

        let list = breadcrumbs(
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

        let create = breadcrumbs(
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

        let show = breadcrumbs(
            &RouteState::show("customers", admin_core::RecordRef::labeled("7", "Ada")),
            &resources,
            &groups,
            &label,
            &t,
        );
        assert_eq!(show[3].label, "<breadcrumb.show>");
        assert_eq!(show[4].label, "Ada");
        assert!(show[4].current);

        let edit = breadcrumbs(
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
    fn breadcrumbs_fall_back_for_unknown_resources_and_have_one_current_crumb() {
        let t = |key: &str| format!("<{key}>");
        let label = |meta: &ResourceMeta| meta.label.to_string();
        let crumbs = breadcrumbs(&RouteState::list("ghost"), &[], &[], &label, &t);
        assert_eq!(crumbs.len(), 2);
        assert_eq!(crumbs[1].label, "ghost");
        assert!(crumbs[1].current);
        for (index, crumb) in crumbs.iter().enumerate() {
            assert_eq!(crumb.current, index == crumbs.len() - 1);
        }
    }

    #[test]
    fn collapse_state_round_trips_and_tolerates_junk() {
        let collapsed: BTreeSet<String> = ["sales".to_string(), "online".to_string()]
            .into_iter()
            .collect();
        let encoded = encode_collapsed(&collapsed);
        assert_eq!(decode_collapsed(&encoded), collapsed);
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
            &["sales".to_string()].into_iter().collect()
        ));
    }
}
