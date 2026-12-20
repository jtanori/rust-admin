//! Unified lifecycle state views: empty, filtered-empty, 404, 401, 403,
//! offline, error/retry, and destructive confirmation dialogs.

use admin_core::import::MAX_IMPORT_BYTES;
use admin_core::DataError;
use leptos::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{DragEvent, File};

use crate::badge::{Badge, BadgeVariant};
use crate::button::{Button, ButtonSize, ButtonVariant};
use crate::sheet::Dialog;
use crate::utils::WindowKeyListener;

const DEFAULT_IMPORT_EXTENSIONS: &[&str] = &["csv", "json"];
static CONFIRM_DIALOG_SEQ: AtomicUsize = AtomicUsize::new(1);

/// Coarse error category derived from [`DataError`] so views can pick the right
/// lifecycle state without changing `DataError` itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListErrorKind {
    Unauthorized,
    AccessDenied,
    NotFound,
    Network,
    Other,
}

impl ListErrorKind {
    /// Classifies a [`DataError`], accounting for `admin-rest` encoding HTTP
    /// `403` inside `DataError::Unauthorized` and HTTP `401` inside
    /// `DataError::Custom`.
    pub fn from_data_error(error: &DataError) -> Self {
        match error {
            DataError::NotFound(_) => Self::NotFound,
            DataError::Network(_) => Self::Network,
            DataError::Unauthorized(message) => {
                if looks_like_forbidden(message) {
                    Self::AccessDenied
                } else {
                    Self::Unauthorized
                }
            }
            DataError::Custom(message) => {
                let trimmed = message.trim_start();
                if trimmed.starts_with("HTTP 401") {
                    Self::Unauthorized
                } else if trimmed.starts_with("HTTP 403") {
                    Self::AccessDenied
                } else if trimmed.starts_with("HTTP 404") {
                    Self::NotFound
                } else {
                    Self::Other
                }
            }
            DataError::Serialization(_) | DataError::Conflict(_) => Self::Other,
        }
    }
}

fn looks_like_forbidden(message: &str) -> bool {
    message.contains("403") || message.to_ascii_lowercase().contains("forbidden")
}

/// Checks whether `file_name` ends with one of `allowed` (case-insensitive,
/// with or without a leading dot).
pub fn is_accepted_extension(file_name: &str, allowed: &[&str]) -> bool {
    let Some((_, ext)) = file_name.rsplit_once('.') else {
        return false;
    };
    if ext.is_empty() {
        return false;
    }
    allowed
        .iter()
        .any(|candidate| candidate.trim_start_matches('.').eq_ignore_ascii_case(ext))
}

/// Formats an extension list for user-facing drop-zone hints.
pub fn format_extensions_label(allowed: &[&str]) -> String {
    let dotted: Vec<String> = allowed
        .iter()
        .map(|ext| ext.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|ext| !ext.is_empty())
        .map(|ext| format!(".{ext}"))
        .collect();
    match dotted.as_slice() {
        [] => "supported".to_string(),
        [only] => only.clone(),
        [first, second] => format!("{first} or {second}"),
        [head @ .., last] => format!("{}, or {last}", head.join(", ")),
    }
}

fn read_dropped_text(
    file: File,
    token: u64,
    read_generation: RwSignal<u64>,
    on_file_dropped: Callback<(String, String)>,
    drop_error: RwSignal<Option<String>>,
) {
    let name = file.name();
    leptos::task::spawn_local(async move {
        let result = JsFuture::from(file.text()).await;
        if read_generation.try_get_untracked() != Some(token) {
            return;
        }
        match result.ok().and_then(|val| val.as_string()) {
            Some(text) => on_file_dropped.run((name, text)),
            None => {
                let _ = drop_error.try_set(Some(format!("Could not read '{name}'.")));
            }
        }
    });
}

