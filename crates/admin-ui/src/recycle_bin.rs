//! Slide-over recycle bin drawer for inspecting, restoring, and permanently
//! purging soft-deleted records.

use admin_core::{AdminResource, RecordId};
use leptos::prelude::*;
use std::collections::HashSet;

use crate::badge::{Badge, BadgeVariant};
use crate::button::{Button, ButtonSize, ButtonVariant};
use crate::input::Input;
use crate::sheet::Sheet;

/// Default number of soft-deleted records requested for one drawer page.
pub const RECYCLE_BIN_PAGE_SIZE: u64 = 100;

/// Query state for the recycle-bin drawer. Search changes always return to the
/// first page so a result set cannot be inspected with a stale page number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecycleBinQuery {
    pub page: u64,
    pub per_page: u64,
    pub search: String,
}

impl Default for RecycleBinQuery {
    fn default() -> Self {
        Self {
            page: 1,
            per_page: RECYCLE_BIN_PAGE_SIZE,
            search: String::new(),
        }
    }
}

impl RecycleBinQuery {
    pub fn with_page(mut self, page: u64) -> Self {
        self.page = page.max(1);
        self
    }

    pub fn with_search(mut self, search: impl Into<String>) -> Self {
        self.search = search.into();
        self.page = 1;
        self
    }

    /// Number of pages needed for `total`. An empty result has zero pages;
    /// callers displaying a page indicator can clamp that to one.
    pub fn page_count(&self, total: u64) -> u64 {
        let per_page = self.per_page.max(1);
        total / per_page + u64::from(!total.is_multiple_of(per_page))
    }

    /// Clamp a page after rows are restored, purged, or filtered.
    pub fn clamped(&self, total: u64) -> Self {
        self.clone()
            .with_page(self.page.min(self.page_count(total).max(1)))
    }

    /// One-based visible range for the currently loaded page.
    pub fn visible_range(&self, total: u64, loaded: usize) -> (u64, u64) {
        if loaded == 0 || total == 0 {
            return (0, 0);
        }
        let per_page = self.per_page.max(1);
        let start = self
            .page
            .saturating_sub(1)
            .saturating_mul(per_page)
            .saturating_add(1);
        if start > total {
            return (0, 0);
        }
        let end = start.saturating_add(loaded as u64 - 1).min(total);
        (start, end)
    }
}

/// Describes exactly which records a bulk-purge confirmation covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecycleBinPurgeScope {
    CurrentPage,
    CurrentSearch,
    AllRecycleBin,
}

pub fn recycle_bin_purge_scope(
    query: &RecycleBinQuery,
    loaded: usize,
    total: u64,
) -> RecycleBinPurgeScope {
    if query.page > 1 || total > loaded as u64 {
        RecycleBinPurgeScope::CurrentPage
    } else if query.search.trim().is_empty() {
        RecycleBinPurgeScope::AllRecycleBin
    } else {
        RecycleBinPurgeScope::CurrentSearch
    }
}

