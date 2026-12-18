//! Workspace settings panel: database connections and workspace preferences
//! beyond the first-run setup wizard.
//!
//! Two tabs, each backed by real state:
//!
//! * **Database connections** — lists the server's profiles, runs a real
//!   `SELECT 1` probe on *Test*, swaps the live backend on *Activate*, and
//!   registers a new profile through `POST /api/_admin/connections`. A failed
//!   switch restores the previous backend on the server; the panel re-reads
//!   `/api/_admin/setup` afterwards so the active flag stays truthful.
//! * **Workspace preferences** — the theme configurator (color mode
//!   light/dark/system, accent, surface preset, corner radius, font scale,
//!   JSON import/export) plus density, mutation mode, realtime SSE and
//!   locale. Every change persists to `localStorage`
//!   ([`crate::preferences`]) and applies live through `--ra-*` tokens
//!   ([`crate::theme::apply_preferences`]).
//!
//! The panel itself is styled exclusively with the semantic Tailwind tokens
//! (`surface`, `panel`, `line`, `ink`, `subtle`, `accent`, `positive`,
//! `warning`, `danger`) mapped to CSS custom properties in the host app's
//! `input.css` / `tailwind.config.js` — no literal `zinc-*` classes.

use admin_core::config::{
    ConnectionStatus, DatabaseConnectionProfile, DatabaseDriver, GridDensity, MutationMode,
};
use admin_core::i18n::Locale;
use admin_core::theme::{Accent, SurfacePreset, ThemeExport, ThemeMode};
use admin_core::{Role, WorkspacePreferences};
use leptos::prelude::*;

use crate::admin_client::{AddConnectionRequest, AdminClient, SetupStatus};
use crate::preferences::persist_preferences;
use crate::setup_wizard::{refresh_for, RefreshGeneration};
use crate::theme::apply_preferences;

const TABS: [&str; 2] = ["Database connections", "Workspace preferences"];

/// Semantic button classes built from the `--ra-*` design tokens.
const BTN: &str = "inline-flex h-8 cursor-pointer items-center justify-center gap-1.5 rounded-[var(--ra-radius)] px-3 text-xs font-medium transition-colors disabled:pointer-events-none disabled:opacity-50";
const BTN_PRIMARY: &str = "bg-accent text-accent-fg hover:bg-accent-hover";
const BTN_OUTLINE: &str = "border border-line bg-panel text-ink hover:bg-line/40";
const CARD: &str = "rounded-[var(--ra-radius)] border border-line bg-panel p-4";
const FIELD: &str = "h-9 w-full rounded-[var(--ra-radius)] border border-line bg-panel px-3 text-sm text-ink placeholder:text-subtle focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-accent";

/// Tone + human text for a connection's current status.
pub(crate) fn connection_summary(profile: &DatabaseConnectionProfile) -> (&'static str, String) {
    match &profile.status {
        ConnectionStatus::Connected {
            latency_ms,
            record_count,
        } => (
            "positive",
            format!("connected · {latency_ms}ms · {record_count} rows"),
        ),
        ConnectionStatus::Disconnected => ("subtle", "not tested".to_string()),
        ConnectionStatus::Error(error) => ("danger", format!("error: {error}")),
    }
}

/// Why an administrator cannot manage connections right now, if so.
///
/// Unlike the wizard's helper this never points at "step 1": the settings panel
/// is its own page, so it sends the user to Setup instead.
pub(crate) fn connection_gate_message(status: Option<&SetupStatus>) -> Option<String> {
    let status = status?;
    if status.mode != "session" {
        return None;
    }
    if status.authenticated && status.role == Some(Role::Admin) {
        return None;
    }
    if status.setup_required {
        Some(
            "Create the first administrator on the Setup page before you manage database connections."
                .to_string(),
        )
    } else if !status.authenticated {
        Some("Sign in as an administrator before you manage database connections.".to_string())
    } else {
        Some("Administrator access is required to manage database connections.".to_string())
    }
}

/// Validates and applies an accent choice to a copy of the preferences.
pub(crate) fn with_accent(
    preferences: &WorkspacePreferences,
    accent_id: &str,
) -> Option<WorkspacePreferences> {
    let accent = Accent::from_id(accent_id)?;
    let mut next = preferences.clone();
    next.accent_color = accent.id().to_string();
    Some(next)
}

/// Validates and applies a surface preset choice to a copy of the preferences.
pub(crate) fn with_preset(
    preferences: &WorkspacePreferences,
    preset_id: &str,
) -> Option<WorkspacePreferences> {
    let preset = SurfacePreset::from_id(preset_id)?;
    let mut next = preferences.clone();
    next.theme_preset = preset.id().to_string();
    Some(next)
}

/// Serialises the theme half of the preferences as portable JSON — what the
/// configurator's Export button writes to the textarea.
pub(crate) fn export_theme_json(preferences: &WorkspacePreferences) -> String {
    let snapshot = ThemeExport::from_theme(&preferences.theme(), preferences.theme_mode());
    serde_json::to_string_pretty(&snapshot).unwrap_or_default()
}

/// Parses an imported theme JSON snapshot onto a copy of the preferences.
/// Unknown ids and malformed JSON return a human error; unrelated settings
/// (density, locale, …) are left untouched.
pub(crate) fn import_theme_json(
    preferences: &WorkspacePreferences,
    json: &str,
) -> Result<WorkspacePreferences, String> {
    let snapshot: ThemeExport =
        serde_json::from_str(json).map_err(|error| format!("invalid JSON: {error}"))?;
    let (theme, mode) = snapshot.to_theme()?;
    let mut next = preferences.clone();
    next.accent_color = theme.accent.id().to_string();
    next.theme_radius_px = theme.radius_px;
    next.theme_font_scale_pct = theme.font_scale_pct;
    next.theme_preset = theme.preset.id().to_string();
    next.theme_mode = mode.id().to_string();
    Ok(next)
}

