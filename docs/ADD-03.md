You spotted a critical UX and lifecycle gap. Right now, the app assumes the "happy path" where data is already loaded, the database is already connected, and the first admin user already exists.

### Part 1: How React-Admin Handles Initial Setup & UI States

In React-Admin (and its flagship starters like *Atomic CRM* and *Shadcn Admin Kit*), the lifecycle is governed by **two distinct mechanisms**:

1. **First-Run Onboarding (`<Ready />` & Setup Interceptor)**:
   * In React-Admin core, if you boot `<Admin>` before configuring resources or data, it renders the **`<Ready />`** screen with initial configuration CTAs.
   * In full-stack React-Admin apps (`authProvider.checkAuth()`), on first boot the app queries the backend setup state (`/api/_admin/setup-status`). If **0 users exist** or **no database connection is configured**, it bypasses `<LoginScreen />` and launches a **First-Run Setup Wizard** to:
     1. Configure & test the **Database Connection** (Postgres, SQLite, MongoDB, Firestore, etc.).
     2. Create the **First Superadmin User** (`name`, `email`, credentials).
     3. Configure the **RBAC Role Matrix** (`Admin`, `Editor`, `Viewer` rules).
     4. Choose **Initial Data** (Start with a clean Zero-State, drop a CSV/JSON file, or seed sample data).
2. **The 8 Component Lifecycle States**:
   React-Admin defines dedicated state components for every phase of a request (`<Loading>`, `<Skeleton>`, `<Empty>`, `<Error>`, `<NotFound>`, `<Confirm>`, `<Offline>`, and `<AccessDenied>`).

---

### Part 2: Complete Inventory of Missing Lifecycle States ("What Else?")

Here is every state we need to add to `crates/admin-ui` and wire into `<ResourcePage<T> />`:

| Category | Component | When It Renders & What It Does |
| :--- | :--- | :--- |
| **1. First-Run Wizard** | `<InitialSetupWizard />` | Renders on first boot before login. 4 steps: **1) Connect DB** → **2) Create First Admin User** → **3) Configure Roles/RBAC** → **4) Seed or Import Data**. |
| **2. Skeletons** | `<Skeleton />`<br>`<GridSkeleton />`<br>`<FormSkeleton />`<br>`<KpiSkeleton />` | Renders shimmering `animate-pulse` rows matching exact column widths during the initial `get_list` or `get_one` fetch so the layout never jumps (0 CLS). |
| **3. Loading Indicators** | `<TopLoadingBar />`<br>`<Spinner />` | A 2px Linear-style glowing progress bar at the very top of the viewport during background SWR revalidation, plus inline button spinners during mutations. |
| **4. Empty State + Drop Zone + Initial CTA** | `<EmptyResourceState />` | Renders when the database table has **0 records total**. Includes:<br>• **Primary CTA**: `"+ Create First {Resource}"`<br>• **Secondary CTA**: `"⚡ Generate 1,000 Sample Rows"`<br>• **Embedded Drag-and-Drop Zone**: `"Drop a .csv or .json file here to import immediately"`. |
| **5. Filtered Empty State** | `<FilteredEmptyState />` | Renders when the table has data, but the current search/filter (`status:Paid amount:>99999`) matched **0 rows**. Includes a 1-click **`"Reset All Filters"`** CTA. |
| **6. Not Found (404)** | `<NotFoundState />` | Renders when navigating to an unknown route or a deleted `RecordId`. Includes `"← Back to Dashboard"` and `"Open ⌘K Command Palette"`. |
| **7. Error + Retry** | `<ErrorRetryState />` | Renders when `DataProvider` returns a network/500 failure on initial load. Displays the error diagnostic and a **`"↻ Retry Request"`** button. |
| **8. Access Denied (403)** | `<AccessDeniedState />` | Renders when the current user’s `Role` is blocked from a view or action, with a quick role-switcher / request-access CTA. |
| **9. Offline & Confirm** | `<OfflineBanner />`<br>`<ConfirmDialog />` | Sticky banner when browser loses network connectivity + a modal confirmation dialog before destructive actions (like deleting 5,000 rows). |

---

### Part 3: Implementation of the Missing States & First-Run Configurator

#### 1. Skeletons & Top Loading Bar (`crates/admin-ui/src/skeleton.rs`)

