//! Keyboard-first command palette (`⌘K` / `Ctrl+K`) with optional federated
//! search.

use admin_core::{
    flatten_search_groups, group_search_results, Role, SearchCaller, SearchError, SearchGroup,
    SearchRequest, SearchResult, SharedSearchProvider,
};
use leptos::prelude::*;
use std::collections::HashMap;

#[cfg(target_arch = "wasm32")]
use crate::utils::is_command_key;

/// Default debounce applied before issuing a federated search request.
pub const DEFAULT_SEARCH_DEBOUNCE_MS: u32 = 250;

#[derive(Clone, PartialEq, Eq)]
pub struct CommandItem {
    pub id: String,
    pub label: String,
    pub category: String,
    pub shortcut: Option<String>,
}

impl CommandItem {
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        category: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            category: category.into(),
            shortcut: None,
        }
    }

    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }
}

/// Lifecycle state of the palette's federated search request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FederatedSearchStatus {
    /// No search is active (closed palette, no provider, or empty query).
    Idle,
    /// A debounced request is in flight.
    Loading,
    /// Results are available.
    Ready,
    /// The request completed with no results.
    Empty,
    /// The request failed; the message is safe to display.
    Error(String),
}

/// A selectable palette entry in unified navigation order.
#[derive(Clone, Debug, PartialEq)]
pub enum PaletteActivation {
    /// A local command item; carries its `CommandItem::id`.
    Command(String),
    /// A federated search result.
    Result(SearchResult),
}

/// Whether the palette should issue a search request for this state.
fn should_search(open: bool, has_provider: bool, query: &str) -> bool {
    open && has_provider && !query.trim().is_empty()
}

/// Whether an in-flight response belongs to a stale generation or closed
/// palette and must be discarded.
fn is_stale_response(open: bool, current_generation: u64, request_generation: u64) -> bool {
    !open || current_generation != request_generation
}

/// Computes the next selection index with wrap-around navigation.
#[cfg(any(target_arch = "wasm32", test))]
fn next_selection(current: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    (current as isize + delta).rem_euclid(len as isize) as usize
}

/// Clamps a selection index into the valid range for `len` entries.
fn clamp_selection(current: usize, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        current.min(len - 1)
    }
}

/// Resolves the unified palette index to either a local command or a federated
/// result. Local commands come first, followed by federated results in group
/// order.
#[cfg(any(target_arch = "wasm32", test))]
fn activation_at(
    local: &[CommandItem],
    flat_results: &[SearchResult],
    index: usize,
) -> Option<PaletteActivation> {
    if let Some(item) = local.get(index) {
        return Some(PaletteActivation::Command(item.id.clone()));
    }
    let result_index = index.checked_sub(local.len())?;
    flat_results
        .get(result_index)
        .cloned()
        .map(PaletteActivation::Result)
}

/// Maps a completed request to a display status, or `None` when the response
/// is stale or the palette closed.
fn status_after_outcome(
    open: bool,
    current_generation: u64,
    request_generation: u64,
    outcome: &Result<Vec<SearchResult>, SearchError>,
) -> Option<FederatedSearchStatus> {
    if is_stale_response(open, current_generation, request_generation) {
        return None;
    }
    Some(match outcome {
        Ok(results) if results.is_empty() => FederatedSearchStatus::Empty,
        Ok(_) => FederatedSearchStatus::Ready,
        Err(error) => FederatedSearchStatus::Error(error.to_string()),
    })
}

/// Renders a single local command option.
fn render_command_row(
    idx: usize,
    item: CommandItem,
    selected_idx: ReadSignal<usize>,
    set_selected_idx: WriteSignal<usize>,
    set_open: WriteSignal<bool>,
    on_select: Callback<String>,
) -> impl IntoView {
    let item_id = item.id.clone();
    let active = move || selected_idx.get() == idx;
    view! {
        <button
            type="button"
            id=format!("command-palette-option-{idx}")
            role="option"
            aria-selected=move || if active() { "true" } else { "false" }
            class=move || format!(
                "flex w-full cursor-pointer items-center justify-between rounded-lg px-3 py-2 text-left text-sm transition-colors {}",
                if active() {
                    "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                } else {
                    "text-zinc-700 hover:bg-zinc-100 dark:text-zinc-300 dark:hover:bg-zinc-900"
                },
            )
            on:mouseenter=move |_| set_selected_idx.set(idx)
            on:click=move |_| {
                set_open.set(false);
                on_select.run(item_id.clone());
            }
        >
            <span class="flex items-center gap-2.5">
                <span class="rounded bg-zinc-200/60 px-1.5 py-0.5 text-[10px] font-mono uppercase tracking-wider text-zinc-500 dark:bg-zinc-800 dark:text-zinc-400">
                    {item.category}
                </span>
                <span class="font-medium">{item.label}</span>
            </span>
            {item.shortcut.map(|shortcut| view! {
                <kbd class="font-mono text-xs opacity-60">{shortcut}</kbd>
            })}
        </button>
    }
}

