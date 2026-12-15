//! Repeatable nested sub-form iterator (`<ArrayFieldIterator />`) and string
//! list wrapper (`<ArrayStringInput />`).
//!
//! Row DOM identity is tracked with monotonic keys stored alongside the list
//! length so adding, removing, or reordering entries keeps sibling inputs'
//! focus and internal state intact without requiring each item to carry an ID.

use leptos::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

use crate::input::Input;
use crate::utils::FOCUS_RING;

/// Removes the item at `index` when in bounds.
fn remove_item_at<T>(items: &mut Vec<T>, index: usize) -> Option<T> {
    if index < items.len() {
        Some(items.remove(index))
    } else {
        None
    }
}

/// Moves the item at `from` to `to`, shifting intervening items while keeping
/// their relative order. Returns `true` when the slice changed.
fn move_item<T>(items: &mut [T], from: usize, to: usize) -> bool {
    if from >= items.len() || to >= items.len() || from == to {
        return false;
    }
    if from < to {
        items[from..=to].rotate_left(1);
    } else {
        items[to..=from].rotate_right(1);
    }
    true
}

/// Keeps `keys` aligned with `len` by truncating extras or minting monotonic
/// keys from `next_key`.
pub(crate) fn reconcile_row_keys(keys: &mut Vec<u64>, next_key: &mut u64, len: usize) -> bool {
    if keys.len() == len {
        return false;
    }
    if keys.len() > len {
        keys.truncate(len);
        return true;
    }
    while keys.len() < len {
        let key = *next_key;
        *next_key = key.wrapping_add(1);
        keys.push(key);
    }
    true
}

