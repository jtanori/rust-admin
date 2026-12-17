//! First-run setup wizard.
//!
//! Four steps, each backed by a real endpoint rather than a local illusion:
//!
//! 1. **Administrator** — creates the first admin through
//!    `/api/_admin/auth/bootstrap` (before any protected control-plane action);
//!    the server refuses a second bootstrap.
//! 2. **Database** — lists the server's connection profiles, runs a real
//!    `SELECT 1` probe on *Test* and genuinely swaps the backend on *Activate*.
//! 3. **Roles** — renders the RBAC matrix from `Role::can_*`, which is the same
//!    predicate the handlers enforce.
//! 4. **Seed data** — seeds N rows per resource (or zero for a blank workspace)
//!    while the in-memory backend is active and reports the server's row counts.

use admin_core::config::{ConnectionStatus, DatabaseConnectionProfile, DatabaseDriver};
use admin_core::Role;
use leptos::prelude::*;

use crate::admin_client::{
    email_problem, password_problem, AdminClient, ResourceSeed, SetupStatus,
};
use crate::button::{Button, ButtonSize, ButtonVariant};

const STEPS: [&str; 4] = ["setup.admin", "setup.database", "setup.roles", "setup.seed"];

#[allow(clippy::too_many_lines)]
pub fn setup_wizard(client: AdminClient, on_complete: Callback<()>) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    let client = StoredValue::new(client);
    let step = RwSignal::new(0usize);
    let status = RwSignal::new(Option::<SetupStatus>::None);
    let status_gen = RwSignal::new(RefreshGeneration::default());
    let busy = RwSignal::new(false);
    let message = RwSignal::new(Option::<(bool, String)>::None);
    let email = RwSignal::new(String::new());
    let name = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let keep = RwSignal::new(1_000usize);

    let refresh = move || {
        let client = client.get_value();
        leptos::task::spawn_local(async move {
            if let Some(error) = refresh_for(&client, status, status_gen).await {
                let _ = message.try_set(Some((false, error)));
            }
        });
    };
    Effect::new(move |_| refresh());

    let test_connection = Callback::new(move |id: String| {
        let client = client.get_value();
        busy.set(true);
        leptos::task::spawn_local(async move {
            match client.test_connection(&id).await {
                Ok(profile) => {
                    let detail = match &profile.status {
                        ConnectionStatus::Connected {
                            latency_ms,
                            record_count,
                        } => format!("connected in {latency_ms}ms · {record_count} rows"),
                        ConnectionStatus::Disconnected => "not connected".to_string(),
                        ConnectionStatus::Error(error) => format!("failed: {error}"),
                    };
                    message.set(Some((true, format!("{}: {detail}", profile.name))));
                    let _ = refresh_for(&client, status, status_gen).await;
                }
                Err(error) => message.set(Some((false, error.to_string()))),
            }
            busy.set(false);
        });
    });

    let activate_connection = Callback::new(move |id: String| {
        let client = client.get_value();
        busy.set(true);
        leptos::task::spawn_local(async move {
            match client.activate_connection(&id).await {
                Ok(profiles) => {
                    let active = profiles
                        .iter()
                        .find(|profile| profile.is_active)
                        .map(|profile| profile.name.clone())
                        .unwrap_or_else(|| "none".to_string());
                    message.set(Some((true, format!("Live backend is now {active}"))));
                }
                Err(error) => message.set(Some((false, error.to_string()))),
            }
            // Refresh on failure too so the server's restored backend and
            // active-profile flag are reflected immediately.
            let _ = refresh_for(&client, status, status_gen).await;
            busy.set(false);
        });
    });

    let create_admin = move || {
        if let Some(problem) = email_problem(&email.get_untracked()) {
            message.set(Some((false, problem)));
            return;
        }
        if let Some(problem) = password_problem(&password.get_untracked()) {
            message.set(Some((false, problem)));
            return;
        }
        let client = client.get_value();
        let mail = email.get_untracked();
        let display = name.get_untracked();
        let pass = password.get_untracked();
        busy.set(true);
        leptos::task::spawn_local(async move {
            match client.bootstrap(&mail, &display, &pass).await {
                Ok(success) => {
                    message.set(Some((
                        true,
                        format!(
                            "Signed in as {} ({}) · session valid for {}s",
                            success.user.email, success.user.role, success.expires_in_secs
                        ),
                    )));
                    password.set(String::new());
                    let _ = refresh_for(&client, status, status_gen).await;
                }
                Err(error) => message.set(Some((false, error.to_string()))),
            }
            busy.set(false);
        });
    };

    let seed = move || {
        let client = client.get_value();
        let keep = keep.get_untracked();
        busy.set(true);
        leptos::task::spawn_local(async move {
            match client.seed(keep, None).await {
                Ok(result) => {
                    let summary = result
                        .seeded
                        .iter()
                        .map(|resource| format!("{}: {}", resource.name, resource.rows))
                        .collect::<Vec<_>>()
                        .join(", ");
                    message.set(Some((true, format!("Seeded — {summary}"))));
                    let _ = refresh_for(&client, status, status_gen).await;
                }
                Err(error) => message.set(Some((false, error.to_string()))),
            }
            busy.set(false);
        });
    };

    view! {
        <section class="mx-auto w-full max-w-3xl space-y-4">
            <header class="space-y-1">
                <h1 class="text-lg font-semibold text-zinc-900 dark:text-zinc-50">
                    {move || i18n.t("setup.title")}
                </h1>
                <p class="text-xs text-zinc-500">
                    "Every step calls the server; nothing here is a local preview."
                </p>
            </header>

            <ol class="flex flex-wrap items-center gap-2 text-xs">
                {STEPS
                    .into_iter()
                    .enumerate()
                    .map(|(index, key)| {
                        let current = move || step.get() == index;
                        view! {
                            <li>
                                <button
                                    type="button"
                                    class=move || format!(
                                        "cursor-pointer rounded-full border px-3 py-1 font-medium transition-colors {}",
                                        if current() {
                                            "border-indigo-500 bg-indigo-500/10 text-indigo-600 dark:text-indigo-300"
                                        } else {
                                            "border-zinc-200 text-zinc-500 hover:text-zinc-900 dark:border-zinc-800 dark:hover:text-zinc-100"
                                        },
                                    )
                                    on:click=move |_| step.set(index)
                                >
                                    {move || format!("{}. {}", index + 1, i18n.t(key))}
                                </button>
                            </li>
                        }
                    })
                    .collect_view()}
            </ol>

            {move || message.get().map(|(ok, text)| {
                let class = if ok {
                    "rounded-lg border border-emerald-500/30 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-700 dark:text-emerald-300"
                } else {
                    "rounded-lg border border-rose-500/30 bg-rose-500/10 px-3 py-2 text-xs text-rose-700 dark:text-rose-300"
                };
                view! { <p class=class>{text}</p> }
            })}

            <div class="rounded-lg border border-zinc-200 bg-white p-4 text-xs dark:border-zinc-800 dark:bg-zinc-950">
                {move || match step.get() {
                    0 => admin_step(
                        i18n,
                        status.get(),
                        busy.get(),
                        email,
                        name,
                        password,
                        Callback::new(move |_| create_admin()),
                    ).into_any(),
                    1 => connection_step(i18n, status.get(), busy.get(), test_connection, activate_connection).into_any(),
                    2 => roles_step(i18n, status.get()).into_any(),
                    _ => seed_step(i18n, status.get(), busy.get(), keep, Callback::new(move |_| seed())).into_any(),
                }}
            </div>

            <footer class="flex items-center justify-between">
                <Button
                    variant=ButtonVariant::Ghost
                    size=ButtonSize::Sm
                    on_click=Callback::new(move |_| step.update(|step| *step = step.saturating_sub(1)))
                >
                    {move || format!("← {}", i18n.t("action.back"))}
                </Button>
                <div class="flex items-center gap-2">
                    <Button
                        variant=ButtonVariant::Outline
                        size=ButtonSize::Sm
                        on_click=Callback::new(move |_| refresh())
                    >
                        {move || i18n.t("setup.refresh_status")}
                    </Button>
                    <Button
                        variant=ButtonVariant::Primary
                        size=ButtonSize::Sm
                        on_click=Callback::new(move |_| {
                            if step.get_untracked() >= STEPS.len() - 1 {
                                on_complete.run(());
                            } else {
                                step.update(|step| *step += 1);
                            }
                        })
                    >
                        {move || {
                            if step.get() >= STEPS.len() - 1 {
                                i18n.t("action.finish")
                            } else {
                                format!("{} →", i18n.t("action.next"))
                            }
                        }}
                    </Button>
                </div>
            </footer>
        </section>
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RefreshGeneration(u64);

impl RefreshGeneration {
    pub(crate) fn advance(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(1);
        self.0
    }

    pub(crate) fn is_current(self, ticket: u64) -> bool {
        self.0 == ticket
    }
}

/// Fetches `/api/_admin/setup` and writes `status` only if no newer refresh
/// started while the request was in flight. Returns `Some(error)` only when the
/// request failed while still being the latest generation.
pub(crate) async fn refresh_for(
    client: &AdminClient,
    status: RwSignal<Option<SetupStatus>>,
    status_gen: RwSignal<RefreshGeneration>,
) -> Option<String> {
    let mut current = status_gen.try_get_untracked()?;
    let ticket = current.advance();
    if status_gen.try_set(current).is_some() {
        return None;
    }

    let result = client.setup_status().await;
    let latest = status_gen.try_get_untracked()?;
    if !latest.is_current(ticket) {
        return None;
    }

    match result {
        Ok(next) => {
            let _ = status.try_set(Some(next));
            None
        }
        Err(error) => Some(error.to_string()),
    }
}

pub(crate) fn admin_gate_message(status: Option<&SetupStatus>, action: &str) -> Option<String> {
    let status = status?;
    if status.mode != "session" {
        return None;
    }
    if status.authenticated && status.role == Some(Role::Admin) {
        return None;
    }
    if status.setup_required {
        Some(format!(
            "Create the first administrator in step 1 before you {action}."
        ))
    } else if !status.authenticated {
        Some(format!("Sign in as an administrator before you {action}."))
    } else {
        Some(format!("Administrator access is required to {action}."))
    }
}

fn active_non_memory(status: Option<&SetupStatus>) -> Option<(String, &'static str)> {
    let status = status?;
    status
        .database_connections
        .iter()
        .find(|profile| profile.is_active && profile.driver != DatabaseDriver::InMemory)
        .map(|profile| (profile.name.clone(), profile.driver.label()))
}

fn connection_step(
    i18n: crate::i18n::I18nController,
    status: Option<SetupStatus>,
    busy: bool,
    on_test: Callback<String>,
    on_activate: Callback<String>,
) -> impl IntoView {
    let gate = admin_gate_message(status.as_ref(), "test or activate database connections");
    let can_manage = status.is_some() && gate.is_none();
    let profiles = status
        .map(|status| status.database_connections)
        .unwrap_or_default();

    view! {
        <div class="space-y-3">
            <h2 class="font-semibold text-zinc-900 dark:text-zinc-50">
                {move || format!("2. {}", i18n.t("setup.db_heading"))}
            </h2>
            <p class="text-zinc-500">
                "\"Test\" opens a pool and runs a real query. \"Activate\" swaps the live backend used by every CRUD handler; a failed switch restores each resource's previous backend."
            </p>
            {gate.map(|reason| view! {
                <p class="rounded border border-amber-500/30 bg-amber-500/10 px-2 py-1 text-amber-700 dark:text-amber-300">
                    {reason}
                </p>
            })}
            <div class="space-y-2">
                {profiles
                    .into_iter()
                    .map(|profile| connection_row(i18n, profile, busy, can_manage, on_test, on_activate))
                    .collect_view()}
            </div>
        </div>
    }
}

fn connection_row(
    i18n: crate::i18n::I18nController,
    profile: DatabaseConnectionProfile,
    busy: bool,
    can_manage: bool,
    on_test: Callback<String>,
    on_activate: Callback<String>,
) -> impl IntoView {
    let id_for_test = profile.id.clone();
    let id_for_activate = profile.id.clone();
    let status = profile.status.clone();
    let is_error = matches!(profile.status, ConnectionStatus::Error(_));

    view! {
        <div class="flex flex-wrap items-center justify-between gap-2 rounded-md border border-zinc-200 px-3 py-2 dark:border-zinc-800">
            <div class="min-w-0">
                <p class="flex items-center gap-2 font-medium text-zinc-800 dark:text-zinc-100">
                    {profile.name.clone()}
                    {profile.is_active.then(|| view! {
                        <span class="rounded bg-emerald-500/10 px-1.5 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-emerald-600 dark:text-emerald-400">
                            {move || i18n.t("setup.db_active")}
                        </span>
                    })}
                </p>
                <p class=format!(
                    "truncate font-mono text-[11px] {}",
                    if is_error { "text-rose-500" } else { "text-zinc-400" },
                )>
                    {profile.driver.label().to_string()}
                    " · "
                    {admin_core::config::redact_uri(&profile.connection_uri)}
                </p>
                <p class="text-[11px] text-zinc-500">
                    {move || match &status {
                        ConnectionStatus::Connected {
                            latency_ms,
                            record_count,
                        } => {
                            let latency = i18n.format_count(*latency_ms);
                            let rows = i18n.format_count(*record_count);
                            i18n.tf("setup.db_connected", &[("latency", &latency), ("rows", &rows)])
                        }
                        ConnectionStatus::Disconnected => i18n.t("setup.db_not_tested"),
                        ConnectionStatus::Error(error) => {
                            i18n.tf("setup.db_error", &[("error", error)])
                        }
                    }}
                </p>
            </div>
            <div class="flex items-center gap-2">
                <Button
                    variant=ButtonVariant::Outline
                    size=ButtonSize::Sm
                    disabled=Signal::derive(move || busy || !can_manage)
                    on_click=Callback::new(move |_| on_test.run(id_for_test.clone()))
                >
                    {move || i18n.t("setup.db_test")}
                </Button>
                <Button
                    variant=ButtonVariant::Primary
                    size=ButtonSize::Sm
                    disabled=Signal::derive(move || {
                        busy
                            || !can_manage
                            || (profile.driver == DatabaseDriver::InMemory && profile.is_active)
                    })
                    on_click=Callback::new(move |_| on_activate.run(id_for_activate.clone()))
                >
                    {move || i18n.t("setup.db_activate")}
                </Button>
            </div>
        </div>
    }
}

fn admin_step(
    i18n: crate::i18n::I18nController,
    status: Option<SetupStatus>,
    busy: bool,
    email: RwSignal<String>,
    name: RwSignal<String>,
    password: RwSignal<String>,
    on_create: Callback<()>,
) -> impl IntoView {
    let setup_required = status.as_ref().map(|s| s.setup_required).unwrap_or(true);
    let authenticated = status.as_ref().map(|s| s.authenticated).unwrap_or(false);
    let users = status.as_ref().and_then(|s| s.users);
    let dev_mode = status
        .as_ref()
        .map(|s| s.mode == "development-header")
        .unwrap_or(false);

    view! {
        <div class="space-y-3">
            <h2 class="font-semibold text-zinc-900 dark:text-zinc-50">
                {move || format!("1. {}", i18n.t("setup.admin_heading"))}
            </h2>
            {if dev_mode {
                view! {
                    <p class="rounded border border-amber-500/30 bg-amber-500/10 px-2 py-1 text-amber-700 dark:text-amber-300">
                        "This server runs in development-header mode: it trusts the x-admin-role request header and has no user store, so there is no administrator to create here. Start the server with secure_auth (or with_auth_service) for real accounts."
                    </p>
                }.into_any()
            } else if setup_required {
                view! {
                    <p class="text-zinc-500">
                        "No administrator exists yet. This creates one with an Argon2id-hashed password and signs you in with an HttpOnly session cookie."
                    </p>
                    <div class="grid gap-2 sm:grid-cols-2">
                        <label class="space-y-1">
                            <span class="text-zinc-500">{move || i18n.t("setup.admin_email")}</span>
                            <input
                                type="email"
                                class="w-full rounded border border-zinc-200 px-2 py-1 dark:border-zinc-700 dark:bg-zinc-900"
                                prop:value=move || email.get()
                                on:input=move |event| email.set(event_target_value(&event))
                            />
                        </label>
                        <label class="space-y-1">
                            <span class="text-zinc-500">{move || i18n.t("setup.admin_display_name")}</span>
                            <input
                                type="text"
                                class="w-full rounded border border-zinc-200 px-2 py-1 dark:border-zinc-700 dark:bg-zinc-900"
                                prop:value=move || name.get()
                                on:input=move |event| name.set(event_target_value(&event))
                            />
                        </label>
                        <label class="space-y-1 sm:col-span-2">
                            <span class="text-zinc-500">{move || i18n.t("setup.admin_password")}</span>
                            <input
                                type="password"
                                class="w-full rounded border border-zinc-200 px-2 py-1 dark:border-zinc-700 dark:bg-zinc-900"
                                prop:value=move || password.get()
                                on:input=move |event| password.set(event_target_value(&event))
                            />
                        </label>
                    </div>
                    <Button
                        variant=ButtonVariant::Primary
                        size=ButtonSize::Sm
                        disabled=Signal::derive(move || busy)
                        on_click=Callback::new(move |_| on_create.run(()))
                    >
                        {move || i18n.t("setup.admin_create")}
                    </Button>
                }.into_any()
            } else {
                view! {
                    <p class="text-zinc-500">
                        {move || format!("{} ", i18n.t("setup.admin_exists_prefix"))}
                        <strong>{users.unwrap_or(0)}</strong>
                        {if authenticated {
                            " user(s); you are signed in and can continue to database setup."
                        } else {
                            " user(s); the server refuses a second bootstrap. Sign in from the login screen."
                        }}
                    </p>
                }.into_any()
            }}
        </div>
    }
}

fn roles_step(i18n: crate::i18n::I18nController, status: Option<SetupStatus>) -> impl IntoView {
    let authenticated = status.as_ref().map(|s| s.authenticated).unwrap_or(false);

    view! {
        <div class="space-y-3">
            <h2 class="font-semibold text-zinc-900 dark:text-zinc-50">
                {move || format!("3. {}", i18n.t("setup.roles_heading"))}
            </h2>
            <p class="text-zinc-500">
                "Authorization is derived from the server-side session role, not from a request header."
            </p>
            <table class="w-full text-left">
                <thead class="text-[10px] uppercase tracking-wide text-zinc-400">
                    <tr>
                        <th class="py-1">{move || i18n.t("setup.roles_col_role")}</th>
                        <th class="py-1">{move || i18n.t("setup.roles_col_read")}</th>
                        <th class="py-1">{move || i18n.t("setup.roles_col_create")}</th>
                        <th class="py-1">{move || i18n.t("setup.roles_col_edit")}</th>
                        <th class="py-1">{move || i18n.t("setup.roles_col_delete")}</th>
                        <th class="py-1">{move || i18n.t("setup.roles_col_audit")}</th>
                    </tr>
                </thead>
                <tbody class="divide-y divide-zinc-100 dark:divide-zinc-900">
                    {Role::ALL
                        .into_iter()
                        .map(|role| {
                            let cell = |allowed: bool| {
                                if allowed { "✓" } else { "—" }
                            };
                            view! {
                                <tr>
                                    <td class="py-1 font-medium text-zinc-700 dark:text-zinc-200">{role.as_str()}</td>
                                    <td class="py-1">{cell(role.can_read())}</td>
                                    <td class="py-1">{cell(role.can_create())}</td>
                                    <td class="py-1">{cell(role.can_edit())}</td>
                                    <td class="py-1">{cell(role.can_delete())}</td>
                                    <td class="py-1">{cell(role.can_audit())}</td>
                                </tr>
                            }
                        })
                        .collect_view()}
                </tbody>
            </table>
            <p class="text-zinc-500">
                {if authenticated {
                    "You are signed in; role changes take effect on the next request."
                } else {
                    "Sign in as an administrator to manage users."
                }}
            </p>
        </div>
    }
}

fn seed_step(
    i18n: crate::i18n::I18nController,
    status: Option<SetupStatus>,
    busy: bool,
    keep: RwSignal<usize>,
    on_seed: Callback<()>,
) -> impl IntoView {
    let gate = admin_gate_message(status.as_ref(), "seed workspace data");
    let non_memory = active_non_memory(status.as_ref());
    let can_seed = status.is_some() && gate.is_none() && non_memory.is_none();
    let resources: Vec<ResourceSeed> = status.map(|s| s.resources).unwrap_or_default();

    view! {
        <div class="space-y-3">
            <h2 class="font-semibold text-zinc-900 dark:text-zinc-50">
                {move || format!("4. {}", i18n.t("setup.seed_heading"))}
            </h2>
            <p class="text-zinc-500">
                "Seeding rebuilds the in-memory store from the host's seed set. Zero produces a blank workspace; the server clamps to what the host supplied."
            </p>
            {gate.map(|reason| view! {
                <p class="rounded border border-amber-500/30 bg-amber-500/10 px-2 py-1 text-amber-700 dark:text-amber-300">
                    {reason}
                </p>
            })}
            {non_memory.map(|(name, label)| view! {
                <p class="rounded border border-amber-500/30 bg-amber-500/10 px-2 py-1 text-amber-700 dark:text-amber-300">
                    {format!(
                        "Seeding is only available while the in-memory backend is active. '{name}' ({label}) is active; switch back to the in-memory profile in step 2 first."
                    )}
                </p>
            })}
            <label class="flex items-center gap-2">
                <span class="text-zinc-500">{move || i18n.t("setup.seed_rows_label")}</span>
                <input
                    type="number"
                    min="0"
                    class="w-28 rounded border border-zinc-200 px-2 py-1 dark:border-zinc-700 dark:bg-zinc-900"
                    prop:value=move || keep.get().to_string()
                    on:input=move |event| {
                        if let Ok(value) = event_target_value(&event).parse::<usize>() {
                            keep.set(value);
                        }
                    }
                />
            </label>
            <ul class="space-y-1">
                {resources
                    .into_iter()
                    .map(|resource| {
                        let rows = resource.rows;
                        let capacity = resource.seed_capacity;
                        view! {
                            <li class="flex items-center justify-between border-b border-zinc-100 py-1 last:border-0 dark:border-zinc-900">
                                <span class="font-medium text-zinc-700 dark:text-zinc-200">{resource.name}</span>
                                <span class="font-mono text-[11px] text-zinc-500">
                                    {move || {
                                        let rows_str = i18n.format_count(rows);
                                        let avail_str = i18n.format_count(capacity);
                                        i18n.tf("setup.seed_counts", &[("rows", &rows_str), ("available", &avail_str)])
                                    }}
                                </span>
                            </li>
                        }
                    })
                    .collect_view()}
            </ul>
            <Button
                variant=ButtonVariant::Primary
                size=ButtonSize::Sm
                disabled=Signal::derive(move || busy || !can_seed)
                on_click=Callback::new(move |_| on_seed.run(()))
            >
                {move || i18n.t("setup.seed_apply")}
            </Button>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_status(
        mode: &str,
        setup_required: bool,
        authenticated: bool,
        role: Option<Role>,
    ) -> SetupStatus {
        SetupStatus {
            mode: mode.to_string(),
            setup_required,
            authenticated,
            role,
            database_connections: Vec::new(),
            resources: Vec::new(),
            users: Some(usize::from(!setup_required)),
        }
    }

    #[test]
    fn admin_gate_requires_admin_only_in_session_mode() {
        assert!(admin_gate_message(None, "seed").is_none());

        let dev = sample_status("development-header", false, false, None);
        assert!(admin_gate_message(Some(&dev), "seed").is_none());

        let needs_bootstrap = sample_status("session", true, false, None);
        let msg = admin_gate_message(Some(&needs_bootstrap), "seed").unwrap();
        assert!(msg.contains("step 1"));

        let anon = sample_status("session", false, false, None);
        let msg = admin_gate_message(Some(&anon), "seed").unwrap();
        assert!(msg.contains("Sign in"));

        let viewer = sample_status("session", false, true, Some(Role::Viewer));
        let msg = admin_gate_message(Some(&viewer), "seed").unwrap();
        assert!(msg.contains("Administrator access"));

        let admin = sample_status("session", false, true, Some(Role::Admin));
        assert!(admin_gate_message(Some(&admin), "seed").is_none());
    }

    #[test]
    fn active_non_memory_detects_active_sql_profile() {
        let mut status = sample_status("session", false, true, Some(Role::Admin));
        let mut mem = DatabaseConnectionProfile::new(
            "conn-memory",
            "Memory",
            DatabaseDriver::InMemory,
            "memory://local",
        );
        mem.is_active = true;
        let mut sql = DatabaseConnectionProfile::new(
            "conn-sqlite",
            "SQLite",
            DatabaseDriver::SQLite,
            "sqlite::memory:",
        );
        status.database_connections = vec![mem.clone(), sql.clone()];
        assert!(active_non_memory(Some(&status)).is_none());

        mem.is_active = false;
        sql.is_active = true;
        status.database_connections = vec![mem, sql];
        assert_eq!(
            active_non_memory(Some(&status)),
            Some(("SQLite".to_string(), DatabaseDriver::SQLite.label()))
        );
    }

    #[test]
    fn refresh_generation_rejects_stale_tickets_and_wraps() {
        let mut counter = RefreshGeneration::default();
        let first = counter.advance();
        assert_eq!(first, 1);
        assert!(counter.is_current(first));

        // Claiming a second ticket invalidates the first, even if the second
        // request later fails without updating `status`.
        let second = counter.advance();
        assert_eq!(second, 2);
        assert!(!counter.is_current(first));
        assert!(counter.is_current(second));

        let mut max = RefreshGeneration(u64::MAX);
        let wrapped = max.advance();
        assert_eq!(wrapped, 0);
        assert!(!max.is_current(u64::MAX));
        assert!(max.is_current(wrapped));
    }
}
