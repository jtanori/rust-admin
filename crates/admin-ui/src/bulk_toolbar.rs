//! Linear-inspired floating bulk action toolbar.

use admin_core::{ExportFormat, SelectFieldMeta};
use leptos::prelude::*;

use crate::button::{Button, ButtonSize, ButtonVariant};

#[component]
pub fn BulkActionToolbar(
    #[prop(into)] selected_count: Signal<usize>,
    #[prop(into)] total_filtered_count: Signal<usize>,
    #[prop(into)] select_fields: Vec<SelectFieldMeta>,
    #[prop(into)] can_edit: Signal<bool>,
    #[prop(into)] can_delete: Signal<bool>,
    #[prop(optional, into)] delete_blocked: Option<Signal<Option<&'static str>>>,
    #[prop(optional, into)] delete_label: Option<TextProp>,
    on_select_all_filtered: Callback<usize>,
    on_clear_selection: Callback<()>,
    on_bulk_update_field: Callback<(String, String)>,
    on_export: Callback<ExportFormat>,
    on_bulk_delete: Callback<()>,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    let first_field = select_fields.first();
    let (selected_field, set_selected_field) = signal(
        first_field
            .map(|field| field.key.to_string())
            .unwrap_or_default(),
    );
    let (selected_value, set_selected_value) = signal(
        first_field
            .and_then(|field| field.options.first().map(|option| option.to_string()))
            .unwrap_or_default(),
    );

    let fields = select_fields.clone();
    let fields_for_lookup = select_fields;
    let delete_label = StoredValue::new(delete_label);

    view! {
        {move || {
            let fields = fields.clone();
            let fields_for_lookup = fields_for_lookup.clone();
            if selected_count.get() == 0 {
                return view! { <span class="hidden" /> }.into_any();
            }

            let cap = total_filtered_count.get().min(5_000);

            view! {
                <div class="animate-in slide-in-from-bottom-4 fixed bottom-6 left-1/2 z-50 flex -translate-x-1/2 flex-wrap items-center gap-3 rounded-xl border border-zinc-700/80 bg-zinc-900/95 px-4 py-2.5 text-zinc-100 shadow-2xl backdrop-blur-md">
                    <div class="flex items-center gap-2 border-r border-zinc-700/80 pr-3">
                        <span class="inline-flex items-center justify-center rounded-md border border-indigo-500/30 bg-indigo-500/20 px-2 py-0.5 font-mono text-xs font-semibold text-indigo-300">
                            {move || {
                                let count = i18n.format_count(selected_count.get() as u64);
                                i18n.tf("resource.bulk_selected", &[("count", &count)])
                            }}
                        </span>

                        <button
                            type="button"
                            class="cursor-pointer px-1.5 py-0.5 text-xs text-zinc-300 underline underline-offset-2 hover:text-white"
                            on:click=move |_| on_select_all_filtered.run(cap)
                        >
                            {move || {
                                let count = i18n.format_count(cap as u64);
                                i18n.tf("action.select_rows", &[("count", &count)])
                            }}
                        </button>

                        <button
                            type="button"
                            class="cursor-pointer px-1 py-0.5 text-xs text-zinc-400 hover:text-zinc-200"
                            title=move || i18n.t("action.clear_selection")
                            on:click=move |_| on_clear_selection.run(())
                        >
                            {move || i18n.t("action.clear")}
                        </button>
                    </div>

                    {if fields.is_empty() {
                        view! { <span class="hidden" /> }.into_any()
                    } else {
                        let fields_for_change = fields.clone();
                        view! {
                            <div class="flex items-center gap-1.5 border-r border-zinc-700/80 pr-3">
                                <span class="text-xs font-medium text-zinc-400">
                                    {move || i18n.t("resource.bulk_set")}
                                </span>
                                <select
                                    class="h-7 rounded-md border border-zinc-700 bg-zinc-800 px-2 text-xs text-zinc-100 focus:outline-none focus:ring-1 focus:ring-indigo-500"
                                    on:change=move |event| {
                                        let key = event_target_value(&event);
                                        if let Some(meta) = fields_for_change.iter().find(|field| field.key == key) {
                                            if let Some(first) = meta.options.first() {
                                                set_selected_value.set((*first).to_string());
                                            }
                                        }
                                        set_selected_field.set(key);
                                    }
                                >
                                    {fields
                                        .iter()
                                        .map(|field| view! { <option value=field.key>{field.label}</option> })
                                        .collect_view()}
                                </select>

                                <span class="text-xs text-zinc-500">"→"</span>

                                <select
                                    class="h-7 rounded-md border border-zinc-700 bg-zinc-800 px-2 text-xs text-zinc-100 focus:outline-none focus:ring-1 focus:ring-indigo-500"
                                    on:change=move |event| set_selected_value.set(event_target_value(&event))
                                >
                                    {move || {
                                        let active = selected_field.get();
                                        fields_for_lookup
                                            .iter()
                                            .find(|field| field.key == active)
                                            .map(|field| field.options.clone())
                                            .unwrap_or_default()
                                            .into_iter()
                                            .map(|option| {
                                                view! { <option value=option>{option}</option> }
                                            })
                                            .collect_view()
                                    }}
                                </select>

                                <button
                                    type="button"
                                    class="h-7 cursor-pointer rounded-md bg-indigo-600 px-2.5 text-xs font-medium text-white transition-colors hover:bg-indigo-500 disabled:cursor-not-allowed disabled:opacity-40"
                                    disabled=move || !can_edit.get()
                                    on:click=move |_| {
                                        on_bulk_update_field.run((selected_field.get(), selected_value.get()));
                                    }
                                >
                                    {move || i18n.t("resource.bulk_apply_fast")}
                                </button>
                            </div>
                        }.into_any()
                    }}

                    <div class="flex items-center gap-1.5 border-r border-zinc-700/80 pr-3">
                        <button
                            type="button"
                            class="flex h-7 cursor-pointer items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-800 px-2.5 text-xs font-medium text-zinc-100 transition-colors hover:bg-zinc-700"
                            on:click=move |_| on_export.run(ExportFormat::CsvExcel)
                        >
                            <span>{move || format!("⬇ {}", i18n.t("action.export_csv"))}</span>
                        </button>
                        <button
                            type="button"
                            class="flex h-7 cursor-pointer items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-800 px-2.5 text-xs font-medium text-zinc-100 transition-colors hover:bg-zinc-700"
                            on:click=move |_| on_export.run(ExportFormat::Json)
                        >
                            <span>{move || format!("{{ }} {}", i18n.t("action.export_json"))}</span>
                        </button>
                    </div>

                    <Button
                        variant=ButtonVariant::Destructive
                        size=ButtonSize::Sm
                        class="!h-7 !bg-rose-600/90 !px-2.5 !text-xs hover:!bg-rose-500"
                        disabled=move || {
                            !can_delete.get()
                                || delete_blocked.and_then(|signal| signal.get()).is_some()
                        }
                        on_click=Callback::new(move |_| on_bulk_delete.run(()))
                    >
                        {move || {
                            if !can_delete.get() {
                                format!("🔒 {}", i18n.t("action.delete_admin_only"))
                            } else if let Some(reason) =
                                delete_blocked.and_then(|signal| signal.get())
                            {
                                reason.to_string()
                            } else {
                                delete_label.with_value(|label| {
                                    label
                                        .as_ref()
                                        .map(|prop| prop.get().to_string())
                                        .unwrap_or_else(|| {
                                            format!("🗑 {}", i18n.t("action.delete_selected"))
                                        })
                                })
                            }
                        }}
                    </Button>
                </div>
            }.into_any()
        }}
    }
}