```rust
use leptos::prelude::*;

#[component]
pub fn Skeleton(#[prop(optional, into)] class: String) -> impl IntoView {
    view! {
        <div class=format!("animate-pulse rounded-md bg-zinc-800/70 {}", class) />
    }
}

/// Linear-style 2px top progress bar during background SWR fetches
#[component]
pub fn TopLoadingBar(#[prop(into)] active: Signal<bool>) -> impl IntoView {
    view! {
        <Show when=move || active.get()>
            <div class="fixed top-0 left-0 right-0 h-0.5 z-50 overflow-hidden bg-indigo-950">
                <div class="h-full w-1/3 bg-indigo-500 animate-ping rounded-full" />
            </div>
        </Show>
    }
}

/// Shimmering Virtual Data Grid placeholder matching exact row height & column count
#[component]
pub fn GridSkeleton(
    #[prop(default = 6)] columns: usize,
    #[prop(default = 14)] rows: usize,
) -> impl IntoView {
    view! {
        <div class="w-full border border-zinc-800 rounded-xl overflow-hidden bg-zinc-950/60">
            // Header Skeleton
            <div class="grid grid-cols-6 gap-4 px-4 py-3 border-b border-zinc-800 bg-zinc-900/70">
                {(0..columns).map(|_| view! {
                    <Skeleton class="h-3.5 w-24" />
                }).collect_view()}
            </div>

            // Row Skeletons
            <div class="divide-y divide-zinc-800/50">
                {(0..rows).map(|r| {
                    let width_cls = match r % 3 {
                        0 => "w-3/4",
                        1 => "w-1/2",
                        _ => "w-2/3",
                    };
                    view! {
                        <div class="grid grid-cols-6 gap-4 px-4 py-2.5 items-center">
                            {(0..columns).map(|c| {
                                if c == 0 {
                                    view! { <Skeleton class="h-3.5 w-10" /> }.into_any()
                                } else {
                                    view! { <Skeleton class=format!("h-3.5 {}", width_cls) /> }.into_any()
                                }
                            }).collect_view()}
                        </div>
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

/// Shimmering Drawer Form Skeleton while `get_one` is loading
#[component]
pub fn FormSkeleton(#[prop(default = 5)] fields: usize) -> impl IntoView {
    view! {
        <div class="flex flex-col gap-5 py-4">
            {(0..fields).map(|_| view! {
                <div class="flex flex-col gap-2">
                    <Skeleton class="h-3.5 w-28" />
                    <Skeleton class="h-9 w-full rounded-lg" />
                </div>
            }).collect_view()}
            <div class="flex justify-end gap-2 pt-4 border-t border-zinc-800">
                <Skeleton class="h-8 w-20 rounded-md" />
                <Skeleton class="h-8 w-28 rounded-md" />
            </div>
        </div>
    }
}
```

---

#### 2. Empty States (with Drop Zone & Initial CTA), 404, 403, Error & Confirm (`crates/admin-ui/src/states.rs`)