/// Zero-state rendered when a resource collection has zero records total.
///
/// Only the actions supplied by the caller are rendered so the view never
/// exposes inert buttons.
#[component]
pub fn EmptyResourceState(
    #[prop(into)] resource_label: String,
    #[prop(into, optional)] resource_singular: Option<String>,
    #[prop(into, optional)] on_create: Option<Callback<()>>,
    #[prop(into, optional)] on_seed: Option<Callback<usize>>,
    #[prop(default = 1_000usize)] seed_count: usize,
    #[prop(into, optional)] on_import_click: Option<Callback<()>>,
    #[prop(into, optional)] on_file_dropped: Option<Callback<(String, String)>>,
    #[prop(into, optional)] drop_generation: Option<Signal<u64>>,
    #[prop(default = DEFAULT_IMPORT_EXTENSIONS)] accepted_extensions: &'static [&'static str],
    #[prop(default = MAX_IMPORT_BYTES)] max_file_bytes: usize,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    let (dragging, set_dragging) = signal(false);
    let drop_error = RwSignal::new(Option::<String>::None);
    let read_generation = RwSignal::new(0u64);

    if let Some(external) = drop_generation {
        Effect::new(move |prev: Option<u64>| {
            let current = external.get();
            if prev.is_some_and(|prior| prior != current) {
                read_generation.update(|rev| *rev = rev.wrapping_add(1));
            }
            current
        });
    }

    let singular = resource_singular.unwrap_or_else(|| resource_label.clone());
    let singular_lower = singular.to_ascii_lowercase();
    let label_lower = resource_label.to_ascii_lowercase();
    let accepts_drops = on_file_dropped.is_some();
    let has_actions = on_create.is_some() || on_seed.is_some() || on_import_click.is_some();
    let ext_label = format_extensions_label(accepted_extensions);

    let subtitle = if accepts_drops {
        format!(
            "There are no {label_lower} yet. Drop a {ext_label} file here or use an action below to populate this workspace."
        )
    } else {
        format!("There are no {label_lower} in this workspace yet.")
    };

    view! {
        <div
            class=move || {
                let base = "my-4 flex w-full flex-col items-center justify-center rounded-2xl border-2 border-dashed px-8 py-12 text-center transition-colors";
                if accepts_drops && dragging.get() {
                    format!("{base} border-indigo-500 bg-indigo-500/10")
                } else {
                    format!("{base} border-zinc-200 bg-zinc-50/70 dark:border-zinc-800 dark:bg-zinc-900/30")
                }
            }
            on:dragover=move |event: DragEvent| {
                if accepts_drops {
                    event.prevent_default();
                    set_dragging.set(true);
                }
            }
            on:dragleave=move |_| {
                if accepts_drops {
                    set_dragging.set(false);
                }
            }
            on:drop=move |event: DragEvent| {
                let Some(callback) = on_file_dropped else {
                    return;
                };
                event.prevent_default();
                set_dragging.set(false);
                let Some(file) = event
                    .data_transfer()
                    .and_then(|transfer| transfer.files())
                    .and_then(|files| files.get(0))
                else {
                    return;
                };
                let token = read_generation.get_untracked().wrapping_add(1);
                read_generation.set(token);
                let name = file.name();
                if !is_accepted_extension(&name, accepted_extensions) {
                    let allowed = format_extensions_label(accepted_extensions);
                    drop_error.set(Some(format!("Unsupported file '{name}'. Expected {allowed}.")));
                    return;
                }
                let size = file.size();
                if !size.is_finite() || size < 0.0 || size > max_file_bytes as f64 {
                    let limit_mb = max_file_bytes as f64 / 1_048_576.0;
                    drop_error.set(Some(format!(
                        "'{name}' exceeds the {limit_mb:.1} MB import limit."
                    )));
                    return;
                }
                drop_error.set(None);
                read_dropped_text(file, token, read_generation, callback, drop_error);
            }
        >
            <div class="mb-3 flex h-11 w-11 items-center justify-center rounded-xl border border-zinc-200 bg-white text-lg text-zinc-700 shadow-sm dark:border-zinc-800 dark:bg-zinc-950 dark:text-zinc-200">
                "∅"
            </div>
            <h3 class="text-sm font-semibold text-zinc-900 dark:text-zinc-50">
                {move || i18n.tf("state.empty_title", &[("resource", &label_lower)])}
            </h3>
            <p class="mt-1 max-w-md text-xs text-zinc-500 dark:text-zinc-400">{subtitle}</p>

            {has_actions.then(|| {
                let singular_for_create = singular_lower.clone();
                view! {
                    <div class="mt-5 flex flex-wrap items-center justify-center gap-2">
                        {on_create.map(|cb| {
                            let text = singular_for_create.clone();
                            view! {
                                <Button
                                    variant=ButtonVariant::Primary
                                    size=ButtonSize::Sm
                                    on_click=Callback::new(move |_| {
                                        read_generation.update(|rev| *rev = rev.wrapping_add(1));
                                        cb.run(());
                                    })
                                >
                                    {move || i18n.tf("state.empty_create_first", &[("resource", &text)])}
                                </Button>
                            }
                        })}
                        {on_seed.map(|cb| {
                            view! {
                                <Button
                                    variant=ButtonVariant::Secondary
                                    size=ButtonSize::Sm
                                    on_click=Callback::new(move |_| {
                                        read_generation.update(|rev| *rev = rev.wrapping_add(1));
                                        cb.run(seed_count);
                                    })
                                >
                                    {move || {
                                        let count = i18n.format_count(seed_count as u64);
                                        i18n.tf("state.empty_seed", &[("count", &count)])
                                    }}
                                </Button>
                            }
                        })}
                        {on_import_click.map(|cb| {
                            view! {
                                <Button
                                    variant=ButtonVariant::Outline
                                    size=ButtonSize::Sm
                                    on_click=Callback::new(move |_| {
                                        read_generation.update(|rev| *rev = rev.wrapping_add(1));
                                        cb.run(());
                                    })
                                >
                                    {move || format!("⬆ {}", i18n.t("action.import_file"))}
                                </Button>
                            }
                        })}
                    </div>
                }
            })}

            {accepts_drops.then(|| {
                view! {
                    <div class="mt-5 flex flex-wrap items-center justify-center gap-1.5 border-t border-zinc-200/80 pt-4 font-mono text-[11px] text-zinc-500 dark:border-zinc-800">
                        {move || {
                            let prefix = i18n.t("state.empty_drop_prefix");
                            (!prefix.is_empty()).then(|| view! { <span>{prefix}</span> })
                        }}
                        {accepted_extensions
                            .iter()
                            .map(|ext| {
                                let clean = ext.trim().trim_start_matches('.').to_ascii_lowercase();
                                view! {
                                    <span class="rounded bg-zinc-200/70 px-1.5 py-0.5 text-zinc-700 dark:bg-zinc-800 dark:text-zinc-200">
                                        {format!(".{clean}")}
                                    </span>
                                }
                            })
                            .collect_view()}
                        <span>{move || i18n.t("state.empty_drop_suffix")}</span>
                    </div>
                }
            })}

            {move || {
                drop_error.get().map(|error| {
                    view! {
                        <p class="mt-3 text-xs font-medium text-rose-600 dark:text-rose-400" role="alert">
                            {error}
                        </p>
                    }
                })
            }}
        </div>
    }
}

