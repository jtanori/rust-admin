//! Relational reference display ([`reference_field`]) and async searchable
//! foreign-key picker ([`ReferenceAutocompleteInput`]).

use admin_core::{GetListParams, RecordId, SharedProvider};
use admin_query::{DataLoader, QueryClient};
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use serde::de::DeserializeOwned;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::utils::FOCUS_RING;

static LISTBOX_COUNTER: AtomicU64 = AtomicU64::new(1);

const DEFAULT_LABEL_KEYS: [&str; 6] = ["name", "title", "label", "email", "username", "code"];

/// A resolved record option shown in [`ReferenceAutocompleteInput`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferenceOption {
    pub id: RecordId,
    pub label: String,
}

fn value_to_display(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        serde_json::Value::Number(num) => Some(num.to_string()),
        serde_json::Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// Extracts `(id, display_label)` from a raw JSON record returned by a
/// `DataProvider`.
pub fn extract_reference_option(
    record: &serde_json::Value,
    label_field: Option<&str>,
) -> Option<ReferenceOption> {
    let map = record.as_object()?;
    let id = match map.get("id")? {
        serde_json::Value::Number(num) => num
            .as_u64()
            .map(RecordId::Number)
            .unwrap_or_else(|| RecordId::String(num.to_string())),
        serde_json::Value::String(text) if !text.trim().is_empty() => {
            RecordId::String(text.clone())
        }
        _ => return None,
    };

    let explicit = label_field
        .and_then(|key| map.get(key))
        .and_then(value_to_display);
    let label = explicit
        .or_else(|| {
            DEFAULT_LABEL_KEYS
                .iter()
                .find_map(|key| map.get(*key).and_then(value_to_display))
        })
        .unwrap_or_else(|| format!("#{id}"));

    Some(ReferenceOption { id, label })
}

/// Computes the next highlighted dropdown index for ArrowUp / ArrowDown wrapping.
pub fn next_highlighted_index(current: Option<usize>, len: usize, delta: isize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match current {
        None => {
            if delta >= 0 {
                Some(0)
            } else {
                Some(len - 1)
            }
        }
        Some(idx) => {
            let len_isize = len as isize;
            let clamped = (idx.min(len - 1)) as isize;
            Some((clamped + delta).rem_euclid(len_isize) as usize)
        }
    }
}

/// Returns `true` when an async response belongs to an older request sequence,
/// provider `source_epoch`, or cache `invalidation_revision`.
pub fn is_stale_response(
    request_seq: u64,
    latest_seq: u64,
    start_epoch: u64,
    current_epoch: u64,
    start_rev: u64,
    current_rev: u64,
) -> bool {
    request_seq != latest_seq || start_epoch != current_epoch || start_rev != current_rev
}

/// Renders a foreign key by resolving it through a batched loader.
///
/// All `ReferenceField`s rendered in the same microtask share a single request,
/// eliminating the classic N+1 waterfall.
pub fn reference_field<T, F, V>(
    record_id: Signal<RecordId>,
    fallback: &'static str,
    loader: Arc<DataLoader<T>>,
    render: F,
) -> impl IntoView
where
    T: admin_core::AdminResource + DeserializeOwned,
    F: Fn(T) -> V + Send + Sync + 'static,
    V: IntoView + 'static,
{
    let (resolved, set_resolved) = signal(Option::<T>::None);
    let render = Arc::new(render);

    Effect::new(move |_| {
        let id = record_id.get();
        let loader = loader.clone();
        let set_resolved = set_resolved;
        loader.load(id, move |value| set_resolved.set(value));
    });

    let render_for_view = render.clone();

    view! {
        <span class="inline-flex items-center">
            {move || match resolved.get() {
                Some(record) => (render_for_view)(record).into_any(),
                None => view! {
                    <span class="animate-pulse text-xs text-zinc-400">{fallback}</span>
                }.into_any(),
            }}
        </span>
    }
}

/// Async searchable foreign-key picker backed by [`SharedProvider`].
///
/// Queries `resource` lazily once opened (debounced on typing), guards against
/// out-of-order responses as well as provider `source_epoch` and cache
/// `invalidation_revision` changes, resolves the label of the currently
/// selected `RecordId`, and supports keyboard navigation (`ArrowDown`,
/// `ArrowUp`, `Enter`, `Escape`).
#[allow(clippy::too_many_lines)]
#[component]
pub fn ReferenceAutocompleteInput(
    #[prop(into)] resource: String,
    #[prop(into)] value: Signal<Option<RecordId>>,
    #[prop(into)] on_change: Callback<Option<RecordId>>,
    #[prop(into, optional)] label_field: Option<String>,
    #[prop(optional)] provider: Option<SharedProvider>,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(default = true)] clearable: bool,
    #[prop(default = 20)] page_size: u64,
    #[prop(default = 200)] debounce_ms: u32,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let provider = StoredValue::new(provider.or_else(use_context::<SharedProvider>));
    let invalidation_revision =
        use_context::<QueryClient>().map(|client| client.invalidation_revision);

    let resource_value = StoredValue::new(resource.clone());
    let label_field_value = StoredValue::new(label_field);
    let page_limit = page_size.clamp(1, 100);

    let listbox_id = StoredValue::new(id.as_ref().map_or_else(
        || {
            format!(
                "ra-ref-listbox-{}",
                LISTBOX_COUNTER.fetch_add(1, Ordering::Relaxed)
            )
        },
        |input_id| format!("{input_id}-listbox"),
    ));

    let open = RwSignal::new(false);
    let query = RwSignal::new(String::new());
    let options = RwSignal::new(Vec::<ReferenceOption>::new());
    // `(source_epoch, invalidation_revision)` under which `options` were loaded.
    let options_generation = RwSignal::new(Option::<(u64, u64)>::None);
    // `(id, label, source_epoch, invalidation_revision)` for the selected value.
    let resolved = RwSignal::new(Option::<(RecordId, String, u64, u64)>::None);
    let loading = RwSignal::new(false);
    let error = RwSignal::new(Option::<String>::None);
    let highlighted = RwSignal::new(Option::<usize>::None);
    let refresh_nonce = RwSignal::new(0u64);

    let search_seq = StoredValue::new(Arc::new(AtomicU64::new(0)));
    let resolve_seq = StoredValue::new(Arc::new(AtomicU64::new(0)));

    let has_provider = provider.with_value(Option::is_some);
    let is_disabled = move || !has_provider || disabled.map(|flag| flag.get()).unwrap_or(false);
    let is_disabled_untracked =
        move || !has_provider || disabled.map(|flag| flag.get_untracked()).unwrap_or(false);

    let read_revision_tracked = move || {
        invalidation_revision
            .map(|signal| signal.get())
            .unwrap_or(0)
    };
    let read_revision_untracked = move || {
        invalidation_revision
            .and_then(|signal| signal.try_get_untracked())
            .unwrap_or(0)
    };
    let current_epoch =
        move || provider.with_value(|slot| slot.as_ref().map_or(0, |client| client.source_epoch()));

    // Drop cached options and labels whenever the global query cache invalidates.
    Effect::new(move |prev: Option<u64>| {
        let rev = read_revision_tracked();
        if prev.is_some_and(|prior| prior != rev) {
            search_seq.with_value(|seq| seq.fetch_add(1, Ordering::SeqCst));
            resolve_seq.with_value(|seq| seq.fetch_add(1, Ordering::SeqCst));
            options.set(Vec::new());
            options_generation.set(None);
            resolved.set(None);
            error.set(None);
            highlighted.set(None);
            loading.set(false);
        }
        rev
    });

    // Resolve the display label for the currently selected `RecordId`.
    Effect::new(move |_| {
        let selected = value.get();
        let rev = read_revision_tracked();
        let Some(id) = selected else {
            resolve_seq.with_value(|seq| seq.fetch_add(1, Ordering::SeqCst));
            resolved.set(None);
            return;
        };
        let Some(client) = provider.get_value() else {
            return;
        };
        let start_epoch = client.source_epoch();

        let already_resolved = resolved.with_untracked(|slot| {
            slot.as_ref().is_some_and(|(rid, _, epoch, rrev)| {
                *rid == id && *epoch == start_epoch && *rrev == rev
            })
        });
        if already_resolved {
            return;
        }

        if options_generation.get_untracked() == Some((start_epoch, rev)) {
            if let Some(found) = options.with_untracked(|list| {
                list.iter()
                    .find(|option| option.id == id)
                    .map(|option| option.label.clone())
            }) {
                resolved.set(Some((id, found, start_epoch, rev)));
                return;
            }
        }

        let counter = resolve_seq.get_value();
        let token = counter.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        let target_resource = resource_value.get_value();
        let target_label_field = label_field_value.get_value();
        let id_for_fetch = id.clone();

        leptos::task::spawn_local(async move {
            let result = client.get_one_raw(&target_resource, &id_for_fetch).await;
            let live_rev = match invalidation_revision {
                Some(signal) => {
                    let Some(live) = signal.try_get_untracked() else {
                        return;
                    };
                    live
                }
                None => 0,
            };
            let live_epoch = client.source_epoch();
            let latest = counter.load(Ordering::SeqCst);
            if is_stale_response(token, latest, start_epoch, live_epoch, rev, live_rev) {
                return;
            }
            if let Ok(record) = result {
                let label = extract_reference_option(&record, target_label_field.as_deref())
                    .map(|option| option.label)
                    .unwrap_or_else(|| format!("#{id_for_fetch}"));
                let _ = resolved.try_set(Some((id_for_fetch, label, start_epoch, rev)));
            }
        });
    });

    // Fetch matching options lazily whenever the dropdown is open.
    Effect::new(move |_| {
        let is_open = open.get();
        let term = query.get();
        let rev = read_revision_tracked();
        let _ = refresh_nonce.get();
        let disabled_now = is_disabled();

        if !is_open || disabled_now {
            search_seq.with_value(|seq| seq.fetch_add(1, Ordering::SeqCst));
            loading.set(false);
            highlighted.set(None);
            if is_open && disabled_now {
                open.set(false);
            }
            return;
        }

        let Some(client) = provider.get_value() else {
            return;
        };
        let start_epoch = client.source_epoch();
        if options_generation.get_untracked() != Some((start_epoch, rev)) {
            options.set(Vec::new());
            options_generation.set(None);
            highlighted.set(None);
        }
        if resolved.with_untracked(|slot| {
            slot.as_ref()
                .is_some_and(|(_, _, epoch, rrev)| *epoch != start_epoch || *rrev != rev)
        }) {
            resolved.set(None);
        }

        let counter = search_seq.get_value();
        let token = counter.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        loading.set(true);
        error.set(None);

        let delay = if term.trim().is_empty() {
            0
        } else {
            debounce_ms
        };
        let target_resource = resource_value.get_value();
        let target_label_field = label_field_value.get_value();

        leptos::task::spawn_local(async move {
            if delay > 0 {
                TimeoutFuture::new(delay).await;
            }
            let live_rev = match invalidation_revision {
                Some(signal) => {
                    let Some(live) = signal.try_get_untracked() else {
                        return;
                    };
                    live
                }
                None => 0,
            };
            let live_epoch = client.source_epoch();
            let latest = counter.load(Ordering::SeqCst);
            if is_stale_response(token, latest, start_epoch, live_epoch, rev, live_rev) {
                if token == latest {
                    let _ = loading.try_set(false);
                }
                return;
            }

            let params = GetListParams::new(1, page_limit).with_search(term);
            let result = client.get_list_raw(&target_resource, params).await;

            let live_rev = match invalidation_revision {
                Some(signal) => {
                    let Some(live) = signal.try_get_untracked() else {
                        return;
                    };
                    live
                }
                None => 0,
            };
            let live_epoch = client.source_epoch();
            let latest = counter.load(Ordering::SeqCst);
            if is_stale_response(token, latest, start_epoch, live_epoch, rev, live_rev) {
                if start_epoch != live_epoch
                    && options_generation.try_get_untracked().flatten() == Some((start_epoch, rev))
                {
                    let _ = options.try_set(Vec::new());
                    let _ = options_generation.try_set(None);
                }
                if token == latest {
                    let _ = loading.try_set(false);
                }
                return;
            }

            let _ = loading.try_set(false);
            match result {
                Ok(page) => {
                    let parsed: Vec<ReferenceOption> = page
                        .data
                        .iter()
                        .filter_map(|record| {
                            extract_reference_option(record, target_label_field.as_deref())
                        })
                        .collect();
                    let next_highlight = (!parsed.is_empty()).then_some(0);
                    let _ = options.try_set(parsed);
                    let _ = options_generation.try_set(Some((start_epoch, rev)));
                    let _ = highlighted.try_set(next_highlight);
                }
                Err(err) => {
                    let _ = options.try_set(Vec::new());
                    let _ = options_generation.try_set(None);
                    let _ = highlighted.try_set(None);
                    let _ = error.try_set(Some(err.to_string()));
                }
            }
        });
    });

    let selected_display = move || {
        let Some(id) = value.get() else {
            return String::new();
        };
        let rev = read_revision_tracked();
        let epoch = current_epoch();
        if let Some(label) = resolved.with(|slot| {
            slot.as_ref()
                .filter(|(rid, _, e, r)| *rid == id && *e == epoch && *r == rev)
                .map(|(_, label, _, _)| label.clone())
        }) {
            return label;
        }
        if options_generation.get() == Some((epoch, rev)) {
            if let Some(label) = options.with(|list| {
                list.iter()
                    .find(|option| option.id == id)
                    .map(|option| option.label.clone())
            }) {
                return label;
            }
        }
        format!("#{id}")
    };

    let select_option = move |option: ReferenceOption| {
        if is_disabled_untracked() {
            return;
        }
        let epoch = current_epoch();
        let rev = read_revision_untracked();
        if options_generation.get_untracked() != Some((epoch, rev)) {
            options.set(Vec::new());
            options_generation.set(None);
            resolved.set(None);
            highlighted.set(None);
            error.set(Some(
                "Data source changed — refreshing results…".to_string(),
            ));
            refresh_nonce.update(|count| *count = count.wrapping_add(1));
            return;
        }
        resolved.set(Some((option.id.clone(), option.label, epoch, rev)));
        query.set(String::new());
        open.set(false);
        highlighted.set(None);
        on_change.run(Some(option.id));
    };

    let default_placeholder = if has_provider {
        placeholder.unwrap_or_else(|| format!("Search {resource}…"))
    } else {
        "No data provider available".to_string()
    };

    let can_clear = move || clearable && !is_disabled() && value.with(Option::is_some);

    view! {
        <div class=format!("relative {class}")>
            <div class="relative flex items-center">
                <input
                    id=id
                    type="text"
                    role="combobox"
                    autocomplete="off"
                    aria-expanded=move || if open.get() { "true" } else { "false" }
                    aria-autocomplete="list"
                    aria-controls=listbox_id.get_value()
                    aria-activedescendant=move || {
                        open.get()
                            .then(|| highlighted.get())
                            .flatten()
                            .map(|idx| format!("{}-opt-{idx}", listbox_id.get_value()))
                    }
                    disabled=is_disabled
                    placeholder=move || {
                        if open.get() {
                            let label = selected_display();
                            if label.is_empty() {
                                default_placeholder.clone()
                            } else {
                                label
                            }
                        } else {
                            default_placeholder.clone()
                        }
                    }
                    prop:value=move || {
                        if open.get() {
                            query.get()
                        } else {
                            selected_display()
                        }
                    }
                    class=move || {
                        let border = if has_error.map(|flag| flag.get()).unwrap_or(false) {
                            "border-rose-500 text-rose-900 focus-visible:ring-rose-500 dark:text-rose-100"
                        } else {
                            "border-zinc-200 text-zinc-900 dark:border-zinc-800 dark:text-zinc-50"
                        };
                        let pad_right = if can_clear() { "pr-8" } else { "pr-3" };
                        format!(
                            "flex h-9 w-full rounded-md border bg-white py-1 pl-3 {pad_right} text-sm shadow-sm transition-colors placeholder:text-zinc-400 disabled:cursor-not-allowed disabled:opacity-50 dark:bg-zinc-950 {border} {FOCUS_RING}"
                        )
                    }
                    on:focus=move |_| {
                        if !is_disabled_untracked() {
                            open.set(true);
                        }
                    }
                    on:click=move |_| {
                        if !is_disabled_untracked() && !open.get_untracked() {
                            open.set(true);
                        }
                    }
                    on:input=move |event| {
                        query.set(event_target_value(&event));
                        if !open.get_untracked() && !is_disabled_untracked() {
                            open.set(true);
                        }
                    }
                    on:keydown=move |event| match event.key().as_str() {
                        "ArrowDown" => {
                            event.prevent_default();
                            if !open.get_untracked() {
                                if !is_disabled_untracked() {
                                    open.set(true);
                                }
                            } else {
                                let len = options.with_untracked(Vec::len);
                                highlighted.update(|current| {
                                    *current = next_highlighted_index(*current, len, 1);
                                });
                            }
                        }
                        "ArrowUp" => {
                            event.prevent_default();
                            if !open.get_untracked() {
                                if !is_disabled_untracked() {
                                    open.set(true);
                                }
                            } else {
                                let len = options.with_untracked(Vec::len);
                                highlighted.update(|current| {
                                    *current = next_highlighted_index(*current, len, -1);
                                });
                            }
                        }
                        "Enter" if open.get_untracked() => {
                            event.prevent_default();
                            let chosen = highlighted.get_untracked().and_then(|idx| {
                                options.with_untracked(|list| list.get(idx).cloned())
                            });
                            if let Some(option) = chosen {
                                select_option(option);
                            }
                        }
                        "Escape" if open.get_untracked() => {
                            event.prevent_default();
                            open.set(false);
                            query.set(String::new());
                            highlighted.set(None);
                        }
                        _ => {}
                    }
                    on:blur=move |_| {
                        open.set(false);
                        query.set(String::new());
                        highlighted.set(None);
                        if let Some(handler) = on_blur {
                            handler.run(());
                        }
                    }
                />

                {move || {
                    can_clear().then(|| view! {
                        <button
                            type="button"
                            aria-label="Clear selection"
                            title="Clear"
                            class=format!(
                                "absolute right-1.5 flex h-6 w-6 cursor-pointer items-center justify-center rounded text-xs text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200 {FOCUS_RING}"
                            )
                            on:mousedown=move |event| event.prevent_default()
                            on:click=move |_| {
                                resolved.set(None);
                                query.set(String::new());
                                highlighted.set(None);
                                on_change.run(None);
                            }
                        >
                            "×"
                        </button>
                    })
                }}
            </div>

            {move || {
                open.get().then(|| view! {
                    <div
                        id=listbox_id.get_value()
                        role="listbox"
                        class="absolute left-0 right-0 z-40 mt-1 max-h-56 overflow-y-auto rounded-md border border-zinc-200 bg-white p-1 text-xs shadow-lg dark:border-zinc-800 dark:bg-zinc-900"
                    >
                        {move || {
                            if let Some(message) = error.get() {
                                return view! {
                                    <div class="flex items-center justify-between gap-2 px-2 py-2 text-rose-600 dark:text-rose-400">
                                        <span class="truncate">{message}</span>
                                        <button
                                            type="button"
                                            class="shrink-0 cursor-pointer underline"
                                            on:mousedown=move |event| event.prevent_default()
                                            on:click=move |_| {
                                                refresh_nonce.update(|count| *count = count.wrapping_add(1));
                                            }
                                        >
                                            "Retry"
                                        </button>
                                    </div>
                                }
                                .into_any();
                            }

                            let list = options.get();
                            if list.is_empty() {
                                let status = if loading.get() {
                                    "Searching…"
                                } else {
                                    "No matching records."
                                };
                                return view! {
                                    <div class="px-2 py-2 text-zinc-400">{status}</div>
                                }
                                .into_any();
                            }

                            let current_id = value.get();
                            let prefix = listbox_id.get_value();
                            list.into_iter()
                                .enumerate()
                                .map(|(idx, option)| {
                                    let option_id = format!("{prefix}-opt-{idx}");
                                    let is_selected = current_id.as_ref() == Some(&option.id);
                                    let display_id = option.id.to_string();
                                    let display_label = option.label.clone();
                                    let option_for_click = option;
                                    view! {
                                        <button
                                            id=option_id
                                            type="button"
                                            role="option"
                                            aria-selected=if is_selected { "true" } else { "false" }
                                            class=move || {
                                                let active = highlighted.get() == Some(idx);
                                                let tone = if active {
                                                    "bg-indigo-500/15 text-indigo-700 dark:text-indigo-300"
                                                } else if is_selected {
                                                    "bg-zinc-100 font-medium text-zinc-900 dark:bg-zinc-800 dark:text-zinc-50"
                                                } else {
                                                    "text-zinc-700 hover:bg-zinc-100 dark:text-zinc-200 dark:hover:bg-zinc-800"
                                                };
                                                format!(
                                                    "flex w-full cursor-pointer items-center justify-between gap-2 rounded px-2 py-1.5 text-left {tone}"
                                                )
                                            }
                                            on:mouseenter=move |_| highlighted.set(Some(idx))
                                            on:mousedown=move |event| event.prevent_default()
                                            on:click=move |_| select_option(option_for_click.clone())
                                        >
                                            <span class="truncate">{display_label}</span>
                                            <span class="shrink-0 font-mono text-[10px] text-zinc-400">
                                                "#" {display_id}
                                            </span>
                                        </button>
                                    }
                                })
                                .collect_view()
                                .into_any()
                        }}
                    </div>
                })
            }}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extract_reference_option_prefers_explicit_then_common_then_id() {
        let explicit = json!({"id": 7, "name": "Fallback", "company": "Acme Corp"});
        assert_eq!(
            extract_reference_option(&explicit, Some("company")),
            Some(ReferenceOption {
                id: RecordId::Number(7),
                label: "Acme Corp".into(),
            })
        );

        let common = json!({"id": "org-1", "title": "Platform"});
        assert_eq!(
            extract_reference_option(&common, Some("missing")),
            Some(ReferenceOption {
                id: RecordId::String("org-1".into()),
                label: "Platform".into(),
            })
        );

        let id_only = json!({"id": 42, "name": "   "});
        assert_eq!(
            extract_reference_option(&id_only, None),
            Some(ReferenceOption {
                id: RecordId::Number(42),
                label: "#42".into(),
            })
        );

        assert_eq!(
            extract_reference_option(&json!({"name": "No id"}), None),
            None
        );
        assert_eq!(extract_reference_option(&json!({"id": "  "}), None), None);
        assert_eq!(
            extract_reference_option(&json!("not-an-object"), None),
            None
        );
    }

    #[test]
    fn next_highlighted_index_wraps_safely() {
        assert_eq!(next_highlighted_index(None, 0, 1), None);
        assert_eq!(next_highlighted_index(None, 3, 1), Some(0));
        assert_eq!(next_highlighted_index(None, 3, -1), Some(2));
        assert_eq!(next_highlighted_index(Some(2), 3, 1), Some(0));
        assert_eq!(next_highlighted_index(Some(0), 3, -1), Some(2));
        assert_eq!(next_highlighted_index(Some(9), 3, 1), Some(0));
    }

    #[test]
    fn is_stale_response_detects_seq_epoch_and_revision_drift() {
        assert!(!is_stale_response(5, 5, 1, 1, 2, 2));
        assert!(is_stale_response(4, 5, 1, 1, 2, 2));
        assert!(is_stale_response(5, 5, 0, 1, 2, 2));
        assert!(is_stale_response(5, 5, 1, 1, 1, 2));
    }
}
