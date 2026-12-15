//! RustAdmin CRM workspace — a pure-Rust Leptos + WASM administration UI.

use admin_core::{
    AdminResource, AuditAction, AuditStatus, ResourceMeta, Role, SharedProvider, UserIdentity,
};
use admin_dashboard::DashboardOverview;
use admin_leptos::{
    install_global_shortcuts, AuditController, AuthController, LiveFeed, ShortcutController,
};
use admin_query::QueryClient;
use admin_rest::{ResilientDataProvider, RestDataProvider};
use admin_ui::{
    setup_wizard, toggle_dark_mode, AdminClient, AppShell, AuditDrawer, CommandItem,
    CommandPalette, LoginScreen, NotFoundState, OfflineBanner, ToastController, Toaster,
};
// Glob import so `cargo admin` can register new resources without also
// patching the import list.
use crm_shared::*;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use std::sync::atomic::Ordering;
use std::sync::Arc;

const API_BASE: &str = "http://127.0.0.1:3000/api";

#[component]
pub fn App() -> impl IntoView {
    let (simulate_error, set_simulate_error) = signal(false);

    // ---- State controllers ------------------------------------------------
    let auth = AuthController::new(Some(UserIdentity::demo_admin()));
    let audit = AuditController::new();
    let query_client = QueryClient::new();
    let toaster = ToastController::new();
    let shortcuts = ShortcutController::new();
    let live_feed = LiveFeed::new();
    let (audit_open, set_audit_open) = signal(false);

    // ---- Data providers: Axum REST with in-memory fallback ----------------
    let local = Arc::new(MemoryDataProvider::demo_light());
    let chaos_flag = local.error_flag();

    let remote = RestDataProvider::new(API_BASE)
        .with_chaos_signal(simulate_error)
        .with_role_signal(auth.role);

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

    live_feed.connect(API_BASE.to_string());

    install_global_shortcuts(shortcuts);

    // ---- Contexts ---------------------------------------------------------
    provide_context(provider);
    provide_context(auth);
    provide_context(audit);
    provide_context(query_client.clone());
    provide_context(toaster);
    provide_context(shortcuts);
    provide_context(live_feed);
    provide_context(resilient.clone());

    let hits = query_client.hits;
    let misses = query_client.misses;
    let rollbacks = query_client.rollbacks;
    let cache_for_retry = query_client.clone();

    // ---- Navigation state -------------------------------------------------
    let (active_resource, set_active_resource) = signal("dashboard".to_string());
    let cmd_open = shortcuts.command_palette;

    let resources = vec![
        ResourceMeta::new("dashboard", "Dashboard", "⊞"),
        Customer::meta(),
        Product::meta(),
        Order::meta(),
        Category::meta(),
        ResourceMeta::new("setup", "Setup", "⚙"),
        // <admin:sidebar>
    ];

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
        "nav:dashboard" => set_active_resource.set("dashboard".into()),
        "nav:customers" => set_active_resource.set("customers".into()),
        "nav:products" => set_active_resource.set("products".into()),
        "nav:orders" => set_active_resource.set("orders".into()),
        "nav:categories" => set_active_resource.set("categories".into()),
        "nav:setup" => set_active_resource.set("setup".into()),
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

    let on_jump = Callback::new(move |resource: String| set_active_resource.set(resource));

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
            if auth.user.get().is_none() {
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
                    on_select_resource=Callback::new(move |resource| set_active_resource.set(resource))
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
                        auth.logout();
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
                                <strong class="text-emerald-400">{move || hits.get()}</strong>
                            </span>
                            <span>
                                "FETCHES: "
                                <strong class="text-sky-400">{move || misses.get()}</strong>
                            </span>
                            <span>
                                "ROLLBACKS: "
                                <strong class="text-rose-400">{move || rollbacks.get()}</strong>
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
                                {move || if reconnecting.get() { "Reconnecting…" } else { "Reconnect" }}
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
                            <DashboardOverview on_jump_resource=on_jump />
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
                                    Callback::new(move |_| {
                                        set_active_resource.set("dashboard".into());
                                    }),
                                )}
                            </div>
                        }
                        .into_any(),
                        // <admin:routes>
                        _ => view! {
                            <NotFoundState
                                path_or_id=Signal::derive(move || active_resource.get())
                                on_go_home=Callback::new(move |_| {
                                    set_active_resource.set("dashboard".into());
                                })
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
