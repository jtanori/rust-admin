//! Browser `localStorage` draft helpers and the `<AutoSaveIndicator />` badge.
//!
//! Pure configuration, status enums, key formatting, and versioned JSON codecs
//! live in `admin-forms::autosave`.

use admin_forms::{deserialize_form_draft, serialize_form_draft, AutoSaveStatus, DecodedDraft};
use leptos::prelude::*;
use serde::{de::DeserializeOwned, Serialize};

use crate::badge::{Badge, BadgeVariant};
use crate::utils::{always, cx, FOCUS_RING};

fn local_storage() -> Option<web_sys::Storage> {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()?.local_storage().ok().flatten()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

fn has_unsupported_draft_version(raw: &str) -> bool {
    matches!(
        deserialize_form_draft::<serde::de::IgnoredAny>(raw),
        DecodedDraft::UnsupportedVersion(_)
    )
}

/// Persists `value` under `key` wrapped in a versioned draft envelope.
///
/// Returns `false` when `localStorage` is unavailable (non-WASM targets,
/// private browsing), serialization fails, the browser quota is exceeded, or
/// `key` already holds a draft with an unsupported schema version (which is
/// left intact so a newer bundle's draft is not overwritten; best-effort
/// single-tab check).
pub fn save_form_draft<T: Serialize>(key: &str, value: &T, saved_at: &str) -> bool {
    let (Some(storage), Some(json)) = (local_storage(), serialize_form_draft(value, saved_at))
    else {
        return false;
    };
    if storage
        .get_item(key)
        .ok()
        .flatten()
        .is_some_and(|raw| has_unsupported_draft_version(&raw))
    {
        return false;
    }
    storage.set_item(key, &json).is_ok()
}

/// Loads and decodes a draft previously saved under `key`.
///
/// Returns `None` when storage is unavailable or no entry exists. Drafts with
/// an unsupported schema version are returned as
/// [`DecodedDraft::UnsupportedVersion`] without being removed so rolling back
/// to an older bundle does not wipe newer drafts.
pub fn load_form_draft<T: DeserializeOwned>(key: &str) -> Option<DecodedDraft<T>> {
    let storage = local_storage()?;
    let raw = storage.get_item(key).ok().flatten()?;
    Some(deserialize_form_draft(&raw))
}

/// Unconditionally removes any draft stored under `key`.
pub fn clear_form_draft(key: &str) {
    if let Some(storage) = local_storage() {
        let _ = storage.remove_item(key);
    }
}

fn draft_matches<T: DeserializeOwned + PartialEq>(raw: &str, expected: &T) -> bool {
    matches!(
        deserialize_form_draft::<T>(raw),
        DecodedDraft::Loaded(envelope) if envelope.value == *expected
    )
}

/// Removes the draft stored under `key` when the currently stored entry
/// decodes as the current schema version and its payload equals `expected`.
///
/// This is a best-effort, single-tab check-then-remove: `localStorage` is
/// synchronous and offers no atomic cross-tab compare-and-delete, so two
/// same-origin tabs sharing a key can still race between reads, writes, and
/// removal. Within a single tab it prevents a completing async save from
/// wiping a newer edit, and it preserves drafts with unsupported schema
/// versions. Returns `true` when the inspected entry matched `expected` and
/// `remove_item` succeeded.
pub fn clear_form_draft_if_matches<T: DeserializeOwned + PartialEq>(
    key: &str,
    expected: &T,
) -> bool {
    let Some(storage) = local_storage() else {
        return false;
    };
    let Ok(Some(raw)) = storage.get_item(key) else {
        return false;
    };
    if !draft_matches(&raw, expected) {
        return false;
    }
    storage.remove_item(key).is_ok()
}

#[derive(Clone, PartialEq, Eq)]
struct StatusPresentation {
    variant: BadgeVariant,
    label: String,
    dot: bool,
    retryable: bool,
    tooltip: Option<String>,
}

fn format_timestamped(prefix: &str, saved_at: &str) -> String {
    let trimmed = saved_at.trim();
    if trimmed.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix} · {trimmed}")
    }
}