/// Rendered when the current search or filter query matches zero records.
#[component]
pub fn FilteredEmptyState(
    #[prop(into)] active_query: Signal<String>,
    #[prop(into)] on_clear_filters: Callback<()>,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    view! {
        <div class="my-4 flex w-full flex-col items-center justify-center rounded-xl border border-zinc-200 bg-zinc-50/70 px-8 py-10 text-center dark:border-zinc-800 dark:bg-zinc-900/30">
            <h4 class="text-sm font-semibold text-zinc-900 dark:text-zinc-50">
                {move || i18n.t("grid.empty_matching")}
            </h4>
            <p class="mt-1 max-w-md text-xs text-zinc-500 dark:text-zinc-400">
                {move || {
                    let query = active_query.get();
                    if query.trim().is_empty() {
                        view! { <span>{move || i18n.t("state.empty")}</span> }.into_any()
                    } else {
                        view! {
                            <span>
                                {move || i18n.t("state.filtered_with_query_prefix")}
                                <code class="rounded bg-zinc-200/80 px-1.5 py-0.5 font-mono text-zinc-800 dark:bg-zinc-800 dark:text-zinc-200">
                                    {query}
                                </code>
                                "."
                            </span>
                        }
                        .into_any()
                    }
                }}
            </p>
            <div class="mt-4">
                <Button variant=ButtonVariant::Outline size=ButtonSize::Sm on_click=on_clear_filters>
                    {move || i18n.t("action.reset_filters")}
                </Button>
            </div>
        </div>
    }
}

