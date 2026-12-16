//! `<ReferenceManyField>` — master-detail child sub-tables.
//!
//! The expanded row of a master grid (see `admin_grid::DetailRenderer`)
//! renders one of these: a compact table of the parent's children, fetched
//! through [`DataProviderExt::get_many_reference`](admin_core::DataProviderExt)
//! so the **server** filters on the foreign field *before* pagination — the
//! count in the header is the true number of children, never a post-filtered
//! page.
//!
//! Cached pages are stamped with the `QueryClient` revision, the resource's
//! mutation counter and the provider epoch they were fetched in. Edits, bulk
//! changes, live SSE deltas, undo/redo, invalidations and backend switches
//! invalidate the stamp, so returning to an expanded row never shows stale
//! children — while unchanged scroll rebuilds keep reusing the cached page.

use admin_core::{
    AdminResource, DataProvider, DataProviderExt, EnterprisePolicy, FieldPermission, GetListParams,
    RecordId, SharedProvider,
};
use admin_leptos::AuthController;
use admin_query::QueryClient;
use crm_shared::{Customer, Order};
use leptos::prelude::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Monotonic id for in-flight reference requests, shared by every
/// `reference_many_field` instance so a completion can always tell whether
/// it still owns its cache entry.
static REQUEST_SEQ: AtomicU64 = AtomicU64::new(0);

/// Fetch state of one reference page, keyed by `target=parent_value`.
///
/// `Ready`/`Failed` carry the stamps they were produced under; a mismatch
/// against the current values marks the entry stale and forces a refetch.
#[derive(Clone)]
pub enum ReferenceState<T> {
    Loading {
        /// Identity of the in-flight request: completions from a request a
        /// newer one replaced are dropped instead of overwriting it.
        token: u64,
        /// Stamps captured when the request started — an invalidation that
        /// arrives while it is in flight supersedes it with a fresh one.
        revision: u64,
        resource_rev: u64,
        epoch: u64,
    },
    /// The children plus the pre-pagination `total` reported by the provider.
    Ready {
        rows: Arc<Vec<T>>,
        total: u64,
        /// `QueryClient::invalidation_revision` at fetch time.
        revision: u64,
        /// `QueryClient::resource_revision(reference)` at fetch time.
        resource_rev: u64,
        /// `DataProvider::source_epoch` at fetch time.
        epoch: u64,
    },
    Failed {
        message: String,
        revision: u64,
        resource_rev: u64,
        epoch: u64,
    },
}

/// `target=parent_value` → state.
///
/// The map lives in a signal owned by the host app, so the virtual grid
/// rebuilding its row views on every scroll frame hits `Loading`/`Ready`
/// instead of firing the request again — and so every stamp change is
/// observable by the fetch effect below.
pub type ReferenceCache<T> = RwSignal<HashMap<String, ReferenceState<T>>>;

