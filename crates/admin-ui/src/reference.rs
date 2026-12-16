//! Relational reference display ([`reference_field`]) and async searchable
//! foreign-key picker ([`ReferenceAutocompleteInput`]).

use admin_core::{GetListParams, RecordId, SharedProvider};
use admin_query::{DataLoader, QueryClient};
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use serde::de::DeserializeOwned;
use std::collections::HashSet;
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

/// Restricts which [`RecordId`] variants [`ReferenceAutocompleteInput`]
/// displays and accepts so typed foreign-key fields round-trip without losing
/// their variant or empty-sentinel meaning.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReferenceIdFilter {
    /// Accept any [`RecordId`] (`RecordId` / `Option<RecordId>` fields).
    #[default]
    Any,
    /// Accept any native [`RecordId::Number`] (`Option<u64>` fields).
    Number,
    /// Accept non-zero native [`RecordId::Number`] (bare `u64` fields where `0`
    /// denotes an unset reference).
    NonZeroNumber,
    /// Accept only native [`RecordId::String`] (`String` / `Option<String>`
    /// fields) so numeric IDs are never coerced into strings that fail exact-ID
    /// lookup.
    String,
}

impl ReferenceIdFilter {
    /// Returns `true` when `id` matches this filter.
    pub fn accepts(self, id: &RecordId) -> bool {
        match (self, id) {
            (Self::Any, _) | (Self::Number, RecordId::Number(_)) => true,
            (Self::NonZeroNumber, RecordId::Number(n)) => *n != 0,
            (Self::String, RecordId::String(_)) => true,
            _ => false,
        }
    }
}

/// Extracts `(id, display_label)` from a raw JSON record returned by a
/// `DataProvider`, reading the primary key from `"id"`.
pub fn extract_reference_option(
    record: &serde_json::Value,
    label_field: Option<&str>,
) -> Option<ReferenceOption> {
    extract_reference_option_with_id(record, "id", label_field)
}

