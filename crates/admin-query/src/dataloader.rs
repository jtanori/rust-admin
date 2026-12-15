//! In-WASM foreign-key loader that coalesces N lookups into one request.

use admin_core::{AdminResource, DataProvider, RecordId};
use gloo_timers::future::TimeoutFuture;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use wasm_bindgen_futures::spawn_local;

type ProviderRef = Arc<dyn DataProvider + Send + Sync>;
type Callback<T> = Box<dyn FnOnce(Option<T>) + Send + 'static>;

struct LoaderState<T> {
    cache: HashMap<RecordId, T>,
    pending: Vec<RecordId>,
    waiting: Vec<(RecordId, Callback<T>)>,
    scheduled: bool,
}

impl<T> Default for LoaderState<T> {
    fn default() -> Self {
        Self {
            cache: HashMap::new(),
            pending: Vec::new(),
            waiting: Vec::new(),
            scheduled: false,
        }
    }
}

/// Deduplicating, microtask-batched loader.
///
/// All `load` calls issued in the same task are merged into a single
/// `get_many` request, then distributed back to their callbacks.
pub struct DataLoader<T: AdminResource> {
    resource: &'static str,
    provider: ProviderRef,
    state: Arc<Mutex<LoaderState<T>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl<T: AdminResource> Clone for DataLoader<T> {
    fn clone(&self) -> Self {
        Self {
            resource: self.resource,
            provider: self.provider.clone(),
            state: self.state.clone(),
        }
    }
}

impl<T: AdminResource + serde::de::DeserializeOwned> DataLoader<T> {
    pub fn new(resource: &'static str, provider: ProviderRef) -> Self {
        Self {
            resource,
            provider,
            state: Arc::new(Mutex::new(LoaderState::default())),
        }
    }

    /// Loads one record. Calls back immediately on a cache hit.
    pub fn load(&self, id: RecordId, callback: impl FnOnce(Option<T>) + Send + 'static) {
        let cached = {
            let state = lock(&self.state);
            state.cache.get(&id).cloned()
        };

        if let Some(value) = cached {
            callback(Some(value));
            return;
        }

        let should_schedule = {
            let mut state = lock(&self.state);
            if !state.pending.contains(&id) {
                state.pending.push(id.clone());
            }
            state.waiting.push((id, Box::new(callback)));

            if state.scheduled {
                false
            } else {
                state.scheduled = true;
                true
            }
        };

        if should_schedule {
            self.schedule_flush();
        }
    }

    pub fn insert(&self, id: RecordId, value: T) {
        lock(&self.state).cache.insert(id, value);
    }

    pub fn cached(&self, id: &RecordId) -> Option<T> {
        lock(&self.state).cache.get(id).cloned()
    }

    pub fn clear(&self) {
        let mut state = lock(&self.state);
        state.cache.clear();
        state.pending.clear();
        state.waiting.clear();
        state.scheduled = false;
    }

    fn schedule_flush(&self) {
        let state = self.state.clone();
        let provider = self.provider.clone();
        let resource = self.resource;

        spawn_local(async move {
            // Yield to the end of the current task so sibling lookups coalesce.
            TimeoutFuture::new(0).await;

            let (ids, waiting) = {
                let mut guard = lock(&state);
                guard.scheduled = false;
                (
                    std::mem::take(&mut guard.pending),
                    std::mem::take(&mut guard.waiting),
                )
            };

            if ids.is_empty() {
                return;
            }

            let fetched = provider.get_many_raw(resource, &ids).await;

            match fetched {
                Ok(values) => {
                    let mut guard = lock(&state);
                    for value in values {
                        if let Ok(record) = serde_json::from_value::<T>(value) {
                            let id = record.record_id();
                            guard.cache.insert(id, record);
                        }
                    }

                    for (id, callback) in waiting {
                        let value = guard.cache.get(&id).cloned();
                        drop(guard);
                        callback(value);
                        guard = lock(&state);
                    }
                }
                Err(_) => {
                    for (_, callback) in waiting {
                        callback(None);
                    }
                }
            }
        });
    }
}
