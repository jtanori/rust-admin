//! RustAdmin CRM workspace — a pure-Rust Leptos + WASM administration UI.

use admin_core::i18n::TranslationOverrides;
use admin_core::{
    AdminResource, AuditAction, AuditStatus, Locale, NavAccess, NavAccessMap, NavGroup,
    ResourceMeta, Role, RouteState, SharedProvider, UserIdentity,
};
use admin_grid::DetailRenderer;
use admin_leptos::{
    install_beforeunload_guard, install_global_shortcuts, AuditController, AuthController,
    LiveFeed, ShortcutController, UnsavedChangesDialog, UnsavedChangesGuard,
};
use admin_query::QueryClient;
use admin_rest::{ResilientDataProvider, RestDataProvider};
use admin_ui::{
    apply_preferences, load_preferences, provide_i18n, settings_panel, setup_wizard,
    toggle_dark_mode, AdminClient, AppShell, AuditDrawer, CommandItem, CommandPalette,
    I18nController, LoginScreen, NotFoundState, OfflineBanner, SessionAuthScreen, SessionUser,
    TelemetryHud, TelemetrySources, ToastController, Toaster,
};
// Glob import so `cargo admin` can register new resources without also
// patching the import list.
use crm_shared::*;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

mod dashboard;
mod reference;

use dashboard::CrmDashboard;
use reference::{customer_orders_detail, ReferenceCache};

const API_BASE: &str = "http://127.0.0.1:3000/api";

/// Result of asking the server which identity model it runs.
///
/// `/api/_admin/auth/status` is mounted only in session mode (auth service
/// present). A `404` therefore means `AuthMode::DevelopmentHeader`; a
/// transport failure keeps the offline demo usable with the demo personas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AuthBoot {
    /// Waiting for the discovery request.
    Loading,
    /// Development-header mode (or an unreachable backend): `x-admin-role` is
    /// trusted and the demo persona login screen is shown after sign-out.
    DevelopmentHeader,
    /// Session mode: the server requires a signed `HttpOnly` session cookie.
    Session,
}

fn identity_from_session(user: SessionUser) -> UserIdentity {
    UserIdentity::new(user.id, user.name, user.email, user.role)
}

/// Path currently shown in the address bar, without surrounding slashes.
fn current_route() -> String {
    web_sys::window()
        .and_then(|window| window.location().pathname().ok())
        .map(|path| path.trim_matches('/').to_string())
        .unwrap_or_default()
}

/// Maps a URL path to the workspace route key.
fn route_for_path(path: &str) -> String {
    match path.trim_matches('/') {
        "" | "dashboard" => "dashboard".to_string(),
        "customers" | "products" | "orders" | "categories" | "setup" | "settings" => {
            path.trim_matches('/').to_string()
        }
        _ => "dashboard".to_string(),
    }
}

/// Path for a workspace route key (`dashboard` lives at `/`).
fn path_for_route(route: &str) -> String {
    match route {
        "dashboard" => "/".to_string(),
        other => format!("/{other}"),
    }
}

/// Sidebar groups.
///
/// Membership is declared here (`containing`), not on `ResourceMeta`, so the
/// resource list stays a plain list of identities. Labels are i18n keys resolved
/// against the catalog with a verbatim fallback — `nav_group_overrides` supplies
/// the translations, and a host that does not bother sees the key only if it
/// registers none, so the keys below double as English fallbacks via the
/// overrides table.
fn nav_groups() -> Vec<NavGroup> {
    vec![
        NavGroup::new("sales", "nav.group.sales")
            .ordered(10)
            .containing(&["customers", "orders"]),
        NavGroup::new("catalog", "nav.group.catalog")
            .ordered(20)
            .containing(&["products", "categories"]),
        NavGroup::new("system", "nav.group.system")
            .ordered(30)
            .containing(&["setup", "settings"]),
    ]
}

/// Demo translations for the group keys used by [`nav_groups`]. A real host would
/// load these with its own locale files; the point here is that group labels go
/// through the same catalog as the rest of the shell.
fn nav_group_overrides() -> TranslationOverrides {
    let mut overrides = TranslationOverrides::new();
    let table = [
        (Locale::EnUs, ["Sales", "Catalog", "System"]),
        (Locale::DeDe, ["Vertrieb", "Katalog", "System"]),
        (Locale::FrFr, ["Ventes", "Catalogue", "Système"]),
        (Locale::EsEs, ["Ventas", "Catálogo", "Sistema"]),
        (Locale::JaJp, ["営業", "カタログ", "システム"]),
    ];
    for (locale, [sales, catalog, system]) in table {
        overrides.insert(
            locale,
            HashMap::from([
                ("nav.group.sales".to_string(), sales.to_string()),
                ("nav.group.catalog".to_string(), catalog.to_string()),
                ("nav.group.system".to_string(), system.to_string()),
            ]),
        );
    }
    overrides
}

/// Navigation visibility for the active role.
///
/// Derived from the registered resource list rather than a hand-written allow
/// list, so a resource scaffolded by `cargo admin` (which appends to the sidebar
/// vec) appears without touching this function. Only `ADMIN_ONLY` is denied.
///
/// This is a convenience filter only: the REST router still authorizes every
/// operation, and a role switch re-runs this signal so the sidebar and
/// breadcrumbs refresh together.
const ADMIN_ONLY: [&str; 2] = ["setup", "settings"];

