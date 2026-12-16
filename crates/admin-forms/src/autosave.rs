//! Headless autosave configuration, status, versioned draft codecs, and
//! collision-free storage key formatting.
//!
//! Browser storage I/O and UI rendering live in `admin-ui::autosave` so
//! `admin-forms` stays free of `web-sys` dependencies.

use admin_core::RecordId;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::fmt::Write as _;

/// Current persisted schema version for form drafts.
pub const FORM_DRAFT_VERSION: u8 = 1;

/// Prefix shared by every persisted form draft key.
pub const FORM_DRAFT_KEY_PREFIX: &str = "rust-admin:draft:v1";

/// Default debounce delay (in milliseconds) before saving a draft or
/// auto-committing edits.
pub const DEFAULT_AUTOSAVE_DEBOUNCE_MS: u32 = 1_000;

/// Lower bound enforced on debounce delays to prevent save storms on every
/// keystroke.
pub const MIN_AUTOSAVE_DEBOUNCE_MS: u32 = 200;

/// How a form persists edits in the background.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoSaveMode {
    /// Do not write drafts or auto-commit in the background.
    Off,
    /// Periodically persist unsaved edits to local browser storage.
    #[default]
    Draft,
    /// Periodically commit valid, dirty edits through the data provider.
    AutoCommit,
}

/// Configuration for background form autosave.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoSaveConfig {
    pub mode: AutoSaveMode,
    pub debounce_ms: u32,
}

impl Default for AutoSaveConfig {
    fn default() -> Self {
        Self {
            mode: AutoSaveMode::Draft,
            debounce_ms: DEFAULT_AUTOSAVE_DEBOUNCE_MS,
        }
    }
}

impl AutoSaveConfig {
    pub const fn off() -> Self {
        Self {
            mode: AutoSaveMode::Off,
            debounce_ms: DEFAULT_AUTOSAVE_DEBOUNCE_MS,
        }
    }

    pub const fn draft(debounce_ms: u32) -> Self {
        Self {
            mode: AutoSaveMode::Draft,
            debounce_ms: clamp_debounce_ms(debounce_ms),
        }
    }

    pub const fn auto_commit(debounce_ms: u32) -> Self {
        Self {
            mode: AutoSaveMode::AutoCommit,
            debounce_ms: clamp_debounce_ms(debounce_ms),
        }
    }

    /// Returns `debounce_ms` clamped to [`MIN_AUTOSAVE_DEBOUNCE_MS`], even when
    /// constructed from a struct literal or deserialized JSON.
    pub const fn effective_debounce_ms(self) -> u32 {
        clamp_debounce_ms(self.debounce_ms)
    }
}

const fn clamp_debounce_ms(debounce_ms: u32) -> u32 {
    if debounce_ms < MIN_AUTOSAVE_DEBOUNCE_MS {
        MIN_AUTOSAVE_DEBOUNCE_MS
    } else {
        debounce_ms
    }
}

/// Observable autosave lifecycle state surfaced by UI status indicators.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AutoSaveStatus {
    /// Clean form with no recent background save event to display.
    #[default]
    Idle,
    /// The form has local edits awaiting debounce or manual save.
    Dirty,
    /// A background draft save or provider commit is currently running.
    Saving,
    /// Current edits were written to local browser storage.
    SavedDraft { saved_at: String },
    /// Current edits were committed to the data provider.
    Saved { saved_at: String },
    /// `AutoCommit` is active and the form is dirty, but validation fails.
    Invalid,
    /// `Draft` mode could not write to browser storage (disabled or quota full).
    StorageUnavailable,
    /// `AutoCommit` failed; the message describes the last provider error.
    Error(String),
}

/// Pure decision returned by [`decide_autosave`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoSaveDecision {
    /// Nothing to schedule (disabled, clean, busy, or read-only role).
    Skip,
    /// Persist a local draft (allowed while partially invalid so work is kept).
    SaveDraft,
    /// Commit the current record through the data provider.
    Commit,
    /// `AutoCommit` is enabled and the form is dirty, but validation failed.
    WaitForValid,
}

/// Decides what a debounced autosave controller should do for a form snapshot.
///
/// Both `Draft` and `AutoCommit` are skipped when `can_edit` is `false` so
/// read-only viewers neither send background 403 mutations nor accumulate
/// un-submittable drafts in `localStorage`. `Draft` mode intentionally permits
/// saving invalid snapshots so half-finished forms survive a reload.
pub const fn decide_autosave(
    mode: AutoSaveMode,
    is_dirty: bool,
    is_valid: bool,
    can_edit: bool,
    is_busy: bool,
) -> AutoSaveDecision {
    if !is_dirty || is_busy || !can_edit {
        return AutoSaveDecision::Skip;
    }
    match mode {
        AutoSaveMode::Off => AutoSaveDecision::Skip,
        AutoSaveMode::Draft => AutoSaveDecision::SaveDraft,
        AutoSaveMode::AutoCommit if is_valid => AutoSaveDecision::Commit,
        AutoSaveMode::AutoCommit => AutoSaveDecision::WaitForValid,
    }
}

