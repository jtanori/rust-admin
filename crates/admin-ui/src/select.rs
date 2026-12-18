use leptos::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use wasm_bindgen::JsCast;

use crate::reference::next_highlighted_index;
use crate::utils::FOCUS_RING;

static TAG_LISTBOX_COUNTER: AtomicU64 = AtomicU64::new(1);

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
    #[prop(into, optional)] described_by: Option<String>,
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
            aria-invalid=move || {
                has_error
                    .map(|signal| signal.get())
                    .unwrap_or(false)
                    .then_some("true")
            }
            aria-describedby=move || {
                has_error
                    .map(|signal| signal.get())
                    .unwrap_or(false)
                    .then(|| described_by.clone())
                    .flatten()
            }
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

/// Appends `candidate` to `tags` after rejecting empties, entries past
/// `max_tags`, and duplicates. When `exact_identity` is `true`, `candidate` is
/// preserved verbatim and compared case-sensitively (for predefined option IDs);
/// otherwise it is trimmed and deduplicated ASCII case-insensitively.
fn append_tag_with_mode(
    tags: &mut Vec<String>,
    candidate: &str,
    max_tags: Option<usize>,
    exact_identity: bool,
) -> bool {
    let normalized = if exact_identity {
        candidate
    } else {
        candidate.trim()
    };
    if normalized.trim().is_empty() {
        return false;
    }
    if max_tags.is_some_and(|limit| tags.len() >= limit) {
        return false;
    }
    let duplicate = if exact_identity {
        tags.iter().any(|existing| existing == normalized)
    } else {
        tags.iter()
            .any(|existing| existing.eq_ignore_ascii_case(normalized))
    };
    if duplicate {
        return false;
    }
    tags.push(normalized.to_string());
    true
}

#[cfg(test)]
fn append_tag(tags: &mut Vec<String>, candidate: &str, max_tags: Option<usize>) -> bool {
    append_tag_with_mode(tags, candidate, max_tags, false)
}

/// Splits comma- or newline-delimited input into `(completed, trailing)` so
/// typing or pasting `"a, b, c"` or `"a\nb"` commits `"a"` (and `"b"` when a
/// trailing delimiter is present) while keeping the trailing fragment in the
/// draft box until Enter or blur.
pub(crate) fn split_completed_tags(raw: &str) -> (Vec<String>, String) {
    let Some(last_sep) = raw.rfind([',', '\n', '\r']) else {
        return (Vec::new(), raw.to_string());
    };
    let head = &raw[..last_sep];
    let tail = raw[last_sep + 1..].replace('\r', "");
    let completed = head
        .split([',', '\n', '\r'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect();
    (completed, tail)
}

/// Converts a UTF-16 code-unit offset (from `HtmlInputElement::selection_start`
/// / `selection_end`) into a valid UTF-8 byte index clamped to `text.len()`.
fn utf16_to_byte_index(text: &str, utf16_offset: usize) -> usize {
    let mut units = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        if units >= utf16_offset {
            return byte_idx;
        }
        units += ch.len_utf16();
    }
    text.len()
}

/// Replaces the UTF-16 selection range `start..end` in `current` with
/// `inserted` (normalizing `\r\n` and `\r` to `\n`).
fn splice_utf16_text(
    current: &str,
    inserted: &str,
    start: Option<usize>,
    end: Option<usize>,
) -> String {
    let normalized = inserted.replace("\r\n", "\n").replace('\r', "\n");
    let start_byte = utf16_to_byte_index(current, start.unwrap_or(usize::MAX));
    let end_byte = utf16_to_byte_index(current, end.unwrap_or(usize::MAX)).max(start_byte);
    let mut out = String::with_capacity(current.len() - (end_byte - start_byte) + normalized.len());
    out.push_str(&current[..start_byte]);
    out.push_str(&normalized);
    out.push_str(&current[end_byte..]);
    out
}

/// Resolves typed text to `(value, is_predefined)`.
///
/// Prefers exact value match, then exact label match, then a unique
/// case-insensitive value/label match so distinct case-variant IDs like `"US"`
/// and `"us"` are never conflated.
fn resolve_tag_candidate(
    raw: &str,
    suggestions: &[SelectOption],
    allow_custom: bool,
) -> Option<(String, bool)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(exact) = suggestions.iter().find(|option| option.value == trimmed) {
        return Some((exact.value.clone(), true));
    }
    if let Some(exact_label) = suggestions.iter().find(|option| option.label == trimmed) {
        return Some((exact_label.value.clone(), true));
    }
    let mut ci_matches = suggestions.iter().filter(|option| {
        option.value.eq_ignore_ascii_case(trimmed) || option.label.eq_ignore_ascii_case(trimmed)
    });
    if let Some(first) = ci_matches.next() {
        if ci_matches.next().is_none() {
            return Some((first.value.clone(), true));
        }
        return None;
    }
    allow_custom.then(|| (trimmed.to_string(), false))
}