#[allow(clippy::too_many_lines)]
pub fn settings_panel(client: AdminClient) -> impl IntoView {
    let client = StoredValue::new(client);
    let tab = RwSignal::new(0usize);
    let status = RwSignal::new(Option::<SetupStatus>::None);
    let status_gen = RwSignal::new(RefreshGeneration::default());
    let busy = RwSignal::new(false);
    let message = RwSignal::new(Option::<(bool, String)>::None);

    // ---- Preferences state -------------------------------------------------
    let i18n = crate::i18n::try_use_i18n();
    // Same session-aware base the controls commit against: a remount after
    // a rejected write shows the applied theme, not the stale stored one.
    // A read, not a save — observe (never reconcile) so merely opening
    // Settings cannot retire a pending grid edit; it agrees with Export.
    let initial_preferences = crate::preferences::observe_base();
    apply_preferences(&initial_preferences);
    let preferences = RwSignal::new(initial_preferences);
    // Set by the Locale select when the user *chooses* a language, consumed
    // by `persist`: the save must apply an explicit choice even when storage
    // already holds that value, and must never apply a locale adopted from
    // another tab on an unrelated save.
    let explicit_locale = RwSignal::new(Option::<String>::None);

    // Keep the Locale select aligned if the user switches language from the
    // header `<LocalesMenuButton />` while this panel stays mounted. Mirror
    // unpersisted controllers too so the select and "Reset to defaults" stay in
    // sync with the active preview locale; the save path below keeps preview
    // locales out of browser storage.
    if let Some(controller) = i18n {
        Effect::new(move |_| {
            let active_id = controller.locale.get().id();
            let differs = preferences
                .try_with_untracked(|prefs| prefs.locale != active_id)
                .unwrap_or(false);
            if differs {
                let _ = preferences.try_update(|prefs| {
                    prefs.locale = active_id.to_string();
                });
            }
        });
    }

    // Keep the mode selector in sync with mode changes made outside this
    // panel (the shell theme button): watch the root class and re-read the
    // *applied* mode — not the DOM class — so `system` stays selected when
    // the OS flips the class underneath it.
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::closure::Closure;
        use wasm_bindgen::JsCast;
        if let Some(root) = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.document_element())
        {
            let preferences_signal = preferences;
            // `on_cleanup` requires `Send + Sync`, which a
            // `wasm_bindgen::Closure` cannot satisfy (the same constraint the
            // command palette documents): the callback therefore lives as long
            // as the page, and the disposer flips this flag first so a
            // disconnected, disposed panel's callback is a no-op — later class
            // changes never touch a stale panel, and repeated visits never
            // stack live callbacks.
            let alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            let alive_for_cleanup = alive.clone();
            let listener: Closure<dyn Fn(js_sys::Array)> =
                Closure::new(move |_records: js_sys::Array| {
                    if !alive.load(std::sync::atomic::Ordering::SeqCst) {
                        return;
                    }
                    // Refresh only the appearance fields, from the applied
                    // record: a shell toggle repaints preset/radius here too,
                    // while unrelated fields stay as the panel has them and
                    // the mode comes from the applied record (so `system`
                    // stays selected across an OS flip).
                    if let Some((mode, theme)) = crate::preferences::applied_theme() {
                        preferences_signal.update(|prefs| {
                            prefs.theme_mode = mode;
                            prefs.accent_color = theme.accent.id().to_string();
                            prefs.theme_radius_px = theme.radius_px;
                            prefs.theme_font_scale_pct = theme.font_scale_pct;
                            prefs.theme_preset = theme.preset.id().to_string();
                        });
                    }
                });
            match web_sys::MutationObserver::new(listener.as_ref().unchecked_ref()) {
                Ok(observer) => {
                    let options = web_sys::MutationObserverInit::new();
                    let filter = js_sys::Array::new();
                    filter.push(&"class".into());
                    // Token writes rewrite the inline palette without
                    // touching the class (System on a light host, a preset
                    // change): the style attribute carries those.
                    filter.push(&"style".into());
                    options.set_attributes(true);
                    options.set_attribute_filter(&filter);
                    let _ = observer.observe_with_options(&root, &options);
                    // Page-lifetime callback (see above); cleanup disconnects
                    // the observer and poisons the flag.
                    std::mem::forget(listener);
                    on_cleanup(move || {
                        let _ = observer.disconnect();
                        alive_for_cleanup.store(false, std::sync::atomic::Ordering::SeqCst);
                    });
                }
                // Setup failed: drop the callback now so nothing leaks.
                Err(_) => drop(listener),
            }
        }
    }

    let persist = move |mut next: WorkspacePreferences, is_reset: bool| {
        // The `<html class="dark">` toggle is the truth for dark mode: the
        // panel's dark-mode checkbox and the reset button set the class before
        // calling this, and a toggle from the command palette while the panel
        // is open is picked up here instead of being overwritten by a stale
        // copy of `preferences`.
        // The mode being committed is the truth for the legacy boolean: the
        // class is applied from it below, so deriving from the class here
        // would persist the previous mode's value.
        next.dark_mode = crate::theme::resolve_dark(next.theme_mode());
        // Compared against the fresh base (not the mounted snapshot) so an
        // adopted field another tab saved never masquerades as part of this
        // edit — that is what keeps a preview-only locale session-only.
        let previous = crate::preferences::commit_base();
        // Only an explicit choice from the Locale select counts as a locale
        // change: selecting `de-DE` when storage already holds `de-DE` must
        // still switch the controller, while an unrelated save that merely
        // adopts another tab's locale must not.
        let chosen = explicit_locale.get_untracked();
        explicit_locale.set(None);
        let locale_changed = chosen.as_deref() == Some(next.locale.as_str());
        let preview_only_locale = i18n.is_some_and(|controller| !controller.persists());
        let mut parsed_locale = None;
        let mut reset_locale_clamped = false;
        if let Some(controller) = i18n {
            if locale_changed || is_reset {
                if let Some(parsed) = Locale::from_id_or_language(&next.locale) {
                    if controller.set_locale_ephemeral(parsed) {
                        parsed_locale = Some(parsed);
                    } else if is_reset {
                        if let Some(supported) = controller.available().into_iter().next() {
                            if controller.set_locale_ephemeral(supported) {
                                parsed_locale = Some(supported);
                            }
                            next.locale = controller.current_untracked().id().to_string();
                            reset_locale_clamped = next.locale != parsed.id();
                        } else {
                            next.locale = controller.current_untracked().id().to_string();
                        }
                    } else {
                        next.locale = controller.current_untracked().id().to_string();
                    }
                }
            }
        }
        // Reset can clamp an unsupported stored locale to the
        // controller's fallback: mark that *accepted* locale so a rejected
        // write still retries it (the button's comparison saw the raw
        // defaults, which match the stored `en-US`, and marked nothing).
        // Preview-only locales never enter persistence, so no marker.
        if is_reset && !preview_only_locale && next.locale != previous.locale {
            let mut marker_base = next.clone();
            marker_base.locale = previous.locale.clone();
            crate::preferences::mark_pending(&marker_base, &next);
        }
        // Under `without_persistence()`, an explicit language change applies
        // only to the active session and must neither write to storage nor
        // report "Preferences saved.".
        let only_locale_changed = !is_reset && {
            let mut compared = previous.clone();
            compared.locale = next.locale.clone();
            compared == next
        };
        if preview_only_locale && locale_changed && only_locale_changed {
            apply_preferences(&next);
            preferences.set(next);
            let _ = message.try_set(Some((
                true,
                "Language updated for this session only (persistence is disabled).".to_string(),
            )));
            return;
        }
        let mut to_save = next.clone();
        let preserve_stored_locale = if preview_only_locale {
            true
        } else if is_reset {
            false
        } else {
            match i18n {
                Some(controller) => !locale_changed && controller.is_current_persisted(),
                None => !locale_changed,
            }
        };
        if preserve_stored_locale {
            // The session-aware committed locale — not a raw storage
            // read — so a pending Reset locale survives a theme-only
            // import (the raw key may still hold the unsupported value
            // the reset rejected).
            to_save.locale = previous.locale.clone();
        }
        // The displayed selection follows the *controller* — whichever
        // kind — so an unrelated save never flips the dropdown to a
        // locale the page is not actually showing, while the storage
        // payload above keeps the fresh base (another tab's saved locale
        // stays preserved).
        if let Some(controller) = i18n {
            next.locale = controller.current_untracked().id().to_string();
        }
        apply_preferences(&next);
        preferences.set(next);
        let saved = persist_preferences(&to_save);
        if let Some(controller) = i18n.filter(crate::i18n::I18nController::persists) {
            if let Some(parsed) = parsed_locale.or_else(|| {
                (!preserve_stored_locale)
                    .then(|| Locale::from_id_or_language(&to_save.locale))
                    .flatten()
            }) {
                controller.mark_persisted(parsed, saved);
            }
        }
        if saved {
            let note = if is_reset && preview_only_locale {
                "Preferences reset; language stays session-only while persistence is disabled."
            } else if is_reset && reset_locale_clamped {
                "Preferences reset; language set to the default supported locale."
            } else if preview_only_locale && locale_changed {
                "Preferences saved; language stays session-only while persistence is disabled."
            } else {
                "Preferences saved."
            };
            let _ = message.try_set(Some((true, note.to_string())));
        } else {
            let _ = message.try_set(Some((
                false,
                "Preferences applied for this session, but browser storage is unavailable — they will not survive a reload.".to_string(),
            )));
        }
    };

    // ---- Add-connection form state ----------------------------------------
    let new_name = RwSignal::new(String::new());
    let new_driver = RwSignal::new(DatabaseDriver::SQLite);
    let new_uri = RwSignal::new(String::new());
    let new_database = RwSignal::new(String::new());
    let new_pool_size = RwSignal::new("16".to_string());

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
                    let (_, detail) = connection_summary(&profile);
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

    let add_connection = move || {
        let name = new_name.get_untracked().trim().to_string();
        if name.is_empty() {
            message.set(Some((false, "Give the connection a name.".to_string())));
            return;
        }
        let driver = new_driver.get_untracked();
        let uri = new_uri.get_untracked().trim().to_string();
        if uri.is_empty() {
            message.set(Some((
                false,
                format!(
                    "Enter a connection URI, e.g. {}",
                    driver.default_uri_placeholder()
                ),
            )));
            return;
        }
        let request = AddConnectionRequest {
            name,
            driver: driver.key().to_string(),
            connection_uri: uri,
            database_name: new_database.get_untracked().trim().to_string(),
            max_pool_size: Some(
                new_pool_size
                    .get_untracked()
                    .trim()
                    .parse::<u32>()
                    .unwrap_or(16)
                    .max(1),
            ),
            auth_token: None,
        };
        let client = client.get_value();
        busy.set(true);
        leptos::task::spawn_local(async move {
            match client.add_connection(&request).await {
                Ok(profile) => {
                    message.set(Some((
                        true,
                        format!(
                            "Saved '{}' ({}). Test and activate it when you are ready.",
                            profile.name,
                            profile.driver.label()
                        ),
                    )));
                    new_name.set(String::new());
                    new_uri.set(String::new());
                    new_database.set(String::new());
                    let _ = refresh_for(&client, status, status_gen).await;
                }
                Err(error) => message.set(Some((false, error.to_string()))),
            }
            busy.set(false);
        });
    };

    view! {
        <section class="mx-auto w-full max-w-4xl space-y-4">
            <header class="space-y-1">
                <h1 class="text-lg font-semibold text-ink">"Workspace settings"</h1>
                <p class="text-xs text-subtle">
                    "Database connections and workspace preferences. Every action calls the server or persists to browser storage — nothing is a local preview."
                </p>
            </header>

            <nav class="flex flex-wrap items-center gap-1 border-b border-line pb-1 text-xs">
                {TABS
                    .into_iter()
                    .enumerate()
                    .map(|(index, label)| {
                        let is_current = move || tab.get() == index;
                        view! {
                            <button
                                type="button"
                                class=move || format!(
                                    "cursor-pointer rounded-[var(--ra-radius)] px-3 py-1.5 font-medium transition-colors {}",
                                    if is_current() {
                                        "bg-panel text-ink shadow-xs ring-1 ring-line"
                                    } else {
                                        "text-subtle hover:text-ink"
                                    },
                                )
                                on:click=move |_| tab.set(index)
                            >
                                {label}
                            </button>
                        }
                    })
                    .collect_view()}
            </nav>

            {move || message.get().map(|(ok, text)| {
                let class = if ok {
                    "rounded-[var(--ra-radius)] border border-positive/30 bg-positive/10 px-3 py-2 text-xs text-positive-text"
                } else {
                    "rounded-[var(--ra-radius)] border border-danger/30 bg-danger/10 px-3 py-2 text-xs text-danger-text"
                };
                view! { <p class=class>{text}</p> }
            })}

            {move || if tab.get() == 0 {
                connections_section(
                    status.get(),
                    busy.get(),
                    test_connection,
                    activate_connection,
                    new_name,
                    new_driver,
                    new_uri,
                    new_database,
                    new_pool_size,
                    Callback::new(move |_| add_connection()),
                )
                .into_any()
            } else {
                preferences_section(
                    preferences,
                    explicit_locale,
                    Callback::new(move |next: WorkspacePreferences| persist(next, false)),
                    Callback::new(move |_| persist(WorkspacePreferences::default(), true)),
                )
                .into_any()
            }}
        </section>
    }
}

