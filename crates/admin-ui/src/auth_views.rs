//! Login screen and audit-log drawer.

use admin_core::{AuditEvent, AuditStatus, Role, UserIdentity};
use leptos::prelude::*;

use crate::admin_client::AdminClient;
use crate::badge::{Badge, BadgeVariant};
use crate::button::{Button, ButtonSize, ButtonVariant};
use crate::sheet::Sheet;

#[component]
pub fn LoginScreen(on_login: Callback<UserIdentity>) -> impl IntoView {
    let personas = vec![
        (
            UserIdentity::demo_admin(),
            "Full CRUD access, schema management and security audit logs.",
            BadgeVariant::Success,
        ),
        (
            UserIdentity::demo_editor(),
            "Can view and edit existing records across all resources.",
            BadgeVariant::Warning,
        ),
        (
            UserIdentity::demo_viewer(),
            "Read-only access. Write attempts trigger a 403 RBAC rollback.",
            BadgeVariant::Neutral,
        ),
    ];

    view! {
        <div class="flex min-h-screen items-center justify-center bg-zinc-50 p-6 font-sans text-zinc-900 dark:bg-zinc-950 dark:text-zinc-50">
            <div class="w-full max-w-md space-y-6 rounded-xl border border-zinc-200 bg-white p-8 shadow-xl dark:border-zinc-800 dark:bg-zinc-900/80">
                <div class="space-y-2 text-center">
                    <div class="mx-auto flex h-10 w-10 items-center justify-center rounded-lg bg-zinc-900 text-lg font-bold text-white shadow-sm dark:bg-zinc-100 dark:text-zinc-900">
                        "◈"
                    </div>
                    <h1 class="text-2xl font-bold tracking-tight">"Sign in to RustAdmin"</h1>
                    <p class="text-xs text-zinc-500">
                        "Select an RBAC workspace persona to test full-stack permissions."
                    </p>
                </div>

                <div class="space-y-3">
                    {personas
                        .into_iter()
                        .map(|(user, description, badge_variant)| {
                            let click_target = user.clone();
                            view! {
                                <button
                                    type="button"
                                    class="group w-full cursor-pointer rounded-lg border border-zinc-200 bg-zinc-50/60 p-4 text-left transition-all hover:border-zinc-900 dark:border-zinc-800 dark:bg-zinc-950/60 dark:hover:border-zinc-400"
                                    on:click=move |_| on_login.run(click_target.clone())
                                >
                                    <div class="flex items-center justify-between">
                                        <div>
                                            <div class="text-sm font-semibold group-hover:underline">
                                                {user.name.clone()}
                                            </div>
                                            <div class="font-mono text-xs text-zinc-400">
                                                {user.email.clone()}
                                            </div>
                                        </div>
                                        <Badge variant=badge_variant>{user.role.as_str()}</Badge>
                                    </div>
                                    <p class="mt-2 text-xs text-zinc-500">{description}</p>
                                </button>
                            }
                        })
                        .collect_view()}
                </div>

                <div class="pt-2 text-center font-mono text-[11px] text-zinc-400">
                    "Protected by RustAdmin RBAC & Axum header guard"
                </div>
            </div>
        </div>
    }
}