/// Reads the UTF-16 caret/selection range from an `HtmlInputElement` event
/// target, returning `(None, None)` when unavailable.
fn target_selection_range(event: &web_sys::Event) -> (Option<usize>, Option<usize>) {
    let input = event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok());
    let start = input
        .as_ref()
        .and_then(|el| el.selection_start().ok().flatten())
        .map(|idx| idx as usize);
    let end = input
        .as_ref()
        .and_then(|el| el.selection_end().ok().flatten())
        .map(|idx| idx as usize);
    (start, end)
}

/// Indexed view over `SelectOption` entries preserving the exact resolution
/// precedence and ambiguity semantics of [`resolve_tag_candidate`] in O(1) per
/// candidate during batch pastes.
struct SuggestionIndex<'a> {
    options: &'a [SelectOption],
    exact_value: HashMap<&'a str, &'a str>,
    exact_label: HashMap<&'a str, &'a str>,
    /// Maps ASCII-lowercased value/label to `Some(index)` when unique or `None`
    /// when two distinct options collide.
    ci: HashMap<String, Option<usize>>,
}

impl<'a> SuggestionIndex<'a> {
    fn new(options: &'a [SelectOption]) -> Self {
        let mut exact_value = HashMap::with_capacity(options.len());
        let mut exact_label = HashMap::with_capacity(options.len());
        let mut ci: HashMap<String, Option<usize>> = HashMap::with_capacity(options.len() * 2);
        for (idx, option) in options.iter().enumerate() {
            exact_value
                .entry(option.value.as_str())
                .or_insert(option.value.as_str());
            exact_label
                .entry(option.label.as_str())
                .or_insert(option.value.as_str());
            for key in [
                option.value.to_ascii_lowercase(),
                option.label.to_ascii_lowercase(),
            ] {
                ci.entry(key)
                    .and_modify(|slot| {
                        if *slot != Some(idx) {
                            *slot = None;
                        }
                    })
                    .or_insert(Some(idx));
            }
        }
        Self {
            options,
            exact_value,
            exact_label,
            ci,
        }
    }

    fn resolve(&self, raw: &str, allow_custom: bool) -> Option<(String, bool)> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(&value) = self.exact_value.get(trimmed) {
            return Some((value.to_string(), true));
        }
        if let Some(&value) = self.exact_label.get(trimmed) {
            return Some((value.to_string(), true));
        }
        if let Some(slot) = self.ci.get(&trimmed.to_ascii_lowercase()) {
            return slot.map(|idx| (self.options[idx].value.clone(), true));
        }
        allow_custom.then(|| (trimmed.to_string(), false))
    }
}

