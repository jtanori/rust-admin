//! Slide-over recycle bin drawer for inspecting, restoring, and permanently
//! purging soft-deleted records.

use admin_core::{AdminResource, RecordId};
use leptos::prelude::*;
use std::collections::HashSet;

use crate::badge::{Badge, BadgeVariant};
use crate::button::{Button, ButtonSize, ButtonVariant};
use crate::sheet::Sheet;

const PREFERRED_LABEL_KEYS: [&str; 6] = [
    "name",
    "title",
    "label",
    "email",
    "customer_name",
    "description",
];

/// Chooses a concise human-readable label for a soft-deleted record, checking
/// common display columns first, then the first non-empty visible non-`id`
/// column, and finally falling back to `#<id>`.
pub fn recycle_bin_record_label<T: AdminResource>(record: &T) -> String {
    for key in PREFERRED_LABEL_KEYS {
        let value = record.field_value(key);
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    for column in T::columns() {
        if column.key == "id" {
            continue;
        }
        let value = record.field_value(column.key);
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    format!("#{}", record.record_id())
}

/// Returns the label for the drawer's bulk-purge button. When the server holds
/// more soft-deleted rows than are currently loaded, the label states the exact
/// loaded count so operators never assume unseen rows will be purged.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn empty_bin_button_label(loaded: usize, total: u64) -> String {
    if total > loaded as u64 {
        format!("Purge {loaded} shown")
    } else {
        "Empty Bin".to_string()
    }
}

/// Admin slide-over drawer listing soft-deleted records for resource `T`.
///
/// Built on [`Sheet`] so it shares backdrop dismissal, dark/light styling, and
/// LIFO `Escape` handling (deferring to higher-priority modals such as a
/// destructive purge [`crate::ConfirmDialog`]). Callers should mount their
/// purge confirmation dialog *after* this component in the DOM so it stacks
/// above the drawer.
#[component]
pub fn RecycleBinDrawer<T>(
    #[prop(into)] is_open: Signal<bool>,
    on_close: Callback<()>,
    #[prop(into)] rows: Signal<Vec<T>>,
    #[prop(into)] total: Signal<u64>,
    #[prop(into)] loading: Signal<bool>,
    #[prop(into)] error: Signal<Option<String>>,
    #[prop(into)] busy_ids: Signal<HashSet<RecordId>>,
    #[prop(into)] can_manage: Signal<bool>,
    #[prop(optional, into)] actions_blocked: Option<Signal<Option<&'static str>>>,
    on_refresh: Callback<()>,
    on_restore: Callback<RecordId>,
    on_purge: Callback<RecordId>,
    on_purge_all: Callback<()>,
) -> impl IntoView
where
    T: AdminResource + Clone + Send + Sync + 'static,
{
    let i18n = crate::i18n::use_i18n();
    view! {
        <Sheet
            is_open=is_open
            on_close=on_close
            title=move || i18n.tf("trash.title", &[("resource", T::RESOURCE_LABEL)])
            description="Restore soft-deleted records or purge them permanently."
        >
            <div class="space-y-4">
                <div class="flex flex-wrap items-center justify-between gap-2 border-b border-zinc-200 pb-3 dark:border-zinc-800">
                    <div class="flex items-center gap-2">
                        <Badge variant=BadgeVariant::Neutral>
                            {move || {
                                let count = total.get();
                                let formatted = i18n.format_count(count);
                                let key = if count == 1 {
                                    "trash.count_one"
                                } else {
                                    "trash.count_many"
                                };
                                i18n.tf(key, &[("count", &formatted)])
                            }}
                        </Badge>
                        {move || {
                            let loaded = rows.with(Vec::len);
                            let count = total.get();
                            (count > loaded as u64).then(|| {
                                let loaded_str = i18n.format_count(loaded as u64);
                                let total_str = i18n.format_count(count);
                                view! {
                                    <span class="font-mono text-[11px] text-amber-600 dark:text-amber-400">
                                        {i18n.tf("trash.showing_of", &[("loaded", &loaded_str), ("total", &total_str)])}
                                    </span>
                                }
                            })
                        }}
                    </div>

                    <div class="flex items-center gap-2">
                        <span
                            class="inline-flex"
                            title=move || i18n.t("trash.refresh_title")
                        >
                            <Button
                                variant=ButtonVariant::Outline
                                size=ButtonSize::Sm
                                disabled=Signal::derive(move || loading.get() || !can_manage.get())
                                on_click=Callback::new(move |_| on_refresh.run(()))
                            >
                                {move || format!("↻ {}", i18n.t("action.refresh"))}
                            </Button>
                        </span>
                        <Button
                            variant=ButtonVariant::Destructive
                            size=ButtonSize::Sm
                            disabled=Signal::derive(move || {
                                !can_manage.get()
                                    || loading.get()
                                    || rows.with(Vec::is_empty)
                                    || busy_ids.with(|ids| !ids.is_empty())
                                    || actions_blocked.and_then(|signal| signal.get()).is_some()
                            })
                            on_click=Callback::new(move |_| on_purge_all.run(()))
                        >
                            {move || {
                                let loaded = rows.with(Vec::len);
                                if total.get() > loaded as u64 {
                                    let count = i18n.format_count(loaded as u64);
                                    i18n.tf("action.purge_shown", &[("count", &count)])
                                } else {
                                    i18n.t("action.empty_bin")
                                }
                            }}
                        </Button>
                    </div>
                </div>

                {move || {
                    if !can_manage.get() {
                        return Some(
                            view! {
                                <div class="rounded-lg border border-amber-500/30 bg-amber-500/10 p-3 text-xs text-amber-700 dark:text-amber-300">
                                    "Administrator permissions are required to view or manage soft-deleted records."
                                </div>
                            }
                            .into_any(),
                        );
                    }
                    if let Some(message) = error.get() {
                        return Some(
                            view! {
                                <div
                                    role="alert"
                                    class="flex items-center justify-between gap-2 rounded-lg border border-rose-500/30 bg-rose-500/10 p-3 text-xs text-rose-700 dark:text-rose-300"
                                >
                                    <span class="min-w-0 flex-1 break-words">{message}</span>
                                    <Button
                                        variant=ButtonVariant::Outline
                                        size=ButtonSize::Sm
                                        on_click=Callback::new(move |_| on_refresh.run(()))
                                    >
                                        {move || i18n.t("action.retry")}
                                    </Button>
                                </div>
                            }
                            .into_any(),
                        );
                    }
                    actions_blocked.and_then(|signal| signal.get()).map(|reason| {
                        view! {
                            <div class="rounded-lg border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-300">
                                {reason}
                            </div>
                        }
                        .into_any()
                    })
                }}

                <div class="max-h-[70vh] space-y-2.5 overflow-y-auto pr-1">
                    {move || {
                        if loading.get() && rows.with(Vec::is_empty) {
                            return view! {
                                <div class="rounded-lg border border-dashed border-zinc-200 py-12 text-center text-xs text-zinc-500 dark:border-zinc-800 dark:text-zinc-400">
                                    {move || i18n.t("trash.loading")}
                                </div>
                            }
                            .into_any();
                        }

                        if rows.with(Vec::is_empty) {
                            return view! {
                                <div class="rounded-lg border border-dashed border-zinc-200 py-12 text-center text-xs text-zinc-500 dark:border-zinc-800 dark:text-zinc-400">
                                    "Recycle bin is empty. Soft-deleted records appear here and can be restored or purged permanently."
                                </div>
                            }
                            .into_any();
                        }

                        view! {
                            <For
                                each=move || rows.get()
                                key=|item| item.record_id()
                                children=move |item| {
                                    let id = item.record_id();
                                    let id_for_busy = id.clone();
                                    let id_for_restore = id.clone();
                                    let id_for_purge = id.clone();
                                    let id_label = id.to_string();
                                    let title = recycle_bin_record_label(&item);
                                    let deleted_at = item.field_value("deleted_at");
                                    let is_busy = Signal::derive(move || {
                                        busy_ids.with(|ids| ids.contains(&id_for_busy))
                                    });
                                    let is_disabled = Signal::derive(move || {
                                        !can_manage.get()
                                            || is_busy.get()
                                            || actions_blocked
                                                .and_then(|signal| signal.get())
                                                .is_some()
                                    });

                                    view! {
                                        <div class="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-zinc-200 bg-zinc-50/60 p-3 text-xs dark:border-zinc-800 dark:bg-zinc-900/50">
                                            <div class="min-w-0 flex-1 space-y-1">
                                                <div class="flex items-center gap-2">
                                                    <span class="truncate font-medium text-zinc-800 line-through decoration-zinc-400 dark:text-zinc-200 dark:decoration-zinc-600">
                                                        {title}
                                                    </span>
                                                    <span class="shrink-0 font-mono text-[10px] text-zinc-400">
                                                        {format!("#{id_label}")}
                                                    </span>
                                                </div>
                                                <p class="font-mono text-[10px] text-zinc-500 dark:text-zinc-400">
                                                    {move || {
                                                        if deleted_at.trim().is_empty() {
                                                            i18n.t("trash.soft_deleted")
                                                        } else {
                                                            i18n.tf("trash.deleted_at", &[("timestamp", &deleted_at)])
                                                        }
                                                    }}
                                                </p>
                                            </div>
                                            <div class="flex shrink-0 items-center gap-1.5">
                                                <Button
                                                    variant=ButtonVariant::Outline
                                                    size=ButtonSize::Sm
                                                    disabled=is_disabled
                                                    on_click=Callback::new(move |_| {
                                                        on_restore.run(id_for_restore.clone())
                                                    })
                                                >
                                                    {move || {
                                                        if is_busy.get() {
                                                            i18n.t("action.working")
                                                        } else {
                                                            format!("↺ {}", i18n.t("action.restore"))
                                                        }
                                                    }}
                                                </Button>
                                                <Button
                                                    variant=ButtonVariant::Destructive
                                                    size=ButtonSize::Sm
                                                    disabled=is_disabled
                                                    on_click=Callback::new(move |_| {
                                                        on_purge.run(id_for_purge.clone())
                                                    })
                                                >
                                                    {move || i18n.t("action.purge")}
                                                </Button>
                                            </div>
                                        </div>
                                    }
                                }
                            />
                        }
                        .into_any()
                    }}
                </div>
            </div>
        </Sheet>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::ColumnDef;

    #[derive(Clone)]
    struct Item {
        id: u64,
        name: String,
        code: String,
    }

    impl AdminResource for Item {
        const RESOURCE_NAME: &'static str = "items";
        const RESOURCE_LABEL: &'static str = "Items";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn columns() -> Vec<ColumnDef> {
            vec![
                ColumnDef {
                    key: "id",
                    label: "ID",
                    sortable: true,
                    searchable: false,
                    is_badge: false,
                    readonly: true,
                },
                ColumnDef {
                    key: "code",
                    label: "Code",
                    sortable: false,
                    searchable: true,
                    is_badge: false,
                    readonly: false,
                },
            ]
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "id" => self.id.to_string(),
                "name" => self.name.clone(),
                "code" => self.code.clone(),
                _ => String::new(),
            }
        }
    }

    #[test]
    fn label_prefers_common_keys_then_first_column_then_id() {
        let named = Item {
            id: 7,
            name: "  Widget Alpha ".into(),
            code: "W-7".into(),
        };
        assert_eq!(recycle_bin_record_label(&named), "Widget Alpha");

        let coded = Item {
            id: 8,
            name: "   ".into(),
            code: "W-8".into(),
        };
        assert_eq!(recycle_bin_record_label(&coded), "W-8");

        let bare = Item {
            id: 9,
            name: String::new(),
            code: String::new(),
        };
        assert_eq!(recycle_bin_record_label(&bare), "#9");
    }

    #[test]
    fn empty_bin_label_reflects_truncation() {
        assert_eq!(empty_bin_button_label(5, 5), "Empty Bin");
        assert_eq!(empty_bin_button_label(0, 0), "Empty Bin");
        assert_eq!(empty_bin_button_label(1_000, 1_450), "Purge 1000 shown");
    }
}