/// Versioned envelope written to browser storage for a single form draft.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormDraftEnvelope<T> {
    pub version: u8,
    pub saved_at: String,
    pub value: T,
}

#[derive(Serialize)]
struct FormDraftEnvelopeRef<'a, T: Serialize> {
    version: u8,
    saved_at: &'a str,
    value: &'a T,
}

#[derive(Deserialize)]
struct VersionProbe {
    version: u64,
}

/// Result of decoding raw draft JSON from browser storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodedDraft<T> {
    Loaded(FormDraftEnvelope<T>),
    UnsupportedVersion(u8),
    Invalid,
}

/// Serializes `value` inside a [`FORM_DRAFT_VERSION`] envelope without cloning
/// `value`.
pub fn serialize_form_draft<T: Serialize>(value: &T, saved_at: &str) -> Option<String> {
    serde_json::to_string(&FormDraftEnvelopeRef {
        version: FORM_DRAFT_VERSION,
        saved_at,
        value,
    })
    .ok()
}

/// Decodes raw draft JSON, distinguishing unsupported schema versions from
/// malformed payloads so callers do not silently discard drafts written by a
/// newer bundle.
pub fn deserialize_form_draft<T: DeserializeOwned>(raw: &str) -> DecodedDraft<T> {
    if let Ok(probe) = serde_json::from_str::<VersionProbe>(raw) {
        let current = u64::from(FORM_DRAFT_VERSION);
        if probe.version != current {
            let clamped = u8::try_from(probe.version).unwrap_or(u8::MAX);
            return DecodedDraft::UnsupportedVersion(clamped);
        }
    } else {
        return DecodedDraft::Invalid;
    }

    match serde_json::from_str::<FormDraftEnvelope<T>>(raw) {
        Ok(envelope) if envelope.version == FORM_DRAFT_VERSION => DecodedDraft::Loaded(envelope),
        Ok(envelope) => DecodedDraft::UnsupportedVersion(envelope.version),
        Err(_) => DecodedDraft::Invalid,
    }
}

fn push_segment(out: &mut String, tag: &str, value: &str) {
    let _ = write!(out, ":{tag}:{}={value}", value.len());
}