/// Extracts `(id, display_label)` from a raw JSON record returned by a
/// `DataProvider`, reading the primary key from `id_field`.
pub fn extract_reference_option_with_id(
    record: &serde_json::Value,
    id_field: &str,
    label_field: Option<&str>,
) -> Option<ReferenceOption> {
    let map = record.as_object()?;
    let id_key = if id_field.trim().is_empty() {
        "id"
    } else {
        id_field.trim()
    };
    let id = match map.get(id_key)? {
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

/// Returns the extracted display label only when `record`'s ID matches
/// `expected_id`, preventing a misrouted/aliased response from attaching a
/// different record's label to the selected ID.
pub(crate) fn extract_matching_reference_label(
    record: &serde_json::Value,
    expected_id: &RecordId,
    id_field: &str,
    label_field: Option<&str>,
) -> Option<String> {
    let option = extract_reference_option_with_id(record, id_field, label_field)?;
    (option.id == *expected_id).then_some(option.label)
}

/// Returns `true` when a still-current async request (`token == latest`)
/// observes a different `live_epoch` than `stored_epoch`, meaning it may clear
/// that stale cached entry without overwriting state from a newer request or
/// source epoch.
fn should_clear_stale_epoch_entry(
    token: u64,
    latest: u64,
    stored_epoch: u64,
    live_epoch: u64,
) -> bool {
    token == latest && stored_epoch != live_epoch
}

/// Returns `true` when additional server pages remain after fetching
/// `requested_page` (`1`-indexed) with `raw_len` raw items before filtering.
pub(crate) fn has_more_pages(
    requested_page: u64,
    page_limit: u64,
    raw_len: usize,
    total: u64,
) -> bool {
    if raw_len == 0 {
        return false;
    }
    let fetched = requested_page
        .saturating_sub(1)
        .saturating_mul(page_limit)
        .saturating_add(raw_len as u64);
    fetched < total
}

/// Filters `incoming` options against `seen`, assigning consecutive indices
/// starting at `start_idx` and returning only the newly added `(index, Arc)`
/// entries so callers can extend the list without re-indexing or cloning
/// previously loaded rows.
pub(crate) fn collect_new_reference_rows(
    start_idx: usize,
    seen: &mut HashSet<RecordId>,
    incoming: Vec<ReferenceOption>,
) -> Vec<(usize, Arc<ReferenceOption>)> {
    let mut added = Vec::new();
    for option in incoming {
        if seen.insert(option.id.clone()) {
            let idx = start_idx + added.len();
            added.push((idx, Arc::new(option)));
        }
    }
    added
}

/// Computes the next highlighted dropdown index for ArrowUp / ArrowDown wrapping.
pub(crate) fn next_highlighted_index(
    current: Option<usize>,
    len: usize,
    delta: isize,
) -> Option<usize> {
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
    /// Serialized primary-key property name on the target resource (defaults to
    /// `"id"` for resources using `#[admin(id)] id: ...`).
    #[prop(default = "id".to_string(), into)]
    id_field: String,
    #[prop(into, optional)] label_field: Option<String>,
    #[prop(optional)] provider: Option<SharedProvider>,
    /// Optional reactive source-epoch signal (for example from a resilient
    /// provider switcher) so cached options and resolved labels refresh even
    /// without a [`QueryClient`] cache invalidation.
    #[prop(into, optional)]
    source_epoch: Option<Signal<u64>>,
    /// Restricts which [`RecordId`] variants are offered and selectable so
    /// typed foreign-key fields round-trip without coercion or sentinel loss.
    #[prop(default = ReferenceIdFilter::Any)]
    id_filter: ReferenceIdFilter,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] described_by: Option<String>,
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
    let normalized_id_field = id_field.trim();
    let id_field_value = StoredValue::new(if normalized_id_field.is_empty() {
        "id".to_string()
    } else {
        normalized_id_field.to_string()
    });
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
    let page = RwSignal::new(1u64);
    let has_more = RwSignal::new(false);
    let total_count = RwSignal::new(Option::<u64>::None);
    // Append-only `(index, Arc<ReferenceOption>)` within each `list_generation`
    // so keyed `<For>` reuses already-rendered rows without cloning strings.
    let options = RwSignal::new(Vec::<(usize, Arc<ReferenceOption>)>::new());
    let seen_option_ids = StoredValue::new(HashSet::<RecordId>::new());
    let list_generation = StoredValue::new(0u64);
    // `(source_epoch, invalidation_revision, query)` under which `options` were loaded.
    let options_generation = RwSignal::new(Option::<(u64, u64, String)>::None);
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
    let read_epoch_tracked = move || {
        if let Some(signal) = source_epoch {
            let _ = signal.get();
        }
        current_epoch()
    };

    let clear_resolved_if_stale = move |token: u64, latest: u64, live_epoch: u64| {
        let should_clear = resolved
            .try_with_untracked(|slot| {
                slot.as_ref().is_some_and(|(_, _, stored_epoch, _)| {
                    should_clear_stale_epoch_entry(token, latest, *stored_epoch, live_epoch)
                })
            })
            .unwrap_or(false);
        if should_clear {
            let _ = resolved.try_set(None);
        }
    };

    let reset_options = move || {
        seen_option_ids.update_value(HashSet::clear);
        list_generation.update_value(|generation| *generation = generation.wrapping_add(1));
        options.set(Vec::new());
        options_generation.set(None);
        highlighted.set(None);
        has_more.set(false);
        total_count.set(None);
    };

    // Drop cached options and labels whenever the global query cache invalidates
    // or an optional reactive `source_epoch` signal advances.
    Effect::new(move |prev: Option<(u64, u64)>| {
        let rev = read_revision_tracked();
        let ext_epoch = source_epoch.map(|signal| signal.get()).unwrap_or(0);
        if prev.is_some_and(|prior| prior != (rev, ext_epoch)) {
            search_seq.with_value(|seq| seq.fetch_add(1, Ordering::SeqCst));
            resolve_seq.with_value(|seq| seq.fetch_add(1, Ordering::SeqCst));
            reset_options();
            resolved.set(None);
            page.set(1);
            error.set(None);
            loading.set(false);
        }
        (rev, ext_epoch)
    });

    // Resolve the display label for the currently selected `RecordId`.
    Effect::new(move |_| {
        let selected = value.get();
        let rev = read_revision_tracked();
        let start_epoch = read_epoch_tracked();
        let Some(id) = selected else {
            resolve_seq.with_value(|seq| seq.fetch_add(1, Ordering::SeqCst));
            resolved.set(None);
            return;
        };
        let Some(client) = provider.get_value() else {
            return;
        };

        let already_resolved = resolved.with_untracked(|slot| {
            slot.as_ref().is_some_and(|(rid, _, epoch, rrev)| {
                *rid == id && *epoch == start_epoch && *rrev == rev
            })
        });
        if already_resolved {
            // Supersede any in-flight lookup for a previously selected ID.
            resolve_seq.with_value(|seq| seq.fetch_add(1, Ordering::SeqCst));
            return;
        }

        let options_match_source = options_generation.with_untracked(|slot| {
            slot.as_ref()
                .is_some_and(|(epoch, rrev, _)| *epoch == start_epoch && *rrev == rev)
        });
        if options_match_source {
            if let Some(found) = options.with_untracked(|list| {
                list.iter()
                    .find(|(_, option)| option.id == id)
                    .map(|(_, option)| option.label.clone())
            }) {
                // Supersede any in-flight lookup before storing the cached label.
                resolve_seq.with_value(|seq| seq.fetch_add(1, Ordering::SeqCst));
                resolved.set(Some((id, found, start_epoch, rev)));
                return;
            }
        }

        let counter = resolve_seq.get_value();
        let token = counter.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        let target_resource = resource_value.get_value();
        let target_id_field = id_field_value.get_value();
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
                if start_epoch != live_epoch {
                    clear_resolved_if_stale(token, latest, live_epoch);
                }
                return;
            }
            if value.try_get_untracked().flatten().as_ref() != Some(&id_for_fetch) {
                return;
            }
            if let Ok(record) = result {
                if let Some(label) = extract_matching_reference_label(
                    &record,
                    &id_for_fetch,
                    &target_id_field,
                    target_label_field.as_deref(),
                ) {
                    let _ = resolved.try_set(Some((id_for_fetch, label, start_epoch, rev)));
                }
            }
        });
    });

    // Fetch matching options lazily whenever the dropdown is open, supporting
    // both fresh page-1 searches and appending subsequent pages via "Load more".
    Effect::new(move |_| {
        let is_open = open.get();
        let term = query.get();
        let requested_page = page.get();
        let rev = read_revision_tracked();
        let start_epoch = read_epoch_tracked();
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

        let same_query_generation = options_generation.with_untracked(|slot| {
            slot.as_ref()
                .is_some_and(|(e, r, q)| *e == start_epoch && *r == rev && q == &term)
        });
        let appending = requested_page > 1 && same_query_generation;
        let effective_page = if appending { requested_page } else { 1 };
        if !appending {
            if requested_page != 1 {
                page.set(1);
                return;
            }
            reset_options();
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

        let delay = if appending || term.trim().is_empty() {
            0
        } else {
            debounce_ms
        };
        let target_resource = resource_value.get_value();
        let target_id_field = id_field_value.get_value();
        let target_label_field = label_field_value.get_value();
        let query_for_request = term.clone();

        leptos::task::spawn_local(async move {
            let try_reset_options = || {
                let _ = seen_option_ids.try_update_value(HashSet::clear);
                let _ = list_generation
                    .try_update_value(|generation| *generation = generation.wrapping_add(1));
                let _ = options.try_set(Vec::new());
                let _ = options_generation.try_set(None);
                let _ = highlighted.try_set(None);
                let _ = has_more.try_set(false);
                let _ = total_count.try_set(None);
            };
            let clear_stale_search_state = |latest: u64, live_epoch: u64| {
                let clear_options = options_generation
                    .try_with_untracked(|slot| {
                        slot.as_ref().is_some_and(|(stored_epoch, _, _)| {
                            should_clear_stale_epoch_entry(token, latest, *stored_epoch, live_epoch)
                        })
                    })
                    .unwrap_or(false);
                if clear_options {
                    try_reset_options();
                }
                clear_resolved_if_stale(token, latest, live_epoch);
            };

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
                    if start_epoch != live_epoch {
                        clear_stale_search_state(latest, live_epoch);
                    }
                    let _ = loading.try_set(false);
                }
                return;
            }

            let params =
                GetListParams::new(effective_page, page_limit).with_search(query_for_request);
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
                if token == latest {
                    if start_epoch != live_epoch {
                        clear_stale_search_state(latest, live_epoch);
                    }
                    let _ = loading.try_set(false);
                }
                return;
            }

            let _ = loading.try_set(false);
            match result {
                Ok(result_page) => {
                    let raw_len = result_page.data.len();
                    let total = result_page.total;
                    let parsed: Vec<ReferenceOption> = result_page
                        .data
                        .iter()
                        .filter_map(|record| {
                            extract_reference_option_with_id(
                                record,
                                &target_id_field,
                                target_label_field.as_deref(),
                            )
                        })
                        .filter(|option| id_filter.accepts(&option.id))
                        .collect();
                    let more = has_more_pages(effective_page, page_limit, raw_len, total);
                    if appending {
                        let start_idx = options.try_with_untracked(Vec::len).unwrap_or(0);
                        let added = seen_option_ids
                            .try_update_value(|seen| {
                                collect_new_reference_rows(start_idx, seen, parsed)
                            })
                            .unwrap_or_default();
                        if !added.is_empty() {
                            let _ = options.try_update(|list| list.extend(added));
                        }
                        if highlighted.try_get_untracked().flatten().is_none()
                            && options
                                .try_with_untracked(|list| !list.is_empty())
                                .unwrap_or(false)
                        {
                            let _ = highlighted.try_set(Some(0));
                        }
                    } else {
                        let mut fresh_seen = HashSet::with_capacity(parsed.len());
                        let fresh = collect_new_reference_rows(0, &mut fresh_seen, parsed);
                        let next_highlight = (!fresh.is_empty()).then_some(0);
                        let _ = seen_option_ids.try_update_value(|slot| *slot = fresh_seen);
                        let _ = list_generation.try_update_value(|generation| {
                            *generation = generation.wrapping_add(1);
                        });
                        let _ = options.try_set(fresh);
                        let _ = highlighted.try_set(next_highlight);
                    }
                    let _ = options_generation.try_set(Some((start_epoch, rev, term)));
                    let _ = has_more.try_set(more);
                    let _ = total_count.try_set(Some(total));
                }
                Err(err) => {
                    if !appending {
                        try_reset_options();
                    }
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
        let epoch = read_epoch_tracked();
        if let Some(label) = resolved.with(|slot| {
            slot.as_ref()
                .filter(|(rid, _, e, r)| *rid == id && *e == epoch && *r == rev)
                .map(|(_, label, _, _)| label.clone())
        }) {
            return label;
        }
        let matches_source = options_generation.with(|slot| {
            slot.as_ref()
                .is_some_and(|(e, r, _)| *e == epoch && *r == rev)
        });
        if matches_source {
            if let Some(label) = options.with(|list| {
                list.iter()
                    .find(|(_, option)| option.id == id)
                    .map(|(_, option)| option.label.clone())
            }) {
                return label;
            }
        }
        format!("#{id}")
    };

    let trigger_retry = move || {
        error.set(None);
        refresh_nonce.update(|count| *count = count.wrapping_add(1));
    };

    let select_option = move |option: ReferenceOption| {
        if is_disabled_untracked() || !id_filter.accepts(&option.id) {
            return;
        }
        let epoch = current_epoch();
        let rev = read_revision_untracked();
        let active_query = query.get_untracked();
        let matches_generation = options_generation.with_untracked(|slot| {
            slot.as_ref()
                .is_some_and(|(e, r, q)| *e == epoch && *r == rev && *q == active_query)
        });
        if !matches_generation {
            let source_changed = options_generation.with_untracked(|slot| {
                slot.as_ref()
                    .is_some_and(|(e, r, _)| *e != epoch || *r != rev)
            });
            reset_options();
            page.set(1);
            if source_changed {
                resolved.set(None);
                error.set(Some(
                    "Data source changed — refreshing results…".to_string(),
                ));
                refresh_nonce.update(|count| *count = count.wrapping_add(1));
            }
            return;
        }
        resolved.set(Some((option.id.clone(), option.label, epoch, rev)));
        query.set(String::new());
        page.set(1);
        has_more.set(false);
        total_count.set(None);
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
                    aria-invalid=move || {
                        has_error
                            .map(|flag| flag.get())
                            .unwrap_or(false)
                            .then_some("true")
                    }
                    aria-describedby=move || {
                        has_error
                            .map(|flag| flag.get())
                            .unwrap_or(false)
                            .then(|| described_by.clone())
                            .flatten()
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
                        let next_query = event_target_value(&event);
                        query.set(next_query);
                        // Immediately invalidate options produced by the previous query so
                        // Enter or pointer clicks during debounce cannot select stale results.
                        reset_options();
                        page.set(1);
                        error.set(None);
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
                        "PageDown" if open.get_untracked() => {
                            if has_more.get_untracked()
                                && !loading.get_untracked()
                                && error.with_untracked(Option::is_none)
                            {
                                event.prevent_default();
                                page.update(|current| *current = current.saturating_add(1));
                            }
                        }
                        "Enter" if open.get_untracked() => {
                            event.prevent_default();
                            if error.with_untracked(Option::is_some) {
                                trigger_retry();
                                return;
                            }
                            let chosen = highlighted.get_untracked().and_then(|idx| {
                                options.with_untracked(|list| {
                                    list.get(idx).map(|(_, option)| (**option).clone())
                                })
                            });
                            if let Some(option) = chosen {
                                select_option(option);
                            }
                        }
                        "Escape" if open.get_untracked() => {
                            event.prevent_default();
                            open.set(false);
                            query.set(String::new());
                            page.set(1);
                            has_more.set(false);
                            total_count.set(None);
                            highlighted.set(None);
                        }
                        _ => {}
                    }
                    on:blur=move |_| {
                        open.set(false);
                        query.set(String::new());
                        page.set(1);
                        has_more.set(false);
                        total_count.set(None);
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
                                page.set(1);
                                has_more.set(false);
                                total_count.set(None);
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
                            options.with(Vec::is_empty).then(|| {
                                let err_msg = error.get();
                                let is_loading = loading.get();
                                let more = has_more.get();
                                if let Some(message) = err_msg {
                                    return view! {
                                        <div class="flex items-center justify-between gap-2 px-2 py-2 text-rose-600 dark:text-rose-400">
                                            <span class="truncate">{message}</span>
                                            <button
                                                type="button"
                                                class="shrink-0 cursor-pointer underline"
                                                on:mousedown=move |event| event.prevent_default()
                                                on:click=move |_| trigger_retry()
                                            >
                                                "Retry"
                                            </button>
                                        </div>
                                    }
                                    .into_any();
                                }
                                let status = if is_loading {
                                    "Searching…"
                                } else if more {
                                    "No compatible records on this page."
                                } else {
                                    "No matching records."
                                };
                                view! {
                                    <div>
                                        <div class="px-2 py-2 text-zinc-400">{status}</div>
                                        {(more && !is_loading).then(|| view! {
                                            <button
                                                type="button"
                                                class="w-full cursor-pointer rounded border-t border-zinc-100 px-2 py-1.5 text-center text-[11px] font-medium text-indigo-600 hover:bg-zinc-100 dark:border-zinc-800 dark:text-indigo-400 dark:hover:bg-zinc-800"
                                                on:mousedown=move |event| event.prevent_default()
                                                on:click=move |_| {
                                                    if !loading.get_untracked() && has_more.get_untracked() {
                                                        page.update(|current| *current = current.saturating_add(1));
                                                    }
                                                }
                                            >
                                                "Load more"
                                            </button>
                                        })}
                                    </div>
                                }
                                .into_any()
                            })
                        }}

                        <For
                            each=move || options.get()
                            key=move |(_, option)| (list_generation.get_value(), option.id.clone())
                            children=move |(idx, option)| {
                                let option_id =
                                    listbox_id.with_value(|prefix| format!("{prefix}-opt-{idx}"));
                                let id_for_aria = option.id.clone();
                                let id_for_class = option.id.clone();
                                let display_id = option.id.to_string();
                                let display_label = option.label.clone();
                                let option_for_click = option;
                                view! {
                                    <button
                                        id=option_id
                                        type="button"
                                        role="option"
                                        aria-selected=move || {
                                            if value.with(|v| v.as_ref() == Some(&id_for_aria)) {
                                                "true"
                                            } else {
                                                "false"
                                            }
                                        }
                                        class=move || {
                                            let active = highlighted.get() == Some(idx);
                                            let is_selected =
                                                value.with(|v| v.as_ref() == Some(&id_for_class));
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
                                        on:click=move |_| select_option((*option_for_click).clone())
                                    >
                                        <span class="truncate">{display_label}</span>
                                        <span class="shrink-0 font-mono text-[10px] text-zinc-400">
                                            "#" {display_id}
                                        </span>
                                    </button>
                                }
                            }
                        />

                        {move || {
                            let loaded_len = options.with(Vec::len);
                            (loaded_len > 0).then(|| {
                                let err_msg = error.get();
                                let has_page_error = err_msg.is_some();
                                let is_loading = loading.get();
                                let more = has_more.get();
                                let total = total_count.get();
                                view! {
                                    <div>
                                        {err_msg.map(|message| view! {
                                            <div class="mt-1 flex items-center justify-between gap-2 border-t border-zinc-100 px-2 py-1.5 text-rose-600 dark:border-zinc-800 dark:text-rose-400">
                                                <span class="truncate">{message}</span>
                                                <button
                                                    type="button"
                                                    class="shrink-0 cursor-pointer underline"
                                                    on:mousedown=move |event| event.prevent_default()
                                                    on:click=move |_| trigger_retry()
                                                >
                                                    "Retry"
                                                </button>
                                            </div>
                                        })}
                                        {(more && !has_page_error).then(|| {
                                            let footer_label = if is_loading {
                                                "Loading more…".to_string()
                                            } else if let Some(total_rows) = total {
                                                format!("Load more ({loaded_len} of {total_rows})")
                                            } else {
                                                "Load more".to_string()
                                            };
                                            view! {
                                                <button
                                                    type="button"
                                                    disabled=is_loading
                                                    class="mt-1 w-full cursor-pointer rounded border-t border-zinc-100 px-2 py-1.5 text-center text-[11px] font-medium text-indigo-600 hover:bg-zinc-100 disabled:cursor-not-allowed disabled:opacity-50 dark:border-zinc-800 dark:text-indigo-400 dark:hover:bg-zinc-800"
                                                    on:mousedown=move |event| event.prevent_default()
                                                    on:click=move |_| {
                                                        if !loading.get_untracked() && has_more.get_untracked() {
                                                            error.set(None);
                                                            page.update(|current| *current = current.saturating_add(1));
                                                        }
                                                    }
                                                >
                                                    {footer_label}
                                                </button>
                                            }
                                        })}
                                    </div>
                                }
                            })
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

    #[test]
    fn extract_matching_reference_label_rejects_mismatched_id() {
        let record = json!({"id": "item", "name": "Wrong Record"});
        assert_eq!(
            extract_matching_reference_label(
                &record,
                &RecordId::String("item#1".into()),
                "id",
                None
            ),
            None
        );
        assert_eq!(
            extract_matching_reference_label(&record, &RecordId::String("item".into()), "id", None),
            Some("Wrong Record".into())
        );
        let numeric = json!({"id": 7, "name": "Acme"});
        assert_eq!(
            extract_matching_reference_label(&numeric, &RecordId::Number(7), "id", None),
            Some("Acme".into())
        );
        assert_eq!(
            extract_matching_reference_label(&numeric, &RecordId::String("7".into()), "id", None),
            None
        );
        // Custom serialized primary-key field name (e.g. `#[admin(id)] sku: String`).
        let by_sku = json!({"sku": "A-1", "title": "Widget"});
        assert_eq!(
            extract_reference_option_with_id(&by_sku, "sku", Some("title")),
            Some(ReferenceOption {
                id: RecordId::String("A-1".into()),
                label: "Widget".into(),
            })
        );
        assert_eq!(
            extract_matching_reference_label(
                &by_sku,
                &RecordId::String("A-1".into()),
                "sku",
                Some("title")
            ),
            Some("Widget".into())
        );
        assert_eq!(
            extract_matching_reference_label(
                &by_sku,
                &RecordId::String("A-1".into()),
                "id",
                Some("title")
            ),
            None
        );
    }

    #[test]
    fn id_filter_and_pagination_helpers_behave_safely() {
        assert!(ReferenceIdFilter::Any.accepts(&RecordId::Number(0)));
        assert!(ReferenceIdFilter::Any.accepts(&RecordId::String("ext-1".into())));

        assert!(ReferenceIdFilter::Number.accepts(&RecordId::Number(0)));
        assert!(ReferenceIdFilter::Number.accepts(&RecordId::Number(7)));
        assert!(!ReferenceIdFilter::Number.accepts(&RecordId::String("42".into())));
        assert!(!ReferenceIdFilter::Number.accepts(&RecordId::String("0042".into())));

        assert!(!ReferenceIdFilter::NonZeroNumber.accepts(&RecordId::Number(0)));
        assert!(ReferenceIdFilter::NonZeroNumber.accepts(&RecordId::Number(7)));
        assert!(!ReferenceIdFilter::NonZeroNumber.accepts(&RecordId::String("7".into())));

        assert!(ReferenceIdFilter::String.accepts(&RecordId::String("ext-1".into())));
        assert!(!ReferenceIdFilter::String.accepts(&RecordId::Number(42)));

        assert!(has_more_pages(1, 20, 20, 21));
        assert!(!has_more_pages(2, 20, 1, 21));
        assert!(!has_more_pages(1, 20, 0, 50));

        // Only the still-current request observing an epoch mismatch may clear a cached entry.
        assert!(!should_clear_stale_epoch_entry(1, 2, 1, 2));
        assert!(!should_clear_stale_epoch_entry(2, 2, 2, 2));
        assert!(should_clear_stale_epoch_entry(1, 1, 1, 2));

        let mut seen = HashSet::new();
        let mut merged = collect_new_reference_rows(
            0,
            &mut seen,
            vec![ReferenceOption {
                id: RecordId::Number(1),
                label: "One".into(),
            }],
        );
        let page2 = collect_new_reference_rows(
            merged.len(),
            &mut seen,
            vec![
                ReferenceOption {
                    id: RecordId::Number(1),
                    label: "Duplicate".into(),
                },
                ReferenceOption {
                    id: RecordId::String("1".into()),
                    label: "String One".into(),
                },
                ReferenceOption {
                    id: RecordId::Number(2),
                    label: "Two".into(),
                },
            ],
        );
        assert_eq!(page2.len(), 2);
        assert_eq!(page2[0].0, 1);
        assert_eq!(page2[1].0, 2);
        merged.extend(page2);
        assert_eq!(merged.len(), 3);
        assert_eq!(seen.len(), 3);
        assert_eq!(merged[0].1.label, "One");
        assert_eq!(merged[1].1.id, RecordId::String("1".into()));
        assert_eq!(merged[2].1.id, RecordId::Number(2));
    }
}