/// 404 state for an unknown route or missing record/resource.
#[component]
pub fn NotFoundState(
    #[prop(into)] path_or_id: Signal<String>,
    #[prop(into, optional)] on_go_home: Option<Callback<()>>,
    #[prop(into, optional)] on_open_commands: Option<Callback<()>>,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    let has_actions = on_go_home.is_some() || on_open_commands.is_some();

    view! {
        <div class="flex min-h-[50vh] w-full flex-col items-center justify-center px-6 py-12 text-center">
            <Badge variant=BadgeVariant::Outline>{move || i18n.t("state.not_found_badge")}</Badge>
            <h2 class="mt-3 text-lg font-semibold text-zinc-900 dark:text-zinc-50">
                {move || i18n.t("state.not_found_title")}
            </h2>
            <p class="mt-1 max-w-md text-xs text-zinc-500 dark:text-zinc-400">
                {move || i18n.t("state.not_found_prefix")}
                <code class="rounded bg-zinc-100 px-1.5 py-0.5 font-mono text-zinc-800 dark:bg-zinc-900 dark:text-zinc-200">
                    {move || path_or_id.get()}
                </code>
                "."
            </p>
            {has_actions.then(|| {
                view! {
                    <div class="mt-5 flex flex-wrap items-center justify-center gap-2">
                        {on_go_home.map(|cb| {
                            view! {
                                <Button variant=ButtonVariant::Primary size=ButtonSize::Sm on_click=cb>
                                    {move || format!("← {}", i18n.t("action.back_to_dashboard"))}
                                </Button>
                            }
                        })}
                        {on_open_commands.map(|cb| {
                            view! {
                                <Button variant=ButtonVariant::Outline size=ButtonSize::Sm on_click=cb>
                                    {move || i18n.t("action.open_commands")}
                                </Button>
                            }
                        })}
                    </div>
                }
            })}
        </div>
    }
}

/// 401 state shown when an authenticated session is missing or expired.
#[component]
pub fn UnauthorizedState(
    #[prop(into, optional)] detail: Option<Signal<String>>,
    #[prop(into, optional)] on_sign_in: Option<Callback<()>>,
    #[prop(into, optional)] on_retry: Option<Callback<()>>,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    let has_actions = on_sign_in.is_some() || on_retry.is_some();

    view! {
        <div
            class="my-4 flex w-full flex-col items-center justify-center rounded-xl border border-amber-500/30 bg-amber-500/5 px-8 py-10 text-center"
            role="alert"
        >
            <Badge variant=BadgeVariant::Warning>{move || i18n.t("state.unauthorized_badge")}</Badge>
            <h3 class="mt-3 text-sm font-semibold text-zinc-900 dark:text-zinc-50">
                {move || i18n.t("state.unauthorized_title")}
            </h3>
            <p class="mt-1 max-w-md text-xs text-zinc-500 dark:text-zinc-400">
                "Your session is missing or has expired. Sign in to continue."
            </p>
            {detail.map(|message| {
                view! {
                    <p class="mt-2 max-w-lg font-mono text-[11px] text-amber-700 dark:text-amber-300">
                        {move || message.get()}
                    </p>
                }
            })}
            {has_actions.then(|| {
                view! {
                    <div class="mt-4 flex flex-wrap items-center justify-center gap-2">
                        {on_sign_in.map(|cb| {
                            view! {
                                <Button variant=ButtonVariant::Primary size=ButtonSize::Sm on_click=cb>
                                    {move || i18n.t("action.sign_in")}
                                </Button>
                            }
                        })}
                        {on_retry.map(|cb| {
                            view! {
                                <Button variant=ButtonVariant::Outline size=ButtonSize::Sm on_click=cb>
                                    {move || i18n.t("action.retry")}
                                </Button>
                            }
                        })}
                    </div>
                }
            })}
        </div>
    }
}