fn status_presentation(status: &AutoSaveStatus) -> Option<StatusPresentation> {
    match status {
        AutoSaveStatus::Idle => None,
        AutoSaveStatus::Dirty => Some(StatusPresentation {
            variant: BadgeVariant::Warning,
            label: "Unsaved".to_string(),
            dot: false,
            retryable: false,
            tooltip: None,
        }),
        AutoSaveStatus::Saving => Some(StatusPresentation {
            variant: BadgeVariant::Info,
            label: "Saving…".to_string(),
            dot: true,
            retryable: false,
            tooltip: None,
        }),
        AutoSaveStatus::SavedDraft { saved_at } => Some(StatusPresentation {
            variant: BadgeVariant::Neutral,
            label: format_timestamped("Draft saved", saved_at),
            dot: false,
            retryable: false,
            tooltip: None,
        }),
        AutoSaveStatus::Saved { saved_at } => Some(StatusPresentation {
            variant: BadgeVariant::Success,
            label: format_timestamped("Saved", saved_at),
            dot: false,
            retryable: false,
            tooltip: None,
        }),
        AutoSaveStatus::Invalid => Some(StatusPresentation {
            variant: BadgeVariant::Warning,
            label: "Fix errors to save".to_string(),
            dot: false,
            retryable: false,
            tooltip: None,
        }),
        AutoSaveStatus::StorageUnavailable => Some(StatusPresentation {
            variant: BadgeVariant::Warning,
            label: "Draft unavailable".to_string(),
            dot: false,
            retryable: false,
            tooltip: Some(
                "Local draft could not be saved (storage unavailable, full, or reserved by an unsupported draft format); save manually before leaving."
                    .to_string(),
            ),
        }),
        AutoSaveStatus::Error(message) => {
            let trimmed = message.trim();
            Some(StatusPresentation {
                variant: BadgeVariant::Error,
                label: "Save failed".to_string(),
                dot: false,
                retryable: true,
                tooltip: (!trimmed.is_empty()).then(|| trimmed.to_string()),
            })
        }
    }
}