/// The `<ReferenceManyField>` child sub-table: one page of `reference` whose
/// `target` field equals `parent_value`, rendered as a compact table.
///
/// RBAC field permissions from the current role are honoured the same way the
/// grid's default detail summary does (hidden → "—", masked → masked).
pub fn reference_many_field<T>(
    reference: &'static str,
    target: &'static str,
    parent_value: String,
    per_page: u64,
) -> AnyView
where
    T: AdminResource + serde::de::DeserializeOwned + 'static,
{
    let cache: ReferenceCache<T> = expect_context();
    let provider = expect_context::<SharedProvider>();
    let query_client = expect_context::<QueryClient>();
    let auth = expect_context::<AuthController>();
    let columns = T::columns();
    let cache_key = format!("{target}={parent_value}");
    let (retry, set_retry) = signal(0u64);

    // One fetch per key, revalidated whenever the data behind it changes.
    // The effect re-runs on scroll rebuilds and view remounts, but a fresh
    // entry — or an in-flight one whose stamps still match — short-circuits,
    // so requests stay at one per key. Stale entries are detected by
    // comparing the stamps the entry was fetched with against the live
    // values; a changed stamp even supersedes a still-running request.
    let key_for_effect = cache_key.clone();
    Effect::new(move |_| {
        let _attempt = retry.get();
        // Reactive stamps: `invalidation_revision` (invalidate_all / imports)
        // and the per-resource mutation counter (optimistic edits, bulk
        // changes, live-feed deltas, undo/redo — every path that calls
        // `QueryClient::bump_resource`).
        let revision = query_client.invalidation_revision.get();
        let resource_rev = query_client.resource_revision(reference);
        // The provider epoch is a plain counter, not a signal: it is compared
        // on every effect run (mount, scroll rebuild, any stamp change) and
        // again after each fetch, which catches backend switches.
        let epoch = provider.source_epoch();

        let cached = cache.with(|map| map.get(&key_for_effect).cloned());
        let needs_fetch = match cached {
            None => true,
            // Any entry — including an in-flight one — only short-circuits
            // while its stamps still match. An invalidation (reconnect,
            // mutation, lag) that arrives mid-flight supersedes the request
            // so a stalled one cannot pin the panel on Loading forever.
            Some(
                ReferenceState::Loading {
                    revision: cached_rev,
                    resource_rev: cached_resource_rev,
                    epoch: cached_epoch,
                    ..
                }
                | ReferenceState::Ready {
                    revision: cached_rev,
                    resource_rev: cached_resource_rev,
                    epoch: cached_epoch,
                    ..
                }
                | ReferenceState::Failed {
                    revision: cached_rev,
                    resource_rev: cached_resource_rev,
                    epoch: cached_epoch,
                    ..
                },
            ) => {
                cached_rev != revision
                    || cached_resource_rev != resource_rev
                    || cached_epoch != epoch
            }
        };
        if !needs_fetch {
            return;
        }
        // Process-wide so tokens stay unique across component instances: a
        // request from a disposed instance keeps running, and its completion
        // must not collide with a reopened row's fresh token.
        let token = REQUEST_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        cache.update(|map| {
            map.insert(
                key_for_effect.clone(),
                ReferenceState::Loading {
                    token,
                    revision,
                    resource_rev,
                    epoch,
                },
            );
        });

        let provider = provider.clone();
        let key = key_for_effect.clone();
        let parent = parent_value.clone();
        leptos::task::spawn_local(async move {
            let params = GetListParams::new(1, per_page);
            let outcome = provider
                .get_many_reference::<T>(reference, target, &RecordId::String(parent), params)
                .await;
            // A newer request owns this key if ours was superseded — drop
            // the completion instead of overwriting the replacement.
            let is_current = cache.with(|map| {
                matches!(
                    map.get(&key),
                    Some(ReferenceState::Loading { token: live, .. }) if *live == token
                )
            });
            if !is_current {
                return;
            }
            // If the backing store switched mid-fetch, do not publish rows
            // from an ambiguous store: drop the entry and retry cleanly.
            if provider.source_epoch() != epoch {
                cache.update(|map| {
                    map.remove(&key);
                });
                set_retry.update(|attempt| *attempt += 1);
                return;
            }
            let state = match outcome {
                Ok(page) => ReferenceState::Ready {
                    rows: Arc::new(page.data),
                    total: page.total,
                    revision,
                    resource_rev,
                    epoch,
                },
                Err(error) => ReferenceState::Failed {
                    message: error.to_string(),
                    revision,
                    resource_rev,
                    epoch,
                },
            };
            cache.update(|map| {
                map.insert(key, state);
            });
        });
    });

    let key_for_header = cache_key.clone();
    let key_for_body = cache_key;
    view! {
        <div class="space-y-1.5">
            <div class="flex items-center gap-2 text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
                <span>{T::RESOURCE_LABEL}</span>
                <span class="font-normal normal-case text-zinc-400">
                    {move || match cache.with(|map| map.get(&key_for_header).cloned()) {
                        Some(ReferenceState::Ready { rows, total, .. }) => format!(
                            "· {total} matching · showing {}",
                            rows.len(),
                        ),
                        _ => String::new(),
                    }}
                </span>
            </div>

            {move || {
                let state = cache.with(|map| map.get(&key_for_body).cloned());
                match state {
                    None | Some(ReferenceState::Loading { .. }) => view! {
                        <div class="rounded-md border border-dashed border-zinc-300 px-3 py-4 text-center text-xs text-zinc-400 dark:border-zinc-700">
                            <span class="animate-pulse">
                                {"Loading ".to_string() + reference + "…"}
                            </span>
                        </div>
                    }
                    .into_any(),
                    Some(ReferenceState::Failed { message, .. }) => {
                        let key_for_click = key_for_body.clone();
                        view! {
                            <div class="flex items-center gap-2 rounded-md border border-rose-300 bg-rose-50 px-3 py-2 text-xs text-rose-600 dark:border-rose-800 dark:bg-rose-950/40 dark:text-rose-300">
                                <span>
                                    "Could not load "
                                    {reference}
                                    <span class="font-mono">" (" {message} ")"</span>
                                </span>
                                <button
                                    type="button"
                                    class="ml-auto cursor-pointer font-medium underline"
                                    on:click=move |_| {
                                        cache.update(|map| {
                                            let _ = map.remove(&key_for_click);
                                        });
                                        set_retry.update(|attempt| *attempt += 1);
                                    }
                                >
                                    "Retry"
                                </button>
                            </div>
                        }
                        .into_any()
                    }
                    Some(ReferenceState::Ready { rows, total, .. }) => {
                        if rows.is_empty() {
                            view! {
                                <p class="px-1 text-xs italic text-zinc-400">
                                    "No "
                                    {reference}
                                    " recorded for this row yet."
                                </p>
                            }
                            .into_any()
                        } else {
                            let role = auth.role.get();
                            // The target column is the parent's own value —
                            // repeating it in every child row adds noise.
                            let visible_columns: Vec<_> = columns
                                .iter()
                                .filter(|column| column.key != target)
                                .collect();
                            let header = visible_columns
                                .iter()
                                .map(|column| {
                                    view! {
                                        <th class="px-2 py-1.5 font-semibold">
                                            {column.label}
                                        </th>
                                    }
                                })
                                .collect_view();
                            let body = rows
                                .iter()
                                .map(|row| {
                                    let cells = visible_columns.iter().map(|column| {
                                        let raw = row.field_value(column.key);
                                        let permission = <T as EnterprisePolicy<T>>::field_permission(
                                            &role,
                                            column.key,
                                        );
                                        let display = match permission {
                                            FieldPermission::Hidden => "—".to_string(),
                                            FieldPermission::Masked => {
                                                admin_core::rbac::mask_sensitive_value(&raw)
                                            }
                                            FieldPermission::ReadOnly | FieldPermission::ReadWrite => {
                                                if raw.is_empty() {
                                                    "—".to_string()
                                                } else {
                                                    raw
                                                }
                                            }
                                        };
                                        view! {
                                            <td class="truncate px-2 py-1.5 font-mono text-zinc-700 dark:text-zinc-300">
                                                {display}
                                            </td>
                                        }
                                    })
                                    .collect_view();
                                    view! { <tr>{cells}</tr> }
                                })
                                .collect_view();
                            view! {
                                <div class="overflow-hidden rounded-md border border-zinc-200 dark:border-zinc-800">
                                    <table class="w-full text-left text-xs">
                                        <thead class="bg-zinc-50 text-[10px] uppercase tracking-wider text-zinc-500 dark:bg-zinc-900">
                                            <tr>{header}</tr>
                                        </thead>
                                        <tbody class="divide-y divide-zinc-100 dark:divide-zinc-900">
                                            {body}
                                        </tbody>
                                    </table>
                                    <p class="border-t border-zinc-100 px-2 py-1 text-[10px] text-zinc-400 dark:border-zinc-800">
                                        {format!(
                                            "page 1 of {total} matching records · server-filtered before pagination",
                                        )}
                                    </p>
                                </div>
                            }
                            .into_any()
                        }
                    }
                }
            }}
        </div>
    }
    .into_any()
}

/// The customer → orders child sub-table mounted under an expanded Customer
/// row: matches `Order::customer_id` against the customer's stable id through
/// `get_many_reference` — a rename cannot break the link.
pub fn customer_orders_detail(customer: Customer) -> AnyView {
    reference_many_field::<Order>("orders", "customer_id", customer.id.to_string(), 8)
}
