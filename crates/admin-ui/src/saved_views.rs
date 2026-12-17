//! Persistent saved views + the Linear-style filter bar.

use admin_core::SavedViewPreset;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::utils::FOCUS_RING;

/// Current persisted schema version for saved views.
///
/// Bumped to `2` when `admin_core::query_dsl` added quoted empty values
/// (`field:""`) and quoted operator-prefix literals (`field:">10"`), so an
/// older bundle on rollback will not read and misinterpret v2 views stored
/// under the versioned key.
pub const SAVED_VIEWS_VERSION: u8 = 2;

#[derive(Serialize, Deserialize)]
struct SavedViewsEnvelope {
    version: u8,
    views: Vec<SavedViewPreset>,
}

/// Outcome of decoding raw saved-view JSON from browser storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodedSavedViews {
    Loaded(Vec<SavedViewPreset>),
    UnsupportedVersion(u8),
    Invalid,
}

pub fn serialize_saved_views(views: &[SavedViewPreset]) -> Option<String> {
    serde_json::to_string(&SavedViewsEnvelope {
        version: SAVED_VIEWS_VERSION,
        views: views.to_vec(),
    })
    .ok()
}

#[derive(Deserialize)]
struct VersionProbe {
    version: u64,
}

pub fn deserialize_saved_views(raw: &str) -> DecodedSavedViews {
    if let Ok(envelope) = serde_json::from_str::<SavedViewsEnvelope>(raw) {
        return if (1..=SAVED_VIEWS_VERSION).contains(&envelope.version) {
            DecodedSavedViews::Loaded(envelope.views)
        } else {
            DecodedSavedViews::UnsupportedVersion(envelope.version)
        };
    }
    if let Ok(probe) = serde_json::from_str::<VersionProbe>(raw) {
        let current = u64::from(SAVED_VIEWS_VERSION);
        if probe.version == 0 || probe.version > current {
            let clamped = u8::try_from(probe.version).unwrap_or(u8::MAX);
            return DecodedSavedViews::UnsupportedVersion(clamped);
        }
        return DecodedSavedViews::Invalid;
    }
    match serde_json::from_str::<Vec<SavedViewPreset>>(raw) {
        Ok(views) => DecodedSavedViews::Loaded(views),
        Err(_) => DecodedSavedViews::Invalid,
    }
}

fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

pub fn load_saved_views(storage_key: &str) -> Vec<SavedViewPreset> {
    let Some(storage) = local_storage() else {
        return SavedViewPreset::default_presets();
    };

    match storage.get_item(storage_key) {
        Ok(Some(raw)) => match deserialize_saved_views(&raw) {
            DecodedSavedViews::Loaded(views) => views,
            DecodedSavedViews::UnsupportedVersion(_) | DecodedSavedViews::Invalid => {
                SavedViewPreset::default_presets()
            }
        },
        _ => SavedViewPreset::default_presets(),
    }
}

/// Loads saved views from `current_key`, falling back to reading `legacy_key`
/// without mutating it when `current_key` is absent (so rolling back to an
/// older bundle keeps the legacy v1 views intact).
///
/// Returns `Some(version)` when `current_key` holds an envelope whose version
/// this bundle does not support, in which case default presets are returned.
pub fn load_saved_views_versioned(
    current_key: &str,
    legacy_key: &str,
) -> (Vec<SavedViewPreset>, Option<u8>) {
    let Some(storage) = local_storage() else {
        return (SavedViewPreset::default_presets(), None);
    };

    if let Ok(Some(raw)) = storage.get_item(current_key) {
        return match deserialize_saved_views(&raw) {
            DecodedSavedViews::Loaded(views) => (views, None),
            DecodedSavedViews::UnsupportedVersion(version) => {
                (SavedViewPreset::default_presets(), Some(version))
            }
            DecodedSavedViews::Invalid => (SavedViewPreset::default_presets(), None),
        };
    }

    if let Ok(Some(raw)) = storage.get_item(legacy_key) {
        if let DecodedSavedViews::Loaded(views) = deserialize_saved_views(&raw) {
            return (views, None);
        }
    }

    (SavedViewPreset::default_presets(), None)
}

pub fn persist_saved_views(storage_key: &str, views: &[SavedViewPreset]) {
    if let (Some(storage), Some(json)) = (local_storage(), serialize_saved_views(views)) {
        let _ = storage.set_item(storage_key, &json);
    }
}

