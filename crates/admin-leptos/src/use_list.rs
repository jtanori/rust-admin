//! `use_list`: SWR-backed, reactive list controller.

use admin_core::{
    AdminResource, DataProviderExt, GetListParams, Pagination, QueryFilter, SharedProvider, Sort,
};
use admin_query::{QueryClient, QueryKey};
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use serde::{de::DeserializeOwned, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub use admin_ui::ListErrorKind;

#[derive(Clone)]
pub struct ListController<T: 'static> {
    pub data: ReadSignal<Vec<T>>,
    pub set_data: WriteSignal<Vec<T>>,
    pub total: ReadSignal<u64>,
    pub loading: ReadSignal<bool>,
    pub error: ReadSignal<Option<String>>,
    pub error_kind: ReadSignal<Option<ListErrorKind>>,
    pub is_revalidating: ReadSignal<bool>,
    pub search: ReadSignal<String>,
    pub set_search: WriteSignal<String>,
    pub sort: ReadSignal<Option<Sort>>,
    pub set_sort: WriteSignal<Option<Sort>>,
    pub refetch: Action<(), ()>,
}

/// Loads a resource page, serving cached data first (SWR) and revalidating in
/// the background. Search input is debounced by 120ms.
pub fn use_list<T>(resource: &'static str, max_records: u64) -> ListController<T>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let data_provider = expect_context::<SharedProvider>();
    let query_client = expect_context::<QueryClient>();
    let invalidation_revision = query_client.invalidation_revision;

    let (data, set_data) = signal(Vec::<T>::new());
    let (total, set_total) = signal(0u64);
    let (loading, set_loading) = signal(true);
    let (error, set_error) = signal(Option::<String>::None);
    let (error_kind, set_error_kind) = signal(Option::<ListErrorKind>::None);
    let (is_revalidating, set_is_revalidating) = signal(false);
    let (search, set_search) = signal(String::new());
    let (sort, set_sort) = signal(Option::<Sort>::None);
    let fetch_seq = Arc::new(AtomicU64::new(0));
    let fetch_seq_for_action = fetch_seq.clone();

    let fetch_data = Action::new_local(move |_: &()| {
        let request_token = fetch_seq_for_action.fetch_add(1, Ordering::SeqCst) + 1;
        let request_revision = invalidation_revision.get_untracked();
        let fetch_seq = fetch_seq_for_action.clone();
        let provider = data_provider.clone();
        let query_client = query_client.clone();
        let current_search = search.get_untracked();
        let current_sort = sort.get_untracked();

        async move {
            let is_current = || {
                fetch_seq.load(Ordering::SeqCst) == request_token
                    && invalidation_revision.try_get_untracked() == Some(request_revision)
            };
            if !is_current() {
                return;
            }

            let params = GetListParams {
                pagination: Pagination::new(1, max_records),
                sort: current_sort,
                filter: QueryFilter {
                    search: if current_search.trim().is_empty() {
                        None
                    } else {
                        Some(current_search)
                    },
                    fields: Default::default(),
                },
            };

            let key = QueryKey::new(resource, &params);
            set_error.set(None);
            set_error_kind.set(None);

            if let Some(cached) = query_client.get_cached_list::<T>(&key) {
                set_data.set(cached.data);
                set_total.set(cached.total);
                set_loading.set(false);
                set_is_revalidating.set(true);
            } else {
                set_loading.set(true);
            }

            let result = provider.get_list::<T>(resource, params).await;
            if !is_current() {
                return;
            }

            match result {
                Ok(result) => {
                    query_client.set_cached_list(key, &result.data, result.total);
                    set_total.set(result.total);
                    set_data.set(result.data);
                }
                Err(error) => {
                    set_error_kind.set(Some(ListErrorKind::from_data_error(&error)));
                    set_error.set(Some(error.to_string()));
                }
            }

            set_loading.set(false);
            set_is_revalidating.set(false);
        }
    });

    // Debounced re-query whenever the search term or sort changes.
    let generation = Arc::new(AtomicU64::new(0));
    let generation_for_effect = generation.clone();

    Effect::new(move |_| {
        let token = generation_for_effect.fetch_add(1, Ordering::SeqCst) + 1;
        let generation = generation_for_effect.clone();
        let fetch = fetch_data;

        let _ = search.get();
        let _ = sort.get();

        leptos::task::spawn_local(async move {
            TimeoutFuture::new(120).await;
            if generation.load(Ordering::SeqCst) == token {
                fetch.dispatch(());
            }
        });
    });

    // Refetch immediately in place when `QueryClient::invalidate_all` fires,
    // cancelling any pending debounced fetch and invalidating in-flight ones.
    Effect::new(move |prev: Option<u64>| {
        let current = invalidation_revision.get();
        if prev.is_some_and(|prior| prior != current) {
            generation.fetch_add(1, Ordering::SeqCst);
            fetch_seq.fetch_add(1, Ordering::SeqCst);
            fetch_data.dispatch(());
        }
        current
    });

    ListController {
        data,
        set_data,
        total,
        loading,
        error,
        error_kind,
        is_revalidating,
        search,
        set_search,
        sort,
        set_sort,
        refetch: fetch_data,
    }
}
