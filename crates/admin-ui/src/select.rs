use leptos::prelude::*;
use std::collections::HashSet;

use crate::utils::FOCUS_RING;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectOption {
    pub value: String,
    pub label: String,
}

impl SelectOption {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }

    pub fn from_options(values: &[&'static str]) -> Vec<Self> {
        values
            .iter()
            .map(|value| Self::new(*value, *value))
            .collect()
    }
}

#[component]
pub fn Select(
    #[prop(into, optional)] value: Option<Signal<String>>,
    #[prop(into, optional)] on_change: Option<Callback<String>>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] options: Option<Vec<SelectOption>>,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let base = format!(
        "flex h-9 w-full rounded-md border bg-white px-3 py-1 text-sm shadow-xs transition-colors disabled:cursor-not-allowed disabled:opacity-50 dark:bg-zinc-950 dark:text-zinc-50 {FOCUS_RING}"
    );

    let options = options.unwrap_or_default();
    let class_for_select = class.clone();
    let value_for_options = value;

    view! {
        <select
            id=id
            class=move || {
                let border = if has_error.map(|signal| signal.get()).unwrap_or(false) {
                    "border-rose-500 focus-visible:ring-rose-500 text-rose-900 dark:text-rose-100"
                } else {
                    "border-zinc-200 dark:border-zinc-800 text-zinc-900"
                };
                format!("{base} {border} {class_for_select}")
            }
            prop:value=move || value.map(|signal| signal.get()).unwrap_or_default()
            on:change=move |event| {
                if let Some(handler) = on_change {
                    handler.run(event_target_value(&event));
                }
            }
            on:blur=move |_| {
                if let Some(handler) = on_blur {
                    handler.run(());
                }
            }
        >
            {options
                .into_iter()
                .map(|option| {
                    let option_value = option.value.clone();
                    let selected_value = option_value.clone();
                    view! {
                        <option
                            value=option_value
                            selected=move || {
                                value_for_options
                                    .map(|signal| signal.get() == selected_value)
                                    .unwrap_or(false)
                            }
                        >
                            {option.label}
                        </option>
                    }
                })
                .collect_view()}
        </select>
    }
}

/// Inline checkbox with label, used by bulk selection toolbars.
#[component]
pub fn Checkbox(
    #[prop(into, optional)] checked: Option<Signal<bool>>,
    #[prop(into, optional)] on_change: Option<Callback<bool>>,
    #[prop(into, optional)] class: String,
    #[prop(into, optional)] title: Option<String>,
) -> impl IntoView {
    view! {
        <input
            type="checkbox"
            class=format!("h-3.5 w-3.5 rounded border-zinc-300 text-zinc-900 accent-zinc-900 cursor-pointer dark:border-zinc-600 {class}")
            title=title
            prop:checked=move || checked.map(|signal| signal.get()).unwrap_or(false)
            on:change=move |event| {
                if let Some(handler) = on_change {
                    handler.run(event_target_checked(&event));
                }
            }
        />
    }
}

/// Appends `candidate` to `tags` after trimming whitespace, rejecting empties,
/// entries past `max_tags`, and case-insensitive duplicates.
pub fn append_tag(tags: &mut Vec<String>, candidate: &str, max_tags: Option<usize>) -> bool {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return false;
    }
    if max_tags.is_some_and(|limit| tags.len() >= limit) {
        return false;
    }
    if tags
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(trimmed))
    {
        return false;
    }
    tags.push(trimmed.to_string());
    true
}

