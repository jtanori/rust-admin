use std::collections::BTreeSet;

use admin_core::{NavAccessMap, NavGroup, ResourceMeta, Role, RouteState, UserIdentity};
use leptos::prelude::*;

use crate::badge::{Badge, BadgeVariant};
use crate::breadcrumbs::{BreadcrumbLink, Breadcrumbs};
use crate::i18n::{try_use_i18n, use_i18n, I18nController, LocalesMenuButton};
use crate::navigation::{
    build_tree, load_collapsed, resolve_breadcrumbs, save_collapsed, sidebar_rows,
    translated_label, SidebarRow, NAV_COLLAPSE_STORAGE_KEY,
};
use crate::theme::toggle_dark_mode;
use crate::toast::ToastController;

fn localized_builtin_nav(i18n: &I18nController, name: &str, fallback: &str) -> String {
    match (name, fallback) {
        ("dashboard", "Dashboard" | "dashboard") => i18n.t("nav.dashboard"),
        ("setup", "Setup" | "setup") => i18n.t("nav.setup"),
        ("settings", "Settings" | "settings") => i18n.t("nav.settings"),
        _ => fallback.to_string(),
    }
}

#[component]
pub fn AppShell(
    #[prop(into)] title: String,
    #[prop(into)] resources: Vec<ResourceMeta>,
    #[prop(into)] active_resource: Signal<String>,
    on_select_resource: Callback<String>,
    on_open_command: Callback<()>,
    #[prop(into)] user: Signal<UserIdentity>,
    on_switch_role: Callback<Role>,
    #[prop(into)] audit_count: Signal<usize>,
    on_open_audit: Callback<()>,
    on_logout: Callback<()>,
    #[prop(into, optional)] version: Option<String>,
    /// Whether the client-side RBAC role switcher is shown. Defaults to `true`
    /// (development-header mode). Session-mode hosts pass `false`: the role
    /// comes from the signed session cookie and the server ignores
    /// `x-admin-role`, so a local switch would only be theatre.
    #[prop(into, optional)]
    allow_role_switch: Option<Signal<bool>>,
    /// Whether the header renders [`LocalesMenuButton`] when an
    /// [`I18nController`] is provided in context. Defaults to `true`.
    #[prop(optional, default = true)]
    show_locale_switcher: bool,
    /// Sidebar groups declared by the host, each listing its members with
    /// [`NavGroup::containing`]. Resources listed by no group stay at the top
    /// level, so omitting `groups` keeps today's flat sidebar byte-for-byte.
    #[prop(into, optional)]
    groups: Option<Vec<NavGroup>>,
    /// Route state that drives breadcrumbs and active-group expansion. When
    /// absent, the header keeps the `Workspace / <resource>` line.
    #[prop(into, optional)]
    route: Option<Signal<RouteState>>,
    /// Navigation access decisions produced by the host's policy layer. `None`
    /// shows everything (today's behaviour); with a map, only
    /// [`admin_core::NavAccess::Allowed`] resources render, so unresolved or
    /// denied routes never flash into view.
    ///
    /// This is a display convenience only: the backend stays authoritative for
    /// every request, including a direct URL load that the sidebar hides.
    #[prop(into, optional)]
    nav_access: Option<Signal<NavAccessMap>>,
    /// Builds a real `href` for breadcrumb links. Without it, ancestor crumbs are
    /// buttons that call `on_select_resource`.
    #[prop(into, optional)]
    href_for_resource: Option<Callback<String, String>>,
    /// Whether manual group collapse state is kept in `localStorage` (best
    /// effort, per browser). Defaults to `true`. Deep links expand their ancestor
    /// groups regardless of what is stored.
    #[prop(optional, default = true)]
    persist_nav_state: bool,
    /// DOM id for the sidebar landmark, targeted by the mobile drawer's
    /// `aria-controls`. Override it if two shells can render on one page.
    #[prop(into, optional)]
    sidebar_id: Option<String>,
    children: Children,
) -> impl IntoView {
    let provided_i18n = try_use_i18n();
    let has_i18n = provided_i18n.is_some();
    let i18n = provided_i18n.unwrap_or_else(use_i18n);
    let toaster = use_context::<ToastController>();
    let version = version.unwrap_or_else(|| "v0.12".to_string());
    let allow_role_switch = allow_role_switch.unwrap_or_else(|| Signal::derive(|| true));
    let resource_labels = StoredValue::new(
        resources
            .iter()
            .map(|resource| (resource.name.to_string(), resource.label))
            .collect::<Vec<(String, &'static str)>>(),
    );

    let sidebar_id = sidebar_id.unwrap_or_else(|| "ra-app-sidebar".to_string());
    let groups = groups.unwrap_or_default();
    let stored_resources = StoredValue::new(resources);
    let stored_groups = StoredValue::new(groups);

    // Tree, access filtering and ordering are pure functions so they can be
    // unit-tested without a DOM; the view only renders their output.
    let tree = Memo::new(move |_| {
        let access = nav_access.map(|signal| signal.get());
        build_tree(
            &stored_resources.get_value(),
            &stored_groups.get_value(),
            access.as_ref(),
        )
    });

    let collapsed = RwSignal::new(BTreeSet::<String>::new());
    if persist_nav_state {
        // Restore after mount so server-rendered markup never disagrees with the
        // first client render.
        Effect::new(move |_| {
            let stored = load_collapsed(NAV_COLLAPSE_STORAGE_KEY);
            if !stored.is_empty() {
                collapsed.set(stored);
            }
        });
    }
    let persistence_warned = RwSignal::new(false);
    let toggle_group = Callback::new(move |key: String| {
        collapsed.update(|set| {
            if !set.remove(&key) {
                set.insert(key);
            }
        });
        if persist_nav_state
            && !save_collapsed(NAV_COLLAPSE_STORAGE_KEY, &collapsed.get_untracked())
            && !persistence_warned.get_untracked()
        {
            persistence_warned.set(true);
            if let Some(toaster) = toaster {
                toaster.warning(
                    i18n.t_untracked("nav.resources"),
                    "Group state updated for this session, but browser storage is unavailable — it may not survive a reload.",
                );
            }
        }
    });
    let rows =
        Memo::new(move |_| sidebar_rows(&tree.get(), &collapsed.get(), &active_resource.get()));

    let mobile_open = RwSignal::new(false);
    let select_resource = Callback::new(move |name: String| {
        mobile_open.set(false);
        on_select_resource.run(name);
    });

    // The mobile drawer closes on Escape as well as on backdrop/selection.
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;

        let handle = window_event_listener_untyped("keydown", move |raw: web_sys::Event| {
            let Ok(event) = raw.dyn_into::<web_sys::KeyboardEvent>() else {
                return;
            };
            if event.key() == "Escape" {
                mobile_open.set(false);
            }
        });
        on_cleanup(move || handle.remove());
    }

    let crumb_link = href_for_resource.map_or(
        BreadcrumbLink::Navigate(select_resource),
        BreadcrumbLink::Href,
    );
    let crumbs = route.map(|route| {
        Signal::derive(move || {
            let route = route.get();
            resolve_breadcrumbs(
                &route,
                &stored_resources.get_value(),
                &stored_groups.get_value(),
                &|meta| localized_builtin_nav(&i18n, meta.name, meta.label),
                &|key| i18n.t(key),
            )
        })
    });

    view! {
        <div class="flex min-h-screen bg-surface/60 font-sans text-ink antialiased">
            {move || {
                mobile_open
                    .get()
                    .then(|| {
                        view! {
                            <button
                                type="button"
                                tabindex="-1"
                                aria-hidden="true"
                                class="fixed inset-0 z-30 cursor-default bg-ink/40 md:hidden"
                                on:click=move |_| mobile_open.set(false)
                            ></button>
                        }
                    })
            }}
            <aside
                id=sidebar_id.clone()
                class=move || {
                    format!(
                        "fixed inset-y-0 left-0 z-40 flex w-64 shrink-0 select-none flex-col justify-between border-r border-line bg-panel transition-[transform,visibility] duration-200 md:static md:z-auto md:translate-x-0 md:visible {}",
                        if mobile_open.get() {
                            "visible translate-x-0 shadow-2xl md:shadow-none"
                        } else {
                            // `invisible` keeps the closed off-canvas drawer out
                            // of the tab order and the accessibility tree.
                            "invisible -translate-x-full"
                        },
                    )
                }
            >
                <div class="space-y-6 p-4">
                    <div class="flex items-center justify-between px-2">
                        <div class="flex items-center gap-2.5">
                            <div class="flex h-6 w-6 items-center justify-center rounded-md bg-ink text-xs font-bold text-surface shadow-xs">
                                "◈"
                            </div>
                            <span class="text-sm font-bold tracking-tight">{title}</span>
                        </div>
                        <span class="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-subtle">
                            {version}
                        </span>
                    </div>

                    <button
                        type="button"
                        class="flex w-full cursor-pointer items-center justify-between rounded-md border border-line bg-panel px-3 py-1.5 text-xs text-subtle transition-colors hover:bg-muted"
                        on:click=move |_| on_open_command.run(())
                    >
                        <span class="flex items-center gap-2">
                            <span>"⌕"</span>
                            <span>{move || i18n.t("shell.quick_actions")}</span>
                        </span>
                        <kbd class="rounded border border-line bg-panel px-1.5 py-0.5 font-mono text-[10px]">
                            "⌘K"
                        </kbd>
                    </button>

                    <nav class="space-y-1" aria-label=move || i18n.t("nav.resources")>
                        <div class="px-2 pb-1 text-[10px] font-semibold uppercase tracking-wider text-subtle">
                            {move || i18n.t("nav.resources")}
                        </div>
                        {move || {
                            rows
                                .get()
                                .into_iter()
                                .map(|row| {
                                    let indent = |depth: usize| {
                                        format!(
                                            "padding-left: calc(0.625rem + {}rem)",
                                            depth as f32 * 0.75,
                                        )
                                    };
                                    match row {
                                        SidebarRow::Group { group, depth, expanded } => {
                                            let style = indent(depth);
                                            // `label` may be an i18n key; the same
                                            // rule the breadcrumbs use decides
                                            // whether it translates or shows as a
                                            // literal.
                                            let label = translated_label(
                                                &|key| i18n.t(key),
                                                group.label,
                                            );
                                            if group.collapsible {
                                                let key = group.key.to_string();
                                                view! {
                                                    <button
                                                        type="button"
                                                        class="flex w-full cursor-pointer items-center gap-1.5 rounded-md py-1.5 pr-2 text-left transition-colors hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                                                        style=style
                                                        aria-expanded=if expanded { "true" } else { "false" }
                                                        on:click=move |_| toggle_group.run(key.clone())
                                                    >
                                                        <span
                                                            class="w-3 shrink-0 text-[10px] text-subtle"
                                                            aria-hidden="true"
                                                        >
                                                            {if expanded { "▾" } else { "▸" }}
                                                        </span>
                                                        <span class="flex-1 truncate text-[10px] font-semibold uppercase tracking-wider text-subtle">
                                                            {label}
                                                        </span>
                                                    </button>
                                                }
                                                    .into_any()
                                            } else {
                                                view! {
                                                    <div
                                                        class="flex w-full items-center gap-1.5 py-1.5 pr-2"
                                                        style=style
                                                    >
                                                        <span class="w-3 shrink-0" aria-hidden="true"></span>
                                                        <span class="flex-1 truncate text-[10px] font-semibold uppercase tracking-wider text-subtle">
                                                            {label}
                                                        </span>
                                                    </div>
                                                }
                                                    .into_any()
                                            }
                                        }
                                        SidebarRow::Resource { meta, depth, active } => {
                                            let name = meta.name.to_string();
                                            let name_for_label = name.clone();
                                            let name_for_click = name.clone();
                                            let fallback_label = meta.label;
                                            view! {
                                                <button
                                                    type="button"
                                                    class=format!(
                                                        "flex w-full cursor-pointer items-center gap-2.5 rounded-md py-2 pr-2.5 text-sm font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus {}",
                                                        if active {
                                                            "bg-ink text-surface shadow-2xs"
                                                        } else {
                                                            "text-subtle hover:bg-muted hover:text-ink"
                                                        },
                                                    )
                                                    style=indent(depth)
                                                    aria-current=active.then_some("page")
                                                    on:click=move |_| select_resource.run(name_for_click.clone())
                                                >
                                                    <span class="text-base leading-none">{meta.icon}</span>
                                                    <span class="truncate">
                                                        {move || {
                                                            localized_builtin_nav(&i18n, &name_for_label, fallback_label)
                                                        }}
                                                    </span>
                                                </button>
                                            }
                                                .into_any()
                                        }
                                    }
                                })
                                .collect_view()
                        }}
                    </nav>
                </div>

                <div class="space-y-3 border-t border-line p-4">
                    <div class="flex items-center justify-between gap-2">
                        <div class="min-w-0">
                            <div class="truncate text-xs font-semibold">{move || user.get().name}</div>
                            <div class="truncate font-mono text-[11px] text-subtle">
                                {move || user.get().email}
                            </div>
                        </div>
                        {move || {
                            let role = user.get().role;
                            let variant = match role {
                                Role::Admin => BadgeVariant::Success,
                                Role::Editor => BadgeVariant::Warning,
                                Role::Viewer => BadgeVariant::Neutral,
                            };
                            view! { <Badge variant=variant>{role.as_str()}</Badge> }
                        }}
                    </div>

                    <div class="flex items-center justify-between border-t border-line/50 pt-2 text-xs text-subtle">
                        <button
                            type="button"
                            class="cursor-pointer hover:text-ink"
                            on:click=move |_| {
                                toggle_dark_mode();
                            }
                        >
                            {move || format!("◐ {}", i18n.t("shell.theme"))}
                        </button>
                        <button
                            type="button"
                            class="cursor-pointer text-danger-text hover:underline"
                            on:click=move |_| on_logout.run(())
                        >
                            {move || i18n.t("action.sign_out")}
                        </button>
                    </div>
                </div>
            </aside>

            <div class="flex min-w-0 flex-1 flex-col">
                <header class="flex h-14 items-center justify-between gap-3 border-b border-line bg-panel/80 px-4 backdrop-blur-sm md:px-8">
                    <div class="flex min-w-0 items-center gap-2 text-sm">
                        <button
                            type="button"
                            class="-ml-1 shrink-0 cursor-pointer rounded-md p-1.5 text-subtle transition-colors hover:bg-muted hover:text-ink focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus md:hidden"
                            aria-controls=sidebar_id.clone()
                            aria-expanded=move || mobile_open.get().to_string()
                            aria-label=move || i18n.t("nav.menu")
                            on:click=move |_| mobile_open.update(|open| *open = !*open)
                        >
                            <span aria-hidden="true">"☰"</span>
                        </button>
                        {move || match crumbs {
                            Some(crumbs) => {
                                view! {
                                    <Breadcrumbs crumbs=crumbs link=crumb_link />
                                }
                                    .into_any()
                            }
                            None => {
                                view! {
                                    <span class="text-subtle">{move || i18n.t("nav.workspace")}</span>
                                    <span class="text-subtle/60">"/"</span>
                                    <span class="font-semibold capitalize text-ink">
                                        {move || {
                                            let active = active_resource.get();
                                            let fallback = resource_labels
                                                .with_value(|labels| {
                                                    labels
                                                        .iter()
                                                        .find(|(name, _)| name == &active)
                                                        .map(|(_, label)| *label)
                                                        .unwrap_or(active.as_str())
                                                });
                                            localized_builtin_nav(&i18n, &active, fallback)
                                        }}
                                    </span>
                                }
                                    .into_any()
                            }
                        }}
                    </div>

                    <div class="flex items-center gap-3">
                        {move || allow_role_switch.get().then(|| view! {
                            <div class="hidden items-center rounded-lg border border-line bg-muted p-0.5 text-xs md:flex">
                                <span class="px-2 font-mono text-[10px] uppercase text-subtle">
                                    {move || i18n.t("shell.role")}
                                </span>
                                {Role::ALL
                                    .into_iter()
                                    .map(|role| {
                                        let is_current = move || user.get().role == role;
                                        view! {
                                            <button
                                                type="button"
                                                class=move || format!(
                                                    "cursor-pointer rounded-md px-2.5 py-1 font-medium transition-colors {}",
                                                    if is_current() {
                                                        "bg-panel text-ink shadow-2xs"
                                                    } else {
                                                        "text-subtle hover:text-ink"
                                                    },
                                                )
                                                on:click=move |_| on_switch_role.run(role)
                                            >
                                                {role.as_str()}
                                            </button>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        })}

                        {(show_locale_switcher && has_i18n).then(|| {
                            let on_storage_error = Callback::new(move |_| {
                                if let Some(toaster) = toaster {
                                    toaster.warning(
                                        i18n.t_untracked("shell.language"),
                                        "Language updated for this session, but browser storage is unavailable — it may not survive a reload. Select it again once storage is available.",
                                    );
                                }
                            });
                            view! {
                                <LocalesMenuButton on_storage_error=on_storage_error />
                            }
                        })}

                        <button
                            type="button"
                            class="inline-flex cursor-pointer items-center gap-1.5 rounded-md border border-line bg-panel px-2.5 py-1.5 text-xs font-medium transition-colors hover:bg-muted sm:gap-2 sm:px-3"
                            on:click=move |_| on_open_audit.run(())
                        >
                            <span class="whitespace-nowrap">
                                <span aria-hidden="true">"◴ "</span>
                                // The label is dropped on narrow screens (the count
                                // and the icon keep the control identifiable) so the
                                // header stays on one line beside the drawer trigger.
                                <span class="hidden sm:inline">
                                    {move || i18n.t("shell.audit_log")}
                                </span>
                                <span class="sr-only sm:hidden">
                                    {move || i18n.t("shell.audit_log")}
                                </span>
                            </span>
                            <span class="rounded-full bg-ink px-1.5 py-0.5 font-mono text-[10px] text-surface">
                                {move || i18n.format_count(audit_count.get() as u64)}
                            </span>
                        </button>
                    </div>
                </header>

                <main class="flex-1 overflow-y-auto">{children()}</main>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use admin_core::Locale;

    use super::*;

    #[test]
    fn localized_builtin_nav_only_translates_canonical_defaults() {
        let owner = Owner::new();
        owner.with(|| {
            let i18n = I18nController::with_locale(Locale::DeDe).without_persistence();
            assert_eq!(
                localized_builtin_nav(&i18n, "dashboard", "Dashboard"),
                i18n.t_untracked("nav.dashboard")
            );
            assert_eq!(
                localized_builtin_nav(&i18n, "setup", "setup"),
                i18n.t_untracked("nav.setup")
            );
            assert_eq!(
                localized_builtin_nav(&i18n, "settings", "Settings"),
                i18n.t_untracked("nav.settings")
            );
            // Caller-supplied labels must be preserved verbatim.
            assert_eq!(
                localized_builtin_nav(&i18n, "dashboard", "Overview"),
                "Overview"
            );
            assert_eq!(
                localized_builtin_nav(&i18n, "contacts", "Contacts"),
                "Contacts"
            );
        });
    }
}