/// Repeatable nested sub-form iterator supporting add, remove, and reorder.
///
/// `render_item` receives `(index, item, on_update)` where `index` and `item`
/// are reactive signals scoped to that row's stable key so reordering does not
/// remount sibling inputs.
#[component]
pub fn ArrayFieldIterator<TItem, FNew, FRender, V>(
    #[prop(into)] items: Signal<Vec<TItem>>,
    #[prop(into)] on_change: Callback<Vec<TItem>>,
    create_item: FNew,
    render_item: FRender,
    #[prop(into, optional)] label: Option<String>,
    #[prop(into, optional)] add_label: Option<String>,
    #[prop(into, optional)] empty_label: Option<String>,
    #[prop(default = true)] reorderable: bool,
    #[prop(optional)] min_items: Option<usize>,
    #[prop(optional)] max_items: Option<usize>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] aria_label: Option<String>,
    #[prop(into, optional)] aria_labelledby: Option<String>,
    #[prop(into, optional)] described_by: Option<String>,
    #[prop(into, optional)] class: String,
) -> impl IntoView
where
    TItem: Clone + Send + Sync + 'static,
    FNew: Fn() -> TItem + Send + Sync + 'static,
    FRender: Fn(Signal<usize>, Signal<TItem>, Callback<TItem>) -> V + Send + Sync + 'static,
    V: IntoView + 'static,
{
    array_field_iterator_inner(
        items,
        on_change,
        create_item,
        render_item,
        label,
        add_label,
        empty_label,
        reorderable,
        min_items,
        max_items,
        disabled,
        has_error,
        id,
        aria_label,
        aria_labelledby,
        described_by,
        class,
    )
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn array_field_iterator_inner<TItem, FNew, FRender, V>(
    items: Signal<Vec<TItem>>,
    on_change: Callback<Vec<TItem>>,
    create_item: FNew,
    render_item: FRender,
    label: Option<String>,
    add_label: Option<String>,
    empty_label: Option<String>,
    reorderable: bool,
    min_items: Option<usize>,
    max_items: Option<usize>,
    disabled: Option<Signal<bool>>,
    has_error: Option<Signal<bool>>,
    id: Option<String>,
    aria_label: Option<String>,
    aria_labelledby: Option<String>,
    described_by: Option<String>,
    class: String,
) -> impl IntoView
where
    TItem: Clone + Send + Sync + 'static,
    FNew: Fn() -> TItem + Send + Sync + 'static,
    FRender: Fn(Signal<usize>, Signal<TItem>, Callback<TItem>) -> V + Send + Sync + 'static,
    V: IntoView + 'static,
{
    let initial_len = items.with_untracked(Vec::len);
    let mut initial_keys = Vec::with_capacity(initial_len);
    let mut seed = 1u64;
    reconcile_row_keys(&mut initial_keys, &mut seed, initial_len);

    let row_keys = RwSignal::new(initial_keys);
    let key_positions = Memo::new(move |_| {
        row_keys.with(|keys| {
            keys.iter()
                .enumerate()
                .map(|(index, &key)| (key, index))
                .collect::<HashMap<u64, usize>>()
        })
    });
    let next_key = StoredValue::new(seed);
    let create_item = StoredValue::new(create_item);
    let render_item = Arc::new(render_item);
    let item_len = Memo::new(move |_| items.with(Vec::len));

    let is_disabled = move || disabled.map(|flag| flag.get()).unwrap_or(false);
    let is_disabled_untracked = move || disabled.map(|flag| flag.get_untracked()).unwrap_or(false);
    let min_count = min_items.unwrap_or(0);

    // Reconcile row keys whenever the parent replaces `items` externally with a
    // different length (or declines an `on_change` update).
    Effect::new(move |_| {
        let len = item_len.get();
        let needs_sync = row_keys.with(Vec::len) != len;
        if needs_sync {
            let mut cursor = next_key.get_value();
            row_keys.update(|keys| {
                reconcile_row_keys(keys, &mut cursor, len);
            });
            next_key.set_value(cursor);
        }
    });

    let can_add = move || !is_disabled() && max_items.is_none_or(|limit| item_len.get() < limit);

    let on_add = move |_| {
        if is_disabled_untracked() {
            return;
        }
        let mut next = items.get_untracked();
        if max_items.is_some_and(|limit| next.len() >= limit) {
            return;
        }
        next.push(create_item.with_value(|factory| factory()));
        let key = next_key.get_value();
        next_key.set_value(key.wrapping_add(1));
        row_keys.update(|keys| keys.push(key));
        on_change.run(next);
    };

    let add_text = add_label.unwrap_or_else(|| "+ Add item".to_string());
    let empty_text = empty_label.unwrap_or_else(|| "No items yet.".to_string());
    let has_header = label.as_deref().is_some_and(|text| !text.is_empty()) || max_items.is_some();
    let group_aria_label = if aria_labelledby.is_some() {
        None
    } else {
        aria_label
            .filter(|text| !text.is_empty())
            .or_else(|| label.as_ref().filter(|text| !text.is_empty()).cloned())
    };

    view! {
        <div
            id=id
            role="group"
            aria-label=group_aria_label
            aria-labelledby=aria_labelledby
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
            class=move || {
            let border = if has_error.map(|flag| flag.get()).unwrap_or(false) {
                "border-rose-500"
            } else {
                "border-zinc-200 dark:border-zinc-800"
            };
            format!(
                "flex flex-col gap-2 rounded-lg border bg-zinc-50/60 p-3 dark:bg-zinc-900/40 {border} {class}"
            )
        }>
            <div class="flex items-center justify-between gap-2">
                {if has_header {
                    let header_label = label.clone().unwrap_or_default();
                    view! {
                        <div class="flex items-center gap-2">
                            {(!header_label.is_empty()).then(|| view! {
                                <span class="text-xs font-medium text-zinc-700 dark:text-zinc-200">
                                    {header_label}
                                </span>
                            })}
                            {max_items.map(|limit| view! {
                                <span class="font-mono text-[10px] text-zinc-400">
                                    {move || format!("{}/{}", item_len.get(), limit)}
                                </span>
                            })}
                        </div>
                    }
                    .into_any()
                } else {
                    view! {
                        <span class="font-mono text-[10px] text-zinc-400">
                            {move || {
                                let count = item_len.get();
                                if count == 1 {
                                    "1 item".to_string()
                                } else {
                                    format!("{count} items")
                                }
                            }}
                        </span>
                    }
                    .into_any()
                }}

                <button
                    type="button"
                    disabled=move || !can_add()
                    class=format!(
                        "cursor-pointer rounded-md border border-indigo-500/30 bg-indigo-500/10 px-2.5 py-1 text-[11px] font-medium text-indigo-700 transition-colors hover:bg-indigo-600 hover:text-white disabled:cursor-not-allowed disabled:opacity-40 dark:text-indigo-300 dark:hover:text-white {FOCUS_RING}"
                    )
                    on:click=on_add
                >
                    {add_text}
                </button>
            </div>

            {move || {
                let text = empty_text.clone();
                (item_len.get() == 0).then(|| view! {
                    <p class="py-2 text-center text-xs text-zinc-400">{text}</p>
                })
            }}

            <div class="flex flex-col gap-2">
                <For
                    each=move || {
                        let _ = item_len.get();
                        let keys = row_keys.get();
                        items.with_untracked(|list| {
                            keys.into_iter()
                                .enumerate()
                                .filter_map(|(index, key)| {
                                    list.get(index).cloned().map(|initial| (key, initial))
                                })
                                .collect::<Vec<_>>()
                        })
                    }
                    key=|(row_key, _)| *row_key
                    children=move |(row_key, initial_item)| {
                        let render_item = render_item.clone();
                        let last_item = StoredValue::new(initial_item);
                        let last_index = StoredValue::new(0usize);

                        let current_index = Signal::derive(move || {
                            if let Some(position) =
                                key_positions.with(|map| map.get(&row_key).copied())
                            {
                                last_index.set_value(position);
                                position
                            } else {
                                last_index.get_value()
                            }
                        });

                        let item_signal = Signal::derive(move || {
                            let position = key_positions.with(|map| map.get(&row_key).copied());
                            if let Some(value) =
                                position.and_then(|idx| items.with(|list| list.get(idx).cloned()))
                            {
                                last_item.set_value(value.clone());
                                value
                            } else {
                                last_item.get_value()
                            }
                        });

                        let on_update = Callback::new(move |updated: TItem| {
                            if is_disabled_untracked() {
                                return;
                            }
                            let Some(idx) =
                                key_positions.with_untracked(|map| map.get(&row_key).copied())
                            else {
                                return;
                            };
                            let mut next = items.get_untracked();
                            if let Some(slot) = next.get_mut(idx) {
                                *slot = updated;
                                on_change.run(next);
                            }
                        });

                        let move_by = move |delta: isize| {
                            if is_disabled_untracked() {
                                return;
                            }
                            let Some(from) =
                                key_positions.with_untracked(|map| map.get(&row_key).copied())
                            else {
                                return;
                            };
                            let Some(to) = from.checked_add_signed(delta) else {
                                return;
                            };
                            let mut next = items.get_untracked();
                            if move_item(&mut next, from, to) {
                                row_keys.update(|keys| {
                                    let _ = move_item(keys, from, to);
                                });
                                on_change.run(next);
                            }
                        };

                        let on_remove = move |_| {
                            if is_disabled_untracked() {
                                return;
                            }
                            let Some(idx) =
                                key_positions.with_untracked(|map| map.get(&row_key).copied())
                            else {
                                return;
                            };
                            let mut next = items.get_untracked();
                            if next.len() <= min_count {
                                return;
                            }
                            if remove_item_at(&mut next, idx).is_some() {
                                row_keys.update(|keys| {
                                    let _ = remove_item_at(keys, idx);
                                });
                                on_change.run(next);
                            }
                        };

                        let can_move_up = move || !is_disabled() && current_index.get() > 0;
                        let can_move_down = move || {
                            let len = item_len.get();
                            !is_disabled() && len > 0 && current_index.get() + 1 < len
                        };
                        let can_remove = move || !is_disabled() && item_len.get() > min_count;

                        view! {
                            <div class="flex items-start gap-2 rounded-md border border-zinc-200 bg-white p-2 dark:border-zinc-800 dark:bg-zinc-950">
                                <span class="mt-2 w-6 shrink-0 text-right font-mono text-[10px] text-zinc-400">
                                    {move || format!("#{}", current_index.get() + 1)}
                                </span>

                                <div class="min-w-0 flex-1">
                                    {(render_item)(current_index, item_signal, on_update)}
                                </div>

                                <div class="flex shrink-0 items-center gap-0.5 pt-0.5">
                                    {reorderable.then(|| view! {
                                        <button
                                            type="button"
                                            title="Move up"
                                            aria-label=move || format!("Move item {} up", current_index.get() + 1)
                                            disabled=move || !can_move_up()
                                            class=format!(
                                                "h-7 w-7 cursor-pointer rounded text-xs text-zinc-500 hover:bg-zinc-100 hover:text-zinc-900 disabled:cursor-not-allowed disabled:opacity-30 dark:hover:bg-zinc-800 dark:hover:text-zinc-100 {FOCUS_RING}"
                                            )
                                            on:click=move |_| move_by(-1)
                                        >
                                            "↑"
                                        </button>
                                        <button
                                            type="button"
                                            title="Move down"
                                            aria-label=move || format!("Move item {} down", current_index.get() + 1)
                                            disabled=move || !can_move_down()
                                            class=format!(
                                                "h-7 w-7 cursor-pointer rounded text-xs text-zinc-500 hover:bg-zinc-100 hover:text-zinc-900 disabled:cursor-not-allowed disabled:opacity-30 dark:hover:bg-zinc-800 dark:hover:text-zinc-100 {FOCUS_RING}"
                                            )
                                            on:click=move |_| move_by(1)
                                        >
                                            "↓"
                                        </button>
                                    })}
                                    <button
                                        type="button"
                                        title="Remove item"
                                        aria-label=move || format!("Remove item {}", current_index.get() + 1)
                                        disabled=move || !can_remove()
                                        class=format!(
                                            "h-7 w-7 cursor-pointer rounded text-xs text-zinc-500 hover:bg-rose-50 hover:text-rose-600 disabled:cursor-not-allowed disabled:opacity-30 dark:hover:bg-rose-950/50 dark:hover:text-rose-400 {FOCUS_RING}"
                                        )
                                        on:click=on_remove
                                    >
                                        "×"
                                    </button>
                                </div>
                            </div>
                        }
                    }
                />
            </div>
        </div>
    }
}

/// Convenience wrapper around [`ArrayFieldIterator`] for editable `Vec<String>` lists.
#[component]
pub fn ArrayStringInput(
    #[prop(into)] items: Signal<Vec<String>>,
    #[prop(into)] on_change: Callback<Vec<String>>,
    #[prop(into, optional)] label: Option<String>,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] add_label: Option<String>,
    #[prop(into, optional)] empty_label: Option<String>,
    #[prop(default = true)] reorderable: bool,
    #[prop(optional)] min_items: Option<usize>,
    #[prop(optional)] max_items: Option<usize>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] aria_label: Option<String>,
    #[prop(into, optional)] aria_labelledby: Option<String>,
    #[prop(into, optional)] described_by: Option<String>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let placeholder = placeholder.unwrap_or_else(|| "Enter value…".to_string());
    let row_label_prefix = aria_label
        .as_ref()
        .filter(|text| !text.is_empty())
        .or_else(|| label.as_ref().filter(|text| !text.is_empty()))
        .cloned()
        .unwrap_or_else(|| "Item".to_string());
    let border_error = has_error;
    let render_string = move |index: Signal<usize>,
                              value: Signal<String>,
                              on_update: Callback<String>| {
        let placeholder = placeholder.clone();
        let prefix = row_label_prefix.clone();
        view! {
            <Input
                value=value
                on_input=on_update
                on_blur=Callback::new(move |_| {
                    if let Some(handler) = on_blur {
                        handler.run(());
                    }
                })
                aria_label=Signal::derive(move || format!("{prefix} item {}", index.get() + 1))
                placeholder=placeholder
                disabled=Signal::derive(move || disabled.map(|flag| flag.get()).unwrap_or(false))
                has_error=Signal::derive(move || border_error.map(|flag| flag.get()).unwrap_or(false))
                class="h-8 text-xs"
            />
        }
    };

    array_field_iterator_inner(
        items,
        on_change,
        String::new,
        render_string,
        label,
        add_label,
        empty_label,
        reorderable,
        min_items,
        max_items,
        disabled,
        has_error,
        id,
        aria_label,
        aria_labelledby,
        described_by,
        class,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_item_at_checks_bounds() {
        let mut items = vec!["a", "b", "c"];
        assert_eq!(remove_item_at(&mut items, 3), None);
        assert_eq!(remove_item_at(&mut items, 1), Some("b"));
        assert_eq!(items, vec!["a", "c"]);
    }

    #[test]
    fn move_item_shifts_in_both_directions_and_ignores_invalid() {
        let mut items = vec!["a", "b", "c", "d"];
        assert!(!move_item(&mut items, 1, 1));
        assert!(!move_item(&mut items, 0, 4));
        assert!(!move_item(&mut items, 4, 0));

        assert!(move_item(&mut items, 0, 2));
        assert_eq!(items, vec!["b", "c", "a", "d"]);

        assert!(move_item(&mut items, 3, 1));
        assert_eq!(items, vec!["b", "d", "c", "a"]);
    }

    #[test]
    fn reconcile_row_keys_grows_and_truncates_monotonically() {
        let mut keys = Vec::new();
        let mut next = 10u64;
        assert!(reconcile_row_keys(&mut keys, &mut next, 3));
        assert_eq!(keys, vec![10, 11, 12]);
        assert_eq!(next, 13);

        assert!(!reconcile_row_keys(&mut keys, &mut next, 3));

        assert!(reconcile_row_keys(&mut keys, &mut next, 1));
        assert_eq!(keys, vec![10]);

        assert!(reconcile_row_keys(&mut keys, &mut next, 2));
        assert_eq!(keys, vec![10, 13]);
        assert_eq!(next, 14);
    }
}