/// Resolves and appends a batch of `candidates` into `tags`, stopping as soon
/// as `max_tags` is reached. For multi-item batches (such as multiline pastes),
/// builds membership and suggestion indexes once to avoid quadratic rescans.
fn append_tag_candidates(
    tags: &mut Vec<String>,
    candidates: &[String],
    suggestions: &[SelectOption],
    allow_custom: bool,
    max_tags: Option<usize>,
) -> bool {
    if candidates.is_empty() || max_tags.is_some_and(|limit| tags.len() >= limit) {
        return false;
    }
    if candidates.len() == 1 {
        let Some((resolved, is_predefined)) =
            resolve_tag_candidate(&candidates[0], suggestions, allow_custom)
        else {
            return false;
        };
        return append_tag_with_mode(tags, &resolved, max_tags, is_predefined);
    }

    let mut exact_seen: HashSet<String> = HashSet::with_capacity(tags.len());
    let mut lower_seen: HashSet<String> = HashSet::with_capacity(tags.len());
    for existing in tags.iter() {
        exact_seen.insert(existing.clone());
        lower_seen.insert(existing.to_ascii_lowercase());
    }
    let suggestion_index = (!suggestions.is_empty()).then(|| SuggestionIndex::new(suggestions));
    let mut changed = false;

    for raw in candidates {
        if max_tags.is_some_and(|limit| tags.len() >= limit) {
            break;
        }
        let resolved = match &suggestion_index {
            Some(index) => index.resolve(raw, allow_custom),
            None => {
                let trimmed = raw.trim();
                (allow_custom && !trimmed.is_empty()).then(|| (trimmed.to_string(), false))
            }
        };
        let Some((value, is_predefined)) = resolved else {
            continue;
        };
        let normalized = if is_predefined {
            value.as_str()
        } else {
            value.trim()
        };
        if normalized.trim().is_empty() {
            continue;
        }
        if is_predefined {
            if exact_seen.contains(normalized) {
                continue;
            }
            exact_seen.insert(normalized.to_string());
            lower_seen.insert(normalized.to_ascii_lowercase());
            tags.push(normalized.to_string());
            changed = true;
        } else {
            let lower = normalized.to_ascii_lowercase();
            if lower_seen.contains(&lower) {
                continue;
            }
            lower_seen.insert(lower);
            exact_seen.insert(normalized.to_string());
            tags.push(normalized.to_string());
            changed = true;
        }
    }

    changed
}