fn nav_access_for(resource_names: &[&'static str], user: Option<&UserIdentity>) -> NavAccessMap {
    let Some(user) = user else {
        // Session still loading: fail closed instead of flashing every route.
        return NavAccessMap::new();
    };
    let mut access = NavAccessMap::new();
    for name in resource_names {
        let allowed = matches!(user.role, Role::Admin) || !ADMIN_ONLY.contains(name);
        access.set(
            *name,
            if allowed {
                NavAccess::Allowed
            } else {
                NavAccess::Denied
            },
        );
    }
    access
}

const HISTORY_INDEX_PREFIX: &str = "ra-nav-idx:";

fn encode_history_index(index: u32) -> String {
    format!("{HISTORY_INDEX_PREFIX}{index}")
}

#[cfg(any(target_arch = "wasm32", test))]
fn parse_history_index(raw: &str) -> Option<u32> {
    raw.strip_prefix(HISTORY_INDEX_PREFIX)?.parse::<u32>().ok()
}

#[cfg(any(target_arch = "wasm32", test))]
fn history_restore_delta(target_index: Option<u32>, current_index: Option<u32>) -> Option<i32> {
    let delta = i64::from(target_index?) - i64::from(current_index?);
    if delta == 0 {
        return None;
    }
    i32::try_from(delta).ok()
}

fn history_state_for_index(index: u32) -> wasm_bindgen::JsValue {
    wasm_bindgen::JsValue::from_str(&encode_history_index(index))
}

#[cfg(target_arch = "wasm32")]
fn current_history_index() -> Option<u32> {
    let state = web_sys::window()?.history().ok()?.state().ok()?;
    parse_history_index(&state.as_string()?)
}

fn push_history_route(route: &str, index: u32) {
    let path = path_for_route(route);
    if let Some(window) = web_sys::window() {
        if let Ok(history) = window.history() {
            let _ = history.push_state_with_url(&history_state_for_index(index), "", Some(&path));
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn replace_history_route(route: &str, index: u32) {
    let path = path_for_route(route);
    if let Some(window) = web_sys::window() {
        if let Ok(history) = window.history() {
            let _ =
                history.replace_state_with_url(&history_state_for_index(index), "", Some(&path));
        }
    }
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct DeferredHistoryTarget {
    route: String,
    index: Option<u32>,
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct HistoryRestoreState {
    restoring_to: Option<u32>,
    deferred_target: Option<DeferredHistoryTarget>,
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
enum PopStateAction {
    /// Self-triggered restoration landed; adopt `index` and do not re-dispatch.
    Settled(u32),
    /// Self-triggered restoration landed; now transition to the deferred target.
    ApplyDeferred {
        landed: u32,
        target: DeferredHistoryTarget,
    },
    /// User-initiated or unrelated traversal; run normal popstate handling.
    HandleUser,
}

#[cfg(any(target_arch = "wasm32", test))]
impl HistoryRestoreState {
    fn clear(&mut self) {
        self.restoring_to = None;
        self.deferred_target = None;
    }

    /// Returns `true` if the target was deferred behind an in-flight restore.
    fn defer_if_restoring(&mut self, route: &str, index: Option<u32>) -> bool {
        let Some(pending) = self.restoring_to else {
            return false;
        };
        if index == Some(pending) {
            self.deferred_target = None;
        } else {
            self.deferred_target = Some(DeferredHistoryTarget {
                route: route.to_string(),
                index,
            });
        }
        true
    }

    fn on_popstate(&mut self, landed_index: Option<u32>) -> PopStateAction {
        let Some(expected) = self.restoring_to else {
            return PopStateAction::HandleUser;
        };
        if landed_index == Some(expected) {
            self.restoring_to = None;
            if let Some(target) = self.deferred_target.take() {
                PopStateAction::ApplyDeferred {
                    landed: expected,
                    target,
                }
            } else {
                PopStateAction::Settled(expected)
            }
        } else {
            self.clear();
            PopStateAction::HandleUser
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn restore_history_entry(
    route: &str,
    target_index: u32,
    current_index: Option<u32>,
    restore_state: StoredValue<HistoryRestoreState>,
    history_index: StoredValue<u32>,
) {
    let deferred =
        restore_state.try_update_value(|state| state.defer_if_restoring(route, Some(target_index)));
    if deferred == Some(true) {
        return;
    }
    if let Some(delta) = history_restore_delta(Some(target_index), current_index) {
        if let Some(history) = web_sys::window().and_then(|window| window.history().ok()) {
            restore_state.update_value(|state| {
                state.restoring_to = Some(target_index);
                state.deferred_target = None;
            });
            if history.go_with_delta(delta).is_ok() {
                return;
            }
            restore_state.update_value(HistoryRestoreState::clear);
        }
    }
    if route_for_path(&current_route()) != route {
        let next = target_index.saturating_add(1);
        push_history_route(route, next);
        history_index.set_value(next);
    }
}

#[cfg(target_arch = "wasm32")]
fn apply_committed_pop(
    route: &str,
    to_index: Option<u32>,
    current_index: Option<u32>,
    restore_state: StoredValue<HistoryRestoreState>,
    history_index: StoredValue<u32>,
) {
    let deferred =
        restore_state.try_update_value(|state| state.defer_if_restoring(route, to_index));
    if deferred == Some(true) {
        return;
    }
    if let Some(target_idx) = to_index {
        history_index.set_value(target_idx);
        if current_index != Some(target_idx) {
            if let Some(delta) = history_restore_delta(Some(target_idx), current_index) {
                if let Some(history) = web_sys::window().and_then(|window| window.history().ok()) {
                    restore_state.update_value(|state| {
                        state.restoring_to = Some(target_idx);
                        state.deferred_target = None;
                    });
                    if history.go_with_delta(delta).is_ok() {
                        return;
                    }
                    restore_state.update_value(HistoryRestoreState::clear);
                }
            }
            replace_history_route(route, target_idx);
        }
    } else {
        let idx = current_index.unwrap_or(0);
        history_index.set_value(idx);
        if route_for_path(&current_route()) != route {
            replace_history_route(route, idx);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingNav {
    Push(String),
    #[cfg(target_arch = "wasm32")]
    Pop {
        from: String,
        from_index: u32,
        to: String,
        to_index: Option<u32>,
    },
    Logout,
}

#[component]
pub fn App() -> impl IntoView {
    let (simulate_error, set_simulate_error) = signal(false);

    // ---- Theme: apply persisted dark mode + --ra-* tokens ---------------
    apply_preferences(&load_preferences());

    // ---- State controllers ------------------------------------------------
    // Starts signed out: discovery fills in either the session user or the
    // demo administrator for development-header mode.
    let auth = AuthController::new(None);
    let audit = AuditController::new();
    let query_client = QueryClient::new();
    let toaster = ToastController::new();
    let shortcuts = ShortcutController::new();
    let live_feed = LiveFeed::new();
    let unsaved_guard = UnsavedChangesGuard::new();
    let (audit_open, set_audit_open) = signal(false);

    let boot = RwSignal::new(AuthBoot::Loading);
    let setup_required = RwSignal::new(false);
    let (include_credentials, set_include_credentials) = signal(false);

    // ---- Data providers: Axum REST with in-memory fallback ----------------
    let local = Arc::new(MemoryDataProvider::demo_light());
    let chaos_flag = local.error_flag();

    let remote = RestDataProvider::new(API_BASE)
        .with_chaos_signal(simulate_error)
        .with_role_signal(auth.role)
        .with_credentials_signal(include_credentials);

    let cache_for_state_change = query_client.clone();
    let resilient = Arc::new(
        ResilientDataProvider::new(remote, local).with_on_state_change(move |_| {
            cache_for_state_change.invalidate_all();
        }),
    );
    let live = resilient.live();
    let provider: SharedProvider = resilient.clone();

    Effect::new(move |_| {
        chaos_flag.store(simulate_error.get(), Ordering::SeqCst);
    });

    // ---- Auth mode discovery ----------------------------------------------
    // `GET /api/_admin/auth/status` exists only when the server runs session
    // auth. 404 → development-header mode. Any session-mode answer (setup or
    // signed in) turns on `credentials: include` for CRUD + control-plane calls.
    Effect::new(move |_| {
        let client = AdminClient::new(API_BASE);
        leptos::task::spawn_local(async move {
            match client.auth_status().await {
                Ok(status) => {
                    let _ = set_include_credentials.try_set(true);
                    let _ = setup_required.try_set(status.setup_required);
                    if status.authenticated {
                        if let Some(user) = status.user {
                            auth.login(identity_from_session(user));
                        }
                    }
                    let _ = boot.try_set(AuthBoot::Session);
                }
                Err(error) if error.status == 404 => {
                    // Auth routes are not mounted: development-header mode.
                    auth.login(UserIdentity::demo_admin());
                    let _ = boot.try_set(AuthBoot::DevelopmentHeader);
                }
                Err(_) => {
                    // Backend unreachable: keep the offline demo usable.
                    auth.login(UserIdentity::demo_admin());
                    let _ = boot.try_set(AuthBoot::DevelopmentHeader);
                }
            }
        });
    });

    // Session mode: open the SSE stream only once a user is signed in (browsers
    // do not retry `EventSource` after a 401) and close it on sign-out. Keyed
    // on the user id so switching the demo role does not churn the stream.
    let signed_in = Memo::new(move |_| auth.user.get().map(|user| user.id));
    Effect::new(move |_| match signed_in.get() {
        Some(_) => live_feed.connect(API_BASE.to_string()),
        None => live_feed.disconnect(),
    });

    install_global_shortcuts(shortcuts);
    install_beforeunload_guard(unsaved_guard);

    // Live deltas bump the affected resource's revision app-wide, so caches
    // derived from other pages (reference sub-tables under an expanded row)
    // revalidate too — a mounted resource page only ever sees deltas for its
    // own resource. Reconnecting or a `Lagged` frame invalidates everything:
    // the server does not replay deltas missed while the stream was down.
    let query_client_for_deltas = query_client.clone();
    let live_feed_for_deltas = live_feed;
    Effect::new(move |prev: Option<(u64, bool, u64)>| {
        let seq = live_feed_for_deltas.seq.get();
        let connected = live_feed_for_deltas.connected.get();
        let lagged = live_feed_for_deltas.lagged.get();
        let prior = prev.unwrap_or((seq, connected, lagged));
        if seq != prior.0 {
            if let Some(delta) = live_feed_for_deltas.latest.get_untracked() {
                query_client_for_deltas.bump_resource(&delta.resource);
            }
        }
        if lagged != prior.2 || (!prior.1 && connected) {
            query_client_for_deltas.invalidate_all();
        }
        (seq, connected, lagged)
    });

    // ---- Contexts ---------------------------------------------------------
    let i18n =
        provide_i18n(I18nController::from_preferences().with_overrides(nav_group_overrides()));
    provide_context(provider);
    provide_context(auth);
    provide_context(audit);
    provide_context(query_client.clone());
    provide_context(toaster);
    provide_context(shortcuts);
    provide_context(live_feed);
    provide_context(unsaved_guard);
    provide_context(resilient.clone());

    // Master-detail: the Customers grid's expanded row renders an Orders
    // child sub-table through `get_many_reference` (server-side filter, true
    // pre-pagination total). The cache lives at app scope so scroll-driven
    // grid rebuilds do not refetch.
    let customer_orders: ReferenceCache<Order> = RwSignal::new(HashMap::new());
    provide_context(customer_orders);
    provide_context(DetailRenderer::<Customer> {
        render: Callback::new(|(customer, _role)| customer_orders_detail(customer)),
        // Body only: child-table header + 8 rows + footer. The grid adds
        // its fixed 52px shell (record header + cell padding) on top.
        height_px: 340.0,
    });

    let hits = query_client.hits;
    let misses = query_client.misses;
    let rollbacks = query_client.rollbacks;
    let cache_for_retry = query_client.clone();

    // Telemetry HUD sources: measured SWR cache stats and the shared SSE feed.
    // Active driver / row counters have no real source in the demo and stay N/A.
    let telemetry_cache_client = query_client.clone();
    let telemetry_sources = TelemetrySources {
        cache_stats: Some(Signal::derive(move || {
            // Touch the reactive counters so the snapshot refreshes on cache
            // activity; entry_count is read from the client's current state.
            let _ = telemetry_cache_client.hits.get();
            let _ = telemetry_cache_client.misses.get();
            let _ = telemetry_cache_client.rollbacks.get();
            let _ = telemetry_cache_client.invalidation_revision.get();
            let _ = telemetry_cache_client.entries_revision.get();
            Some(telemetry_cache_client.cache_stats())
        })),
        sse_connected: Some(Signal::derive(move || live_feed.connected.get())),
        sse_seq: Some(Signal::derive(move || live_feed.seq.get())),
        sse_lagged: Some(Signal::derive(move || live_feed.lagged.get())),
        ..TelemetrySources::default()
    };

    // ---- Navigation state -------------------------------------------------
    // Path-based routes: `/`, `/customers`, `/products`, `/orders`,
    // `/categories`, `/setup`, `/settings`. Trunk serves index.html for
    // unknown paths (SPA fallback), so a reload on `/settings` lands here.
    let (active_resource, set_active_resource) = signal(route_for_path(&current_route()));
    let cmd_open = shortcuts.command_palette;

    #[cfg(target_arch = "wasm32")]
    let initial_history_index = {
        if let Some(existing) = current_history_index() {
            existing
        } else {
            if let Some(history) = web_sys::window().and_then(|window| window.history().ok()) {
                let _ = history.replace_state_with_url(&history_state_for_index(0), "", None);
            }
            0
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    let initial_history_index = 0u32;
    let history_index = StoredValue::new(initial_history_index);
    #[cfg(target_arch = "wasm32")]
    let restore_state = StoredValue::new(HistoryRestoreState::default());

    let pending_nav = StoredValue::new(Option::<PendingNav>::None);
    let commit_nav = Callback::new(move |_| {
        let Some(action) = pending_nav.try_update_value(Option::take).flatten() else {
            return;
        };
        match action {
            PendingNav::Push(resource) => {
                #[cfg(target_arch = "wasm32")]
                restore_state.update_value(HistoryRestoreState::clear);
                let next_index = history_index.get_value().saturating_add(1);
                history_index.set_value(next_index);
                set_active_resource.set(resource.clone());
                push_history_route(&resource, next_index);
            }
            #[cfg(target_arch = "wasm32")]
            PendingNav::Pop { to, to_index, .. } => {
                set_active_resource.set(to.clone());
                apply_committed_pop(
                    &to,
                    to_index,
                    current_history_index(),
                    restore_state,
                    history_index,
                );
            }
            PendingNav::Logout => {
                if let Some(user) = auth.current() {
                    audit.log(
                        &user,
                        AuditAction::Logout,
                        "session",
                        user.id.clone(),
                        "Signed out of the workspace",
                        AuditStatus::Committed,
                    );
                }
                if boot.get_untracked() == AuthBoot::Session {
                    // Clear the server-side session cookie too; the
                    // SSE effect closes the stream on sign-out.
                    let client = AdminClient::new(API_BASE);
                    leptos::task::spawn_local(async move {
                        let _ = client.logout().await;
                    });
                }
                auth.logout();
            }
        }
    });
    let cancel_nav = Callback::new(move |_| {
        let action = pending_nav.try_update_value(Option::take).flatten();
        #[cfg(target_arch = "wasm32")]
        if let Some(PendingNav::Pop {
            from, from_index, ..
        }) = action
        {
            let cur_idx = current_history_index();
            if cur_idx != Some(from_index) || route_for_path(&current_route()) != from {
                restore_history_entry(&from, from_index, cur_idx, restore_state, history_index);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = action;
    });
    let request_nav = Callback::new(move |action: PendingNav| {
        if unsaved_guard.prompt_open_signal().get_untracked() {
            return;
        }
        pending_nav.set_value(Some(action));
        unsaved_guard.confirm_or_run(commit_nav, Some(cancel_nav));
    });

    let navigate = Callback::new(move |resource: String| {
        if active_resource.get_untracked() == resource {
            return;
        }
        request_nav.run(PendingNav::Push(resource));
    });

    // Browser back/forward re-syncs the route signal (guarded when dirty) and
    // detaches on cleanup because `WindowListenerHandle` does not implement Drop.
    #[cfg(target_arch = "wasm32")]
    {
        let popstate_handle = window_event_listener_untyped("popstate", move |_| {
            let landed_index = current_history_index();
            let action = restore_state
                .try_update_value(|state| state.on_popstate(landed_index))
                .unwrap_or(PopStateAction::HandleUser);
            match action {
                PopStateAction::Settled(index) => {
                    history_index.set_value(index);
                    return;
                }
                PopStateAction::ApplyDeferred { landed, target } => {
                    history_index.set_value(landed);
                    apply_committed_pop(
                        &target.route,
                        target.index,
                        Some(landed),
                        restore_state,
                        history_index,
                    );
                    return;
                }
                PopStateAction::HandleUser => {}
            }
            let target = route_for_path(&current_route());
            let current = active_resource.get_untracked();
            let from_index = history_index.get_value();
            if unsaved_guard.prompt_open_signal().get_untracked() {
                restore_history_entry(
                    &current,
                    from_index,
                    landed_index,
                    restore_state,
                    history_index,
                );
                return;
            }
            if target == current {
                if let Some(idx) = landed_index {
                    history_index.set_value(idx);
                }
                return;
            }
            request_nav.run(PendingNav::Pop {
                from: current,
                from_index,
                to: target,
                to_index: landed_index,
            });
        });
        on_cleanup(move || popstate_handle.remove());
    }

    let resources = vec![
        ResourceMeta::new("dashboard", "Dashboard", "⊞"),
        Customer::meta(),
        Product::meta(),
        Order::meta(),
        Category::meta(),
        ResourceMeta::new("setup", "Setup", "⚙"),
        ResourceMeta::new("settings", "Settings", "⚙"),
        // <admin:sidebar>
    ];
    // Sidebar access decisions are derived from whatever the list above contains,
    // so `cargo admin`'s scaffolded entries stay visible.
    let resource_names = StoredValue::new(
        resources
            .iter()
            .map(|meta| meta.name)
            .collect::<Vec<&'static str>>(),
    );

    let switch_role = move |role: Role| {
        auth.switch_role(role);
        if let Some(user) = auth.current() {
            audit.log(
                &user,
                AuditAction::RoleSwitch,
                "workspace",
                user.id.clone(),
                format!("Switched active RBAC role to {role}"),
                AuditStatus::Committed,
            );
            toaster.info(
                format!("Active role: {role}"),
                format!("Requests now send x-admin-role: {role}"),
            );
        }
    };

    let command_items = vec![
        CommandItem::new(
            "nav:settings",
            "Open workspace settings (database & preferences)",
            "Navigation",
        ),
        CommandItem::new("nav:dashboard", "Go to Executive Dashboard", "Navigation")
            .shortcut("G D"),
        CommandItem::new(
            "nav:customers",
            "Go to Customers (100,000 rows)",
            "Navigation",
        )
        .shortcut("G C"),
        CommandItem::new("nav:products", "Go to Products (10,000 SKUs)", "Navigation")
            .shortcut("G P"),
        CommandItem::new("nav:orders", "Go to Orders (50,000 records)", "Navigation")
            .shortcut("G O"),
        CommandItem::new("nav:categories", "Go to Categories (tree)", "Navigation").shortcut("G K"),
        CommandItem::new("rbac:admin", "Switch role to Admin", "RBAC Security").shortcut("R 1"),
        CommandItem::new("rbac:editor", "Switch role to Editor", "RBAC Security").shortcut("R 2"),
        CommandItem::new(
            "rbac:viewer",
            "Switch role to Viewer (read-only)",
            "RBAC Security",
        )
        .shortcut("R 3"),
        CommandItem::new(
            "action:audit",
            "Open security & activity audit log",
            "Audit",
        )
        .shortcut("⌘ L"),
        CommandItem::new(
            "action:chaos",
            "Toggle simulated server error",
            "Chaos Engineering",
        )
        .shortcut("⌘ E"),
        CommandItem::new("action:theme", "Toggle dark / light theme", "Appearance").shortcut("⌘ T"),
        CommandItem::new(
            "nav:setup",
            "Open workspace setup (database, admin, seeding)",
            "Navigation",
        ),
        // <admin:commands>
    ];

    let handle_command = Callback::new(move |command: String| match command.as_str() {
        "nav:dashboard" => navigate.run("dashboard".into()),
        "nav:customers" => navigate.run("customers".into()),
        "nav:products" => navigate.run("products".into()),
        "nav:orders" => navigate.run("orders".into()),
        "nav:categories" => navigate.run("categories".into()),
        "nav:setup" => navigate.run("setup".into()),
        "nav:settings" => navigate.run("settings".into()),
        "rbac:admin" => switch_role(Role::Admin),
        "rbac:editor" => switch_role(Role::Editor),
        "rbac:viewer" => switch_role(Role::Viewer),
        "action:audit" => set_audit_open.set(true),
        "action:chaos" => set_simulate_error.update(|enabled| *enabled = !*enabled),
        "action:theme" => {
            toggle_dark_mode();
        }
        _ => {}
    });

    let on_jump = Callback::new(move |resource: String| navigate.run(resource));

    let (reconnecting, set_reconnecting) = signal(false);
    let (probe_generation, set_probe_generation) = signal(0u64);
    let resilient_for_retry = resilient.clone();

    let retry_backend = Callback::new(move |_| {
        if reconnecting.get_untracked() {
            return;
        }
        let token = probe_generation.get_untracked().wrapping_add(1);
        set_probe_generation.set(token);
        set_reconnecting.set(true);

        let resilient = resilient_for_retry.clone();
        let cache = cache_for_retry.clone();

        // Bound the probe so a stalled `/api/health` request cannot leave the
        // retry buttons disabled indefinitely.
        leptos::task::spawn_local(async move {
            TimeoutFuture::new(5_000).await;
            if probe_generation.get_untracked() == token && reconnecting.get_untracked() {
                set_probe_generation.set(token.wrapping_add(1));
                set_reconnecting.set(false);
                toaster.error(
                    "Reconnect timed out",
                    "The backend did not respond within 5 seconds.",
                );
            }
        });

        leptos::task::spawn_local(async move {
            let result = AdminClient::new(API_BASE).health().await;
            if probe_generation.get_untracked() != token {
                return;
            }
            set_probe_generation.set(token.wrapping_add(1));
            match result {
                Ok(_) => {
                    let was_live = resilient.live().get_untracked();
                    resilient.retry_remote();
                    if was_live {
                        cache.invalidate_all();
                    }
                    toaster.success(
                        "Reconnected to Axum",
                        "Live REST queries resumed and open views are refreshing.",
                    );
                }
                Err(error) => {
                    toaster.error("Backend still unreachable", error.to_string());
                }
            }
            set_reconnecting.set(false);
        });
    });

    view! {
        {move || {
            let mode = boot.get();
            if mode == AuthBoot::Loading {
                return view! {
                    <div class="flex min-h-screen items-center justify-center bg-surface text-xs text-subtle">
                        {move || i18n.t("state.checking_auth")}
                    </div>
                }
                .into_any();
            }

            if auth.user.get().is_none() {
                // Session mode: a real email/password form. The server sets the
                // HttpOnly cookie and the SSE feed reconnects once signed in
                // (the effect above keys on the signed-in user id).
                if mode == AuthBoot::Session {
                    return view! {
                        <SessionAuthScreen
                            client=AdminClient::new(API_BASE)
                            setup_required=Signal::derive(move || setup_required.get())
                            on_signed_in=Callback::new(move |user: SessionUser| {
                                let identity = identity_from_session(user);
                                audit.log(
                                    &identity,
                                    AuditAction::Login,
                                    "session",
                                    identity.id.clone(),
                                    format!("Signed in as {} ({})", identity.name, identity.role),
                                    AuditStatus::Committed,
                                );
                                setup_required.set(false);
                                auth.login(identity);
                            })
                        />
                    }
                    .into_any();
                }

                return view! {
                    <LoginScreen
                        on_login=Callback::new(move |identity: UserIdentity| {
                            audit.log(
                                &identity,
                                AuditAction::Login,
                                "session",
                                identity.id.clone(),
                                format!("Signed in as {} ({})", identity.name, identity.role),
                                AuditStatus::Committed,
                            );
                            auth.login(identity);
                        })
                    />
                }
                .into_any();
            }

            view! {
                <AppShell
                    title="RustAdmin"
                    resources=resources.clone()
                    active_resource=Signal::derive(move || active_resource.get())
                    on_select_resource=Callback::new(move |resource| navigate.run(resource))
                    on_open_command=Callback::new(move |_| cmd_open.set(true))
                    user=Signal::derive(move || {
                        auth.user
                            .get()
                            .unwrap_or_else(UserIdentity::demo_admin)
                    })
                    on_switch_role=Callback::new(switch_role)
                    audit_count=Signal::derive(move || audit.events.with(Vec::len))
                    on_open_audit=Callback::new(move |_| set_audit_open.set(true))
                    on_logout=Callback::new(move |_| {
                        request_nav.run(PendingNav::Logout);
                    })
                    allow_role_switch=Signal::derive(move || boot.get() != AuthBoot::Session)
                    groups=nav_groups()
                    route=Signal::derive(move || RouteState::list(active_resource.get()))
                    nav_access=Signal::derive(move || {
                        nav_access_for(&resource_names.get_value(), auth.user.get().as_ref())
                    })
                    version="v0.14"
                >
                    <div class="flex flex-wrap items-center justify-between gap-4 border-b border-zinc-800 bg-zinc-900 px-8 py-2 font-mono text-xs text-zinc-200">
                        <div class="flex flex-wrap items-center gap-6">
                            <span class="flex items-center gap-1.5">
                                <span class=move || {
                                    if live.get() {
                                        "h-2 w-2 animate-pulse rounded-full bg-emerald-400"
                                    } else {
                                        "h-2 w-2 rounded-full bg-amber-400"
                                    }
                                }></span>
                                <span class="text-zinc-400">"BACKEND:"</span>
                                <strong class="text-white">
                                    {move || {
                                        if live.get() {
                                            "Axum REST · :3000"
                                        } else {
                                            "In-memory fallback"
                                        }
                                    }}
                                </strong>
                            </span>
                            <span>
                                "SWR HITS: "
                                <strong class="text-emerald-400">
                                    {move || i18n.format_count(hits.get())}
                                </strong>
                            </span>
                            <span>
                                "FETCHES: "
                                <strong class="text-sky-400">
                                    {move || i18n.format_count(misses.get())}
                                </strong>
                            </span>
                            <span>
                                "ROLLBACKS: "
                                <strong class="text-rose-400">
                                    {move || i18n.format_count(rollbacks.get())}
                                </strong>
                            </span>
                            <span>
                                "REALTIME: "
                                <strong class="text-violet-400">
                                    {move || {
                                        if live_feed.connected.get() { "SSE live" } else { "offline" }
                                    }}
                                </strong>
                            </span>
                        </div>

                        <div class="flex items-center gap-4">
                            <button
                                type="button"
                                class="cursor-pointer rounded border border-zinc-700 px-2 py-0.5 text-[11px] text-zinc-300 hover:bg-zinc-800 disabled:cursor-not-allowed disabled:opacity-50"
                                disabled=move || reconnecting.get()
                                on:click=move |_| retry_backend.run(())
                            >
                                {move || {
                                    if reconnecting.get() {
                                        i18n.t("action.reconnecting")
                                    } else {
                                        i18n.t("action.reconnect")
                                    }
                                }}
                            </button>
                            <label class="flex cursor-pointer select-none items-center gap-2">
                                <input
                                    type="checkbox"
                                    class="cursor-pointer rounded border-zinc-700"
                                    prop:checked=move || simulate_error.get()
                                    on:change=move |event| {
                                        set_simulate_error.set(event_target_checked(&event));
                                    }
                                />
                                <span class=move || {
                                    if simulate_error.get() {
                                        "font-bold text-rose-400"
                                    } else {
                                        "text-zinc-400"
                                    }
                                }>
                                    "Simulate HTTP 500"
                                </span>
                            </label>
                        </div>
                    </div>

                    <OfflineBanner
                        offline=Signal::derive(move || !live.get())
                        message="Axum REST backend unreachable — serving the in-memory fallback."
                        on_retry=retry_backend
                        retrying=Signal::derive(move || reconnecting.get())
                    />

                    {move || match active_resource.get().as_str() {
                        "dashboard" => view! {
                            <CrmDashboard on_jump_resource=on_jump />
                        }
                        .into_any(),
                        "customers" => view! { <CustomerPage /> }.into_any(),
                        "products" => view! { <ProductPage /> }.into_any(),
                        "orders" => view! { <OrderPage /> }.into_any(),
                        "categories" => view! { <CategoryPage /> }.into_any(),
                        "setup" => view! {
                            <div class="p-6">
                                {setup_wizard(
                                    AdminClient::new(API_BASE),
                                    Callback::new(move |_| navigate.run("dashboard".into())),
                                )}
                            </div>
                        }
                        .into_any(),
                        "settings" => view! {
                            <div class="p-6">
                                {settings_panel(AdminClient::new(API_BASE))}
                            </div>
                        }
                        .into_any(),
                        // <admin:routes>
                        _ => view! {
                            <NotFoundState
                                path_or_id=Signal::derive(move || active_resource.get())
                                on_go_home=Callback::new(move |_| navigate.run("dashboard".into()))
                                on_open_commands=Callback::new(move |_| cmd_open.set(true))
                            />
                        }
                        .into_any(),
                    }}
                </AppShell>

                <CommandPalette
                    is_open=Signal::derive(move || cmd_open.get())
                    set_open=cmd_open.write_only()
                    items=command_items.clone()
                    on_select=handle_command
                />

                <AuditDrawer
                    is_open=Signal::derive(move || audit_open.get())
                    on_close=Callback::new(move |_| set_audit_open.set(false))
                    events=Signal::derive(move || audit.events.get())
                    on_clear=Callback::new(move |_| audit.clear())
                />

                <UnsavedChangesDialog
                    guard=unsaved_guard
                    confirm_label=move || i18n.t("action.leave_without_saving")
                />

                <TelemetryHud sources=telemetry_sources />

                <Toaster />
            }
            .into_any()
        }}
    }
}

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}

#[cfg(test)]
mod tests {
    use super::{
        encode_history_index, history_restore_delta, nav_access_for, nav_group_overrides,
        nav_groups, parse_history_index, DeferredHistoryTarget, HistoryRestoreState,
        PopStateAction,
    };
    use admin_core::{Locale, NavAccess, Role, UserIdentity};

    #[test]
    fn history_index_round_trips_and_computes_restore_deltas() {
        assert_eq!(encode_history_index(0), "ra-nav-idx:0");
        assert_eq!(parse_history_index(&encode_history_index(42)), Some(42));
        assert_eq!(parse_history_index("42"), None);
        assert_eq!(parse_history_index("ra-nav-idx:-1"), None);
        assert_eq!(parse_history_index("ra-nav-idx:abc"), None);

        // Back from 2 to 1 restores with +1; forward from 1 to 3 restores with -2.
        assert_eq!(history_restore_delta(Some(2), Some(1)), Some(1));
        assert_eq!(history_restore_delta(Some(1), Some(3)), Some(-2));
        assert_eq!(history_restore_delta(Some(2), Some(2)), None);
        assert_eq!(history_restore_delta(Some(2), None), None);
        assert_eq!(history_restore_delta(None, Some(1)), None);
    }

    #[test]
    fn history_restore_state_defers_confirmed_leave_until_restore_lands() {
        let mut state = HistoryRestoreState::default();
        // Idle: does not defer, popstate is user-initiated.
        assert!(!state.defer_if_restoring("products", Some(2)));
        assert_eq!(state.on_popstate(Some(2)), PopStateAction::HandleUser);

        // Overlapping Back queued a restore to Orders (3); Leave to Products (2)
        // arrives before the restore's popstate fires.
        state.restoring_to = Some(3);
        assert!(state.defer_if_restoring("products", Some(2)));
        assert_eq!(state.restoring_to, Some(3));

        // When Orders (3) lands, it is suppressed and triggers the deferred
        // transition to Products (2) with delta -1 (2 - 3).
        assert_eq!(
            state.on_popstate(Some(3)),
            PopStateAction::ApplyDeferred {
                landed: 3,
                target: DeferredHistoryTarget {
                    route: "products".to_string(),
                    index: Some(2),
                },
            }
        );
        assert_eq!(history_restore_delta(Some(2), Some(3)), Some(-1));

        // Second traversal settles at Products (2).
        state.restoring_to = Some(2);
        assert_eq!(state.on_popstate(Some(2)), PopStateAction::Settled(2));
        assert_eq!(state, HistoryRestoreState::default());

        // Deferring to the already-pending target clears any older deferred target.
        state.restoring_to = Some(3);
        assert!(state.defer_if_restoring("products", Some(2)));
        assert!(state.defer_if_restoring("orders", Some(3)));
        assert_eq!(state.deferred_target, None);

        // An unexpected popstate resets pending state so explicit user navigation proceeds.
        assert!(state.defer_if_restoring("products", Some(2)));
        assert_eq!(state.on_popstate(Some(0)), PopStateAction::HandleUser);
        assert_eq!(state, HistoryRestoreState::default());
    }

    fn user(role: Role) -> UserIdentity {
        let mut user = UserIdentity::demo_admin();
        user.role = role;
        user
    }

    #[test]
    fn nav_access_hides_admin_only_routes_and_fails_closed_while_loading() {
        let names = ["dashboard", "customers", "setup", "settings"];
        let admin = nav_access_for(&names, Some(&user(Role::Admin)));
        assert!(admin.get("settings").is_allowed());
        assert!(admin.get("setup").is_allowed());
        assert!(admin.get("customers").is_allowed());

        let viewer = nav_access_for(&names, Some(&user(Role::Viewer)));
        assert!(viewer.get("customers").is_allowed());
        assert_eq!(viewer.get("settings"), NavAccess::Denied);
        assert_eq!(viewer.get("setup"), NavAccess::Denied);

        // No session yet: nothing resolves, so the sidebar shows no routes
        // instead of flashing admin entries.
        let loading = nav_access_for(&names, None);
        assert!(loading.is_empty());
        assert_eq!(loading.get("customers"), NavAccess::Unresolved);
    }

    #[test]
    fn demo_groups_place_each_resource_once() {
        let groups = nav_groups();
        let keys: Vec<&str> = groups.iter().map(|group| group.key).collect();
        assert_eq!(keys, ["sales", "catalog", "system"]);
        assert!(groups.iter().all(|group| group.parent.is_none()));
        let mut seen = std::collections::BTreeSet::new();
        for group in &groups {
            for name in group.resources {
                assert!(seen.insert(*name), "{name} is listed by two groups");
            }
        }
    }

    #[test]
    fn a_scaffolded_resource_is_visible_without_touching_the_access_map() {
        // `cargo admin` appends to the sidebar vec; the access map is derived from
        // it, so a brand-new resource must not resolve to Unresolved (hidden).
        let names = ["dashboard", "invoices"];
        let viewer = nav_access_for(&names, Some(&user(Role::Viewer)));
        assert!(viewer.get("invoices").is_allowed());
    }

    #[test]
    fn every_group_key_is_translated_in_each_locale() {
        let overrides = nav_group_overrides();
        for locale in Locale::ALL {
            for key in ["nav.group.sales", "nav.group.catalog", "nav.group.system"] {
                let value = admin_core::i18n::resolve_translation(locale, key, Some(&overrides));
                assert_ne!(value, key, "{locale:?} is missing {key}");
            }
        }
    }
}