/// Renders a single federated result option.
fn render_result_row(
    idx: usize,
    result: SearchResult,
    selected_idx: ReadSignal<usize>,
    set_selected_idx: WriteSignal<usize>,
    set_open: WriteSignal<bool>,
    on_open_search_result: Option<Callback<SearchResult>>,
) -> impl IntoView {
    let title = result.title.clone();
    let description = result.description.clone();
    let resource_label = result
        .resource_label
        .clone()
        .unwrap_or_else(|| result.resource.clone());
    let id_label = result.id.to_string();
    let result_for_click = result.clone();
    let active = move || selected_idx.get() == idx;
    view! {
        <button
            type="button"
            id=format!("command-palette-option-{idx}")
            role="option"
            aria-selected=move || if active() { "true" } else { "false" }
            class=move || format!(
                "flex w-full cursor-pointer items-center justify-between gap-3 rounded-lg px-3 py-2 text-left text-sm transition-colors {}",
                if active() {
                    "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                } else {
                    "text-zinc-700 hover:bg-zinc-100 dark:text-zinc-300 dark:hover:bg-zinc-900"
                },
            )
            on:mouseenter=move |_| set_selected_idx.set(idx)
            on:click=move |_| {
                set_open.set(false);
                if let Some(callback) = on_open_search_result {
                    callback.run(result_for_click.clone());
                }
            }
        >
            <span class="flex min-w-0 flex-col">
                <span class="truncate font-medium">{title}</span>
                {description.map(|text| view! {
                    <span class="truncate text-xs opacity-70">{text}</span>
                })}
            </span>
            <span class="flex shrink-0 items-center gap-2">
                <span class="rounded bg-zinc-200/60 px-1.5 py-0.5 text-[10px] font-mono uppercase tracking-wider text-zinc-500 dark:bg-zinc-800 dark:text-zinc-400">
                    {resource_label}
                </span>
                <kbd class="font-mono text-xs opacity-60">{id_label}</kbd>
            </span>
        </button>
    }
}