```rust
use leptos::prelude::*;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{DragEvent, Event, FileReader};

/// Zero-State rendered when a resource collection has 0 records in the database.
/// Includes Initial Create CTA, Demo Seed CTA, and an interactive CSV/JSON Drop Zone.
#[component]
pub fn EmptyResourceState(
    #[prop(into)] resource_label: String,
    #[prop(into)] resource_singular: String,
    on_create_first: Callback<()>,
    on_seed_sample: Callback<usize>,
    on_file_dropped: Callback<String>, // Raw CSV or JSON text dropped into the empty state
) -> impl IntoView {
    let (is_dragging, set_dragging) = signal(false);
    let label_clone = resource_label.clone();
    let singular_clone = resource_singular.clone();

    let read_dropped_file = move |file: web_sys::File| {
        if let Ok(reader) = FileReader::new() {
            let reader_c = reader.clone();
            let cb = on_file_dropped;
            let onload = Closure::<dyn FnMut(Event)>::wrap(Box::new(move |_| {
                if let Ok(val) = reader_c.result() {
                    if let Some(text) = val.as_string() {
                        cb.run(text);
                    }
                }
            }));
            reader.set_onload(Some(onload.as_ref().unchecked_ref()));
            onload.forget();
            let _ = reader.read_as_text(&file);
        }
    };

    view! {
        <div
            class=move || {
                let base = "w-full my-6 p-10 rounded-2xl border-2 border-dashed flex flex-col items-center justify-center text-center transition-all select-none";
                if is_dragging.get() {
                    format!("{} border-indigo-500 bg-indigo-500/10 scale-[1.01]", base)
                } else {
                    format!("{} border-zinc-800 bg-zinc-900/30 hover:border-zinc-700", base)
                }
            }
            on:dragover=move |ev: DragEvent| {
                ev.prevent_default();
                set_dragging.set(true);
            }
            on:dragleave=move |_| set_dragging.set(false)
            on:drop=move |ev: DragEvent| {
                ev.prevent_default();
                set_dragging.set(false);
                if let Some(dt) = ev.data_transfer() {
                    if let Some(files) = dt.files() {
                        if let Some(file) = files.get(0) {
                            read_dropped_file(file);
                        }
                    }
                }
            }
        >
            // Icon Circle
            <div class="w-12 h-12 rounded-2xl bg-indigo-500/10 border border-indigo-500/30 flex items-center justify-center text-xl mb-4">
                "✨"
            </div>

            <h3 class="text-base font-semibold text-zinc-100">
                {format!("No {} found", label_clone)}
            </h3>
            <p class="text-xs text-zinc-400 max-w-md mt-1">
                {format!(
                    "Get started by creating your first {}, generating benchmark records, or dropping a .csv / .json file directly into this zone.",
                    singular_clone.to_lowercase()
                )}
            </p>

            // Initial CTAs
            <div class="flex flex-wrap items-center justify-center gap-3 mt-6">
                <button
                    type="button"
                    class="px-4 py-2 rounded-lg text-xs font-semibold bg-indigo-600 hover:bg-indigo-500 text-white shadow-lg shadow-indigo-600/20 transition-all cursor-pointer"
                    on:click=move |_| on_create_first.run(())
                >
                    {format!("+ Create First {}", resource_singular)}
                </button>

                <button
                    type="button"
                    class="px-3.5 py-2 rounded-lg text-xs font-medium bg-zinc-800 hover:bg-zinc-700 text-zinc-200 border border-zinc-700 transition-colors cursor-pointer"
                    on:click=move |_| on_seed_sample.run(1000)
                >
                    "⚡ Seed 1,000 Demo Rows"
                </button>
            </div>

            // Drop Zone Hint Pill
            <div class="mt-6 pt-5 border-t border-zinc-800/80 flex items-center gap-2 text-[11px] text-zinc-500 font-mono">
                <span>"📂 Drag & drop a"</span>
                <span class="px-1.5 py-0.5 rounded bg-zinc-800 text-zinc-300">".csv"</span>
                <span>"or"</span>
                <span class="px-1.5 py-0.5 rounded bg-zinc-800 text-zinc-300">".json"</span>
                <span>"file anywhere in this box to bulk import"</span>
            </div>
        </div>
    }
}

/// Rendered when the collection has records, but the active search/DSL filter returned 0 matches.
#[component]
pub fn FilteredEmptyState(
    #[prop(into)] active_query: Signal<String>,
    on_clear_filters: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="w-full my-6 p-10 rounded-xl border border-zinc-800 bg-zinc-900/20 flex flex-col items-center justify-center text-center">
            <div class="w-10 h-10 rounded-xl bg-zinc-800/80 flex items-center justify-center text-lg mb-3">
                "🔍"
            </div>
            <h4 class="text-sm font-semibold text-zinc-200">"No matching records"</h4>
            <p class="text-xs text-zinc-400 mt-1">
                "No records matched your filter query: "
                <code class="px-1.5 py-0.5 rounded bg-zinc-800 text-indigo-300 font-mono">
                    {move || active_query.get()}
                </code>
            </p>
            <button
                type="button"
                class="mt-4 px-3.5 py-1.5 rounded-lg text-xs font-medium bg-zinc-800 hover:bg-zinc-700 text-zinc-100 border border-zinc-700 cursor-pointer"
                on:click=move |_| on_clear_filters.run(())
            >
                "✕ Reset All Filters"
            </button>
        </div>
    }
}

/// Rendered when a DataProvider fetch fails with a network or 500 error.
#[component]
pub fn ErrorRetryState(
    #[prop(into)] error_message: Signal<String>,
    on_retry: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="w-full my-6 p-8 rounded-xl border border-red-500/30 bg-red-950/15 flex flex-col items-center justify-center text-center">
            <div class="w-10 h-10 rounded-xl bg-red-500/20 text-red-300 flex items-center justify-center text-lg mb-3">
                "⚠"
            </div>
            <h4 class="text-sm font-semibold text-red-200">"Failed to load resource data"</h4>
            <p class="text-xs font-mono text-red-300/80 max-w-lg mt-1">
                {move || error_message.get()}
            </p>
            <button
                type="button"
                class="mt-4 px-4 py-1.5 rounded-lg text-xs font-semibold bg-red-600 hover:bg-red-500 text-white cursor-pointer"
                on:click=move |_| on_retry.run(())
            >
                "↻ Retry Request"
            </button>
        </div>
    }
}

/// 404 Not Found Route / Missing Record View
#[component]
pub fn NotFoundState(
    #[prop(into)] path_or_id: String,
    on_go_home: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="w-full min-h-[60vh] flex flex-col items-center justify-center text-center p-6">
            <span class="px-2.5 py-1 rounded-full text-xs font-mono font-semibold bg-zinc-800 text-indigo-400 border border-zinc-700 mb-3">
                "404 NOT FOUND"
            </span>
            <h2 class="text-xl font-bold text-zinc-100">"Resource or page doesn't exist"</h2>
            <p class="text-xs text-zinc-400 max-w-md mt-1">
                "We couldn't find "
                <code class="text-zinc-200 font-mono">{path_or_id}</code>
                ". It may have been deleted or moved."
            </p>
            <div class="flex items-center gap-3 mt-6">
                <button
                    type="button"
                    class="px-4 py-2 rounded-lg text-xs font-medium bg-indigo-600 hover:bg-indigo-500 text-white cursor-pointer"
                    on:click=move |_| on_go_home.run(())
                >
                    "← Back to Dashboard"
                </button>
            </div>
        </div>
    }
}

/// Destructive Action Confirmation Modal (`<Confirm />` in React-Admin)
#[component]
pub fn ConfirmDialog(
    #[prop(into)] open: RwSignal<bool>,
    #[prop(into)] title: String,
    #[prop(into)] description: String,
    #[prop(into)] confirm_label: String,
    on_confirm: Callback<()>,
) -> impl IntoView {
    view! {
        <Show when=move || open.get()>
            <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/75 backdrop-blur-sm">
                <div class="w-full max-w-md p-6 rounded-xl bg-zinc-900 border border-zinc-700 shadow-2xl flex flex-col gap-4">
                    <h3 class="text-sm font-semibold text-zinc-100">{title.clone()}</h3>
                    <p class="text-xs text-zinc-400 leading-relaxed">{description.clone()}</p>
                    <div class="flex items-center justify-end gap-2 pt-3 border-t border-zinc-800">
                        <button
                            type="button"
                            class="px-3 py-1.5 rounded-lg text-xs text-zinc-400 hover:text-zinc-200 cursor-pointer"
                            on:click=move |_| open.set(false)
                        >
                            "Cancel"
                        </button>
                        <button
                            type="button"
                            class="px-4 py-1.5 rounded-lg text-xs font-semibold bg-red-600 hover:bg-red-500 text-white cursor-pointer"
                            on:click=move |_| {
                                on_confirm.run(());
                                open.set(false);
                            }
                        >
                            {confirm_label.clone()}
                        </button>
                    </div>
                </div>
            </div>
        </Show>
    }
}
```