/// Builds a strictly injective, versioned storage key for a form draft.
///
/// Length-prefixed segments and distinct `idn`/`ids` tags prevent collisions
/// across delimiter characters (`:`, `=`), `RecordId::Number(42)` vs.
/// `RecordId::String("42")`, `scope: None` vs. `scope: Some("")`, and different
/// signed-in users.
pub fn form_draft_key(resource: &str, record_id: &RecordId, scope: Option<&str>) -> String {
    let mut key = String::from(FORM_DRAFT_KEY_PREFIX);
    push_segment(&mut key, "r", resource);
    match record_id {
        RecordId::Number(n) => {
            let digits = n.to_string();
            push_segment(&mut key, "idn", &digits);
        }
        RecordId::String(s) => push_segment(&mut key, "ids", s),
    }
    match scope {
        Some(scope) => push_segment(&mut key, "s", scope),
        None => key.push_str(":s:-"),
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct SampleRecord {
        id: u64,
        title: String,
    }

    #[test]
    fn config_defaults_and_clamps_debounce() {
        let default = AutoSaveConfig::default();
        assert_eq!(default.mode, AutoSaveMode::Draft);
        assert_eq!(default.debounce_ms, DEFAULT_AUTOSAVE_DEBOUNCE_MS);
        assert_eq!(default.effective_debounce_ms(), 1_000);

        assert_eq!(AutoSaveConfig::off().mode, AutoSaveMode::Off);
        assert_eq!(
            AutoSaveConfig::draft(0).debounce_ms,
            MIN_AUTOSAVE_DEBOUNCE_MS
        );
        assert_eq!(AutoSaveConfig::auto_commit(1_500).debounce_ms, 1_500);

        let literal = AutoSaveConfig {
            mode: AutoSaveMode::AutoCommit,
            debounce_ms: 10,
        };
        assert_eq!(literal.effective_debounce_ms(), MIN_AUTOSAVE_DEBOUNCE_MS);
    }

    #[test]
    fn decide_autosave_covers_all_modes_and_guards() {
        for mode in [
            AutoSaveMode::Off,
            AutoSaveMode::Draft,
            AutoSaveMode::AutoCommit,
        ] {
            // Clean, busy, or read-only always skips.
            assert_eq!(
                decide_autosave(mode, false, true, true, false),
                AutoSaveDecision::Skip
            );
            assert_eq!(
                decide_autosave(mode, true, true, true, true),
                AutoSaveDecision::Skip
            );
            assert_eq!(
                decide_autosave(mode, true, true, false, false),
                AutoSaveDecision::Skip
            );
        }

        assert_eq!(
            decide_autosave(AutoSaveMode::Off, true, true, true, false),
            AutoSaveDecision::Skip
        );
        // Draft mode saves even when invalid.
        assert_eq!(
            decide_autosave(AutoSaveMode::Draft, true, false, true, false),
            AutoSaveDecision::SaveDraft
        );
        assert_eq!(
            decide_autosave(AutoSaveMode::Draft, true, true, true, false),
            AutoSaveDecision::SaveDraft
        );
        // AutoCommit distinguishes valid from invalid.
        assert_eq!(
            decide_autosave(AutoSaveMode::AutoCommit, true, false, true, false),
            AutoSaveDecision::WaitForValid
        );
        assert_eq!(
            decide_autosave(AutoSaveMode::AutoCommit, true, true, true, false),
            AutoSaveDecision::Commit
        );
    }

    #[test]
    fn draft_envelope_round_trips_and_checks_version() {
        let record = SampleRecord {
            id: 7,
            title: "Draft".to_string(),
        };
        let encoded = serialize_form_draft(&record, "12:34:56").expect("serialize");
        assert_eq!(
            deserialize_form_draft::<SampleRecord>(&encoded),
            DecodedDraft::Loaded(FormDraftEnvelope {
                version: FORM_DRAFT_VERSION,
                saved_at: "12:34:56".to_string(),
                value: record,
            })
        );

        assert_eq!(
            deserialize_form_draft::<SampleRecord>(
                r#"{"version":0,"saved_at":"","value":{"id":1,"title":"x"}}"#
            ),
            DecodedDraft::UnsupportedVersion(0)
        );
        assert_eq!(
            deserialize_form_draft::<SampleRecord>(r#"{"version":2,"future_field":true}"#),
            DecodedDraft::UnsupportedVersion(2)
        );
        assert_eq!(
            deserialize_form_draft::<SampleRecord>(r#"{"version":999}"#),
            DecodedDraft::UnsupportedVersion(u8::MAX)
        );
        assert_eq!(
            deserialize_form_draft::<SampleRecord>(r#"{"version":"1","saved_at":"","value":{}}"#),
            DecodedDraft::Invalid
        );
        assert_eq!(
            deserialize_form_draft::<SampleRecord>(
                r#"{"version":1,"saved_at":"","value":{"id":"wrong"}}"#
            ),
            DecodedDraft::Invalid
        );
        assert_eq!(
            deserialize_form_draft::<SampleRecord>("not json"),
            DecodedDraft::Invalid
        );
    }

    #[test]
    fn draft_keys_are_injective_across_variants_delimiters_and_scopes() {
        let cases = [
            form_draft_key("orders", &RecordId::Number(42), None),
            form_draft_key("orders", &RecordId::String("42".into()), None),
            form_draft_key("orders", &RecordId::String("0042".into()), None),
            form_draft_key("orders", &RecordId::Number(42), Some("")),
            form_draft_key("orders", &RecordId::Number(42), Some("-")),
            form_draft_key("orders", &RecordId::Number(42), Some("alice")),
            form_draft_key("orders", &RecordId::Number(42), Some("bob")),
            form_draft_key("a:idn:1=1:s:-", &RecordId::String(String::new()), None),
            form_draft_key("a", &RecordId::Number(1), None),
            form_draft_key("a:b", &RecordId::String("c".into()), Some("d")),
            form_draft_key("a", &RecordId::String("b:c".into()), Some("d")),
            form_draft_key("orders", &RecordId::String("1:s:1=a".into()), None),
            form_draft_key("orders", &RecordId::String("1".into()), Some("a")),
            form_draft_key("orders", &RecordId::String("é".into()), None),
        ];

        for key in &cases {
            assert!(key.starts_with(FORM_DRAFT_KEY_PREFIX));
        }
        let unique: HashSet<&String> = cases.iter().collect();
        assert_eq!(unique.len(), cases.len());
    }
}
