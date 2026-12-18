use admin_core::{ResourceMeta, Role, UserIdentity};
use leptos::prelude::*;

use crate::badge::{Badge, BadgeVariant};
use crate::i18n::{try_use_i18n, use_i18n, I18nController, LocalesMenuButton};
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
    children: Children,
) -> impl IntoView {
    let provided_i18n = try_use_i18n();
    let has_i18n = provided_i18n.is_some();
    let i18n = provided_i18n.unwrap_or_else(use_i18n);
    let toaster = use_context::<ToastController>();
    let version = version.unwrap_or_else(|| "v0.12".to_string());
    let allow_role_switch = allow_role_switch.unwrap_or_else(|| Signal::derive(|| true));
    let resource_labels: Vec<(String, &'static str)> = resources
        .iter()
        .map(|resource| (resource.name.to_string(), resource.label))
        .collect();

    view! {
        <div class="flex min-h-screen bg-surface/60 font-sans text-ink antialiased">
            <aside class="flex w-64 shrink-0 select-none flex-col justify-between border-r border-line bg-panel">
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

                    <nav class="space-y-1">
                        <div class="px-2 pb-1 text-[10px] font-semibold uppercase tracking-wider text-subtle">
                            {move || i18n.t("nav.resources")}
                        </div>
                        {resources
                            .into_iter()
                            .map(|resource| {
                                let name = resource.name.to_string();
                                let name_for_label = name.clone();
                                let name_for_click = name.clone();
                                let fallback_label = resource.label;
                                let is_active = move || active_resource.get() == name;
                                view! {
                                    <button
                                        type="button"
                                        class=move || format!(
                                            "flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 py-2 text-sm font-medium transition-colors {}",
                                            if is_active() {
                                                "bg-ink text-surface shadow-2xs"
                                            } else {
                                                "text-subtle hover:bg-muted hover:text-ink"
                                            },
                                        )
                                        on:click=move |_| on_select_resource.run(name_for_click.clone())
                                    >
                                        <span class="text-base leading-none">{resource.icon}</span>
                                        <span>{move || localized_builtin_nav(&i18n, &name_for_label, fallback_label)}</span>
                                    </button>
                                }
                            })
                            .collect_view()}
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
                <header class="flex h-14 items-center justify-between border-b border-line bg-panel/80 px-8 backdrop-blur-sm">
                    <div class="flex items-center gap-2 text-sm">
                        <span class="text-subtle">{move || i18n.t("nav.workspace")}</span>
                        <span class="text-subtle/60">"/"</span>
                        <span class="font-semibold capitalize text-ink">
                            {move || {
                                let active = active_resource.get();
                                let fallback = resource_labels
                                    .iter()
                                    .find(|(name, _)| name == &active)
                                    .map(|(_, label)| *label)
                                    .unwrap_or(active.as_str());
                                localized_builtin_nav(&i18n, &active, fallback)
                            }}
                        </span>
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
                            class="inline-flex cursor-pointer items-center gap-2 rounded-md border border-line bg-panel px-3 py-1.5 text-xs font-medium transition-colors hover:bg-muted"
                            on:click=move |_| on_open_audit.run(())
                        >
                            <span>{move || format!("◴ {}", i18n.t("shell.audit_log"))}</span>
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