#[component]
pub fn AuditDrawer(
    #[prop(into)] is_open: Signal<bool>,
    on_close: Callback<()>,
    #[prop(into)] events: Signal<Vec<AuditEvent>>,
    on_clear: Callback<()>,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    view! {
        <Sheet
            is_open=is_open
            on_close=on_close
            title=move || i18n.t("audit.title")
            description="Real-time ledger of workspace mutations and RBAC checks.".to_string()
        >
            <div class="space-y-4">
                <div class="flex items-center justify-between">
                    <span class="font-mono text-xs text-zinc-500">
                        {move || {
                            let count = i18n.format_count(events.with(Vec::len) as u64);
                            i18n.tf("audit.recorded_events", &[("count", &count)])
                        }}
                    </span>
                    <Button
                        variant=ButtonVariant::Ghost
                        size=ButtonSize::Sm
                        on_click=Callback::new(move |_| on_clear.run(()))
                    >
                        {move || i18n.t("action.clear_log")}
                    </Button>
                </div>

                <div class="max-h-[70vh] space-y-2.5 overflow-y-auto pr-1">
                    {move || {
                        let list = events.get();
                        if list.is_empty() {
                            return view! {
                                <div class="rounded-lg border border-dashed border-zinc-200 py-12 text-center text-xs text-zinc-400 dark:border-zinc-800">
                                    "No activity recorded yet. Edit a record or switch roles to generate audit events."
                                </div>
                            }.into_any();
                        }

                        list.into_iter()
                            .map(|event| {
                                let (variant, label) = match event.status {
                                    AuditStatus::Committed => (BadgeVariant::Success, "COMMITTED"),
                                    AuditStatus::RolledBack => (BadgeVariant::Warning, "ROLLED BACK"),
                                    AuditStatus::Denied => (BadgeVariant::Error, "RBAC DENIED"),
                                };

                                view! {
                                    <div class="space-y-1.5 rounded-lg border border-zinc-200 bg-zinc-50/60 p-3 text-xs dark:border-zinc-800 dark:bg-zinc-900/50">
                                        <div class="flex items-center justify-between gap-2">
                                            <span class="truncate font-mono font-semibold text-zinc-800 dark:text-zinc-200">
                                                {event.action.clone()} " → " {event.resource.clone()} "#" {event.target_id.clone()}
                                            </span>
                                            <Badge variant=variant>{label}</Badge>
                                        </div>
                                        <p class="text-zinc-600 dark:text-zinc-400">{event.details.clone()}</p>
                                        <div class="flex items-center justify-between border-t border-zinc-200/70 pt-1 font-mono text-[10px] text-zinc-400 dark:border-zinc-800">
                                            <span>{event.actor_name.clone()} " (" {event.actor_role.as_str()} ")"</span>
                                            <span>"Event #" {event.id} " • " {event.timestamp.clone()}</span>
                                        </div>
                                    </div>
                                }
                            })
                            .collect_view()
                            .into_any()
                    }}
                </div>
            </div>
        </Sheet>
    }
}

/// Small identity chip used in the header and lock badges.
#[component]
pub fn UserChip(#[prop(into)] user: Signal<UserIdentity>) -> impl IntoView {
    view! {
        <span class="inline-flex items-center gap-2">
            <span class="flex h-6 w-6 items-center justify-center rounded-full bg-zinc-900 text-[10px] font-bold text-white dark:bg-zinc-100 dark:text-zinc-900">
                {move || user.get().initials()}
            </span>
            <span class="text-xs font-medium">{move || user.get().name}</span>
            <span class="font-mono text-[10px] text-zinc-400">
                {move || user.get().role.as_str()}
            </span>
        </span>
    }
}

/// Role badge with the canonical colour mapping.
pub fn role_badge_variant(role: Role) -> BadgeVariant {
    match role {
        Role::Admin => BadgeVariant::Success,
        Role::Editor => BadgeVariant::Warning,
        Role::Viewer => BadgeVariant::Neutral,
    }
}