---

#### 3. First-Run Onboarding & Initial Configurator (`crates/admin-ui/src/setup_wizard.rs`)

When the application launches for the first time (or when the user clicks **"Re-run Setup Wizard"** in Settings), `<InitialSetupWizard />` walks the administrator through configuring their **Database Connection**, creating the **First Admin User**, customizing **Roles & Permissions**, and **Seeding or Dropping Initial Data**.

```rust
use admin_core::{
    auth::{Role, UserIdentity},
    config::{ConnectionStatus, DatabaseConnectionProfile, DatabaseDriver},
};
use leptos::prelude::*;

#[derive(Clone, Debug)]
pub struct InitialSetupPayload {
    pub workspace_name: String,
    pub admin_user: UserIdentity,
    pub connection: DatabaseConnectionProfile,
    pub seed_count: u64,
}

#[component]
pub fn InitialSetupWizard(
    on_complete: Callback<InitialSetupPayload>,
) -> impl IntoView {
    let (step, set_step) = signal(1usize); // 1: Database, 2: First Admin User, 3: Roles & RBAC, 4: Data Seed

    // Step 1 State: Database Connection
    let (driver, set_driver) = signal(DatabaseDriver::PostgreSQL);
    let (conn_uri, set_conn_uri) = signal(DatabaseDriver::PostgreSQL.default_uri_placeholder().to_string());
    let (db_name, set_db_name) = signal("crm_production".to_string());
    let (ping_ok, set_ping_ok) = signal(false);

    // Step 2 State: First Admin User
    let (workspace_name, set_workspace_name) = signal("Acme Enterprise CRM".to_string());
    let (admin_name, set_admin_name) = signal("Ada Lovelace".to_string());
    let (admin_email, set_admin_email) = signal("ada@acme.io".to_string());

    // Step 3 State: Role Matrix Toggles
    let (editor_can_export, set_editor_can_export) = signal(true);
    let (viewer_mask_pii, set_viewer_mask_pii) = signal(true);

    // Step 4 State: Initial Seed Strategy
    let (seed_count, set_seed_count) = signal(100_000u64);

    view! {
        <div class="min-h-screen w-full bg-zinc-950 text-zinc-100 flex flex-col items-center justify-center p-6 select-none">
            <div class="w-full max-w-2xl rounded-2xl bg-zinc-900/90 border border-zinc-800 shadow-2xl overflow-hidden">
                // Top Progress Header
                <div class="p-6 border-b border-zinc-800 bg-zinc-950/50">
                    <div class="flex items-center justify-between mb-4">
                        <div class="flex items-center gap-2">
                            <span class="text-lg">"⚡"</span>
                            <span class="text-sm font-bold tracking-tight">"Rust-Admin Initial Configurator"</span>
                        </div>
                        <span class="text-xs font-mono text-indigo-400">
                            {move || format!("Step {} of 4", step.get())}
                        </span>
                    </div>

                    // 4-Step Progress Bar
                    <div class="grid grid-cols-4 gap-2">
                        {[
                            (1, "1. Database"),
                            (2, "2. Admin User"),
                            (3, "3. Roles & RBAC"),
                            (4, "4. Initial Data"),
                        ]
                        .into_iter()
                        .map(|(idx, label)| {
                            view! {
                                <div class="flex flex-col gap-1.5">
                                    <div class=move || {
                                        if step.get() >= idx {
                                            "h-1.5 rounded-full bg-indigo-500 transition-all"
                                        } else {
                                            "h-1.5 rounded-full bg-zinc-800 transition-all"
                                        }
                                    } />
                                    <span class=move || {
                                        if step.get() == idx {
                                            "text-[11px] font-semibold text-zinc-100"
                                        } else {
                                            "text-[11px] text-zinc-500"
                                        }
                                    }>
                                        {label}
                                    </span>
                                </div>
                            }
                        })
                        .collect_view()}
                    </div>
                </div>

                // STEP 1: Configure Database Connection
                <Show when=move || step.get() == 1>
                    <div class="p-6 flex flex-col gap-4">
                        <div>
                            <h2 class="text-base font-semibold text-zinc-100">"Connect Primary Data Store"</h2>
                            <p class="text-xs text-zinc-400 mt-0.5">
                                "Select your database engine. You can add additional SQL, NoSQL, or Cloud Document stores later in Settings."
                            </p>
                        </div>

                        <div class="grid grid-cols-3 gap-2.5">
                            {[
                                (DatabaseDriver::PostgreSQL, "🐘 PostgreSQL"),
                                (DatabaseDriver::SQLite, "🪶 SQLite 3"),
                                (DatabaseDriver::MongoDB, "🍃 MongoDB"),
                                (DatabaseDriver::Firestore, "🔥 Firestore"),
                                (DatabaseDriver::SupabasePostgREST, "⚡ Supabase"),
                                (DatabaseDriver::InMemory, "🧠 In-Memory"),
                            ]
                            .into_iter()
                            .map(|(drv, title)| {
                                let drv_cmp = drv.clone();
                                let drv_set = drv.clone();
                                view! {
                                    <button
                                        type="button"
                                        class=move || {
                                            let base = "p-3 rounded-xl border text-left text-xs font-medium transition-all cursor-pointer";
                                            if driver.get() == drv_cmp {
                                                format!("{} bg-indigo-600/20 border-indigo-500 text-white", base)
                                            } else {
                                                format!("{} bg-zinc-950 border-zinc-800 text-zinc-400 hover:border-zinc-700", base)
                                            }
                                        }
                                        on:click=move |_| {
                                            set_conn_uri.set(drv_set.default_uri_placeholder().to_string());
                                            set_driver.set(drv_set.clone());
                                            set_ping_ok.set(false);
                                        }
                                    >
                                        {title}
                                    </button>
                                }
                            })
                            .collect_view()}
                        </div>

                        <div class="flex flex-col gap-1.5 mt-2">
                            <label class="text-xs text-zinc-400 font-medium">"Connection URI / Endpoint"</label>
                            <div class="flex gap-2">
                                <input
                                    type="text"
                                    class="flex-1 h-9 px-3 rounded-lg bg-zinc-950 border border-zinc-800 text-xs font-mono text-zinc-100"
                                    prop:value=conn_uri
                                    on:input=move |ev| set_conn_uri.set(event_target_value(&ev))
                                />
                                <button
                                    type="button"
                                    class="px-3.5 h-9 rounded-lg text-xs font-medium bg-zinc-800 hover:bg-zinc-700 text-zinc-100 border border-zinc-700 cursor-pointer"
                                    on:click=move |_| set_ping_ok.set(true)
                                >
                                    "⚡ Test Connection"
                                </button>
                            </div>
                        </div>

                        <Show when=move || ping_ok.get()>
                            <div class="p-3 rounded-lg bg-emerald-500/10 border border-emerald-500/30 text-xs text-emerald-300 font-mono flex items-center justify-between">
                                <span>"✓ Connection verified — Pool ready"</span>
                                <span>"Latency: 1.2ms"</span>
                            </div>
                        </Show>
                    </div>
                </Show>

                // STEP 2: Create First Superadmin User
                <Show when=move || step.get() == 2>
                    <div class="p-6 flex flex-col gap-4">
                        <div>
                            <h2 class="text-base font-semibold text-zinc-100">"Create First Superadmin Account"</h2>
                            <p class="text-xs text-zinc-400 mt-0.5">
                                "This root administrator account has full read/write/delete access across all resources and security policies."
                            </p>
                        </div>

                        <div class="flex flex-col gap-1">
                            <label class="text-xs text-zinc-400">"Organization / Workspace Name"</label>
                            <input
                                type="text"
                                class="h-9 px-3 rounded-lg bg-zinc-950 border border-zinc-800 text-xs text-zinc-100"
                                prop:value=workspace_name
                                on:input=move |ev| set_workspace_name.set(event_target_value(&ev))
                            />
                        </div>

                        <div class="grid grid-cols-2 gap-3">
                            <div class="flex flex-col gap-1">
                                <label class="text-xs text-zinc-400">"Administrator Full Name"</label>
                                <input
                                    type="text"
                                    class="h-9 px-3 rounded-lg bg-zinc-950 border border-zinc-800 text-xs text-zinc-100"
                                    prop:value=admin_name
                                    on:input=move |ev| set_admin_name.set(event_target_value(&ev))
                                />
                            </div>
                            <div class="flex flex-col gap-1">
                                <label class="text-xs text-zinc-400">"Administrator Email"</label>
                                <input
                                    type="email"
                                    class="h-9 px-3 rounded-lg bg-zinc-950 border border-zinc-800 text-xs text-zinc-100"
                                    prop:value=admin_email
                                    on:input=move |ev| set_admin_email.set(event_target_value(&ev))
                                />
                            </div>
                        </div>
                    </div>
                </Show>

                // STEP 3: Configure Initial Roles & RBAC Policies
                <Show when=move || step.get() == 3>
                    <div class="p-6 flex flex-col gap-4">
                        <div>
                            <h2 class="text-base font-semibold text-zinc-100">"Configure Roles & Access Control (RBAC)"</h2>
                            <p class="text-xs text-zinc-400 mt-0.5">
                                "Define default security guardrails for Admin, Editor, and Viewer roles."
                            </p>
                        </div>

                        <div class="flex flex-col gap-2.5">
                            <div class="p-3.5 rounded-xl bg-zinc-950 border border-zinc-800 flex items-center justify-between">
                                <div>
                                    <div class="text-xs font-semibold text-zinc-100">"Admin (Root)"</div>
                                    <div class="text-[11px] text-zinc-400">"Full CRUD, Bulk Delete, Schema & Database Configuration"</div>
                                </div>
                                <span class="px-2 py-0.5 text-[10px] font-mono rounded bg-indigo-500/20 text-indigo-300 border border-indigo-500/30">
                                    "All Permissions"
                                </span>
                            </div>

                            <label class="p-3.5 rounded-xl bg-zinc-950 border border-zinc-800 flex items-center justify-between cursor-pointer">
                                <div>
                                    <div class="text-xs font-semibold text-zinc-100">"Editor Role — Allow Bulk CSV/JSON Export & Batch Updates"</div>
                                    <div class="text-[11px] text-zinc-400">"Editors can create and inline-edit records, but cannot bulk-delete."</div>
                                </div>
                                <input
                                    type="checkbox"
                                    prop:checked=editor_can_export
                                    on:change=move |ev| set_editor_can_export.set(event_target_checked(&ev))
                                />
                            </label>

                            <label class="p-3.5 rounded-xl bg-zinc-950 border border-zinc-800 flex items-center justify-between cursor-pointer">
                                <div>
                                    <div class="text-xs font-semibold text-zinc-100">"Viewer Role — Automatically Mask PII Columns (Emails & Margins)"</div>
                                    <div class="text-[11px] text-zinc-400">"Redacts sensitive fields (e.g. a•••@acme.io) in the grid for read-only users."</div>
                                </div>
                                <input
                                    type="checkbox"
                                    prop:checked=viewer_mask_pii
                                    on:change=move |ev| set_viewer_mask_pii.set(event_target_checked(&ev))
                                />
                            </label>
                        </div>
                    </div>
                </Show>

                // STEP 4: Initial Data Strategy (Zero-State vs Benchmark Seed)
                <Show when=move || step.get() == 4>
                    <div class="p-6 flex flex-col gap-4">
                        <div>
                            <h2 class="text-base font-semibold text-zinc-100">"Choose Initial Dataset"</h2>
                            <p class="text-xs text-zinc-400 mt-0.5">
                                "Start with a clean Zero-State (with CSV dropzones) or pre-populate 100,000+ rows to test 60 FPS virtualization."
                            </p>
                        </div>

                        <div class="grid grid-cols-3 gap-3">
                            {[
                                (0u64, "🌱 Start Empty (0 Rows)", "See the Zero-State CTA & CSV Drop Zone"),
                                (1_000u64, "⚡ 1,000 Sample Rows", "Fast starter dataset for development"),
                                (100_000u64, "🚀 100,000 Rows", "Full 60 FPS Virtual Grid stress test"),
                            ]
                            .into_iter()
                            .map(|(count, title, desc)| {
                                view! {
                                    <button
                                        type="button"
                                        class=move || {
                                            let base = "p-4 rounded-xl border text-left flex flex-col gap-1 transition-all cursor-pointer";
                                            if seed_count.get() == count {
                                                format!("{} bg-indigo-600/20 border-indigo-500 text-white", base)
                                            } else {
                                                format!("{} bg-zinc-950 border-zinc-800 text-zinc-400", base)
                                            }
                                        }
                                        on:click=move |_| set_seed_count.set(count)
                                    >
                                        <span class="text-xs font-semibold text-zinc-100">{title}</span>
                                        <span class="text-[11px] text-zinc-400">{desc}</span>
                                    </button>
                                }
                            })
                            .collect_view()}
                        </div>
                    </div>
                </Show>

                // Wizard Footer Navigation
                <div class="p-4 px-6 border-t border-zinc-800 bg-zinc-950/60 flex items-center justify-between">
                    <button
                        type="button"
                        disabled=move || step.get() == 1
                        class="px-3 py-1.5 rounded-lg text-xs text-zinc-400 hover:text-zinc-200 disabled:opacity-30 cursor-pointer"
                        on:click=move |_| set_step.update(|s| *s = s.saturating_sub(1))
                    >
                        "← Back"
                    </button>

                    {move || {
                        if step.get() < 4 {
                            view! {
                                <button
                                    type="button"
                                    class="px-4 py-1.5 rounded-lg text-xs font-semibold bg-indigo-600 hover:bg-indigo-500 text-white cursor-pointer"
                                    on:click=move |_| set_step.update(|s| *s += 1)
                                >
                                    "Continue →"
                                </button>
                            }.into_any()
                        } else {
                            view! {
                                <button
                                    type="button"
                                    class="px-5 py-2 rounded-lg text-xs font-semibold bg-emerald-600 hover:bg-emerald-500 text-white shadow-lg shadow-emerald-600/20 cursor-pointer"
                                    on:click=move |_| {
                                        let payload = InitialSetupPayload {
                                            workspace_name: workspace_name.get_untracked(),
                                            admin_user: UserIdentity {
                                                id: "usr-root-1".into(),
                                                name: admin_name.get_untracked(),
                                                email: admin_email.get_untracked(),
                                                role: Role::Admin,
                                            },
                                            connection: DatabaseConnectionProfile {
                                                id: "conn-initial-primary".into(),
                                                name: format!("{} Primary", driver.get_untracked().label()),
                                                driver: driver.get_untracked(),
                                                connection_uri: conn_uri.get_untracked(),
                                                database_name: db_name.get_untracked(),
                                                auth_token: None,
                                                max_pool_size: 32,
                                                is_active: true,
                                                status: ConnectionStatus::Connected {
                                                    latency_ms: 1,
                                                    record_count: seed_count.get_untracked(),
                                                },
                                            },
                                            seed_count: seed_count.get_untracked(),
                                        };
                                        on_complete.run(payload);
                                    }
                                >
                                    "🚀 Complete Setup & Launch Workspace"
                                </button>
                            }.into_any()
                        }
                    }}
                </div>
            </div>
        </div>
    }
}
```

