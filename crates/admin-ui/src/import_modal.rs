//! CSV bulk-import dialog.
//!
//! The dialog is a real importer, not a mock: it parses RFC 4180 CSV (quoted
//! commas, doubled quotes, embedded newlines, CRLF and BOM — see
//! `admin_core::import`), lets the user map each CSV header onto a resource
//! column, shows a preview of the coerced values, and only emits rows when the
//! plan has no read-only violations.
//!
//! Parsing, coercion and validation live in `admin-core`, so all of it is
//! unit-tested independently of the browser file picker.

use admin_core::import::{
    parse_csv, plan_import, rows_to_payloads, ColumnMapping, CsvError, CsvTable, MAX_IMPORT_BYTES,
};
use admin_core::AdminResource;
use leptos::prelude::*;
use std::collections::{HashMap, HashSet};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::HtmlInputElement;

use crate::button::{Button, ButtonSize, ButtonVariant};

#[derive(Clone, Debug, PartialEq)]
enum ParseState {
    Empty,
    Ready(CsvTable),
    Failed(String),
}

const SKIP: &str = "__skip__";

/// Renders the import dialog.
///
/// A plain function rather than a `#[component]` because `T` appears in no prop;
/// callers use `import_dialog::<Customer>(…)`.
// Each header is cloned into its own view closure, which owns the label; the
// clone is what lets the table borrow the parsed data while handlers mutate the
// mapping.
#[allow(clippy::redundant_iter_cloned)]
pub fn import_dialog<T: AdminResource>(
    is_open: Signal<bool>,
    on_close: Callback<()>,
    on_import: Callback<Vec<serde_json::Value>>,
) -> impl IntoView {
    import_dialog_with_file::<T>(is_open, None, on_close, on_import)
}