/// 403 state shown when the signed-in role lacks permission for a view.
#[component]
pub fn AccessDeniedState(
    #[prop(into, optional)] detail: Option<Signal<String>>,
    #[prop(into, optional)] current_role: Option<String>,
    #[prop(into, optional)] required_role: Option<String>,
    #[prop(into, optional)] on_go_home: Option<Callback<()>>,
    #[prop(into, optional)] on_retry: Option<Callback<()>>,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    let has_actions = on_go_home.is_some() || on_retry.is_some();
    let role_hint = match (current_role, required_role) {
        (Some(current), Some(required)) => {
            Some(format!("Signed in as {current}; requires {required}."))
        }
        (Some(current), None) => Some(format!("Current role: {current}.")),
        (None, Some(required)) => Some(format!("Required role: {required}.")),
        (None, None) => None,
    };

    view! {
        <div
            class="my-4 flex w-full flex-col items-center justify-center rounded-xl border border-rose-500/30 bg-rose-500/5 px-8 py-10 text-center"
            role="alert"
        >
            <Badge variant=BadgeVariant::Error>{move || i18n.t("state.forbidden_badge")}</Badge>
            <h3 class="mt-3 text-sm font-semibold text-zinc-900 dark:text-zinc-50">
                {move || i18n.t("state.forbidden_title")}
            </h3>
            {role_hint.map(|hint| {
                view! {
                    <p class="mt-1 text-xs text-zinc-500 dark:text-zinc-400">{hint}</p>
                }
            })}
            {detail.map(|message| {
                view! {
                    <p class="mt-2 max-w-lg font-mono text-[11px] text-rose-600 dark:text-rose-400">
                        {move || message.get()}
                    </p>
                }
            })}
            {has_actions.then(|| {
                view! {
                    <div class="mt-4 flex flex-wrap items-center justify-center gap-2">
                        {on_go_home.map(|cb| {
                            view! {
                                <Button variant=ButtonVariant::Primary size=ButtonSize::Sm on_click=cb>
                                    {move || format!("← {}", i18n.t("action.back_to_dashboard"))}
                                </Button>
                            }
                        })}
                        {on_retry.map(|cb| {
                            view! {
                                <Button variant=ButtonVariant::Outline size=ButtonSize::Sm on_click=cb>
                                    {move || i18n.t("action.retry")}
                                </Button>
                            }
                        })}
                    </div>
                }
            })}
        </div>
    }
}

/// Banner shown when the backend or network connection is unavailable.
#[component]
pub fn OfflineBanner(
    #[prop(into)] offline: Signal<bool>,
    #[prop(into, optional)] message: Option<String>,
    #[prop(into, optional)] on_retry: Option<Callback<()>>,
    #[prop(into, optional)] retrying: Option<Signal<bool>>,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    let text = StoredValue::new(message);
    let is_retrying = Signal::derive(move || retrying.is_some_and(|signal| signal.get()));

    view! {
        {move || {
            offline.get().then(|| {
                view! {
                    <div
                        class="flex flex-wrap items-center justify-between gap-3 border-b border-amber-500/30 bg-amber-500/10 px-6 py-2 text-xs text-amber-800 dark:text-amber-200"
                        role="status"
                    >
                        <div class="flex items-center gap-2">
                            <span class="h-2 w-2 rounded-full bg-amber-500" aria-hidden="true" />
                            <span>{move || text.get_value().unwrap_or_else(|| i18n.t("state.error_network"))}</span>
                        </div>
                        {on_retry.map(|cb| {
                            view! {
                                <Button
                                    variant=ButtonVariant::Outline
                                    size=ButtonSize::Sm
                                    disabled=is_retrying
                                    on_click=cb
                                >
                                    {move || {
                                        if is_retrying.get() {
                                            i18n.t("action.retrying")
                                        } else {
                                            i18n.t("action.retry")
                                        }
                                    }}
                                </Button>
                            }
                        })}
                    </div>
                }
            })
        }}
    }
}