/// Splits comma- or newline-delimited input into `(completed, trailing)` so
/// typing or pasting `"a, b, c"` commits `"a"` and `"b"` while keeping `"c"` in
/// the draft box until Enter or blur.
pub(crate) fn split_completed_tags(raw: &str) -> (Vec<String>, String) {
    let Some(last_sep) = raw.rfind([',', '\n']) else {
        return (Vec::new(), raw.to_string());
    };
    let head = &raw[..last_sep];
    let tail = raw[last_sep + 1..].to_string();
    let completed = head
        .split([',', '\n'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect();
    (completed, tail)
}

fn resolve_tag_candidate(
    raw: &str,
    suggestions: &[SelectOption],
    allow_custom: bool,
) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(matched) = suggestions.iter().find(|option| {
        option.value.eq_ignore_ascii_case(trimmed) || option.label.eq_ignore_ascii_case(trimmed)
    }) {
        return Some(matched.value.clone());
    }
    allow_custom.then(|| trimmed.to_string())
}

/// Multi-select chip/tag input for `Vec<String>`.
///
/// Supports Enter / comma submission, pasted comma-separated lists, Backspace
/// removal of the last chip, optional predefined `suggestions`, and
/// `allow_custom = false` to restrict choices strictly to `suggestions`.
#[component]
pub fn MultiTagSelectInput(
    #[prop(into)] values: Signal<Vec<String>>,
    #[prop(into)] on_change: Callback<Vec<String>>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] suggestions: Option<Signal<Vec<SelectOption>>>,
    #[prop(default = true)] allow_custom: bool,
    #[prop(optional)] max_tags: Option<usize>,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let draft = RwSignal::new(String::new());
    let open = RwSignal::new(false);
    let is_disabled = move || disabled.map(|flag| flag.get()).unwrap_or(false);
    let is_disabled_untracked = move || disabled.map(|flag| flag.get_untracked()).unwrap_or(false);

    let commit_candidates = move |candidates: Vec<String>| {
        if is_disabled_untracked() || candidates.is_empty() {
            return;
        }
        let option_list = suggestions
            .map(|signal| signal.get_untracked())
            .unwrap_or_default();
        let mut next = values.get_untracked();
        let mut changed = false;
        for raw in candidates {
            if let Some(resolved) = resolve_tag_candidate(&raw, &option_list, allow_custom) {
                if append_tag(&mut next, &resolved, max_tags) {
                    changed = true;
                }
            }
        }
        if changed {
            on_change.run(next);
        }
    };

    let filtered_suggestions = Memo::new(move |_| {
        let Some(signal) = suggestions else {
            return Vec::new();
        };
        let needle = draft.get().trim().to_ascii_lowercase();
        let current = values.get();
        signal
            .get()
            .into_iter()
            .filter(|option| {
                !current
                    .iter()
                    .any(|tag| tag.eq_ignore_ascii_case(&option.value))
            })
            .filter(|option| {
                needle.is_empty()
                    || option.label.to_ascii_lowercase().contains(&needle)
                    || option.value.to_ascii_lowercase().contains(&needle)
            })
            .collect::<Vec<_>>()
    });

    let at_limit = move || max_tags.is_some_and(|limit| values.with(|list| list.len() >= limit));
    let placeholder_text = placeholder.unwrap_or_else(|| "Add tag…".to_string());

    view! {
        <div class=format!("relative {class}")>
            <div class=move || {
                let border = if has_error.map(|flag| flag.get()).unwrap_or(false) {
                    "border-rose-500 focus-within:ring-rose-500"
                } else {
                    "border-zinc-200 focus-within:ring-zinc-950 dark:border-zinc-800 dark:focus-within:ring-zinc-300"
                };
                format!(
                    "flex min-h-9 w-full flex-wrap items-center gap-1.5 rounded-md border bg-white px-2.5 py-1.5 text-sm shadow-sm transition-colors focus-within:ring-1 dark:bg-zinc-950 {border}"
                )
            }>
                {move || {
                    let option_list = suggestions.map(|signal| signal.get()).unwrap_or_default();
                    let disabled_now = is_disabled();
                    values
                        .get()
                        .into_iter()
                        .enumerate()
                        .map(|(index, tag)| {
                            let label = option_list
                                .iter()
                                .find(|option| option.value.eq_ignore_ascii_case(&tag))
                                .map(|option| option.label.clone())
                                .unwrap_or(tag);
                            let remove_label = format!("Remove {label}");
                            view! {
                                <span class="inline-flex items-center gap-1 rounded-full border border-indigo-500/20 bg-indigo-500/10 px-2 py-0.5 text-xs text-indigo-700 dark:text-indigo-300">
                                    <span>{label}</span>
                                    {(!disabled_now).then(|| view! {
                                        <button
                                            type="button"
                                            aria-label=remove_label
                                            title="Remove"
                                            class=format!(
                                                "cursor-pointer rounded-full px-0.5 text-indigo-500 hover:text-rose-500 {FOCUS_RING}"
                                            )
                                            on:mousedown=move |event| event.prevent_default()
                                            on:click=move |_| {
                                                let mut next = values.get_untracked();
                                                if index < next.len() {
                                                    next.remove(index);
                                                    on_change.run(next);
                                                }
                                            }
                                        >
                                            "×"
                                        </button>
                                    })}
                                </span>
                            }
                        })
                        .collect_view()
                }}

                <input
                    id=id
                    type="text"
                    placeholder=move || {
                        if values.with(Vec::is_empty) {
                            placeholder_text.clone()
                        } else {
                            String::new()
                        }
                    }
                    disabled=move || is_disabled() || at_limit()
                    prop:value=move || draft.get()
                    class="min-w-[6rem] flex-1 bg-transparent text-sm text-zinc-900 placeholder:text-zinc-400 focus:outline-none disabled:cursor-not-allowed disabled:opacity-50 dark:text-zinc-50"
                    on:focus=move |_| {
                        if !is_disabled_untracked() && suggestions.is_some() {
                            open.set(true);
                        }
                    }
                    on:input=move |event| {
                        let raw = event_target_value(&event);
                        let (completed, tail) = split_completed_tags(&raw);
                        draft.set(tail);
                        commit_candidates(completed);
                        if suggestions.is_some() {
                            open.set(true);
                        }
                    }
                    on:keydown=move |event| match event.key().as_str() {
                        "Enter" | "," => {
                            let current = draft.get_untracked();
                            if !current.trim().is_empty() || event.key() == "," {
                                event.prevent_default();
                                let parts: Vec<String> = current
                                    .split([',', '\n'])
                                    .map(str::to_string)
                                    .collect();
                                commit_candidates(parts);
                                draft.set(String::new());
                            }
                        }
                        "Backspace" => {
                            if draft.with_untracked(String::is_empty) && !is_disabled_untracked() {
                                let mut next = values.get_untracked();
                                if next.pop().is_some() {
                                    on_change.run(next);
                                }
                            }
                        }
                        "Escape" if open.get_untracked() => {
                            event.prevent_default();
                            open.set(false);
                        }
                        _ => {}
                    }
                    on:blur=move |_| {
                        let trailing = draft.get_untracked();
                        if !trailing.trim().is_empty() {
                            let parts: Vec<String> = trailing
                                .split([',', '\n'])
                                .map(str::to_string)
                                .collect();
                            commit_candidates(parts);
                            draft.set(String::new());
                        }
                        open.set(false);
                        if let Some(handler) = on_blur {
                            handler.run(());
                        }
                    }
                />

                {max_tags.map(|limit| view! {
                    <span class="ml-auto font-mono text-[10px] text-zinc-400">
                        {move || format!("{}/{}", values.with(Vec::len), limit)}
                    </span>
                })}
            </div>

            {move || {
                let choices = filtered_suggestions.get();
                (open.get() && !is_disabled() && !at_limit() && !choices.is_empty()).then(|| view! {
                    <div
                        role="listbox"
                        class="absolute left-0 right-0 z-40 mt-1 max-h-48 overflow-y-auto rounded-md border border-zinc-200 bg-white p-1 text-xs shadow-lg dark:border-zinc-800 dark:bg-zinc-900"
                    >
                        {choices
                            .into_iter()
                            .map(|option| {
                                let value = option.value.clone();
                                let label = option.label.clone();
                                view! {
                                    <button
                                        type="button"
                                        role="option"
                                        aria-selected="false"
                                        class=format!(
                                            "flex w-full cursor-pointer items-center justify-between rounded px-2 py-1.5 text-left text-zinc-700 hover:bg-zinc-100 dark:text-zinc-200 dark:hover:bg-zinc-800 {FOCUS_RING}"
                                        )
                                        on:mousedown=move |event| event.prevent_default()
                                        on:click=move |_| {
                                            commit_candidates(vec![value.clone()]);
                                            draft.set(String::new());
                                        }
                                    >
                                        <span>{label}</span>
                                        <span class="font-mono text-[10px] text-zinc-400">{option.value}</span>
                                    </button>
                                }
                            })
                            .collect_view()}
                    </div>
                })
            }}
        </div>
    }
}

/// Partitions `options` into filtered `(available, selected)` lists for
/// [`DualListTransfer`], preserving `options` order on the left and `selected`
/// order on the right (including unknown selected IDs so data is never lost).
pub fn partition_transfer_options(
    options: &[SelectOption],
    selected: &[String],
    available_filter: &str,
    selected_filter: &str,
) -> (Vec<SelectOption>, Vec<SelectOption>) {
    let selected_set: HashSet<&str> = selected.iter().map(String::as_str).collect();
    let left_needle = available_filter.trim().to_ascii_lowercase();
    let right_needle = selected_filter.trim().to_ascii_lowercase();

    let matches = |option: &SelectOption, needle: &str| {
        needle.is_empty()
            || option.label.to_ascii_lowercase().contains(needle)
            || option.value.to_ascii_lowercase().contains(needle)
    };

    let available = options
        .iter()
        .filter(|option| !selected_set.contains(option.value.as_str()))
        .filter(|option| matches(option, &left_needle))
        .cloned()
        .collect();

    let mut seen_selected = HashSet::new();
    let chosen = selected
        .iter()
        .filter(|value| seen_selected.insert(value.as_str()))
        .map(|value| {
            options
                .iter()
                .find(|option| option.value == *value)
                .cloned()
                .unwrap_or_else(|| SelectOption::new(value.clone(), value.clone()))
        })
        .filter(|option| matches(option, &right_needle))
        .collect();

    (available, chosen)
}

/// Appends keys from `to_add` (in `options` order) that are not already in
/// `current`.
pub fn transfer_to_selected(
    current: &[String],
    to_add: &HashSet<String>,
    options: &[SelectOption],
) -> Vec<String> {
    let mut existing: HashSet<String> = current.iter().cloned().collect();
    let mut next = current.to_vec();
    for option in options {
        if to_add.contains(&option.value) && existing.insert(option.value.clone()) {
            next.push(option.value.clone());
        }
    }
    next
}

/// Returns `current` with every key present in `to_remove` dropped.
pub fn transfer_to_available(current: &[String], to_remove: &HashSet<String>) -> Vec<String> {
    current
        .iter()
        .filter(|value| !to_remove.contains(*value))
        .cloned()
        .collect()
}

/// Two-pane transfer list for many-to-many selections with per-pane filtering,
/// double-click quick move, and move-selected / move-all-filtered buttons.
#[component]
pub fn DualListTransfer(
    #[prop(into)] options: Signal<Vec<SelectOption>>,
    #[prop(into)] selected: Signal<Vec<String>>,
    #[prop(into)] on_change: Callback<Vec<String>>,
    #[prop(into, optional)] available_label: Option<String>,
    #[prop(into, optional)] selected_label: Option<String>,
    #[prop(into, optional)] search_placeholder: Option<String>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let left_filter = RwSignal::new(String::new());
    let right_filter = RwSignal::new(String::new());
    let left_picked = RwSignal::new(HashSet::<String>::new());
    let right_picked = RwSignal::new(HashSet::<String>::new());

    let is_disabled = move || disabled.map(|flag| flag.get()).unwrap_or(false);
    let is_disabled_untracked = move || disabled.map(|flag| flag.get_untracked()).unwrap_or(false);

    let partitioned = Memo::new(move |_| {
        options.with(|opts| {
            selected.with(|sel| {
                partition_transfer_options(opts, sel, &left_filter.get(), &right_filter.get())
            })
        })
    });

    let visible_left_picked_count = move || {
        partitioned.with(|(avail, _)| {
            left_picked.with(|picked| {
                avail
                    .iter()
                    .filter(|option| picked.contains(&option.value))
                    .count()
            })
        })
    };
    let visible_right_picked_count = move || {
        partitioned.with(|(_, chosen)| {
            right_picked.with(|picked| {
                chosen
                    .iter()
                    .filter(|option| picked.contains(&option.value))
                    .count()
            })
        })
    };

    let add_values = move |keys: HashSet<String>| {
        if is_disabled_untracked() || keys.is_empty() {
            return;
        }
        let next = options.with_untracked(|opts| {
            selected.with_untracked(|sel| transfer_to_selected(sel, &keys, opts))
        });
        left_picked.update(|picked| {
            for key in &keys {
                picked.remove(key);
            }
        });
        on_change.run(next);
    };

    let remove_values = move |keys: HashSet<String>| {
        if is_disabled_untracked() || keys.is_empty() {
            return;
        }
        let next = selected.with_untracked(|sel| transfer_to_available(sel, &keys));
        right_picked.update(|picked| {
            for key in &keys {
                picked.remove(key);
            }
        });
        on_change.run(next);
    };

    let left_title = available_label.unwrap_or_else(|| "Available".to_string());
    let right_title = selected_label.unwrap_or_else(|| "Selected".to_string());
    let filter_ph = search_placeholder.unwrap_or_else(|| "Filter…".to_string());
    let filter_ph_right = filter_ph.clone();
    let btn_class = format!(
        "flex h-8 w-8 cursor-pointer items-center justify-center rounded-md border border-zinc-200 bg-white text-xs font-medium text-zinc-700 hover:bg-zinc-100 disabled:cursor-not-allowed disabled:opacity-35 dark:border-zinc-800 dark:bg-zinc-950 dark:text-zinc-200 dark:hover:bg-zinc-800 {FOCUS_RING}"
    );

    view! {
        <div class=format!("grid grid-cols-1 items-center gap-2 sm:grid-cols-[1fr_auto_1fr] {class}")>
            <div class="flex flex-col overflow-hidden rounded-md border border-zinc-200 bg-white dark:border-zinc-800 dark:bg-zinc-950">
                <div class="flex items-center justify-between border-b border-zinc-200 bg-zinc-50 px-2.5 py-1.5 text-[11px] font-semibold uppercase tracking-wider text-zinc-600 dark:border-zinc-800 dark:bg-zinc-900 dark:text-zinc-400">
                    <span>{left_title}</span>
                    <span class="font-mono text-[10px]">
                        {move || partitioned.with(|(avail, _)| avail.len())}
                    </span>
                </div>
                <div class="border-b border-zinc-100 p-1.5 dark:border-zinc-900">
                    <input
                        type="search"
                        aria-label="Filter available items"
                        placeholder=filter_ph
                        disabled=is_disabled
                        prop:value=move || left_filter.get()
                        class="h-7 w-full rounded border border-zinc-200 bg-white px-2 text-xs text-zinc-900 placeholder:text-zinc-400 focus:outline-none focus:ring-1 focus:ring-zinc-950 disabled:opacity-50 dark:border-zinc-800 dark:bg-zinc-950 dark:text-zinc-50 dark:focus:ring-zinc-300"
                        on:input=move |event| left_filter.set(event_target_value(&event))
                    />
                </div>
                <div
                    role="listbox"
                    aria-label="Available items"
                    aria-multiselectable="true"
                    class="h-44 overflow-y-auto p-1 text-xs"
                >
                    {move || {
                        let items = partitioned.with(|(avail, _)| avail.clone());
                        if items.is_empty() {
                            return view! {
                                <p class="py-6 text-center text-[11px] text-zinc-400">"No items"</p>
                            }
                            .into_any();
                        }
                        items
                            .into_iter()
                            .map(|option| {
                                let key_toggle = option.value.clone();
                                let key_check = option.value.clone();
                                let key_class = option.value.clone();
                                let key_dbl = option.value.clone();
                                view! {
                                    <button
                                        type="button"
                                        role="option"
                                        disabled=is_disabled
                                        aria-selected=move || {
                                            if left_picked.with(|set| set.contains(&key_check)) {
                                                "true"
                                            } else {
                                                "false"
                                            }
                                        }
                                        class=move || {
                                            let active = left_picked.with(|set| set.contains(&key_class));
                                            let tone = if active {
                                                "bg-indigo-500/15 font-medium text-indigo-700 dark:text-indigo-300"
                                            } else {
                                                "text-zinc-700 hover:bg-zinc-100 dark:text-zinc-200 dark:hover:bg-zinc-800"
                                            };
                                            format!(
                                                "flex w-full cursor-pointer items-center justify-between rounded px-2 py-1 text-left transition-colors disabled:cursor-not-allowed disabled:opacity-50 {tone} {FOCUS_RING}"
                                            )
                                        }
                                        on:click=move |_| {
                                            left_picked.update(|set| {
                                                if !set.remove(&key_toggle) {
                                                    set.insert(key_toggle.clone());
                                                }
                                            });
                                        }
                                        on:dblclick=move |_| {
                                            let mut single = HashSet::new();
                                            single.insert(key_dbl.clone());
                                            add_values(single);
                                        }
                                    >
                                        <span class="truncate">{option.label}</span>
                                    </button>
                                }
                            })
                            .collect_view()
                            .into_any()
                    }}
                </div>
            </div>

            <div class="flex flex-row justify-center gap-1.5 sm:flex-col">
                <button
                    type="button"
                    aria-label="Move selected items right"
                    title="Move selected right"
                    disabled=move || is_disabled() || visible_left_picked_count() == 0
                    class=btn_class.clone()
                    on:click=move |_| {
                        let visible: HashSet<String> = partitioned.with_untracked(|(avail, _)| {
                            avail.iter().map(|option| option.value.clone()).collect()
                        });
                        let to_add: HashSet<String> = left_picked
                            .get_untracked()
                            .into_iter()
                            .filter(|key| visible.contains(key))
                            .collect();
                        add_values(to_add);
                    }
                >
                    "→"
                </button>
                <button
                    type="button"
                    aria-label="Move all filtered items right"
                    title="Move all right"
                    disabled=move || is_disabled() || partitioned.with(|(avail, _)| avail.is_empty())
                    class=btn_class.clone()
                    on:click=move |_| {
                        let to_add: HashSet<String> = partitioned.with_untracked(|(avail, _)| {
                            avail.iter().map(|option| option.value.clone()).collect()
                        });
                        add_values(to_add);
                    }
                >
                    "»"
                </button>
                <button
                    type="button"
                    aria-label="Move selected items left"
                    title="Move selected left"
                    disabled=move || is_disabled() || visible_right_picked_count() == 0
                    class=btn_class.clone()
                    on:click=move |_| {
                        let visible: HashSet<String> = partitioned.with_untracked(|(_, chosen)| {
                            chosen.iter().map(|option| option.value.clone()).collect()
                        });
                        let to_remove: HashSet<String> = right_picked
                            .get_untracked()
                            .into_iter()
                            .filter(|key| visible.contains(key))
                            .collect();
                        remove_values(to_remove);
                    }
                >
                    "←"
                </button>
                <button
                    type="button"
                    aria-label="Move all filtered items left"
                    title="Move all left"
                    disabled=move || is_disabled() || partitioned.with(|(_, chosen)| chosen.is_empty())
                    class=btn_class
                    on:click=move |_| {
                        let to_remove: HashSet<String> = partitioned.with_untracked(|(_, chosen)| {
                            chosen.iter().map(|option| option.value.clone()).collect()
                        });
                        remove_values(to_remove);
                    }
                >
                    "«"
                </button>
            </div>

            <div class="flex flex-col overflow-hidden rounded-md border border-zinc-200 bg-white dark:border-zinc-800 dark:bg-zinc-950">
                <div class="flex items-center justify-between border-b border-zinc-200 bg-zinc-50 px-2.5 py-1.5 text-[11px] font-semibold uppercase tracking-wider text-zinc-600 dark:border-zinc-800 dark:bg-zinc-900 dark:text-zinc-400">
                    <span>{right_title}</span>
                    <span class="font-mono text-[10px]">
                        {move || partitioned.with(|(_, chosen)| chosen.len())}
                    </span>
                </div>
                <div class="border-b border-zinc-100 p-1.5 dark:border-zinc-900">
                    <input
                        type="search"
                        aria-label="Filter selected items"
                        placeholder=filter_ph_right
                        disabled=is_disabled
                        prop:value=move || right_filter.get()
                        class="h-7 w-full rounded border border-zinc-200 bg-white px-2 text-xs text-zinc-900 placeholder:text-zinc-400 focus:outline-none focus:ring-1 focus:ring-zinc-950 disabled:opacity-50 dark:border-zinc-800 dark:bg-zinc-950 dark:text-zinc-50 dark:focus:ring-zinc-300"
                        on:input=move |event| right_filter.set(event_target_value(&event))
                    />
                </div>
                <div
                    role="listbox"
                    aria-label="Selected items"
                    aria-multiselectable="true"
                    class="h-44 overflow-y-auto p-1 text-xs"
                >
                    {move || {
                        let items = partitioned.with(|(_, chosen)| chosen.clone());
                        if items.is_empty() {
                            return view! {
                                <p class="py-6 text-center text-[11px] text-zinc-400">"None selected"</p>
                            }
                            .into_any();
                        }
                        items
                            .into_iter()
                            .map(|option| {
                                let key_toggle = option.value.clone();
                                let key_check = option.value.clone();
                                let key_class = option.value.clone();
                                let key_dbl = option.value.clone();
                                view! {
                                    <button
                                        type="button"
                                        role="option"
                                        disabled=is_disabled
                                        aria-selected=move || {
                                            if right_picked.with(|set| set.contains(&key_check)) {
                                                "true"
                                            } else {
                                                "false"
                                            }
                                        }
                                        class=move || {
                                            let active = right_picked.with(|set| set.contains(&key_class));
                                            let tone = if active {
                                                "bg-indigo-500/15 font-medium text-indigo-700 dark:text-indigo-300"
                                            } else {
                                                "text-zinc-700 hover:bg-zinc-100 dark:text-zinc-200 dark:hover:bg-zinc-800"
                                            };
                                            format!(
                                                "flex w-full cursor-pointer items-center justify-between rounded px-2 py-1 text-left transition-colors disabled:cursor-not-allowed disabled:opacity-50 {tone} {FOCUS_RING}"
                                            )
                                        }
                                        on:click=move |_| {
                                            right_picked.update(|set| {
                                                if !set.remove(&key_toggle) {
                                                    set.insert(key_toggle.clone());
                                                }
                                            });
                                        }
                                        on:dblclick=move |_| {
                                            let mut single = HashSet::new();
                                            single.insert(key_dbl.clone());
                                            remove_values(single);
                                        }
                                    >
                                        <span class="truncate">{option.label}</span>
                                    </button>
                                }
                            })
                            .collect_view()
                            .into_any()
                    }}
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_tag_trims_dedupes_case_insensitively_and_respects_limit() {
        let mut tags = Vec::new();
        assert!(!append_tag(&mut tags, "   ", Some(2)));
        assert!(append_tag(&mut tags, "  Rust ", Some(2)));
        assert!(!append_tag(&mut tags, "rust", Some(2)));
        assert!(append_tag(&mut tags, "WASM", Some(2)));
        assert!(!append_tag(&mut tags, "Leptos", Some(2)));
        assert_eq!(tags, vec!["Rust", "WASM"]);
    }

    #[test]
    fn split_completed_tags_keeps_trailing_fragment() {
        assert_eq!(split_completed_tags("alpha"), (Vec::new(), "alpha".into()));
        assert_eq!(
            split_completed_tags("alpha, beta, "),
            (vec!["alpha".into(), "beta".into()], " ".into())
        );
        assert_eq!(
            split_completed_tags("one,,two\nthree"),
            (vec!["one".into(), "two".into()], "three".into())
        );
    }

    #[test]
    fn dual_list_partition_and_transfer_preserve_order_and_unknowns() {
        let options = vec![
            SelectOption::new("r1", "Admin"),
            SelectOption::new("r2", "Editor"),
            SelectOption::new("r3", "Viewer"),
        ];
        let selected = vec!["r3".into(), "legacy".into()];

        let (avail, chosen) = partition_transfer_options(&options, &selected, "", "");
        assert_eq!(avail, vec![options[0].clone(), options[1].clone()]);
        assert_eq!(
            chosen,
            vec![options[2].clone(), SelectOption::new("legacy", "legacy")]
        );

        let (avail_filtered, chosen_filtered) =
            partition_transfer_options(&options, &selected, "ed", "leg");
        assert_eq!(avail_filtered, vec![options[1].clone()]);
        assert_eq!(chosen_filtered, vec![SelectOption::new("legacy", "legacy")]);

        let add: HashSet<String> = ["r2".into(), "r1".into(), "r3".into()]
            .into_iter()
            .collect();
        let after_add = transfer_to_selected(&selected, &add, &options);
        assert_eq!(after_add, vec!["r3", "legacy", "r1", "r2"]);

        let remove: HashSet<String> = ["legacy".into(), "r1".into()].into_iter().collect();
        assert_eq!(transfer_to_available(&after_add, &remove), vec!["r3", "r2"]);
    }
}