/// Multi-select chip/tag input for `Vec<String>`.
///
/// Supports Enter / comma submission, comma- and newline-separated clipboard
/// pastes, Backspace removal of the last chip, optional predefined
/// `suggestions` with `ArrowDown` / `ArrowUp` / `Enter` keyboard navigation,
/// and `allow_custom = false` to restrict choices strictly to `suggestions`.
#[allow(clippy::too_many_lines)]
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
    #[prop(into, optional)] described_by: Option<String>,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let draft = RwSignal::new(String::new());
    let open = RwSignal::new(false);
    let highlighted = RwSignal::new(Option::<usize>::None);
    let listbox_id = StoredValue::new(id.as_ref().map_or_else(
        || {
            format!(
                "ra-tag-listbox-{}",
                TAG_LISTBOX_COUNTER.fetch_add(1, Ordering::Relaxed)
            )
        },
        |input_id| format!("{input_id}-listbox"),
    ));
    let has_suggestions = suggestions.is_some();
    let is_disabled = move || disabled.map(|flag| flag.get()).unwrap_or(false);
    let is_disabled_untracked = move || disabled.map(|flag| flag.get_untracked()).unwrap_or(false);

    let commit_exact = move |value: String| {
        if is_disabled_untracked() {
            return;
        }
        let mut next = values.get_untracked();
        if append_tag_with_mode(&mut next, &value, max_tags, true) {
            on_change.run(next);
        }
    };

    let commit_candidates = move |candidates: Vec<String>| {
        if is_disabled_untracked() || candidates.is_empty() {
            return;
        }
        let option_list = suggestions
            .map(|signal| signal.get_untracked())
            .unwrap_or_default();
        let mut next = values.get_untracked();
        if append_tag_candidates(&mut next, &candidates, &option_list, allow_custom, max_tags) {
            on_change.run(next);
        }
    };

    let filtered_suggestions = Memo::new(move |_| {
        let Some(signal) = suggestions else {
            return Vec::new();
        };
        let needle = draft.get().trim().to_ascii_lowercase();
        let current = values.get();
        let selected_set: HashSet<&str> = current.iter().map(String::as_str).collect();
        signal
            .get()
            .into_iter()
            .filter(|option| !selected_set.contains(option.value.as_str()))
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
                    let label_by_id: HashMap<&str, &str> = option_list
                        .iter()
                        .map(|option| (option.value.as_str(), option.label.as_str()))
                        .collect();
                    let disabled_now = is_disabled();
                    values
                        .get()
                        .into_iter()
                        .enumerate()
                        .map(|(index, tag)| {
                            let label = label_by_id
                                .get(tag.as_str())
                                .map(|text| (*text).to_string())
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
                    role=has_suggestions.then_some("combobox")
                    aria-autocomplete=has_suggestions.then_some("list")
                    aria-expanded=move || {
                        has_suggestions.then(|| {
                            let visible = open.get()
                                && !is_disabled()
                                && !at_limit()
                                && filtered_suggestions.with(|list| !list.is_empty());
                            if visible { "true" } else { "false" }
                        })
                    }
                    aria-controls=has_suggestions.then(|| listbox_id.get_value())
                    aria-activedescendant=move || {
                        (has_suggestions && open.get())
                            .then(|| highlighted.get())
                            .flatten()
                            .filter(|&idx| filtered_suggestions.with(|list| idx < list.len()))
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
                        if !is_disabled_untracked() && has_suggestions {
                            open.set(true);
                        }
                    }
                    on:click=move |_| {
                        if !is_disabled_untracked() && has_suggestions && !open.get_untracked() {
                            open.set(true);
                        }
                    }
                    on:paste=move |event| {
                        let Some(pasted) = event
                            .clipboard_data()
                            .and_then(|data| data.get_data("text/plain").ok())
                        else {
                            return;
                        };
                        if !pasted.contains(['\n', '\r']) {
                            return;
                        }
                        event.prevent_default();
                        let (start, end) = target_selection_range(&event);
                        let combined = splice_utf16_text(&draft.get_untracked(), &pasted, start, end);
                        let (completed, tail) = split_completed_tags(&combined);
                        draft.set(tail);
                        highlighted.set(None);
                        commit_candidates(completed);
                        if has_suggestions {
                            open.set(true);
                        }
                    }
                    on:input=move |event| {
                        let raw = event_target_value(&event);
                        let (completed, tail) = split_completed_tags(&raw);
                        draft.set(tail);
                        highlighted.set(None);
                        commit_candidates(completed);
                        if has_suggestions {
                            open.set(true);
                        }
                    }
                    on:keydown=move |event| match event.key().as_str() {
                        "ArrowDown" if has_suggestions && !is_disabled_untracked() && !at_limit() => {
                            event.prevent_default();
                            if !open.get_untracked() {
                                open.set(true);
                            }
                            let len = filtered_suggestions.with_untracked(Vec::len);
                            highlighted.update(|current| {
                                *current = next_highlighted_index(*current, len, 1);
                            });
                        }
                        "ArrowUp" if has_suggestions && !is_disabled_untracked() && !at_limit() => {
                            event.prevent_default();
                            if !open.get_untracked() {
                                open.set(true);
                            }
                            let len = filtered_suggestions.with_untracked(Vec::len);
                            highlighted.update(|current| {
                                *current = next_highlighted_index(*current, len, -1);
                            });
                        }
                        "Enter" => {
                            if has_suggestions && open.get_untracked() {
                                let active = highlighted.get_untracked().and_then(|idx| {
                                    filtered_suggestions
                                        .with_untracked(|list| list.get(idx).cloned())
                                });
                                if let Some(option) = active {
                                    event.prevent_default();
                                    commit_exact(option.value);
                                    draft.set(String::new());
                                    highlighted.set(None);
                                    return;
                                }
                            }
                            let current = draft.get_untracked();
                            if !current.trim().is_empty() {
                                event.prevent_default();
                                let parts: Vec<String> = current
                                    .split([',', '\n'])
                                    .map(str::to_string)
                                    .collect();
                                commit_candidates(parts);
                                draft.set(String::new());
                                highlighted.set(None);
                            }
                        }
                        "," if !event.ctrl_key()
                            && !event.meta_key()
                            && !event.alt_key()
                            && !event.is_composing() =>
                        {
                            event.prevent_default();
                            let (start, end) = target_selection_range(&event);
                            let combined =
                                splice_utf16_text(&draft.get_untracked(), ",", start, end);
                            let (completed, tail) = split_completed_tags(&combined);
                            draft.set(tail);
                            highlighted.set(None);
                            commit_candidates(completed);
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
                            highlighted.set(None);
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
                        highlighted.set(None);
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
                (open.get() && !is_disabled() && !at_limit() && !choices.is_empty()).then(|| {
                    let prefix = listbox_id.get_value();
                    view! {
                        <div
                            id=prefix.clone()
                            role="listbox"
                            class="absolute left-0 right-0 z-40 mt-1 max-h-48 overflow-y-auto rounded-md border border-zinc-200 bg-white p-1 text-xs shadow-lg dark:border-zinc-800 dark:bg-zinc-900"
                        >
                            {choices
                                .into_iter()
                                .enumerate()
                                .map(|(idx, option)| {
                                    let option_id = format!("{prefix}-opt-{idx}");
                                    let value = option.value.clone();
                                    let label = option.label.clone();
                                    view! {
                                        <button
                                            id=option_id
                                            type="button"
                                            role="option"
                                            aria-selected=move || {
                                                if highlighted.get() == Some(idx) {
                                                    "true"
                                                } else {
                                                    "false"
                                                }
                                            }
                                            class=move || {
                                                let tone = if highlighted.get() == Some(idx) {
                                                    "bg-indigo-500/15 text-indigo-700 dark:text-indigo-300"
                                                } else {
                                                    "text-zinc-700 hover:bg-zinc-100 dark:text-zinc-200 dark:hover:bg-zinc-800"
                                                };
                                                format!(
                                                    "flex w-full cursor-pointer items-center justify-between rounded px-2 py-1.5 text-left {tone}"
                                                )
                                            }
                                            on:mouseenter=move |_| highlighted.set(Some(idx))
                                            on:mousedown=move |event| event.prevent_default()
                                            on:click=move |_| {
                                                commit_exact(value.clone());
                                                draft.set(String::new());
                                                highlighted.set(None);
                                            }
                                        >
                                            <span>{label}</span>
                                            <span class="font-mono text-[10px] text-zinc-400">{option.value}</span>
                                        </button>
                                    }
                                })
                                .collect_view()}
                        </div>
                    }
                })
            }}
        </div>
    }
}

/// Partitions `options` into filtered `(available, selected)` lists for
/// [`DualListTransfer`], preserving `options` order on the left and `selected`
/// order on the right (including unknown selected IDs so data is never lost).
fn partition_transfer_options(
    options: &[SelectOption],
    selected: &[String],
    available_filter: &str,
    selected_filter: &str,
) -> (Vec<SelectOption>, Vec<SelectOption>) {
    let selected_set: HashSet<&str> = selected.iter().map(String::as_str).collect();
    let by_id: HashMap<&str, &SelectOption> = options
        .iter()
        .map(|option| (option.value.as_str(), option))
        .collect();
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
            by_id
                .get(value.as_str())
                .copied()
                .cloned()
                .unwrap_or_else(|| SelectOption::new(value.clone(), value.clone()))
        })
        .filter(|option| matches(option, &right_needle))
        .collect();

    (available, chosen)
}