/// Error state with a retry action. Set `compact = true` for an inline banner
/// when stale cached data remains visible beneath it.
#[component]
pub fn ErrorRetryState(
    #[prop(into)] error_message: Signal<String>,
    #[prop(into)] on_retry: Callback<()>,
    #[prop(into, optional)] title: Option<TextProp>,
    #[prop(default = false)] compact: bool,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    let heading = StoredValue::new(title);

    if compact {
        return view! {
            <div
                class="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-rose-500/30 bg-rose-500/10 px-4 py-2.5 text-xs text-rose-700 dark:text-rose-300"
                role="alert"
            >
                <div class="min-w-0">
                    <strong class="font-semibold">
                        {move || {
                            let label = heading.with_value(|h| {
                                h.as_ref()
                                    .map(|prop| prop.get().to_string())
                                    .unwrap_or_else(|| i18n.t("state.error_load_title"))
                            });
                            format!("{label}: ")
                        }}
                    </strong>
                    <span class="break-words">{move || error_message.get()}</span>
                </div>
                <Button variant=ButtonVariant::Outline size=ButtonSize::Sm on_click=on_retry>
                    {move || format!("↻ {}", i18n.t("action.retry"))}
                </Button>
            </div>
        }
        .into_any();
    }

    view! {
        <div
            class="my-4 flex w-full flex-col items-center justify-center rounded-xl border border-rose-500/30 bg-rose-500/5 px-8 py-10 text-center"
            role="alert"
        >
            <Badge variant=BadgeVariant::Error>{move || i18n.t("state.error_badge")}</Badge>
            <h4 class="mt-3 text-sm font-semibold text-zinc-900 dark:text-zinc-50">
                {move || {
                    heading.with_value(|h| {
                        h.as_ref()
                            .map(|prop| prop.get().to_string())
                            .unwrap_or_else(|| i18n.t("state.error_load_title"))
                    })
                }}
            </h4>
            <p class="mt-1 max-w-lg break-words font-mono text-[11px] text-rose-600 dark:text-rose-400">
                {move || error_message.get()}
            </p>
            <div class="mt-4">
                <Button variant=ButtonVariant::Destructive size=ButtonSize::Sm on_click=on_retry>
                    {move || format!("↻ {}", i18n.t("action.retry_request"))}
                </Button>
            </div>
        </div>
    }
    .into_any()
}

fn should_focus_cancel(is_cancel: bool, is_confirm: bool, shift: bool) -> bool {
    if is_cancel {
        false
    } else if is_confirm {
        true
    } else {
        !shift
    }
}

fn has_higher_overlay() -> bool {
    web_sys::window()
        .and_then(|win| win.document())
        .and_then(|doc| {
            doc.query_selector(
                r#"[data-command-palette="open"], [role="alertdialog"][aria-modal="true"], [data-guided-tour="open"]"#,
            )
            .ok()
        })
        .flatten()
        .is_some()
}

fn active_html_element() -> Option<web_sys::HtmlElement> {
    web_sys::window()
        .and_then(|win| win.document())
        .and_then(|doc| doc.active_element())
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
}