#[allow(clippy::too_many_arguments)]
fn connections_section(
    status: Option<SetupStatus>,
    busy: bool,
    on_test: Callback<String>,
    on_activate: Callback<String>,
    new_name: RwSignal<String>,
    new_driver: RwSignal<DatabaseDriver>,
    new_uri: RwSignal<String>,
    new_database: RwSignal<String>,
    new_pool_size: RwSignal<String>,
    on_add: Callback<()>,
) -> impl IntoView {
    let gate = connection_gate_message(status.as_ref());
    let can_manage = status.is_some() && gate.is_none();
    let profiles = status
        .as_ref()
        .map(|status| status.database_connections.clone())
        .unwrap_or_default();
    let mode_line = status.as_ref().map(|status| {
        if status.mode == "session" {
            let who = status
                .role
                .map(|role| format!("signed in as {}", role.as_str()))
                .unwrap_or_else(|| "not signed in".to_string());
            format!("Server auth mode: session · {who}")
        } else {
            "Server auth mode: development-header (x-admin-role is trusted)".to_string()
        }
    });

    view! {
        <div class="space-y-4">
            {mode_line.map(|line| view! {
                <p class="font-mono text-[11px] text-subtle">{line}</p>
            })}

            {gate.map(|reason| view! {
                <p class="rounded-[var(--ra-radius)] border border-warning/30 bg-warning/10 px-3 py-2 text-xs text-warning">
                    {reason}
                </p>
            })}

            <div class="space-y-2">
                {profiles
                    .into_iter()
                    .map(|profile| connection_card(profile, busy, can_manage, on_test, on_activate))
                    .collect_view()}
            </div>

            <div class=CARD>
                <h2 class="text-sm font-semibold text-ink">"Add a connection profile"</h2>
                <p class="mt-1 text-xs text-subtle">
                    "Saving validates the URI scheme for the chosen driver. Profiles start inactive — run Test and Activate to use one."
                </p>
                <div class="mt-3 grid gap-3 sm:grid-cols-2">
                    <label class="space-y-1 text-xs">
                        <span class="text-subtle">"Name"</span>
                        <input
                            type="text"
                            class=FIELD
                            placeholder="Reporting SQLite"
                            prop:value=move || new_name.get()
                            on:input=move |event| new_name.set(event_target_value(&event))
                        />
                    </label>
                    <label class="space-y-1 text-xs">
                        <span class="text-subtle">"Driver"</span>
                        <select
                            class=FIELD
                            on:change=move |event| {
                                if let Some(driver) = DatabaseDriver::from_key(&event_target_value(&event)) {
                                    new_driver.set(driver);
                                }
                            }
                        >
                            {DatabaseDriver::ALL
                                .into_iter()
                                .map(|driver| {
                                    view! {
                                        <option
                                            value=driver.key()
                                            selected=move || new_driver.get() == driver
                                        >
                                            {driver.label()}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                    </label>
                    <label class="space-y-1 text-xs sm:col-span-2">
                        <span class="text-subtle">"Connection URI"</span>
                        <input
                            type="text"
                            class=FIELD
                            placeholder=move || new_driver.get().default_uri_placeholder().to_string()
                            prop:value=move || new_uri.get()
                            on:input=move |event| new_uri.set(event_target_value(&event))
                        />
                    </label>
                    <label class="space-y-1 text-xs">
                        <span class="text-subtle">"Database name (optional)"</span>
                        <input
                            type="text"
                            class=FIELD
                            placeholder="crm_prod"
                            prop:value=move || new_database.get()
                            on:input=move |event| new_database.set(event_target_value(&event))
                        />
                    </label>
                    <label class="space-y-1 text-xs">
                        <span class="text-subtle">"Max pool size"</span>
                        <input
                            type="number"
                            min="1"
                            class=FIELD
                            prop:value=move || new_pool_size.get()
                            on:input=move |event| new_pool_size.set(event_target_value(&event))
                        />
                    </label>
                </div>
                <p class="mt-2 text-[11px] text-warning">
                    {move || {
                        let driver = new_driver.get();
                        if driver.has_storage_adapter() {
                            String::new()
                        } else {
                            format!(
                                "{} has no storage adapter in this build: the profile can be saved and tested, but Activate returns 400.",
                                driver.label()
                            )
                        }
                    }}
                </p>
                <div class="mt-3 flex items-center justify-end">
                    <button
                        type="button"
                        class=format!("{BTN} {BTN_PRIMARY}")
                        disabled=move || busy || !can_manage
                        on:click=move |_| on_add.run(())
                    >
                        {move || if busy { "Saving…" } else { "Save connection" }}
                    </button>
                </div>
            </div>
        </div>
    }
}

fn connection_card(
    profile: DatabaseConnectionProfile,
    busy: bool,
    can_manage: bool,
    on_test: Callback<String>,
    on_activate: Callback<String>,
) -> impl IntoView {
    let id_for_test = profile.id.clone();
    let id_for_activate = profile.id.clone();
    let (tone, status_text) = connection_summary(&profile);
    let status_class = match tone {
        "positive" => "border-positive/30 bg-positive/10 text-positive-text",
        "danger" => "border-danger/30 bg-danger/10 text-danger-text",
        _ => "border-line bg-line/20 text-subtle",
    };
    let is_active_memory = profile.driver == DatabaseDriver::InMemory && profile.is_active;

    view! {
        <article class=format!(
            "{CARD} flex flex-wrap items-center justify-between gap-3 {}",
            if profile.is_active { "ring-1 ring-accent" } else { "" },
        )>
            <div class="min-w-0 space-y-1">
                <p class="flex flex-wrap items-center gap-2 text-sm font-medium text-ink">
                    {profile.name.clone()}
                    {profile.is_active.then(|| view! {
                        <span class="rounded-full bg-accent px-2 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-accent-fg">
                            "active"
                        </span>
                    })}
                    <span class=format!(
                        "rounded-full border px-2 py-0.5 text-[10px] font-medium {}",
                        status_class,
                    )>
                        {status_text}
                    </span>
                </p>
                <p class="truncate font-mono text-[11px] text-subtle">
                    {profile.driver.label().to_string()}
                    " · "
                    {admin_core::config::redact_uri(&profile.connection_uri)}
                </p>
                {(!profile.database_name.is_empty()).then(|| view! {
                    <p class="text-[11px] text-subtle">
                        "database: "
                        {profile.database_name.clone()}
                        " · pool "
                        {profile.max_pool_size}
                    </p>
                })}
            </div>
            <div class="flex items-center gap-2">
                <button
                    type="button"
                    class=format!("{BTN} {BTN_OUTLINE}")
                    disabled=move || busy || !can_manage
                    on:click=move |_| on_test.run(id_for_test.clone())
                >
                    "Test"
                </button>
                <button
                    type="button"
                    class=format!("{BTN} {BTN_PRIMARY}")
                    disabled=move || busy || !can_manage || is_active_memory
                    on:click=move |_| on_activate.run(id_for_activate.clone())
                >
                    "Activate"
                </button>
            </div>
        </article>
    }
}

const SECTION: &str = "rounded-[var(--ra-radius)] border border-line bg-panel p-4";

#[allow(clippy::too_many_lines)]
fn preferences_section(
    preferences: RwSignal<WorkspacePreferences>,
    explicit_locale: RwSignal<Option<String>>,
    on_change: Callback<WorkspacePreferences>,
    on_reset: Callback<()>,
) -> impl IntoView {
    let theme_json = RwSignal::new(String::new());
    let json_error = RwSignal::new(Option::<String>::None);

    fn update(
        on_change: Callback<WorkspacePreferences>,
        mutate: impl FnOnce(&mut WorkspacePreferences),
    ) {
        // Field-level update on the freshest shared record: a theme change
        // made elsewhere (shell toggle, command palette) or a grid write
        // from another tab survives an unrelated edit here, instead of
        // being overwritten by this panel's older snapshot. Mode selection,
        // JSON import and reset go through the same base with their fields
        // set explicitly.
        let base = crate::preferences::commit_base();
        let mut next = base.clone();
        mutate(&mut next);
        crate::preferences::mark_pending(&base, &next);
        on_change.run(next);
    }

    let i18n = crate::i18n::use_i18n();
    // The optional provider — not the rendering fallback — decides whether
    // a host explicitly disabled persistence. Mounted standalone (no
    // provider) `use_i18n` returns an unpersisted fallback for rendering
    // only; treating it as a preview policy would stop the standalone
    // select from saving at all.
    let provided = crate::i18n::try_use_i18n();
    let available_locales = i18n.available();

    view! {
        <div class="space-y-4">
            <div class=SECTION>
                <h2 class="text-sm font-semibold text-ink">"Accent"</h2>
                <p class="mt-1 text-xs text-subtle">
                    "Applies live through --ra-accent / --ra-accent-hover / --ra-accent-fg tokens."
                </p>
                <div class="mt-3 flex flex-wrap gap-2">
                    {Accent::ALL
                        .into_iter()
                        .map(|accent| {
                            let id = accent.id();
                            let (swatch, _, _) = accent.palette();
                            let is_current = move || preferences.get().accent_color == id;
                            view! {
                                <button
                                    type="button"
                                    class=move || format!(
                                        "inline-flex cursor-pointer items-center gap-2 rounded-full border px-3 py-1.5 text-xs font-medium transition-colors {}",
                                        if is_current() {
                                            "border-accent text-ink"
                                        } else {
                                            "border-line text-subtle hover:text-ink"
                                        },
                                    )
                                    on:click=move |_| {
                                        let base = crate::preferences::commit_base();
                                        if let Some(next) = with_accent(&base, id) {
                                            crate::preferences::mark_pending(&base, &next);
                                            on_change.run(next);
                                        }
                                    }
                                >
                                    <span
                                        class="h-3 w-3 rounded-full"
                                        style=format!("background-color: {swatch};")
                                    ></span>
                                    {accent.label()}
                                </button>
                            }
                        })
                        .collect_view()}
                </div>
            </div>

            <div class=SECTION>
                <h2 class="text-sm font-semibold text-ink">"Appearance"</h2>
                <p class="mt-1 text-xs text-subtle">
                    "Color mode, surface preset, radius and font scale apply
                    immediately through --ra-* tokens and persist for reloads."
                </p>
                <div class="mt-3 space-y-3">
                    <div class="flex flex-wrap items-center justify-between gap-3 text-xs text-ink">
                        <span class="text-subtle">"Color mode"</span>
                        <div class="flex overflow-hidden rounded-[var(--ra-radius)] border border-line">
                            {ThemeMode::ALL
                                .into_iter()
                                .map(|mode| {
                                    let is_current =
                                        move || preferences.get().theme_mode() == mode;
                                    view! {
                                        <button
                                            type="button"
                                            aria-pressed=move || is_current().to_string()
                                            class=move || format!(
                                                "cursor-pointer px-3 py-1.5 text-xs font-medium transition-colors {}",
                                                if is_current() {
                                                    "bg-muted text-ink font-semibold shadow-[inset_0_0_0_1px_var(--ra-accent)]"
                                                } else {
                                                    "text-subtle hover:text-ink"
                                                },
                                            )
                                            on:click=move |_| {
                                                update(on_change, |prefs| {
                                                    prefs.theme_mode = mode.id().to_string();
                                                });
                                            }
                                        >
                                            {mode.label()}
                                        </button>
                                    }
                                })
                                .collect_view()}
                        </div>
                    </div>

                    <div class="flex flex-wrap items-center justify-between gap-3 text-xs text-ink">
                        <span class="text-subtle">"Surface preset"</span>
                        <div class="flex overflow-hidden rounded-[var(--ra-radius)] border border-line">
                            {SurfacePreset::ALL
                                .into_iter()
                                .map(|preset| {
                                    let is_current =
                                        move || preferences.get().theme_preset == preset.id();
                                    view! {
                                        <button
                                            type="button"
                                            aria-pressed=move || is_current().to_string()
                                            class=move || format!(
                                                "cursor-pointer px-3 py-1.5 text-xs font-medium transition-colors {}",
                                                if is_current() {
                                                    "bg-muted text-ink font-semibold shadow-[inset_0_0_0_1px_var(--ra-accent)]"
                                                } else {
                                                    "text-subtle hover:text-ink"
                                                },
                                            )
                                            on:click=move |_| {
                                                let base = crate::preferences::commit_base();
                                                if let Some(next) =
                                                    with_preset(&base, preset.id())
                                                {
                                                    crate::preferences::mark_pending(&base, &next);
                                                    on_change.run(next);
                                                }
                                            }
                                        >
                                            {preset.label()}
                                        </button>
                                    }
                                })
                                .collect_view()}
                        </div>
                    </div>

                    <label class="flex flex-wrap items-center gap-3 text-xs text-ink">
                        <span class="text-subtle">"Corner radius"</span>
                        <input
                            type="range"
                            min="0"
                            max="24"
                            step="1"
                            class="h-1.5 w-44 cursor-pointer accent-[var(--ra-accent)]"
                            prop:value=move || preferences.get().theme().radius_px.to_string()
                            on:input=move |event| {
                                let value = event_target_value(&event);
                                let radius = value
                                    .parse::<i64>()
                                    .map(|raw| raw.clamp(0, 24) as u8)
                                    .unwrap_or_else(|_| {
                                        preferences.get_untracked().theme_radius_px
                                    });
                                if radius != preferences.get_untracked().theme_radius_px {
                                    update(on_change, |prefs| {
                                        prefs.theme_radius_px = radius;
                                    });
                                }
                            }
                        />
                        <span class="font-mono text-[11px] text-subtle">
                            {move || format!("{}px", preferences.get().theme().radius_px)}
                        </span>
                    </label>

                    <label class="flex flex-wrap items-center gap-3 text-xs text-ink">
                        <span class="text-subtle">"Font scale"</span>
                        <input
                            type="range"
                            min="80"
                            max="125"
                            step="1"
                            class="h-1.5 w-44 cursor-pointer accent-[var(--ra-accent)]"
                            prop:value=move || preferences.get().theme().font_scale_pct.to_string()
                            on:input=move |event| {
                                let value = event_target_value(&event);
                                let scale = value
                                    .parse::<i64>()
                                    .map(|raw| raw.clamp(80, 125) as u8)
                                    .unwrap_or_else(|_| {
                                        preferences.get_untracked().theme_font_scale_pct
                                    });
                                if scale != preferences.get_untracked().theme_font_scale_pct {
                                    update(on_change, |prefs| {
                                        prefs.theme_font_scale_pct = scale;
                                    });
                                }
                            }
                        />
                        <span class="font-mono text-[11px] text-subtle">
                            {move || format!("{}%", preferences.get().theme().font_scale_pct)}
                        </span>
                    </label>

                    <div class="flex flex-wrap items-center justify-between gap-3 text-xs text-ink">
                        <label class="flex items-center gap-2">
                            <span class="text-subtle">"Grid density"</span>
                            <select
                                class=format!("{FIELD} w-auto")
                                on:change=move |event| {
                                    let value = event_target_value(&event);
                                    let density = value
                                        .parse::<usize>()
                                        .ok()
                                        .and_then(|index| GridDensity::ALL.get(index).copied())
                                        .unwrap_or_default();
                                    update(on_change, |prefs| prefs.density = density);
                                }
                            >
                                {GridDensity::ALL
                                    .into_iter()
                                    .enumerate()
                                    .map(|(index, density)| {
                                        view! {
                                            <option
                                                value=index.to_string()
                                                selected=move || preferences.get().density == density
                                            >
                                                {density.label()}
                                            </option>
                                        }
                                    })
                                    .collect_view()}
                            </select>
                        </label>
                    <label class="flex items-center gap-2">
                        <span class="text-subtle">{move || i18n.t("settings.locale")}</span>
                        <select
                            class=format!("{FIELD} w-auto")
                            prop:value=move || preferences.get().locale
                            on:change=move |event| {
                                let locale = event_target_value(&event);
                                // A preview-only controller applies the
                                // language to this session alone: route it
                                // through the session path before any
                                // pending marker or storage write, so an
                                // unrelated later save cannot persist it —
                                // or clear a pending edit while adopting it.
                                if provided.is_some_and(|controller| !controller.persists()) {
                                    // Session-only: paint and mirror, never
                                    // reconcile a pending grid edit.
                                    let base = crate::preferences::observe_base();
                                    let mut next = base.clone();
                                    // Apply to the live controller (translations
                                    // and `<html lang>`), storing only the id it
                                    // accepted so the selector matches the
                                    // active language — no storage write.
                                    let accepted = Locale::from_id_or_language(&locale)
                                        .filter(|parsed| i18n.set_locale_ephemeral(*parsed))
                                        .map(|parsed| parsed.id().to_string())
                                        .unwrap_or_else(|| {
                                            i18n.current_untracked().id().to_string()
                                        });
                                    next.locale = accepted;
                                    apply_preferences(&next);
                                    preferences.set(next);
                                    return;
                                }
                                explicit_locale.set(Some(locale.clone()));
                                update(on_change, |prefs| prefs.locale = locale);
                            }
                        >
                            {available_locales
                                .into_iter()
                                .map(|locale| {
                                    let id = locale.id();
                                    view! {
                                        <option
                                            value=id
                                            selected=move || preferences.get().locale == id
                                        >
                                            {locale.label()}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                    </label>
                    </div>
                </div>
            </div>

            <div class=SECTION>
                <h2 class="text-sm font-semibold text-ink">"Theme JSON"</h2>
                <p class="mt-1 text-xs text-subtle">
                    "Export the current theme (accent, radius, font scale,
                    preset, mode) or paste a snapshot to import it."
                </p>
                <textarea
                    class="mt-3 h-32 w-full resize-y rounded-[var(--ra-radius)] border border-line bg-panel px-3 py-2 font-mono text-[11px] text-ink placeholder:text-subtle focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-accent"
                    placeholder="Paste a theme JSON snapshot here"
                    prop:value=move || theme_json.get()
                    on:input=move |event| {
                        theme_json.set(event_target_value(&event));
                        json_error.set(None);
                    }
                ></textarea>
                <div class="mt-2 flex flex-wrap items-center gap-2">
                    <button
                        type="button"
                        class=format!("{BTN} {BTN_OUTLINE}")
                        on:click=move |_| {
                            // A read-only snapshot: exporting must not
                            // retire a pending resize (or any other
                            // deferred edit) just by looking.
                            theme_json.set(export_theme_json(
                                &crate::preferences::with_applied_theme(
                                    crate::preferences::observe_base(),
                                ),
                            ));
                            json_error.set(None);
                        }
                    >
                        "Export"
                    </button>
                    <button
                        type="button"
                        class=format!("{BTN} {BTN_PRIMARY}")
                        on:click=move |_| {
                            // Validate against a non-reconciling read: an
                            // invalid payload must not retire anything, and
                            // the preview snapshot's grid state must never
                            // become the save's payload. On success, rebase
                            // only the imported theme fields onto the
                            // reconciled record — a pending grid edit that
                            // commit just cancelled stays cancelled.
                            let preview = crate::preferences::observe_base();
                            match import_theme_json(&preview, &theme_json.get_untracked()) {
                                Ok(validated) => {
                                    let base = crate::preferences::commit_base();
                                    let mut next = base.clone();
                                    next.accent_color = validated.accent_color;
                                    next.theme_mode = validated.theme_mode;
                                    next.theme_radius_px = validated.theme_radius_px;
                                    next.theme_font_scale_pct = validated.theme_font_scale_pct;
                                    next.theme_preset = validated.theme_preset;
                                    json_error.set(None);
                                    crate::preferences::mark_pending(&base, &next);
                                    on_change.run(next);
                                }
                                Err(error) => json_error.set(Some(error)),
                            }
                        }
                    >
                        "Import"
                    </button>
                    {move || {
                        json_error.get().map(|error| {
                            view! {
                                <span class="text-xs text-danger-text">{error}</span>
                            }
                        })
                    }}
                </div>
            </div>

            <div class=SECTION>
                <h2 class="text-sm font-semibold text-ink">"Mutation & realtime"</h2>
                <div class="mt-3 flex flex-wrap items-center gap-4 text-xs text-ink">
                    <label class="flex items-center gap-2">
                        <span class="text-subtle">"Mutation mode"</span>
                        <select
                            class=format!("{FIELD} w-auto")
                            on:change=move |event| {
                                let pessimistic = event_target_value(&event) == "pessimistic";
                                update(on_change, |prefs| {
                                    prefs.mutation_mode = if pessimistic {
                                        MutationMode::Pessimistic
                                    } else {
                                        MutationMode::Optimistic
                                    };
                                });
                            }
                        >
                            {[MutationMode::Optimistic, MutationMode::Pessimistic]
                                .into_iter()
                                .map(|mode| {
                                    view! {
                                        <option
                                            value=if mode == MutationMode::Pessimistic { "pessimistic" } else { "optimistic" }
                                            selected=move || preferences.get().mutation_mode == mode
                                        >
                                            {mode.label()}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                    </label>
                    <label class="flex cursor-pointer items-center gap-2">
                        <input
                            type="checkbox"
                            class="h-3.5 w-3.5 cursor-pointer accent-[var(--ra-accent)]"
                            prop:checked=move || preferences.get().enable_realtime_sse
                            on:change=move |event| {
                                let checked = event_target_checked(&event);
                                update(on_change, |prefs| prefs.enable_realtime_sse = checked);
                            }
                        />
                        <span>"Realtime SSE"</span>
                    </label>
                    <label class="flex cursor-pointer items-center gap-2">
                        <input
                            type="checkbox"
                            class="h-3.5 w-3.5 cursor-pointer accent-[var(--ra-accent)]"
                            prop:checked=move || preferences.get().enable_sound_effects
                            on:change=move |event| {
                                let checked = event_target_checked(&event);
                                update(on_change, |prefs| prefs.enable_sound_effects = checked);
                            }
                        />
                        <span>"Sound effects"</span>
                    </label>
                </div>
                <p class="mt-2 text-[11px] text-subtle">
                    "Mutation mode and density apply when a resource page loads; the theme controls apply immediately."
                </p>
            </div>

            <div class="flex items-center justify-between">
                <p class="font-mono text-[11px] text-subtle">
                    {move || {
                        let prefs = preferences.get();
                        format!(
                            "stored under rust-admin:preferences:v1 · accent {} · density {} · mode {}",
                            prefs.accent_color,
                            prefs.density.label(),
                            if prefs.mutation_mode == MutationMode::Optimistic { "optimistic" } else { "pessimistic" },
                        )
                    }}
                </p>
                <button
                    type="button"
                    class=format!("{BTN} {BTN_OUTLINE}")
                    on:click=move |_| {
                        // Reset marks its wholesale change like any other
                        // edit (pending fields), then goes through the
                        // panel's reset path (i18n locale clamping
                        // included) with the class set first.
                        let base = crate::preferences::commit_base();
                        // The reset discards the working layout, so the
                        // column markers made against it go with it.
                        crate::preferences::retire_column_markers();
                        // A preview-only controller keeps its locale — the
                        // save preserves storage's anyway — so the reset
                        // must not claim the Locale field for retry, or a
                        // failed write would replay it as a local edit.
                        let mut marked = WorkspacePreferences::default();
                        if provided.is_some_and(|controller| !controller.persists()) {
                            marked.locale = base.locale.clone();
                        }
                        crate::preferences::mark_pending(&base, &marked);
                        crate::theme::set_dark_mode(
                            WorkspacePreferences::default().dark_mode,
                        );
                        on_reset.run(());
                    }
                >
                    "Reset to defaults"
                </button>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_summaries_map_status_to_tone_and_text() {
        let mut profile = DatabaseConnectionProfile::new(
            "conn-1",
            "Local",
            DatabaseDriver::SQLite,
            "sqlite::memory:",
        );
        assert_eq!(connection_summary(&profile).0, "subtle");

        profile.status = ConnectionStatus::Connected {
            latency_ms: 12,
            record_count: 42,
        };
        let (tone, text) = connection_summary(&profile);
        assert_eq!(tone, "positive");
        assert!(text.contains("12ms"));
        assert!(text.contains("42 rows"));

        profile.status = ConnectionStatus::Error("boom".into());
        let (tone, text) = connection_summary(&profile);
        assert_eq!(tone, "danger");
        assert!(text.contains("boom"));
    }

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
            users: None,
        }
    }

    #[test]
    fn connection_gate_only_blocks_session_mode_without_an_admin() {
        assert!(connection_gate_message(None).is_none());
        let dev = sample_status("development-header", false, false, None);
        assert!(connection_gate_message(Some(&dev)).is_none());

        let needs_bootstrap = sample_status("session", true, false, None);
        let msg = connection_gate_message(Some(&needs_bootstrap)).unwrap();
        assert!(msg.contains("Setup page"));
        assert!(!msg.contains("step 1"));

        let anon = sample_status("session", false, false, None);
        assert!(connection_gate_message(Some(&anon))
            .unwrap()
            .contains("Sign in"));

        let viewer = sample_status("session", false, true, Some(Role::Viewer));
        assert!(connection_gate_message(Some(&viewer))
            .unwrap()
            .contains("Administrator access"));

        let admin = sample_status("session", false, true, Some(Role::Admin));
        assert!(connection_gate_message(Some(&admin)).is_none());
    }

    #[test]
    fn theme_json_export_import_round_trips_and_preserves_other_settings() {
        let prefs = WorkspacePreferences {
            accent_color: "rose".to_string(),
            locale: "de-DE".to_string(),
            theme_radius_px: 14,
            theme_font_scale_pct: 108,
            theme_preset: "material".to_string(),
            theme_mode: "dark".to_string(),
            dark_mode: true,
            ..WorkspacePreferences::default()
        };
        let json = export_theme_json(&prefs);
        assert!(json.contains("\"material\""));
        assert!(json.contains("\"dark\""));

        // Import onto a *different* base: theme fields take the snapshot,
        // unrelated settings survive.
        let base = WorkspacePreferences {
            locale: "ja-JP".to_string(),
            ..WorkspacePreferences::default()
        };
        let back = import_theme_json(&base, &json).unwrap();
        assert_eq!(back.accent_color, "rose");
        assert_eq!(back.theme_radius_px, 14);
        assert_eq!(back.theme_font_scale_pct, 108);
        assert_eq!(back.theme_preset, "material");
        assert_eq!(back.theme_mode(), ThemeMode::Dark);
        assert_eq!(back.locale, "ja-JP");

        assert!(with_preset(&prefs, "material").is_some());
        assert!(with_preset(&prefs, "neumorphism").is_none());
    }

    #[test]
    fn theme_json_import_rejects_malformed_and_unknown_values() {
        let base = WorkspacePreferences::default();
        let err = import_theme_json(&base, "{not json").unwrap_err();
        assert!(err.contains("invalid JSON"));

        let unknown_accent = r#"{"accent":"chartreuse","radius_px":8,"font_scale_pct":100,"preset":"shadcn","mode":"light"}"#;
        assert!(import_theme_json(&base, unknown_accent)
            .unwrap_err()
            .contains("accent"));

        // Out-of-range numbers are clamped like the live theme, not rejected.
        let wild = r#"{"accent":"rose","radius_px":250,"font_scale_pct":5,"preset":"material","mode":"system"}"#;
        let applied = import_theme_json(&base, wild).unwrap();
        assert_eq!(applied.theme_radius_px, 24);
        assert_eq!(applied.theme_font_scale_pct, 80);
        assert_eq!(applied.theme_mode(), ThemeMode::System);
        assert_eq!(applied.theme_preset, "material");
    }

    #[test]
    fn accent_updates_accept_known_ids_only() {
        let preferences = WorkspacePreferences::default();
        let next = with_accent(&preferences, "emerald").unwrap();
        assert_eq!(next.accent_color, "emerald");
        assert_eq!(preferences.accent_color, "indigo");
        assert!(with_accent(&preferences, "chartreuse").is_none());
    }
}