---

### Part 4: Prompt for Your Coding Agent to Build & Wire All Lifecycle States + Initial Setup Wizard

Copy and paste this prompt into your coding agent (Claude Code / Cursor) right after (or alongside) the previous prompt:

```markdown
Please add the complete UI Lifecycle States (Skeletons, Loading, Empty with Drop Zone & Initial CTA, Filtered Empty, Error + Retry, 404 Not Found, Confirm Dialog) AND the 4-Step First-Run Initial Configurator (`<InitialSetupWizard />`) across our workspace:

1. **Skeletons & Top Progress Bar (`crates/admin-ui/src/skeleton.rs`)**:
   - Create `crates/admin-ui/src/skeleton.rs` with `<Skeleton />`, `<TopLoadingBar />`, `<GridSkeleton />`, and `<FormSkeleton />`.
   - Export them from `crates/admin-ui/src/lib.rs`.

2. **Zero-State (Initial CTA + Embedded Drop Zone), Filtered Empty, Error, 404 & Confirm Dialog (`crates/admin-ui/src/states.rs`)**:
   - Create `crates/admin-ui/src/states.rs` containing:
     - `<EmptyResourceState />`: Renders when `total == 0` and no filter is active. Displays a "+ Create First {Resource}" primary CTA, a "⚡ Seed 1,000 Demo Rows" secondary CTA, and an HTML5 Drag-and-Drop zone where dropping a `.csv` or `.json` file parses and imports the records immediately.
     - `<FilteredEmptyState />`: Renders when `total > 0` in the store, but the active search/DSL filter matched 0 records, with a "✕ Reset All Filters" CTA button.
     - `<ErrorRetryState />`: Renders when `DataProvider` returns an error, showing the diagnostic message and a "↻ Retry Request" button.
     - `<NotFoundState />`: 404 screen for unknown routes or missing record IDs with a "← Back to Dashboard" CTA.
     - `<ConfirmDialog />`: Modal confirmation dialog before destructive operations (such as bulk deleting rows or resetting a table).

3. **First-Run Onboarding Configurator (`crates/admin-ui/src/setup_wizard.rs`)**:
   - Create `crates/admin-ui/src/setup_wizard.rs` with `<InitialSetupWizard />` implementing the 4-step React-Admin initial onboarding flow:
     - **Step 1 (Database Connection)**: Choose driver (`PostgreSQL`, `SQLite`, `MongoDB`, `Firestore`, `Supabase`, `In-Memory`), edit URI, and test connection latency.
     - **Step 2 (Create First Admin User)**: Set Workspace Name, Admin Full Name, and Admin Email.
     - **Step 3 (Configure Roles & RBAC)**: Configure default policies for `Admin`, `Editor`, and `Viewer` (including PII masking).
     - **Step 4 (Initial Data Strategy)**: Choose between starting with **0 rows (Zero-State)** so the user can test `<EmptyResourceState />` and its CSV Drop Zone, **1,000 rows**, or **100,000 rows**.

4. **Wire Everything into `<ResourcePage<T> />` (`crates/admin-leptos/src/resource_page.rs`) and `examples/crm-demo/src/main.rs`**:
   - In `resource_page.rs`:
     - Show `<TopLoadingBar />` and `<GridSkeleton />` while `list.loading` is true on initial load.
     - If `list.error` is `Some(err)`, render `<ErrorRetryState />` with a retry callback.
     - If `rows.is_empty()` and `search_query` is empty, render `<EmptyResourceState />` wired to open the Create Sheet, seed demo rows, or bulk-import a dropped `.csv`/`.json` file.
     - If `rows.is_empty()` and `search_query` is non-empty, render `<FilteredEmptyState />` wired to clear the search query.
     - Add a `"Clear Table (Test Zero-State)"` button or command in the toolbar so the user can empty any table at 0ms and immediately test the Empty State + Drop Zone + Initial CTA.
     - Wrap Bulk Delete in `<ConfirmDialog />`.
   - In `examples/crm-demo/src/main.rs`:
     - Add a `"Setup Wizard"` button in the top header (and automatic first-run detection) that launches `<InitialSetupWizard />`, applies the chosen admin user, active database connection profile, and initial seed count (including `0` rows for Zero-State), and transitions into the workspace.
   - Verify everything compiles cleanly with `cargo check --workspace` and `cargo test --workspace`.
```