fn trap_confirm_tab(
    cancel_ref: NodeRef<leptos::html::Button>,
    confirm_ref: NodeRef<leptos::html::Button>,
    shift: bool,
) {
    let Some(cancel) = cancel_ref.get_untracked() else {
        return;
    };
    let Some(confirm) = confirm_ref.get_untracked() else {
        return;
    };
    let active = web_sys::window()
        .and_then(|win| win.document())
        .and_then(|doc| doc.active_element());
    let active_node: Option<&web_sys::Node> = active.as_ref().map(AsRef::as_ref);
    let is_cancel = active_node.is_some_and(|node| node.is_same_node(Some(cancel.as_ref())));
    let is_confirm = active_node.is_some_and(|node| node.is_same_node(Some(confirm.as_ref())));
    if should_focus_cancel(is_cancel, is_confirm, shift) {
        let _ = cancel.focus();
    } else {
        let _ = confirm.focus();
    }
}

/// Modal confirmation dialog for destructive or high-impact actions.
#[component]
pub fn ConfirmDialog(
    #[prop(into)] is_open: Signal<bool>,
    #[prop(into)] title: TextProp,
    #[prop(into)] description: Signal<String>,
    #[prop(into, optional)] confirm_label: Option<TextProp>,
    #[prop(into, optional)] cancel_label: Option<TextProp>,
    #[prop(default = true)] destructive: bool,
    #[prop(into)] on_cancel: Callback<()>,
    #[prop(into)] on_confirm: Callback<()>,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    let confirm_text = StoredValue::new(confirm_label);
    let cancel_text = StoredValue::new(cancel_label);
    let aria_title = StoredValue::new(title.clone());
    let desc_id = StoredValue::new(format!(
        "confirm-dialog-desc-{}",
        CONFIRM_DIALOG_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let variant = if destructive {
        ButtonVariant::Destructive
    } else {
        ButtonVariant::Primary
    };
    let cancel_ref = NodeRef::<leptos::html::Button>::new();
    let confirm_ref = NodeRef::<leptos::html::Button>::new();
    let previous_focus = StoredValue::new_local(Option::<web_sys::HtmlElement>::None);
    let key_listener = StoredValue::new_local(Option::<WindowKeyListener>::None);

    // Move focus to Cancel on open, keep Tab/Escape inside the dialog while
    // open, and restore the previously focused control on close.
    Effect::new(move |prev: Option<(bool, bool)>| {
        let (was_open, mut focused) = prev.unwrap_or((false, false));
        if is_open.get() {
            if !was_open {
                focused = false;
                if let Some(mut slot) = previous_focus.try_write_value() {
                    *slot = active_html_element();
                }
                let listener = WindowKeyListener::new(move |event: web_sys::KeyboardEvent| {
                    if event.default_prevented() || !is_open.get_untracked() || has_higher_overlay()
                    {
                        return;
                    }
                    match event.key().as_str() {
                        "Escape" => {
                            event.prevent_default();
                            on_cancel.run(());
                        }
                        "Tab" => {
                            event.prevent_default();
                            trap_confirm_tab(cancel_ref, confirm_ref, event.shift_key());
                        }
                        _ => {}
                    }
                });
                if let Some(mut slot) = key_listener.try_write_value() {
                    *slot = listener;
                }
            }
            if !focused {
                if let Some(button) = cancel_ref.get() {
                    let _ = button.focus();
                    focused = true;
                }
            }
            (true, focused)
        } else {
            if was_open {
                if let Some(mut slot) = key_listener.try_write_value() {
                    *slot = None;
                }
                if let Some(mut slot) = cancel_ref.try_write_untracked() {
                    *slot = None;
                }
                if let Some(mut slot) = confirm_ref.try_write_untracked() {
                    *slot = None;
                }
                let prior = previous_focus
                    .try_write_value()
                    .and_then(|mut slot| slot.take());
                if let Some(element) = prior {
                    let _ = element.focus();
                }
            }
            (false, false)
        }
    });

    view! {
        <Dialog is_open=is_open on_close=on_cancel title=title>
            <div
                role="alertdialog"
                aria-modal="true"
                aria-label=move || aria_title.with_value(|t| t.get().to_string())
                aria-describedby=desc_id.get_value()
            >
                <p
                    id=desc_id.get_value()
                    class="text-xs leading-relaxed text-zinc-600 dark:text-zinc-400"
                >
                    {move || description.get()}
                </p>
                <div class="mt-5 flex items-center justify-end gap-2 border-t border-zinc-100 pt-4 dark:border-zinc-900">
                    <Button
                        variant=ButtonVariant::Outline
                        size=ButtonSize::Sm
                        node_ref=cancel_ref
                        on_click=on_cancel
                    >
                        {move || {
                            cancel_text.with_value(|c| {
                                c.as_ref()
                                    .map(|prop| prop.get().to_string())
                                    .unwrap_or_else(|| i18n.t("action.cancel"))
                            })
                        }}
                    </Button>
                    <Button
                        variant=variant
                        size=ButtonSize::Sm
                        node_ref=confirm_ref
                        on_click=on_confirm
                    >
                        {move || {
                            confirm_text.with_value(|c| {
                                c.as_ref()
                                    .map(|prop| prop.get().to_string())
                                    .unwrap_or_else(|| i18n.t("action.confirm"))
                            })
                        }}
                    </Button>
                </div>
            </div>
        </Dialog>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_error_kind_classifies_provider_errors() {
        let classify = ListErrorKind::from_data_error;

        let not_found = DataError::NotFound("/api/orders".into());
        assert_eq!(classify(&not_found), ListErrorKind::NotFound);

        let network = DataError::Network("connection refused".into());
        assert_eq!(classify(&network), ListErrorKind::Network);

        let forbidden = DataError::Unauthorized("HTTP 403 Forbidden: viewer".into());
        assert_eq!(classify(&forbidden), ListErrorKind::AccessDenied);

        let unauth = DataError::Unauthorized("sign in first".into());
        assert_eq!(classify(&unauth), ListErrorKind::Unauthorized);

        let custom_401 = DataError::Custom("HTTP 401: missing session".into());
        assert_eq!(classify(&custom_401), ListErrorKind::Unauthorized);

        let custom_403 = DataError::Custom("HTTP 403: denied".into());
        assert_eq!(classify(&custom_403), ListErrorKind::AccessDenied);

        let custom_500 = DataError::Custom("HTTP 500: boom".into());
        assert_eq!(classify(&custom_500), ListErrorKind::Other);

        let ser = DataError::Serialization("bad json".into());
        assert_eq!(classify(&ser), ListErrorKind::Other);
    }

    #[test]
    fn accepted_extension_matches_case_insensitively() {
        assert!(is_accepted_extension("customers.csv", &["csv", "json"]));
        assert!(is_accepted_extension("CUSTOMERS.CSV", &[".csv"]));
        assert!(is_accepted_extension("backup.2026.json", &["csv", "json"]));
        assert!(!is_accepted_extension("data.json", &["csv"]));
        assert!(!is_accepted_extension("README", &["csv"]));
        assert!(!is_accepted_extension("trailing.", &["csv"]));
    }

    #[test]
    fn format_extensions_label_formats_counts() {
        assert_eq!(format_extensions_label(&[]), "supported");
        assert_eq!(format_extensions_label(&["csv"]), ".csv");
        let two = format_extensions_label(&["csv", ".JSON"]);
        assert_eq!(two, ".csv or .json");
        let three = format_extensions_label(&["csv", "json", "tsv"]);
        assert_eq!(three, ".csv, .json, or .tsv");
    }

    #[test]
    fn confirm_dialog_tab_cycles_between_cancel_and_confirm() {
        assert!(!should_focus_cancel(true, false, false));
        assert!(!should_focus_cancel(true, false, true));
        assert!(should_focus_cancel(false, true, false));
        assert!(should_focus_cancel(false, true, true));
        assert!(should_focus_cancel(false, false, false));
        assert!(!should_focus_cancel(false, false, true));
    }
}