/// Only unavailable IDs present on the published page constrain bulk purge.
/// Failed IDs retained for another query must not disable unrelated rows.
fn has_unavailable_rows<T: AdminResource>(rows: &[T], unavailable_ids: &HashSet<RecordId>) -> bool {
    rows.iter()
        .any(|row| unavailable_ids.contains(&row.record_id()))
}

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
    #[prop(into)] query: Signal<RecycleBinQuery>,
    on_query_change: Callback<RecycleBinQuery>,
    #[prop(into)] loading: Signal<bool>,
    #[prop(into)] error: Signal<Option<String>>,
    #[prop(into)] busy_ids: Signal<HashSet<RecordId>>,
    #[prop(into)] unavailable_ids: Signal<HashSet<RecordId>>,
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
    let on_search = Callback::new(move |value: String| {
        let next = query.with_untracked(|current| current.clone().with_search(value));
        on_query_change.run(next);
    });
    let on_previous_page = Callback::new(move |()| {
        let current = query.get_untracked();
        let next = current.clone().with_page(current.page.saturating_sub(1));
        if next != current {
            on_query_change.run(next);
        }
    });
    let on_next_page = Callback::new(move |()| {
        let current = query.get_untracked();
        if current.page >= current.page_count(total.get_untracked()) {
            return;
        }
        let next_page = current.page.saturating_add(1);
        on_query_change.run(current.with_page(next_page));
    });
    view! {
        <Sheet
            is_open=is_open
            on_close=on_close
            title=move || i18n.tf("trash.title", &[("resource", T::RESOURCE_LABEL)])
            description=move || i18n.t("trash.description")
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
                            let current_query = query.get();
                            let loaded = rows.with(Vec::len);
                            let count = total.get();
                            let (start, end) = current_query.visible_range(count, loaded);
                            let start_str = i18n.format_count(start);
                            let end_str = i18n.format_count(end);
                            let total_str = i18n.format_count(count);
                            view! {
                                <span class="font-mono text-[11px] text-zinc-500 dark:text-zinc-400">
                                    {i18n.tf("trash.range", &[("start", &start_str), ("end", &end_str), ("total", &total_str)])}
                                </span>
                            }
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
                                    || rows.with(|rows| {
                                        unavailable_ids
                                            .with(|ids| has_unavailable_rows(rows, ids))
                                    })
                                    || actions_blocked.and_then(|signal| signal.get()).is_some()
                            })
                            on_click=Callback::new(move |_| on_purge_all.run(()))
                        >
                            {move || {
                                let loaded = rows.with(Vec::len);
                                let current_query = query.get();
                                let count = i18n.format_count(loaded as u64);
                                match recycle_bin_purge_scope(&current_query, loaded, total.get()) {
                                    RecycleBinPurgeScope::CurrentPage => {
                                        i18n.tf("action.purge_page", &[("count", &count)])
                                    }
                                    RecycleBinPurgeScope::CurrentSearch => {
                                        i18n.tf("action.purge_search_results", &[("count", &count)])
                                    }
                                    RecycleBinPurgeScope::AllRecycleBin => {
                                        i18n.t("action.empty_bin")
                                    }
                                }
                            }}
                        </Button>
                    </div>
                </div>

                <Input
                    id="recycle-bin-search".to_string()
                    placeholder=i18n.t_untracked("trash.search_placeholder")
                    aria_label=Signal::derive(move || i18n.t("trash.search_placeholder"))
                    value=Signal::derive(move || query.get().search)
                    on_input=on_search
                    disabled=Signal::derive(move || !can_manage.get())
                    class="h-8 text-xs"
                />

                {move || {
                    if !can_manage.get() {
                        return Some(
                            view! {
                                <div class="rounded-lg border border-amber-500/30 bg-amber-500/10 p-3 text-xs text-amber-700 dark:text-amber-300">
                                    {i18n.t("trash.admin_required")}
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

                        if rows.with(Vec::is_empty) && error.get().is_none() {
                            let key = if query.get().search.trim().is_empty() {
                                "trash.empty"
                            } else {
                                "trash.empty_search"
                            };
                            return view! {
                                <div class="rounded-lg border border-dashed border-zinc-200 py-12 text-center text-xs text-zinc-500 dark:border-zinc-800 dark:text-zinc-400">
                                    {i18n.t(key)}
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
                                    let id_for_unavailable = id.clone();
                                    let id_for_restore = id.clone();
                                    let id_for_purge = id.clone();
                                    let id_label = id.to_string();
                                    let title = recycle_bin_record_label(&item);
                                    let deleted_at = item.field_value("deleted_at");
                                    let is_busy = Signal::derive(move || {
                                        busy_ids.with(|ids| ids.contains(&id_for_busy))
                                    });
                                    let is_unavailable = Signal::derive(move || {
                                        unavailable_ids
                                            .with(|ids| ids.contains(&id_for_unavailable))
                                    });
                                    let is_disabled = Signal::derive(move || {
                                        !can_manage.get()
                                            || is_busy.get()
                                            || is_unavailable.get()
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

                <div class="flex flex-wrap items-center justify-between gap-2 border-t border-zinc-200 pt-3 dark:border-zinc-800">
                    <span class="text-xs text-zinc-500 dark:text-zinc-400">
                        {move || {
                            let current_query = query.get();
                            let pages = current_query.page_count(total.get()).max(1);
                            let page = i18n.format_count(current_query.page);
                            let pages = i18n.format_count(pages);
                            i18n.tf("trash.page", &[("page", &page), ("pages", &pages)])
                        }}
                    </span>
                    <div class="flex items-center gap-2">
                        <Button
                            variant=ButtonVariant::Outline
                            size=ButtonSize::Sm
                            disabled=Signal::derive(move || {
                                loading.get() || query.get().page <= 1 || !can_manage.get()
                            })
                            on_click=on_previous_page
                        >
                            {move || format!("← {}", i18n.t("trash.previous_page"))}
                        </Button>
                        <Button
                            variant=ButtonVariant::Outline
                            size=ButtonSize::Sm
                            disabled=Signal::derive(move || {
                                let current_query = query.get();
                                loading.get()
                                    || current_query.page >= current_query.page_count(total.get())
                                    || !can_manage.get()
                            })
                            on_click=on_next_page
                        >
                            {move || format!("{} →", i18n.t("trash.next_page"))}
                        </Button>
                    </div>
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
    fn recycle_bin_query_search_resets_and_clamps_pages() {
        let query = RecycleBinQuery::default().with_page(4);
        assert_eq!(query.page, 4);
        assert_eq!(query.per_page, 100);

        let searched = query.clone().with_search("  alpha  ");
        assert_eq!(searched.page, 1);
        assert_eq!(searched.search, "  alpha  ");
        assert_eq!(searched.clamped(0).page, 1);
        assert_eq!(searched.clamped(100).page, 1);
        assert_eq!(searched.clamped(101).page, 1);
        assert_eq!(query.clamped(101).page, 2);
        assert_eq!(query.clamped(201).page, 3);
        assert_eq!(query.clamped(100_000).page, 4);
        assert_eq!(query.with_page(0).page, 1);
    }

    #[test]
    fn recycle_bin_query_reports_visible_ranges_and_purge_scope() {
        let first = RecycleBinQuery::default();
        assert_eq!(first.visible_range(250, 100), (1, 100));
        assert_eq!(first.visible_range(250, 0), (0, 0));
        assert_eq!(first.visible_range(0, 0), (0, 0));

        let last = first.clone().with_page(3);
        assert_eq!(last.visible_range(250, 50), (201, 250));
        assert_eq!(last.visible_range(250, 100), (201, 250));
        assert_eq!(last.visible_range(200, 0), (0, 0));
        assert_eq!(
            recycle_bin_purge_scope(&last, 50, 250),
            RecycleBinPurgeScope::CurrentPage
        );
        assert_eq!(
            recycle_bin_purge_scope(&first, 200, 200),
            RecycleBinPurgeScope::AllRecycleBin
        );
        assert_eq!(
            recycle_bin_purge_scope(&first.clone().with_page(2), 100, 100),
            RecycleBinPurgeScope::CurrentPage
        );

        let searched = first.clone().with_search("alpha");
        assert_eq!(
            recycle_bin_purge_scope(&searched, 20, 20),
            RecycleBinPurgeScope::CurrentSearch
        );
        assert_eq!(
            recycle_bin_purge_scope(&first.clone().with_search("   "), 20, 20),
            RecycleBinPurgeScope::AllRecycleBin
        );
        assert_eq!(
            recycle_bin_purge_scope(&searched, 20, 25),
            RecycleBinPurgeScope::CurrentPage
        );
    }

    #[test]
    fn unavailable_ids_only_constrain_matching_published_rows() {
        let rows = vec![
            Item {
                id: 1,
                name: "one".into(),
                code: "1".into(),
            },
            Item {
                id: 2,
                name: "two".into(),
                code: "2".into(),
            },
        ];
        let unrelated = HashSet::from([RecordId::Number(99)]);
        assert!(!has_unavailable_rows(&rows, &unrelated));
        let matching = HashSet::from([RecordId::Number(2)]);
        assert!(has_unavailable_rows(&rows, &matching));
    }
}