#[component]
pub fn SavedViewsBar(
    #[prop(into)] views: Signal<Vec<SavedViewPreset>>,
    #[prop(into)] active_query: Signal<String>,
    on_select_query: Callback<String>,
    on_save_current_view: Callback<String>,
    #[prop(into, optional)] on_delete_view: Option<Callback<String>>,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    let (naming, set_naming) = signal(false);
    let (new_name, set_new_name) = signal(String::new());

    view! {
        <div class="flex flex-wrap items-center justify-between gap-2 border-b border-zinc-200 py-2 dark:border-zinc-800/80">
            <div class="flex items-center gap-1.5 overflow-x-auto">
                <button
                    type="button"
                    class=move || {
                        let base = "cursor-pointer whitespace-nowrap rounded-md px-2.5 py-1 text-xs font-medium transition-colors";
                        if active_query.get().trim().is_empty() {
                            format!("{base} border border-zinc-300 bg-zinc-100 text-zinc-900 dark:border-zinc-700 dark:bg-zinc-800 dark:text-white")
                        } else {
                            format!("{base} text-zinc-500 hover:bg-zinc-100 hover:text-zinc-900 dark:text-zinc-400 dark:hover:bg-zinc-900 dark:hover:text-zinc-200")
                        }
                    }
                    on:click=move |_| on_select_query.run(String::new())
                >
                    {move || i18n.t("view.all_records")}
                </button>

                {move || {
                    views
                        .get()
                        .into_iter()
                        .map(|preset| {
                            let query = preset.query_dsl.clone();
                            let query_check = preset.query_dsl.clone();
                            let id = preset.id.clone();
                            view! {
                                <div class="flex items-center">
                                    <button
                                        type="button"
                                        class=move || {
                                            let base = "flex cursor-pointer items-center gap-1.5 whitespace-nowrap rounded-md px-2.5 py-1 text-xs font-medium transition-colors";
                                            if active_query.get().trim() == query_check.trim() {
                                                format!("{base} border border-indigo-500/40 bg-indigo-500/15 text-indigo-600 dark:text-indigo-300")
                                            } else {
                                                format!("{base} border border-transparent text-zinc-500 hover:bg-zinc-100 hover:text-zinc-900 dark:text-zinc-400 dark:hover:bg-zinc-900 dark:hover:text-zinc-200")
                                            }
                                        }
                                        on:click=move |_| on_select_query.run(query.clone())
                                    >
                                        <span>{preset.name.clone()}</span>
                                        {(!preset.query_dsl.is_empty()).then(|| view! {
                                            <span class="font-mono text-[10px] opacity-60">{preset.query_dsl.clone()}</span>
                                        })}
                                    </button>
                                    {on_delete_view.map(|delete| {
                                        let id = id.clone();
                                        view! {
                                            <button
                                                type="button"
                                                class="ml-0.5 cursor-pointer px-1 text-[10px] text-zinc-400 hover:text-rose-500"
                                                title=move || i18n.t("view.delete_view")
                                                on:click=move |_| delete.run(id.clone())
                                            >
                                                "✕"
                                            </button>
                                        }
                                    })}
                                </div>
                            }
                        })
                        .collect_view()
                }}
            </div>

            <div class="flex items-center gap-2">
                {move || {
                    if naming.get() {
                        view! {
                            <div class="flex items-center gap-1.5">
                                <input
                                    type="text"
                                    placeholder=move || i18n.t("view.preset_name_placeholder")
                                    aria-label=move || i18n.t("view.preset_name_placeholder")
                                    prop:value=move || new_name.get()
                                    on:input=move |event| set_new_name.set(event_target_value(&event))
                                    class=format!(
                                        "flex h-7 w-40 rounded-md border border-line bg-panel px-2.5 text-xs text-ink shadow-xs transition-colors placeholder:text-subtle {FOCUS_RING}"
                                    )
                                />
                                <button
                                    type="button"
                                    class="h-7 cursor-pointer rounded bg-indigo-600 px-2.5 text-xs font-medium text-white hover:bg-indigo-500"
                                    on:click=move |_| {
                                        let name = new_name.get_untracked();
                                        if !name.trim().is_empty() {
                                            on_save_current_view.run(name);
                                            set_new_name.set(String::new());
                                            set_naming.set(false);
                                        }
                                    }
                                >
                                    {move || i18n.t("action.save")}
                                </button>
                                <button
                                    type="button"
                                    class="h-7 cursor-pointer rounded px-2 text-xs text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
                                    on:click=move |_| set_naming.set(false)
                                >
                                    {move || i18n.t("action.cancel")}
                                </button>
                            </div>
                        }.into_any()
                    } else if !active_query.get().trim().is_empty() {
                        view! {
                            <button
                                type="button"
                                class="h-7 cursor-pointer rounded-md border border-zinc-200 bg-zinc-50 px-2.5 text-xs font-medium text-indigo-600 transition-colors hover:bg-zinc-100 dark:border-zinc-800 dark:bg-zinc-900 dark:text-indigo-400 dark:hover:bg-zinc-800"
                                on:click=move |_| set_naming.set(true)
                            >
                                {move || i18n.t("view.save_current")}
                            </button>
                        }.into_any()
                    } else {
                        view! { <span class="hidden" /> }.into_any()
                    }
                }}
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_versioned_envelope() {
        let views = vec![
            SavedViewPreset::new("empty", "Blank status", "status:\"\""),
            SavedViewPreset::new("lit", "Literal gt", "note:\">10\""),
        ];
        let json = serialize_saved_views(&views).unwrap();
        assert!(json.contains("\"version\":2"));
        assert_eq!(
            deserialize_saved_views(&json),
            DecodedSavedViews::Loaded(views)
        );
    }

    #[test]
    fn loads_legacy_unversioned_array() {
        let legacy = vec![SavedViewPreset::new("active", "Active", "status:Active")];
        let json = serde_json::to_string(&legacy).unwrap();
        assert_eq!(
            deserialize_saved_views(&json),
            DecodedSavedViews::Loaded(legacy)
        );
    }

    #[test]
    fn rejects_unsupported_versions_and_invalid_json() {
        let future = r#"{"version":99,"items":[]}"#;
        assert_eq!(
            deserialize_saved_views(future),
            DecodedSavedViews::UnsupportedVersion(99)
        );
        let zero = r#"{"version":0,"views":[]}"#;
        assert_eq!(
            deserialize_saved_views(zero),
            DecodedSavedViews::UnsupportedVersion(0)
        );
        assert_eq!(
            deserialize_saved_views("not json"),
            DecodedSavedViews::Invalid
        );
    }
}
