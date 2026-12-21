//! Grouped-navigation metadata, route state, and navigation access decisions.
//!
//! These types are the shared contract between a host application (which owns
//! routing, records, and policy), the shell/sidebar components, and any policy
//! engine that produces access decisions.
//!
//! Nothing here authorizes anything: navigation access is a display convenience.
//! The backend stays authoritative for every request, and hiding a route is not a
//! permission check.

use std::collections::BTreeMap;

/// A sidebar group. Groups nest by naming another group as [`NavGroup::parent`]
/// and list their members with [`NavGroup::containing`].
///
/// Group membership lives here, not on `ResourceMeta`: the resource contract stays
/// about identity/label/icon, and a resource can never point at a group that does
/// not exist. Declaration order breaks `order` ties, so adding a group without an
/// explicit order never reshuffles existing ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavGroup {
    /// Stable identity, referenced by `ResourceMeta::group` and `parent`.
    pub key: &'static str,
    /// Display label, or an i18n key when the host wants it translated.
    ///
    /// The shell resolves this through the locale catalog and falls back to the
    /// literal, so `"Sales"` renders as-is and `"nav.group.sales"` translates when
    /// the host registers that key (for example with
    /// `I18nController::with_overrides`).
    pub label: &'static str,
    /// Parent group key; `None` places the group at the top level.
    pub parent: Option<&'static str>,
    /// Order among siblings, lower first. Ties keep declaration order.
    pub order: i32,
    /// Whether the sidebar may collapse this group. `false` keeps it always open.
    pub collapsible: bool,
    /// Resource names shown inside this group, in display order. Resources
    /// listed by no group stay at the top level in declaration order; a resource
    /// listed by several groups renders once, under the first declaration.
    pub resources: &'static [&'static str],
}

impl NavGroup {
    pub const fn new(key: &'static str, label: &'static str) -> Self {
        Self {
            key,
            label,
            parent: None,
            order: 0,
            collapsible: true,
            resources: &[],
        }
    }

    /// Nests this group under `parent`.
    pub const fn nested_under(mut self, parent: &'static str) -> Self {
        self.parent = Some(parent);
        self
    }

    /// Sets the sibling order.
    pub const fn ordered(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    /// Keeps the group permanently expanded (no disclosure control).
    pub const fn always_open(mut self) -> Self {
        self.collapsible = false;
        self
    }

    /// Lists the group's resources, in display order.
    pub const fn containing(mut self, resources: &'static [&'static str]) -> Self {
        self.resources = resources;
        self
    }
}

/// Minimal record identity used by breadcrumbs.
///
/// Hosts build it from the provider's `RecordId` and the resource's configured
/// label field (`ResourceMeta::record_label_field`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordRef {
    /// Canonical record id in its string form.
    pub id: String,
    /// Label read from the resource's configured label field, when known.
    pub label: Option<String>,
}

impl RecordRef {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: None,
        }
    }

    pub fn labeled(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: Some(label.into()),
        }
    }

    /// Crumb text: the record label when it is not blank, otherwise `#id`.
    ///
    /// The fallback is derived from the record id, never from a URL segment.
    pub fn display_label(&self) -> String {
        match self.label.as_deref().map(str::trim) {
            Some(label) if !label.is_empty() => label.to_string(),
            _ => format!("#{}", self.id),
        }
    }
}

/// The view a route renders for its resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteView {
    List,
    Show(RecordRef),
    Create,
    Edit(RecordRef),
}

impl RouteView {
    /// The record this view displays, when it has one.
    pub fn record(&self) -> Option<&RecordRef> {
        match self {
            RouteView::Show(record) | RouteView::Edit(record) => Some(record),
            RouteView::List | RouteView::Create => None,
        }
    }
}

/// Route state a host supplies for breadcrumbs and active-group expansion.
///
/// The resource key stays the canonical deep-link identity; the view is
/// presentation state that the host already knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteState {
    pub resource: String,
    pub view: RouteView,
}

impl RouteState {
    pub fn list(resource: impl Into<String>) -> Self {
        Self {
            resource: resource.into(),
            view: RouteView::List,
        }
    }

    pub fn show(resource: impl Into<String>, record: RecordRef) -> Self {
        Self {
            resource: resource.into(),
            view: RouteView::Show(record),
        }
    }

