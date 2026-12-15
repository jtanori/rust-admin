//! Relational reference field backed by the in-WASM `DataLoader`.

use admin_core::RecordId;
use admin_query::DataLoader;
use leptos::prelude::*;
use serde::de::DeserializeOwned;
use std::sync::Arc;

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