/// Real session-mode sign-in screen: posts email + password to
/// `POST /api/_admin/auth/login`, or creates the first administrator through
/// `POST /api/_admin/auth/bootstrap` when `setup_required` is true. The server
/// sets the `HttpOnly` session cookie; the browser sends it back with
/// `credentials: include` on every later request.
///
/// `on_signed_in` receives the authenticated user so the host app can update
/// its [`admin_leptos::AuthController`]-style state and reconnect the SSE feed
/// (browsers do not retry `EventSource` after a `401`).
#[component]
pub fn SessionAuthScreen(
    client: AdminClient,
    #[prop(into)] setup_required: Signal<bool>,
    on_signed_in: Callback<crate::admin_client::SessionUser>,
) -> impl IntoView {
    let client = StoredValue::new(client);
    let email = RwSignal::new(String::new());
    let name = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let message = RwSignal::new(Option::<String>::None);

    let submit = move || {
        let email_value = email.get_untracked();
        if let Some(problem) = crate::admin_client::email_problem(&email_value) {
            message.set(Some(problem));
            return;
        }
        if let Some(problem) = crate::admin_client::password_problem(&password.get_untracked()) {
            message.set(Some(problem));
            return;
        }
        let client = client.get_value();
        let setup = setup_required.get_untracked();
        let display_name = name.get_untracked();
        let pass = password.get_untracked();
        busy.set(true);
        message.set(None);
        leptos::task::spawn_local(async move {
            let result = if setup {
                client.bootstrap(&email_value, &display_name, &pass).await
            } else {
                client.login(&email_value, &pass).await
            };
            match result {
                Ok(success) => {
                    password.set(String::new());
                    on_signed_in.run(success.user);
                }
                Err(error) => message.set(Some(error.to_string())),
            }
            busy.set(false);
        });
    };

    view! {
        <div class="flex min-h-screen items-center justify-center bg-surface p-6 font-sans text-ink">
            <form
                class="w-full max-w-md space-y-5 rounded-xl border border-line bg-panel p-8 shadow-xl"
                on:submit=move |event| {
                    event.prevent_default();
                    submit();
                }
            >
                <div class="space-y-2 text-center">
                    <div class="mx-auto flex h-10 w-10 items-center justify-center rounded-lg bg-accent text-lg font-bold text-accent-fg shadow-sm">
                        "◈"
                    </div>
                    <h1 class="text-2xl font-bold tracking-tight">
                        {move || if setup_required.get() { "Create the first administrator" } else { "Sign in to RustAdmin" }}
                    </h1>
                    <p class="text-xs text-subtle">
                        {move || if setup_required.get() {
                            "This server runs in session mode. The first account becomes the workspace Admin."
                        } else {
                            "Session mode: sign in with the account created during setup. The session cookie is HttpOnly."
                        }}
                    </p>
                </div>

                {move || message.get().map(|text| view! {
                    <p class="rounded-lg border border-danger/30 bg-danger/10 px-3 py-2 text-xs text-danger-text">
                        {text}
                    </p>
                })}

                <div class="space-y-3 text-xs">
                    <label class="block space-y-1">
                        <span class="text-subtle">"Email"</span>
                        <input
                            type="email"
                            autocomplete="username"
                            class="h-9 w-full rounded-md border border-line bg-panel px-3 text-sm text-ink placeholder:text-subtle focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-accent"
                            placeholder="ada@example.com"
                            prop:value=move || email.get()
                            on:input=move |event| email.set(event_target_value(&event))
                        />
                    </label>
                    {move || setup_required.get().then(|| view! {
                        <label class="block space-y-1">
                            <span class="text-subtle">"Display name"</span>
                            <input
                                type="text"
                                autocomplete="name"
                                class="h-9 w-full rounded-md border border-line bg-panel px-3 text-sm text-ink placeholder:text-subtle focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-accent"
                                placeholder="Ada Lovelace"
                                prop:value=move || name.get()
                                on:input=move |event| name.set(event_target_value(&event))
                            />
                        </label>
                    })}
                    <label class="block space-y-1">
                        <span class="text-subtle">"Password (8+ characters)"</span>
                        <input
                            type="password"
                            autocomplete=move || if setup_required.get() { "new-password" } else { "current-password" }
                            class="h-9 w-full rounded-md border border-line bg-panel px-3 text-sm text-ink placeholder:text-subtle focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-accent"
                            placeholder="correct horse battery"
                            prop:value=move || password.get()
                            on:input=move |event| password.set(event_target_value(&event))
                        />
                    </label>
                </div>

                <button
                    type="submit"
                    class="inline-flex h-9 w-full cursor-pointer items-center justify-center rounded-md bg-accent px-4 text-sm font-medium text-accent-fg transition-colors hover:bg-accent-hover disabled:pointer-events-none disabled:opacity-50"
                    disabled=move || busy.get()
                >
                    {move || {
                        if busy.get() {
                            "Working…"
                        } else if setup_required.get() {
                            "Create administrator & sign in"
                        } else {
                            "Sign in"
                        }
                    }}
                </button>

                <div class="pt-1 text-center font-mono text-[11px] text-subtle">
                    "POST /api/_admin/auth/"
                    {move || if setup_required.get() { "bootstrap" } else { "login" }}
                </div>
            </form>
        </div>
    }
}
