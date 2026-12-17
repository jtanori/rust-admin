//! Point-and-click filter builder.
//!
//! Engineers can type `status:Active amount:>5000`, and business users can click
//! the same filter together. Both write to one `RwSignal<String>`: the chips are
//! parsed back out of the query text, and removing a chip rewrites the text. No
//! shadow state, no drift.
//!
//! The DSL is built by `admin_core::query_dsl`, which owns quoting and
//! round-tripping; this module only collects the three choices.

use admin_core::query_dsl::{
    push_expression, remove_predicate_at, ComparisonOp, FilterExpression, ParsedSmartQuery,
};
use admin_core::ColumnDef;
use leptos::prelude::*;

use crate::button::{Button, ButtonSize, ButtonVariant};

fn op_symbol(op: &ComparisonOp) -> &'static str {
    match op {
        ComparisonOp::Equals => "=",
        ComparisonOp::NotEquals => "≠",
        ComparisonOp::GreaterThan => ">",
        ComparisonOp::LessThan => "<",
        ComparisonOp::Contains => "contains",
    }
}

#[component]
pub fn VisualFilterBuilder(
    columns: Vec<ColumnDef>,
    /// The typed query, shared with the search bar.
    query: RwSignal<String>,
) -> impl IntoView {
    let (open, set_open) = signal(false);
    let first_column = columns
        .first()
        .map(|column| column.key.to_string())
        .unwrap_or_else(|| "id".to_string());
    let field = RwSignal::new(first_column);
    let op = RwSignal::new(ComparisonOp::Equals);
    let value = RwSignal::new(String::new());
    let fields: Vec<ColumnDef> = columns;

    let add = move || {
        let value_text = value.get_untracked();
        if value_text.trim().is_empty() {
            return;
        }
        let expression =
            FilterExpression::new(field.get_untracked(), op.get_untracked(), value_text.trim());
        query.update(|current| *current = push_expression(current, &expression));
        value.set(String::new());
        set_open.set(false);
    };

    let i18n = crate::i18n::use_i18n();
    view! {
        <div class="flex flex-wrap items-center gap-1.5">
            <div
                class="relative"
                on:keydown=move |event| {
                    if event.key() == "Escape" && open.get_untracked() {
                        event.prevent_default();
                        set_open.set(false);
                    }
                }
            >
                <button
                    type="button"
                    aria-expanded=move || if open.get() { "true" } else { "false" }
                    aria-haspopup="true"
                    class="cursor-pointer rounded-md border border-zinc-200 px-2 py-1 text-xs font-medium text-zinc-600 hover:text-zinc-900 dark:border-zinc-800 dark:text-zinc-400 dark:hover:text-zinc-100"
                    on:click=move |_| set_open.update(|open| *open = !*open)
                >
                    {move || i18n.t("filter.add")}
                </button>

                <div
                    class=move || {
                        if open.get() {
                            "absolute left-0 z-40 mt-1 w-72 space-y-2 rounded-lg border border-zinc-200 bg-white p-2 text-xs shadow-lg dark:border-zinc-800 dark:bg-zinc-900"
                        } else {
                            "hidden"
                        }
                    }
                >
                    <select
                        aria-label=move || i18n.t("filter.field_aria")
                        class="w-full rounded border border-zinc-200 bg-white px-1.5 py-1 dark:border-zinc-700 dark:bg-zinc-900"
                        prop:value=move || field.get()
                        on:change=move |event| field.set(event_target_value(&event))
                    >
                        {fields
                            .iter()
                            .map(|column| {
                                let key = column.key.to_string();
                                view! { <option value=key.clone()>{column.label}</option> }
                            })
                            .collect_view()}
                    </select>

                    <div class="flex gap-1">
                        {[
                            ComparisonOp::Equals,
                            ComparisonOp::NotEquals,
                            ComparisonOp::GreaterThan,
                            ComparisonOp::LessThan,
                            ComparisonOp::Contains,
                        ]
                        .into_iter()
                        .map(|candidate| {
                            let symbol = op_symbol(&candidate);
                            let for_state = candidate.clone();
                            let for_click = candidate;
                            view! {
                                <button
                                    type="button"
                                    class=move || {
                                        let base = "flex-1 cursor-pointer rounded border px-1 py-0.5 font-mono";
                                        if op.get() == for_state {
                                            format!("{base} border-indigo-500 bg-indigo-500/10 text-indigo-600 dark:text-indigo-300")
                                        } else {
                                            format!("{base} border-zinc-200 text-zinc-500 dark:border-zinc-700")
                                        }
                                    }
                                    on:click=move |_| op.set(for_click.clone())
                                >
                                    {symbol}
                                </button>
                            }
                        })
                        .collect_view()}
                    </div>

                    <input
                        type="text"
                        aria-label=move || i18n.t("filter.value_aria")
                        class="w-full rounded border border-zinc-200 px-2 py-1 dark:border-zinc-700 dark:bg-zinc-900"
                        placeholder=move || i18n.t("filter.value_placeholder")
                        prop:value=move || value.get()
                        on:input=move |event| value.set(event_target_value(&event))
                        on:keydown=move |event| {
                            if event.key() == "Enter" {
                                add();
                            }
                        }
                    />

                    <div class="flex justify-end gap-1">
                        <Button
                            variant=ButtonVariant::Ghost
                            size=ButtonSize::Sm
                            on_click=Callback::new(move |_| set_open.set(false))
                        >
                            {move || i18n.t("action.cancel")}
                        </Button>
                        <Button
                            variant=ButtonVariant::Primary
                            size=ButtonSize::Sm
                            disabled=Signal::derive(move || value.get().trim().is_empty())
                            on_click=Callback::new(move |_| add())
                        >
                            {move || i18n.t("action.add")}
                        </Button>
                    </div>
                </div>
            </div>

            {move || {
                let parsed = ParsedSmartQuery::parse(&query.get());
                parsed
                    .predicates
                    .iter()
                    .enumerate()
                    .map(|(index, predicate)| {
                        let label = format!(
                            "{} {} {}",
                            predicate.field,
                            op_symbol(&predicate.op),
                            predicate.value
                        );
                        let remove_label = format!("Remove filter {label}");
                        view! {
                            <span class="inline-flex items-center gap-1 rounded-full border border-indigo-500/20 bg-indigo-500/10 px-2 py-0.5 text-[11px] text-indigo-700 dark:text-indigo-300">
                                <span class="font-mono">{label}</span>
                                <button
                                    type="button"
                                    class="cursor-pointer text-indigo-500 hover:text-rose-500"
                                    title=move || i18n.t("filter.remove")
                                    aria-label=remove_label
                                    on:click=move |_| {
                                        query.update(|current| *current = remove_predicate_at(current, index));
                                    }
                                >
                                    "×"
                                </button>
                            </span>
                        }
                    })
                    .collect_view()
            }}
        </div>
    }
}