/// Like [`import_dialog`], with an optional `(file_name, csv_text)` slot
/// populated when a file is dropped elsewhere (for example inside
/// [`crate::states::EmptyResourceState`]). The slot is cleared once consumed.
#[allow(clippy::redundant_iter_cloned)]
pub fn import_dialog_with_file<T: AdminResource>(
    is_open: Signal<bool>,
    dropped_file: Option<RwSignal<Option<(String, String)>>>,
    on_close: Callback<()>,
    on_import: Callback<Vec<serde_json::Value>>,
) -> impl IntoView {
    let raw = RwSignal::new(String::new());
    let file_name = RwSignal::new(Option::<String>::None);
    // Explicit header -> column overrides chosen in the mapping selects.
    let overrides = RwSignal::new(HashMap::<String, String>::new());
    // Headers the user explicitly chose to skip.
    let skipped = RwSignal::new(HashSet::<String>::new());
    let show_all = RwSignal::new(false);
    // Monotonic token incremented whenever the dialog closes, resets, receives
    // a dropped file, accepts pasted text, or starts another file pick, so an
    // earlier async file-picker read cannot overwrite a newer import session.
    let session_gen = RwSignal::new(0u64);
    let bump_session = move || {
        let next = session_gen.get_untracked().wrapping_add(1);
        session_gen.set(next);
        next
    };

    Effect::new(move |_| {
        if !is_open.get() {
            bump_session();
        }
    });

    if let Some(incoming) = dropped_file {
        Effect::new(move |_| {
            if let Some((name, text)) = incoming.get() {
                bump_session();
                raw.set(text);
                file_name.set(Some(name));
                overrides.set(HashMap::new());
                skipped.set(HashSet::new());
                show_all.set(false);
                incoming.set(None);
            }
        });
    }

    let parsed = Signal::derive(move || {
        if raw.with(|text| text.trim().is_empty()) {
            return ParseState::Empty;
        }
        raw.with(|text| match parse_csv(text) {
            Ok(table) => ParseState::Ready(table),
            Err(error) => ParseState::Failed(describe(&error)),
        })
    });

    // Identity mapping, minus skipped headers, plus explicit overrides. Pure
    // derivation: nothing is written from inside a computed signal.
    let effective = Signal::derive(move || {
        let ParseState::Ready(table) = parsed.get() else {
            return ColumnMapping::default();
        };
        let mut mapping = ColumnMapping::identity::<T>(&table);
        let skipped = skipped.get();
        mapping
            .columns
            .retain(|header, _| !skipped.contains(header));
        for (header, target) in overrides.get() {
            if table.headers.contains(&header) {
                mapping.columns.insert(header, target);
            }
        }
        mapping
    });

    let plan = Signal::derive(move || match parsed.get() {
        ParseState::Ready(table) => Some(plan_import::<T>(&table, &effective.get())),
        _ => None,
    });

    let reset = move || {
        bump_session();
        raw.set(String::new());
        file_name.set(None);
        overrides.set(HashMap::new());
        skipped.set(HashSet::new());
        show_all.set(false);
    };

    let close = move || {
        bump_session();
        on_close.run(());
    };

    let run_import = move || {
        let ParseState::Ready(table) = parsed.get_untracked() else {
            return;
        };
        let mapping = effective.get_untracked();
        let plan = plan_import::<T>(&table, &mapping);
        if !plan.readonly_violations.is_empty() {
            return;
        }
        let (payloads, _errors) = rows_to_payloads(&table, &mapping);
        if payloads.is_empty() {
            return;
        }
        on_import.run(payloads);
        reset();
        close();
    };

    view! {
        <div
            class=move || {
                if is_open.get() {
                    "fixed inset-0 z-50 flex items-center justify-center bg-black/40 p-4"
                } else {
                    "hidden"
                }
            }
            on:click=move |_| close()
        >
            <div
                class="flex max-h-[85vh] w-full max-w-3xl flex-col overflow-hidden rounded-xl border border-zinc-200 bg-white shadow-xl dark:border-zinc-800 dark:bg-zinc-950"
                on:click=|event| event.stop_propagation()
            >
                <header class="flex items-start justify-between gap-4 border-b border-zinc-200 px-5 py-4 dark:border-zinc-800">
                    <div>
                        <h2 class="text-sm font-semibold text-zinc-900 dark:text-zinc-50">
                            "Import " {T::RESOURCE_LABEL}
                        </h2>
                        <p class="mt-1 text-xs text-zinc-500">
                            "RFC 4180 CSV. Values are coerced per column; read-only columns are refused, not silently dropped."
                        </p>
                    </div>
                    <button
                        type="button"
                        class="cursor-pointer rounded-md px-2 py-1 text-xs text-zinc-500 hover:text-zinc-900 dark:hover:text-zinc-100"
                        on:click=move |_| close()
                    >
                        "✕"
                    </button>
                </header>

                <div class="flex-1 space-y-4 overflow-y-auto px-5 py-4 text-xs">
                    <div class="flex flex-wrap items-center gap-2">
                        <label class="cursor-pointer rounded-md border border-zinc-200 px-2.5 py-1 font-medium text-zinc-700 hover:border-zinc-300 dark:border-zinc-700 dark:text-zinc-200">
                            "Choose CSV file"
                            <input
                                type="file"
                                accept=".csv,text/csv"
                                class="hidden"
                                on:change=move |event| {
                                    let Some(input) = event
                                        .target()
                                        .and_then(|target| target.dyn_into::<HtmlInputElement>().ok())
                                    else {
                                        return;
                                    };
                                    let Some(file) = input.files().and_then(|files| files.get(0)) else {
                                        return;
                                    };
                                    let token = bump_session();
                                    let name = file.name();
                                    let size = file.size();
                                    if !size.is_finite() || size < 0.0 || size > MAX_IMPORT_BYTES as f64 {
                                        raw.set(String::new());
                                        file_name.set(Some(name));
                                        overrides.set(HashMap::new());
                                        skipped.set(HashSet::new());
                                        show_all.set(false);
                                        return;
                                    }
                                    leptos::task::spawn_local(async move {
                                        let result = JsFuture::from(file.text()).await;
                                        if !is_active_picker_read(
                                            token,
                                            session_gen.try_get_untracked(),
                                            is_open.try_get_untracked(),
                                        ) {
                                            return;
                                        }
                                        if let Some(text) =
                                            result.ok().and_then(|value| value.as_string())
                                        {
                                            let _ = raw.try_set(text);
                                            let _ = file_name.try_set(Some(name));
                                            let _ = overrides.try_set(HashMap::new());
                                            let _ = skipped.try_set(HashSet::new());
                                            let _ = show_all.try_set(false);
                                        }
                                    });
                                }
                            />
                        </label>
                        {move || file_name.get().map(|name| view! {
                            <span class="font-mono text-[11px] text-zinc-500">{name}</span>
                        })}
                        <span class="text-zinc-400">
                            {move || match parsed.get() {
                                ParseState::Empty => "no file selected".to_string(),
                                ParseState::Failed(error) => error,
                                ParseState::Ready(table) => format!(
                                    "{} rows · {} columns",
                                    table.row_count(),
                                    table.headers.len()
                                ),
                            }}
                        </span>
                    </div>

                    <details class="rounded-md border border-zinc-200 dark:border-zinc-800">
                        <summary class="cursor-pointer px-3 py-2 font-medium text-zinc-600 dark:text-zinc-300">
                            "…or paste CSV text"
                        </summary>
                        <textarea
                            class="h-32 w-full resize-y border-0 border-t border-zinc-200 bg-transparent p-2 font-mono text-[11px] focus:outline-none dark:border-zinc-800"
                            placeholder="name,email\nAda,ada@example.com"
                            prop:value=move || raw.get()
                            on:input=move |event| {
                                bump_session();
                                raw.set(event_target_value(&event));
                                overrides.set(HashMap::new());
                                skipped.set(HashSet::new());
                                show_all.set(false);
                            }
                        ></textarea>
                    </details>

                    {move || match parsed.get() {
                        ParseState::Ready(table) => {
                            let headers = table.headers.clone();
                            let current = effective.get();
                            let plan_snapshot = plan.get();
                            let row_count = table.row_count();

                            let mapping_rows = headers
                                .iter()
                                .cloned()
                                .map(|header| {
                                    let header_for_value = header.clone();
                                    let options = T::columns();
                                    let target = current.columns.get(&header).cloned();
                                    view! {
                                        <div class="flex items-center gap-2">
                                            <span
                                                class="w-28 truncate font-mono text-[11px] text-zinc-500"
                                                title=header.clone()
                                            >
                                                {header.clone()}
                                            </span>
                                            <select
                                                class="min-w-0 flex-1 rounded border border-zinc-200 bg-white px-1.5 py-1 text-[11px] dark:border-zinc-700 dark:bg-zinc-900"
                                                prop:value=target.clone().unwrap_or_else(|| SKIP.to_string())
                                                on:change=move |event| {
                                                    let selected = event_target_value(&event);
                                                    let header = header_for_value.clone();
                                                    if selected == SKIP {
                                                        skipped.update(|skipped| {
                                                            skipped.insert(header.clone());
                                                        });
                                                        overrides.update(|overrides| {
                                                            overrides.remove(&header);
                                                        });
                                                    } else {
                                                        skipped.update(|skipped| {
                                                            skipped.remove(&header);
                                                        });
                                                        overrides.update(|overrides| {
                                                            overrides.insert(header.clone(), selected.clone());
                                                        });
                                                    }
                                                }
                                            >
                                                <option value=SKIP>"— skip —"</option>
                                                {options
                                                    .into_iter()
                                                    .map(|column| {
                                                        let is_current = target.as_deref() == Some(column.key);
                                                        view! {
                                                            <option value=column.key.to_string() selected=is_current>
                                                                {column.label}
                                                            </option>
                                                        }
                                                    })
                                                    .collect_view()}
                                            </select>
                                        </div>
                                    }
                                })
                                .collect_view();

                            view! {
                                <div class="space-y-2">
                                    <p class="font-semibold uppercase tracking-wide text-zinc-400">"Column mapping"</p>
                                    <div class="grid gap-1 sm:grid-cols-2">{mapping_rows}</div>
                                    {plan_snapshot
                                        .as_ref()
                                        .filter(|plan| !plan.readonly_violations.is_empty())
                                        .map(|plan| view! {
                                            <p class="rounded border border-rose-500/30 bg-rose-500/10 px-2 py-1 text-rose-600 dark:text-rose-400">
                                                "Read-only columns cannot be imported: "
                                                <strong>{plan.readonly_violations.join(", ")}</strong>
                                                " — map those headers somewhere else or skip them."
                                            </p>
                                        })}
                                    {plan_snapshot
                                        .as_ref()
                                        .filter(|plan| !plan.ignored_headers.is_empty())
                                        .map(|plan| view! {
                                            <p class="text-zinc-500">
                                                "Skipped headers: " {plan.ignored_headers.join(", ")}
                                            </p>
                                        })}
                                    <p class="text-zinc-400">
                                        "Rows ready: " <strong class="text-zinc-600 dark:text-zinc-200">{row_count}</strong>
                                    </p>
                                </div>

                                <div class="space-y-1">
                                    <div class="flex items-center justify-between">
                                        <p class="font-semibold uppercase tracking-wide text-zinc-400">"Preview (coerced)"</p>
                                        <button
                                            type="button"
                                            class="cursor-pointer text-[11px] text-zinc-500 underline"
                                            on:click=move |_| show_all.update(|all| *all = !*all)
                                        >
                                            {move || if show_all.get() { "Show first 5" } else { "Show all rows" }}
                                        </button>
                                    </div>
                                    <div class="max-h-64 overflow-auto rounded border border-zinc-200 dark:border-zinc-800">
                                        <table class="w-full text-left text-[11px]">
                                            <thead class="sticky top-0 bg-zinc-50 dark:bg-zinc-900">
                                                <tr>
                                                    <th class="px-2 py-1 text-zinc-400">"#"</th>
                                                    {headers
                                                        .iter()
                                                        .cloned()
                                                        .map(|header| {
                                                            let target = current.columns.get(&header).cloned();
                                                            view! {
                                                                <th class="px-2 py-1 font-medium text-zinc-500">
                                                                    {header}
                                                                    {target.map(|key| view! {
                                                                        <span class="ml-1 font-mono text-[10px] text-zinc-400">"→ " {key}</span>
                                                                    })}
                                                                </th>
                                                            }
                                                        })
                                                        .collect_view()}
                                                </tr>
                                            </thead>
                                            <tbody class="divide-y divide-zinc-100 dark:divide-zinc-900">
                                                {move || {
                                                    let ParseState::Ready(table) = parsed.get() else {
                                                        return view! { <tr /> }.into_any();
                                                    };
                                                    let mapping = effective.get();
                                                    let (payloads, errors) = rows_to_payloads(&table, &mapping);
                                                    let limit = if show_all.get() {
                                                        payloads.len()
                                                    } else {
                                                        payloads.len().min(5)
                                                    };
                                                    view! {
                                                        <>
                                                            {payloads
                                                                .iter()
                                                                .take(limit)
                                                                .enumerate()
                                                                .map(|(index, payload)| {
                                                                    let cells = table
                                                                        .headers
                                                                        .iter()
                                                                        .cloned()
                                                                        .map(|header| {
                                                                            let key = mapping.columns.get(&header).cloned();
                                                                            let value = key
                                                                                .and_then(|key| payload.get(&key).cloned())
                                                                                .map(|value| match value {
                                                                                    serde_json::Value::String(text) => text,
                                                                                    other => other.to_string(),
                                                                                })
                                                                                .unwrap_or_default();
                                                                            view! {
                                                                                <td class="max-w-[14rem] truncate px-2 py-1 text-zinc-600 dark:text-zinc-300">
                                                                                    {value}
                                                                                </td>
                                                                            }
                                                                        })
                                                                        .collect_view();
                                                                    view! {
                                                                        <tr>
                                                                            <td class="px-2 py-1 font-mono text-zinc-400">{index + 1}</td>
                                                                            {cells}
                                                                        </tr>
                                                                    }
                                                                })
                                                                .collect_view()}
                                                            {errors
                                                                .iter()
                                                                .map(|(line, reason)| {
                                                                    view! {
                                                                        <tr class="bg-rose-500/5">
                                                                            <td class="px-2 py-1 font-mono text-rose-500">{*line}</td>
                                                                            <td class="px-2 py-1 text-rose-500" colspan=2>
                                                                                {reason.clone()}
                                                                            </td>
                                                                        </tr>
                                                                    }
                                                                })
                                                                .collect_view()}
                                                        </>
                                                    }.into_any()
                                                }}
                                            </tbody>
                                        </table>
                                    </div>
                                </div>
                            }
                            .into_any()
                        }
                        ParseState::Failed(error) => view! {
                            <p class="rounded border border-rose-500/30 bg-rose-500/10 px-3 py-2 text-rose-600 dark:text-rose-400">
                                {error}
                            </p>
                        }
                        .into_any(),
                        ParseState::Empty => view! {
                            <p class="text-zinc-400">
                                "Select a CSV file or paste text above. Nothing is written until you press Import."
                            </p>
                        }
                        .into_any(),
                    }}
                </div>

                <footer class="flex items-center justify-between gap-2 border-t border-zinc-200 px-5 py-3 dark:border-zinc-800">
                    <span class="text-[11px] text-zinc-500">
                        {move || match plan.get() {
                            Some(plan) if !plan.readonly_violations.is_empty() => {
                                "fix the read-only mapping first".to_string()
                            }
                            _ => match parsed.get() {
                                ParseState::Ready(table) => format!("{} rows ready to import", table.row_count()),
                                _ => "0 rows ready".to_string(),
                            },
                        }}
                    </span>
                    <div class="flex items-center gap-2">
                        <Button
                            variant=ButtonVariant::Ghost
                            size=ButtonSize::Sm
                            on_click=Callback::new(move |_| close())
                        >
                            "Cancel"
                        </Button>
                        <Button
                            variant=ButtonVariant::Primary
                            size=ButtonSize::Sm
                            disabled=Signal::derive(move || match (parsed.get(), plan.get()) {
                                (ParseState::Ready(table), Some(plan)) => {
                                    table.row_count() == 0 || !plan.readonly_violations.is_empty()
                                }
                                _ => true,
                            })
                            on_click=Callback::new(move |_| run_import())
                        >
                            "Import rows"
                        </Button>
                    </div>
                </footer>
            </div>
        </div>
    }
}

fn is_active_picker_read(token: u64, current_session: Option<u64>, is_open: Option<bool>) -> bool {
    current_session == Some(token) && is_open == Some(true)
}

fn describe(error: &CsvError) -> String {
    match error {
        CsvError::Empty => "The file is empty.".to_string(),
        CsvError::TooLarge { bytes } => format!(
            "The file is {:.1} MB; the limit is {:.1} MB.",
            *bytes as f64 / 1_048_576.0,
            MAX_IMPORT_BYTES as f64 / 1_048_576.0
        ),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::is_active_picker_read;

    #[test]
    fn picker_read_must_match_open_session() {
        assert!(is_active_picker_read(3, Some(3), Some(true)));
        assert!(!is_active_picker_read(3, Some(4), Some(true)));
        assert!(!is_active_picker_read(3, Some(3), Some(false)));
        assert!(!is_active_picker_read(3, None, Some(true)));
        assert!(!is_active_picker_read(3, Some(3), None));
    }
}