#[cfg(target_arch = "wasm32")]
fn has_open_alert_dialog() -> bool {
    web_sys::window()
        .and_then(|win| win.document())
        .and_then(|doc| {
            doc.query_selector(r#"[role="alertdialog"][aria-modal="true"]"#)
                .ok()
        })
        .flatten()
        .is_some()
}

#[cfg(target_arch = "wasm32")]
fn has_open_guided_tour() -> bool {
    web_sys::window()
        .and_then(|win| win.document())
        .and_then(|doc| doc.query_selector(r#"[data-guided-tour="open"]"#).ok())
        .flatten()
        .is_some()
}

#[component]
pub fn CommandPalette(
    #[prop(into)] is_open: Signal<bool>,
    set_open: WriteSignal<bool>,
    #[prop(into)] items: Vec<CommandItem>,
    on_select: Callback<String>,
    /// Optional federated search provider. When absent the palette behaves
    /// exactly like the original local-only command palette.
    #[prop(optional)]
    search_provider: Option<SharedSearchProvider>,
    /// Optional caller context passed to `search_provider`. This is not a
    /// security boundary: the server derives authorization from the session.
    #[prop(optional, into)]
    search_caller: Option<Signal<SearchCaller>>,
    /// Called when a federated result is activated (keyboard or click).
    #[prop(optional, into)]
    on_open_search_result: Option<Callback<SearchResult>>,
    /// Optional resource-name → display-label map used for result groups.
    #[prop(optional)]
    resource_labels: Option<HashMap<String, String>>,
    /// Debounce in milliseconds before a federated search request is issued.
    #[prop(default = DEFAULT_SEARCH_DEBOUNCE_MS)]
    search_debounce_ms: u32,
) -> impl IntoView {
    let has_search = search_provider.is_some();
    let (query, set_query) = signal(String::new());
    let (selected_idx, set_selected_idx) = signal(0usize);
    let (federated_groups, set_federated_groups) = signal(Vec::<SearchGroup>::new());
    let (search_status, set_search_status) = signal(FederatedSearchStatus::Idle);
    let (search_generation, set_search_generation) = signal(0u64);

    let items_for_filter = items.clone();
    let filtered = Memo::new(move |_| {
        let needle = query.get().to_lowercase();
        if needle.trim().is_empty() {
            return items_for_filter.clone();
        }
        items_for_filter
            .iter()
            .filter(|item| {
                item.label.to_lowercase().contains(&needle)
                    || item.category.to_lowercase().contains(&needle)
                    || item.id.to_lowercase().contains(&needle)
            })
            .cloned()
            .collect::<Vec<_>>()
    });

    let flat_results =
        Memo::new(move |_| federated_groups.with(|groups| flatten_search_groups(groups)));

    Effect::new(move |_| {
        query.track();
        set_selected_idx.set(0);
    });

    // Keep the selection valid when local filtering or federated results
    // change (e.g. caller changes invalidate results while the query stays the
    // same).
    Effect::new(move |_| {
        let total = filtered.with(Vec::len) + flat_results.with(Vec::len);
        set_selected_idx.update(|idx| *idx = clamp_selection(*idx, total));
    });

    Effect::new(move |_| {
        if is_open.get() {
            set_query.set(String::new());
            set_selected_idx.set(0);
        }
    });

    // Debounced federated search with generation-based stale response
    // protection. Re-runs on open/query/caller changes and clears results when
    // the palette closes or the provider is absent.
    let provider_for_search = search_provider.clone();
    let labels_for_search = resource_labels.clone().unwrap_or_default();
    Effect::new(move |_| {
        let open = is_open.get();
        let raw_query = query.get();
        let caller = search_caller
            .map(|signal| signal.get())
            .unwrap_or(SearchCaller {
                role: Role::Viewer,
                subject: None,
            });

        let generation = search_generation.get_untracked().wrapping_add(1);
        set_search_generation.set(generation);

        let Some(provider) = provider_for_search.clone() else {
            set_federated_groups.set(Vec::new());
            set_search_status.set(FederatedSearchStatus::Idle);
            return;
        };

        if !should_search(open, true, &raw_query) {
            set_federated_groups.set(Vec::new());
            set_search_status.set(FederatedSearchStatus::Idle);
            return;
        }

        let labels = labels_for_search.clone();
        set_federated_groups.set(Vec::new());
        set_search_status.set(FederatedSearchStatus::Loading);

        leptos::task::spawn_local_scoped_with_cancellation(async move {
            if search_debounce_ms > 0 {
                gloo_timers::future::TimeoutFuture::new(search_debounce_ms).await;
            }

            let current = search_generation.get_untracked();
            if is_stale_response(is_open.get_untracked(), current, generation) {
                return;
            }

            let outcome = provider.search(SearchRequest::new(raw_query), caller).await;

            let current = search_generation.get_untracked();
            let Some(status) =
                status_after_outcome(is_open.get_untracked(), current, generation, &outcome)
            else {
                return;
            };

            match outcome {
                Ok(results) if status == FederatedSearchStatus::Ready => {
                    set_federated_groups.set(group_search_results(results, &labels));
                    set_search_status.set(status);
                }
                Ok(_) | Err(_) => set_search_status.set(status),
            }
        });
    });

    // Global keyboard listener; detaches on cleanup/unmount.
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;

        Effect::new(move |_| {
            let handle = window_event_listener_untyped("keydown", move |raw: web_sys::Event| {
                let Ok(event) = raw.dyn_into::<web_sys::KeyboardEvent>() else {
                    return;
                };
                if event.default_prevented() || has_open_guided_tour() {
                    return;
                }
                let key = event.key();
                let command = is_command_key(&event);

                if command && key.eq_ignore_ascii_case("k") {
                    if !is_open.get_untracked() && has_open_alert_dialog() {
                        return;
                    }
                    event.prevent_default();
                    set_open.update(|open| *open = !*open);
                    return;
                }

                if !is_open.get_untracked() {
                    return;
                }

                match key.as_str() {
                    "Escape" => {
                        event.prevent_default();
                        set_open.set(false);
                    }
                    "ArrowDown" => {
                        event.prevent_default();
                        let len = filtered.with(Vec::len) + flat_results.with(Vec::len);
                        if len > 0 {
                            set_selected_idx.update(|idx| {
                                *idx = next_selection(*idx, len, 1);
                            });
                        }
                    }
                    "ArrowUp" => {
                        event.prevent_default();
                        let len = filtered.with(Vec::len) + flat_results.with(Vec::len);
                        if len > 0 {
                            set_selected_idx.update(|idx| {
                                *idx = next_selection(*idx, len, -1);
                            });
                        }
                    }
                    "Enter" => {
                        event.prevent_default();
                        let current = selected_idx.get_untracked();
                        let local = filtered.with(|list| list.clone());
                        let flat = flat_results.with(|list| list.clone());
                        if let Some(activation) = activation_at(&local, &flat, current) {
                            set_open.set(false);
                            match activation {
                                PaletteActivation::Command(id) => on_select.run(id),
                                PaletteActivation::Result(result) => {
                                    if let Some(callback) = on_open_search_result {
                                        callback.run(result);
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            });
            on_cleanup(move || handle.remove());
        });
    }

    let placeholder = if has_search {
        "Search records or run a command…"
    } else {
        "Type a command or jump to a resource…"
    };

    view! {
        {move || {
            if !is_open.get() {
                return view! { <span class="hidden" /> }.into_any();
            }

            let results = filtered.get();
            let groups = federated_groups.get();
            let status = search_status.get();
            let local_len = results.len();

            let local_views = results
                .iter()
                .enumerate()
                .map(|(idx, item)| {
                    render_command_row(
                        idx,
                        item.clone(),
                        selected_idx,
                        set_selected_idx,
                        set_open,
                        on_select,
                    )
                    .into_any()
                })
                .collect_view();

            let local_section = (!results.is_empty()).then(|| {
                if has_search {
                    view! {
                        <div role="group" aria-label="Commands">
                            <div role="presentation" class="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-zinc-400">
                                "Commands"
                            </div>
                            <div class="space-y-0.5">{local_views}</div>
                        </div>
                    }
                    .into_any()
                } else {
                    view! { <div class="space-y-0.5">{local_views}</div> }.into_any()
                }
            });

            let mut next_index = local_len;
            let mut group_views: Vec<AnyView> = Vec::new();
            if has_search && status == FederatedSearchStatus::Ready {
                for group in groups {
                    let label = group.resource_label.clone();
                    let label_attr = label.clone();
                    let mut rows: Vec<AnyView> = Vec::new();
                    for result in group.results {
                        let idx = next_index;
                        next_index += 1;
                        rows.push(
                            render_result_row(
                                idx,
                                result,
                                selected_idx,
                                set_selected_idx,
                                set_open,
                                on_open_search_result,
                            )
                            .into_any(),
                        );
                    }
                    group_views.push(
                        view! {
                            <div role="group" aria-label=label_attr>
                                <div role="presentation" class="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-zinc-400">
                                    {label}
                                </div>
                                <div class="space-y-0.5">
                                    {rows.into_iter().collect_view()}
                                </div>
                            </div>
                        }
                        .into_any(),
                    );
                }
            }

            let federated_state = if has_search {
                match status.clone() {
                    FederatedSearchStatus::Loading => Some(
                        view! {
                            <div
                                role="status"
                                aria-live="polite"
                                class="px-3 py-6 text-center text-xs text-zinc-400"
                            >
                                "Searching records…"
                            </div>
                        }
                        .into_any(),
                    ),
                    FederatedSearchStatus::Error(message) => Some(
                        view! {
                            <div
                                role="alert"
                                class="px-3 py-6 text-center text-xs text-red-500 dark:text-red-400"
                            >
                                {format!("Search failed: {message}")}
                            </div>
                        }
                        .into_any(),
                    ),
                    FederatedSearchStatus::Empty => {
                        let message = if results.is_empty() {
                            "No matching commands or records found."
                        } else {
                            "No matching records found."
                        };
                        Some(
                            view! {
                                <div
                                    role="status"
                                    aria-live="polite"
                                    class="px-3 py-6 text-center text-xs text-zinc-400"
                                >
                                    {message}
                                </div>
                            }
                            .into_any(),
                        )
                    }
                    FederatedSearchStatus::Ready => Some(
                        view! {
                            <div class="space-y-1">
                                {group_views.into_iter().collect_view()}
                            </div>
                        }
                        .into_any(),
                    ),
                    FederatedSearchStatus::Idle => None,
                }
            } else {
                None
            };

            let show_local_empty = results.is_empty()
                && (match status {
                    FederatedSearchStatus::Idle => true,
                    _ => !has_search,
                });

            view! {
                <div
                    data-command-palette="open"
                    class="fixed inset-0 z-[70] flex items-start justify-center pt-24"
                >
                    <div
                        class="animate-in fade-in fixed inset-0 bg-black/50 backdrop-blur-sm"
                        on:click=move |_| set_open.set(false)
                    ></div>

                    <div class="animate-in zoom-in-95 relative z-50 w-full max-w-lg overflow-hidden rounded-xl border border-zinc-200 bg-white shadow-2xl dark:border-zinc-800 dark:bg-zinc-950">
                        <div class="flex items-center gap-3 border-b border-zinc-200 px-4 py-3 dark:border-zinc-800">
                            <span class="text-sm text-zinc-400">"⌕"</span>
                            <input
                                type="text"
                                autofocus=true
                                role="combobox"
                                aria-expanded="true"
                                aria-autocomplete="list"
                                aria-controls="command-palette-listbox"
                                aria-activedescendant=move || {
                                    let total = filtered.with(Vec::len)
                                        + flat_results.with(Vec::len);
                                    let idx = selected_idx.get();
                                    (total > 0 && idx < total)
                                        .then(|| format!("command-palette-option-{idx}"))
                                }
                                placeholder=placeholder
                                class="w-full bg-transparent text-sm text-zinc-900 placeholder:text-zinc-400 focus:outline-none dark:text-zinc-50"
                                prop:value=move || query.get()
                                on:input=move |event| set_query.set(event_target_value(&event))
                            />
                            <kbd class="hidden rounded border border-zinc-200 bg-zinc-100 px-1.5 py-0.5 text-[10px] font-mono text-zinc-500 sm:inline-block dark:border-zinc-800 dark:bg-zinc-900">
                                "ESC"
                            </kbd>
                        </div>

                        <div
                            id="command-palette-listbox"
                            role="listbox"
                            aria-label="Commands and search results"
                            aria-busy=move || if search_status.get() == FederatedSearchStatus::Loading { "true" } else { "false" }
                            class="max-h-80 space-y-1 overflow-y-auto p-2"
                        >
                            {local_section}
                            {federated_state}
                            {show_local_empty.then(|| view! {
                                <div
                                    role="status"
                                    aria-live="polite"
                                    class="py-8 text-center text-xs text-zinc-400"
                                >
                                    "No matching commands found."
                                </div>
                            })}
                        </div>

                        <div class="flex items-center justify-between border-t border-zinc-100 bg-zinc-50/60 px-4 py-2 text-[11px] text-zinc-400 dark:border-zinc-900 dark:bg-zinc-900/40">
                            <div class="flex items-center gap-3">
                                <span>"↑↓ Navigate"</span>
                                <span>"↵ Select"</span>
                                <span>"ESC Close"</span>
                            </div>
                            <span class="font-mono">"RustAdmin Command"</span>
                        </div>
                    </div>
                </div>
            }.into_any()
        }}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::RecordId;

    fn result(resource: &str, id: u64, title: &str) -> SearchResult {
        SearchResult {
            id: RecordId::Number(id),
            resource: resource.to_string(),
            resource_label: None,
            title: title.to_string(),
            description: None,
            url: None,
            score: None,
        }
    }

    #[test]
    fn search_runs_only_when_open_has_provider_and_non_empty_query() {
        assert!(should_search(true, true, "acme"));
        assert!(!should_search(false, true, "acme"));
        assert!(!should_search(true, false, "acme"));
        assert!(!should_search(true, true, ""));
        assert!(!should_search(true, true, "   \t\n"));
    }

    #[test]
    fn stale_responses_are_discarded_by_generation_and_closed_state() {
        assert!(!is_stale_response(true, 3, 3));
        assert!(is_stale_response(true, 4, 3));
        assert!(is_stale_response(false, 3, 3));
        assert!(is_stale_response(false, 4, 3));
    }

    #[test]
    fn status_transitions_cover_loading_empty_ready_and_error() {
        // While open with a provider and non-empty query the palette enters
        // Loading before the request resolves.
        assert!(should_search(true, true, "acme"));

        let empty: Result<Vec<SearchResult>, SearchError> = Ok(Vec::new());
        let ready: Result<Vec<SearchResult>, SearchError> =
            Ok(vec![result("customers", 1, "Acme")]);
        let failed: Result<Vec<SearchResult>, SearchError> = Err(SearchError::Timeout);

        assert_eq!(
            status_after_outcome(true, 2, 2, &empty),
            Some(FederatedSearchStatus::Empty)
        );
        assert_eq!(
            status_after_outcome(true, 2, 2, &ready),
            Some(FederatedSearchStatus::Ready)
        );
        assert_eq!(
            status_after_outcome(true, 2, 2, &failed),
            Some(FederatedSearchStatus::Error("timeout".to_string()))
        );
        // Stale generations and closed palettes never update the status.
        assert_eq!(status_after_outcome(true, 3, 2, &ready), None);
        assert_eq!(status_after_outcome(false, 2, 2, &ready), None);
    }

    #[test]
    fn navigation_wraps_and_handles_empty_lists() {
        assert_eq!(next_selection(0, 0, 1), 0);
        assert_eq!(next_selection(0, 0, -1), 0);
        assert_eq!(next_selection(0, 3, 1), 1);
        assert_eq!(next_selection(2, 3, 1), 0);
        assert_eq!(next_selection(0, 3, -1), 2);
        assert_eq!(next_selection(1, 3, -1), 0);
        // Out-of-range indices recover inside the list.
        assert_eq!(next_selection(5, 3, 1), 0);
        assert_eq!(next_selection(5, 3, -1), 1);
    }

    #[test]
    fn selection_is_clamped_when_entries_invalidate() {
        assert_eq!(clamp_selection(3, 4), 3);
        assert_eq!(clamp_selection(3, 2), 1);
        assert_eq!(clamp_selection(3, 1), 0);
        assert_eq!(clamp_selection(3, 0), 0);
        assert_eq!(clamp_selection(0, 0), 0);
    }

    #[test]
    fn activation_resolves_commands_then_grouped_results() {
        let local = vec![
            CommandItem::new("nav:customers", "Go to Customers", "Navigation"),
            CommandItem::new("action:audit", "Open audit", "Action"),
        ];
        let mut labels = HashMap::new();
        labels.insert("orders".to_string(), "Orders".to_string());
        let results = vec![
            result("orders", 2, "Order 2"),
            result("customers", 1, "Customer 1"),
            result("orders", 3, "Order 3"),
        ];
        let groups = group_search_results(results, &labels);
        // Groups are deterministic alphabetically by resource, preserving
        // provider order within each group.
        assert_eq!(
            groups
                .iter()
                .map(|group| (group.resource.as_str(), group.resource_label.as_str()))
                .collect::<Vec<_>>(),
            vec![("customers", "customers"), ("orders", "Orders")]
        );
        let flat = flatten_search_groups(&groups);
        assert_eq!(
            flat.iter()
                .map(|r| (r.resource.as_str(), r.id.clone()))
                .collect::<Vec<_>>(),
            vec![
                ("customers", RecordId::Number(1)),
                ("orders", RecordId::Number(2)),
                ("orders", RecordId::Number(3)),
            ]
        );

        assert_eq!(
            activation_at(&local, &flat, 0),
            Some(PaletteActivation::Command("nav:customers".to_string()))
        );
        assert_eq!(
            activation_at(&local, &flat, 1),
            Some(PaletteActivation::Command("action:audit".to_string()))
        );
        assert_eq!(
            activation_at(&local, &flat, 2),
            Some(PaletteActivation::Result(flat[0].clone()))
        );
        assert_eq!(
            activation_at(&local, &flat, 4),
            Some(PaletteActivation::Result(flat[2].clone()))
        );
        assert_eq!(activation_at(&local, &flat, 5), None);
        assert_eq!(activation_at(&[], &[], 0), None);
    }
}