    pub fn create(resource: impl Into<String>) -> Self {
        Self {
            resource: resource.into(),
            view: RouteView::Create,
        }
    }

    pub fn edit(resource: impl Into<String>, record: RecordRef) -> Self {
        Self {
            resource: resource.into(),
            view: RouteView::Edit(record),
        }
    }
}

/// A navigation access decision produced by the host's policy layer.
///
/// The tri-state exists so the sidebar can stay quiet while policy is still
/// loading instead of flashing entries the user may not reach.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NavAccess {
    /// No decision yet (policy loading, or no entry for the resource).
    #[default]
    Unresolved,
    Denied,
    Allowed,
}

impl NavAccess {
    pub fn is_allowed(self) -> bool {
        matches!(self, NavAccess::Allowed)
    }
}

/// Per-resource navigation decisions.
///
/// Resources without an entry are [`NavAccess::Unresolved`]; passing a map to the
/// shell therefore fails closed, while omitting the map entirely keeps today's
/// "show everything" behaviour.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NavAccessMap {
    entries: BTreeMap<String, NavAccess>,
}

impl NavAccessMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one decision.
    pub fn with(mut self, resource: impl Into<String>, access: NavAccess) -> Self {
        self.entries.insert(resource.into(), access);
        self
    }

    pub fn set(&mut self, resource: impl Into<String>, access: NavAccess) {
        self.entries.insert(resource.into(), access);
    }

    pub fn get(&self, resource: &str) -> NavAccess {
        self.entries.get(resource).copied().unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_builders_are_const_and_chainable() {
        const SALES: NavGroup = NavGroup::new("sales", "Sales").ordered(10);
        const DETAIL: NavGroup = NavGroup::new("detail", "Detail")
            .nested_under("sales")
            .always_open()
            .containing(&["customers"]);

        // Copied out of the const items so the assertions are ordinary runtime
        // checks (clippy rejects assertions on constant expressions).
        let (sales, detail) = (SALES, DETAIL);
        assert_eq!(sales.parent, None);
        assert!(sales.collapsible);
        assert_eq!(sales.order, 10);
        assert_eq!(detail.parent, Some("sales"));
        assert!(!detail.collapsible);
        assert_eq!(detail.resources, ["customers"]);
        assert!(sales.resources.is_empty());
    }

    #[test]
    fn record_label_falls_back_to_the_id_not_a_url() {
        assert_eq!(RecordRef::labeled("42", "Ada").display_label(), "Ada");
        assert_eq!(RecordRef::new("42").display_label(), "#42");
        assert_eq!(RecordRef::labeled("42", "   ").display_label(), "#42");
        assert_eq!(RecordRef::new("inv-7").display_label(), "#inv-7");
    }

    #[test]
    fn route_state_aliases_expose_the_record() {
        let show = RouteState::show("customers", RecordRef::labeled("1", "Ada"));
        assert_eq!(
            show.view.record().map(RecordRef::display_label),
            Some("Ada".to_string())
        );
        assert!(RouteState::list("customers").view.record().is_none());
        assert!(RouteState::create("customers").view.record().is_none());
        let edit = RouteState::edit("customers", RecordRef::new("1"));
        assert_eq!(edit.resource, "customers");
        assert_eq!(
            edit.view.record().map(RecordRef::display_label),
            Some("#1".to_string())
        );
    }

    #[test]
    fn access_map_defaults_to_unresolved_and_fails_closed() {
        let empty = NavAccessMap::new();
        assert!(empty.is_empty());
        assert_eq!(empty.get("customers"), NavAccess::Unresolved);
        assert!(!empty.get("customers").is_allowed());

        let map = NavAccessMap::new()
            .with("customers", NavAccess::Allowed)
            .with("settings", NavAccess::Denied);
        assert_eq!(map.len(), 2);
        assert!(map.get("customers").is_allowed());
        assert_eq!(map.get("settings"), NavAccess::Denied);
        assert_eq!(map.get("orders"), NavAccess::Unresolved);
    }

    #[test]
    fn access_map_set_overwrites_a_previous_decision() {
        let mut map = NavAccessMap::new().with("customers", NavAccess::Unresolved);
        map.set("customers", NavAccess::Allowed);
        assert!(map.get("customers").is_allowed());
    }
}