/// Accessible status pill reflecting a form's [`AutoSaveStatus`].
///
/// The `role="status"` live region remains mounted even while `Idle` so screen
/// readers announce subsequent transitions, and the optional `Retry` button is
/// placed adjacent to the live region rather than inside it.
#[component]
pub fn AutoSaveIndicator(
    #[prop(into)] status: Signal<AutoSaveStatus>,
    #[prop(into, optional)] on_retry: Option<Callback<()>>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let extra_class = StoredValue::new(class);
    let presentation = Memo::new(move |_| status.with(status_presentation));

    view! {
        <span class=move || {
            let active = presentation.with(Option::is_some);
            if active {
                extra_class.with_value(|extra| cx(&["inline-flex items-center gap-1.5", extra]))
            } else {
                "sr-only".to_string()
            }
        }>
            <span role="status" aria-live="polite" aria-atomic="true">
                {move || {
                    presentation.get().map(|item| {
                        let badge = view! {
                            <Badge variant=item.variant dot=always(item.dot)>
                                {item.label}
                            </Badge>
                        };
                        match item.tooltip {
                            Some(tooltip) => view! { <span title=tooltip>{badge}</span> }.into_any(),
                            None => badge.into_any(),
                        }
                    })
                }}
            </span>
            {move || {
                let show_retry =
                    presentation.with(|item| item.as_ref().is_some_and(|p| p.retryable));
                on_retry.filter(|_| show_retry).map(|retry| {
                    view! {
                        <button
                            type="button"
                            class=format!(
                                "cursor-pointer rounded px-1.5 py-0.5 text-[11px] font-medium text-rose-600 underline underline-offset-2 transition-colors hover:text-rose-700 dark:text-rose-400 dark:hover:text-rose-300 {FOCUS_RING}"
                            )
                            aria-label="Retry saving changes"
                            on:click=move |_| retry.run(())
                        >
                            "Retry"
                        </button>
                    }
                })
            }}
        </span>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_forms::serialize_form_draft;

    #[test]
    fn draft_matches_only_current_equal_payloads() {
        let raw = serialize_form_draft(&"v1-value".to_string(), "10:00:00").unwrap();
        assert!(draft_matches(&raw, &"v1-value".to_string()));
        assert!(!draft_matches(&raw, &"v2-value".to_string()));
        assert!(!draft_matches(
            r#"{"version":2,"saved_at":"10:00:00","value":"v1-value"}"#,
            &"v1-value".to_string()
        ));
        assert!(!draft_matches("corrupt", &"v1-value".to_string()));
    }

    #[test]
    fn has_unsupported_draft_version_detects_foreign_versions_only() {
        let current = serialize_form_draft(&"ok".to_string(), "10:00:00").unwrap();
        assert!(!has_unsupported_draft_version(&current));
        assert!(!has_unsupported_draft_version("not json"));
        assert!(!has_unsupported_draft_version(r#"{"version":"2"}"#));
        assert!(has_unsupported_draft_version(
            r#"{"version":0,"saved_at":"","value":null}"#
        ));
        assert!(has_unsupported_draft_version(
            r#"{"version":2,"future_field":true}"#
        ));
    }

    #[test]
    fn storage_helpers_are_safe_without_window() {
        assert!(!save_form_draft("k", &"val", "10:00:00"));
        assert_eq!(load_form_draft::<String>("k"), None);
        assert!(!clear_form_draft_if_matches("k", &"val".to_string()));
        clear_form_draft("k");
    }

    #[test]
    fn status_presentation_maps_every_variant() {
        assert!(status_presentation(&AutoSaveStatus::Idle).is_none());

        let dirty = status_presentation(&AutoSaveStatus::Dirty).unwrap();
        assert!(dirty.variant == BadgeVariant::Warning);
        assert_eq!(dirty.label, "Unsaved");
        assert!(!dirty.retryable);

        let saving = status_presentation(&AutoSaveStatus::Saving).unwrap();
        assert!(saving.variant == BadgeVariant::Info);
        assert!(saving.dot);

        let draft = status_presentation(&AutoSaveStatus::SavedDraft {
            saved_at: " 12:01:02 ".into(),
        })
        .unwrap();
        assert!(draft.variant == BadgeVariant::Neutral);
        assert_eq!(draft.label, "Draft saved · 12:01:02");

        let draft_blank = status_presentation(&AutoSaveStatus::SavedDraft {
            saved_at: String::new(),
        })
        .unwrap();
        assert_eq!(draft_blank.label, "Draft saved");

        let saved = status_presentation(&AutoSaveStatus::Saved {
            saved_at: "12:02:00".into(),
        })
        .unwrap();
        assert!(saved.variant == BadgeVariant::Success);
        assert_eq!(saved.label, "Saved · 12:02:00");

        let saved_blank = status_presentation(&AutoSaveStatus::Saved {
            saved_at: "   ".into(),
        })
        .unwrap();
        assert_eq!(saved_blank.label, "Saved");

        let invalid = status_presentation(&AutoSaveStatus::Invalid).unwrap();
        assert!(invalid.variant == BadgeVariant::Warning);
        assert!(!invalid.retryable);

        let unavailable = status_presentation(&AutoSaveStatus::StorageUnavailable).unwrap();
        assert!(unavailable.variant == BadgeVariant::Warning);
        assert!(unavailable.tooltip.is_some());

        let err = status_presentation(&AutoSaveStatus::Error("HTTP 500".into())).unwrap();
        assert!(err.variant == BadgeVariant::Error);
        assert!(err.retryable);
        assert_eq!(err.tooltip.as_deref(), Some("HTTP 500"));

        let err_blank = status_presentation(&AutoSaveStatus::Error("  ".into())).unwrap();
        assert!(err_blank.retryable);
        assert_eq!(err_blank.tooltip, None);
    }
}