/// Appends keys from `to_add` (in `options` order) that are not already in
/// `current`.
fn transfer_to_selected(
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
fn transfer_to_available(current: &[String], to_remove: &HashSet<String>) -> Vec<String> {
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

    #[test]
    fn exact_identity_distinguishes_case_variant_predefined_options() {
        let options = vec![
            SelectOption::new("US", "Upper"),
            SelectOption::new("us", "Lower"),
            SelectOption::new("eu", "Europe"),
        ];
        assert_eq!(
            resolve_tag_candidate("US", &options, false),
            Some(("US".into(), true))
        );
        assert_eq!(
            resolve_tag_candidate("us", &options, false),
            Some(("us".into(), true))
        );
        assert_eq!(
            resolve_tag_candidate("Lower", &options, false),
            Some(("us".into(), true))
        );
        // Ambiguous case-insensitive match is rejected rather than guessing.
        assert_eq!(resolve_tag_candidate("Us", &options, true), None);
        // Unambiguous case-insensitive match resolves to the option value.
        assert_eq!(
            resolve_tag_candidate("EU", &options, false),
            Some(("eu".into(), true))
        );

        let mut tags = Vec::new();
        assert!(append_tag_with_mode(&mut tags, "US", None, true));
        assert!(append_tag_with_mode(&mut tags, "us", None, true));
        assert!(!append_tag_with_mode(&mut tags, "us", None, true));
        assert_eq!(tags, vec!["US", "us"]);
    }

    #[test]
    fn splice_utf16_text_handles_selection_crlf_and_emoji() {
        assert_eq!(
            splice_utf16_text("", "alpha\r\nbeta\rgamma", None, None),
            "alpha\nbeta\ngamma"
        );
        // "🦀" occupies 2 UTF-16 code units.
        assert_eq!(
            splice_utf16_text("a🦀z", "one\ntwo", Some(1), Some(3)),
            "aone\ntwoz"
        );
        assert_eq!(
            split_completed_tags("alpha\nbeta"),
            (vec!["alpha".into()], "beta".into())
        );
        // Typing a comma at the caret splits around the caret or replaces the selection.
        assert_eq!(
            split_completed_tags(&splice_utf16_text("alphabeta", ",", Some(5), Some(5))),
            (vec!["alpha".into()], "beta".into())
        );
        assert_eq!(
            split_completed_tags(&splice_utf16_text("alXYbeta", ",", Some(2), Some(4))),
            (vec!["al".into()], "beta".into())
        );
        assert_eq!(
            split_completed_tags(&splice_utf16_text("alpha", ",", Some(5), Some(5))),
            (vec!["alpha".into()], String::new())
        );
    }

    #[test]
    fn append_tag_candidates_indexes_batches_and_respects_cap() {
        let options = vec![
            SelectOption::new("US", "Upper"),
            SelectOption::new("us", "Lower"),
            SelectOption::new("eu", "EU"),
        ];
        let mut tags = vec!["existing".to_string()];
        let candidates: Vec<String> = [
            "EXISTING", "US", "us", "Us", "Eu", "fresh", "FRESH", "extra",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        assert!(append_tag_candidates(
            &mut tags,
            &candidates,
            &options,
            true,
            Some(5)
        ));
        // "EXISTING" deduped case-insensitively; "US" and "us" kept distinct;
        // "Us" skipped as ambiguous; "Eu" resolves uniquely to "eu"; "fresh" fills cap of 5;
        // "FRESH" and "extra" skipped past cap.
        assert_eq!(tags, vec!["existing", "US", "us", "eu", "fresh"]);

        // Already at cap returns false without mutating.
        assert!(!append_tag_candidates(
            &mut tags,
            &["more".into(), "items".into()],
            &options,
            true,
            Some(5)
        ));

        // Disallowing custom tags drops unknown entries while accepting predefined matches.
        let mut strict = Vec::new();
        assert!(append_tag_candidates(
            &mut strict,
            &["unknown".into(), "Upper".into(), "eu".into()],
            &options,
            false,
            None
        ));
        assert_eq!(strict, vec!["US", "eu"]);
    }
}
