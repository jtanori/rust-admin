//! Reactive form state container.
//!
//! `FormContext` is `Send + Sync` so it can be captured by Leptos
//! `Callback`s, `Signal::derive` closures and `ChildrenFn` render props.

use crate::validation::{first_error, FieldErrors};
use leptos::prelude::*;
use std::collections::HashSet;
use std::sync::Arc;

pub type ValidatorFn<T> = Arc<dyn Fn(&T) -> Result<(), FieldErrors> + Send + Sync>;

#[derive(Clone)]
pub struct FormContext<T: Clone + PartialEq + Send + Sync + 'static> {
    pub values: ReadSignal<T>,
    pub set_values: WriteSignal<T>,
    pub errors: ReadSignal<FieldErrors>,
    pub set_errors: WriteSignal<FieldErrors>,
    pub touched: ReadSignal<HashSet<String>>,
    pub set_touched: WriteSignal<HashSet<String>>,
    pub is_submitting: ReadSignal<bool>,
    pub set_is_submitting: WriteSignal<bool>,
    pub is_dirty: Memo<bool>,
    /// Snapshot originally passed to [`FormContext::new`]. Kept immutable for
    /// backwards compatibility; [`is_dirty`](Self::is_dirty) and
    /// [`reset`](Self::reset) compare against the reactive baseline updated by
    /// [`mark_clean`](Self::mark_clean).
    pub initial_values: T,
    baseline: RwSignal<T>,
    validator: Option<ValidatorFn<T>>,
}

impl<T: Clone + PartialEq + Send + Sync + 'static> FormContext<T> {
    pub fn new(initial: T) -> Self {
        let (values, set_values) = signal(initial.clone());
        let (errors, set_errors) = signal(FieldErrors::new());
        let (touched, set_touched) = signal(HashSet::new());
        let (is_submitting, set_is_submitting) = signal(false);

        let baseline = RwSignal::new(initial.clone());
        let is_dirty =
            Memo::new(move |_| values.with(|current| baseline.with(|base| current != base)));

        Self {
            values,
            set_values,
            errors,
            set_errors,
            touched,
            set_touched,
            is_submitting,
            set_is_submitting,
            is_dirty,
            initial_values: initial,
            baseline,
            validator: None,
        }
    }

    pub fn with_validator(mut self, validator: ValidatorFn<T>) -> Self {
        self.validator = Some(validator);
        self
    }

    pub fn set_field_touched(&self, field: &str) {
        let field = field.to_string();
        self.set_touched.update(|set| {
            set.insert(field);
        });
    }

    pub fn is_field_touched(&self, field: &str) -> bool {
        self.touched.with(|set| set.contains(field))
    }

    /// First visible error for a field (errors only surface once touched).
    pub fn get_field_error(&self, field: &str) -> Option<String> {
        if !self.is_field_touched(field) {
            return None;
        }
        self.errors.with(|errors| first_error(errors, field))
    }

    /// All errors for a field, regardless of touched state.
    pub fn all_field_errors(&self, field: &str) -> Vec<String> {
        self.errors
            .with(|errors| errors.get(field).cloned())
            .unwrap_or_default()
    }

    /// Runs the validator against the current snapshot and replaces errors.
    /// Called from generated `on_input` / `on_change` / `on_blur` handlers so
    /// validation is live without re-rendering sibling fields.
    pub fn validate_field(&self, field: &str) {
        self.set_field_touched(field);

        let Some(validator) = self.validator.clone() else {
            return;
        };

        let snapshot = self.values.get_untracked();
        match validator(&snapshot) {
            Ok(()) => {
                self.set_errors.update(|errors| {
                    errors.remove(field);
                });
            }
            Err(mut fresh) => {
                let field_errors = fresh.remove(field).unwrap_or_default();
                self.set_errors.update(|errors| {
                    if field_errors.is_empty() {
                        errors.remove(field);
                    } else {
                        errors.insert(field.to_string(), field_errors);
                    }
                });
            }
        }
    }

    /// Re-runs the validator and marks every errored field touched.
    pub fn validate_all(&self) -> Result<T, FieldErrors> {
        let snapshot = self.values.get_untracked();
        match &self.validator {
            Some(validator) => match validator(&snapshot) {
                Ok(()) => {
                    self.set_errors.set(FieldErrors::new());
                    Ok(snapshot)
                }
                Err(errors) => {
                    let keys: Vec<String> = errors.keys().cloned().collect();
                    self.set_touched.update(|touched| {
                        for key in keys {
                            touched.insert(key);
                        }
                    });
                    self.set_errors.set(errors.clone());
                    Err(errors)
                }
            },
            None => Ok(snapshot),
        }
    }

    pub fn touch_all(&self) {
        let keys: Vec<String> = Self::columns_hint(self);
        self.set_touched.update(|touched| {
            for key in keys {
                touched.insert(key);
            }
        });
    }

    fn columns_hint(_ctx: &Self) -> Vec<String> {
        // The generic context has no compile-time column list; generated forms
        // pass explicit field names through `validate_field`.
        Vec::new()
    }

    /// Runs the validator against the current snapshot without mutating
    /// `touched` or `errors`, returning `true` when valid (or when no validator
    /// is registered). Used by background autosave so untouched fields are not
    /// highlighted while the user is still filling out a form.
    pub fn check_valid(&self) -> bool {
        let Some(validator) = &self.validator else {
            return true;
        };
        self.values
            .with_untracked(|snapshot| validator(snapshot).is_ok())
    }

    /// Advances the clean baseline to `saved` without overwriting `values`.
    ///
    /// If the user kept editing while an async save was in flight, `values`
    /// still differs from `saved` and [`is_dirty`](Self::is_dirty) stays
    /// `true`. Safe to call after the owning reactive scope is disposed.
    pub fn mark_clean(&self, saved: T) {
        let _ = self.baseline.try_set(saved);
    }

    /// Replaces the current `values` without changing the clean baseline, and
    /// clears stale `errors` and `touched` markers (e.g. when restoring a
    /// saved draft onto a freshly loaded record).
    pub fn replace_values(&self, next: T) {
        self.set_values.set(next);
        self.set_errors.set(FieldErrors::new());
        self.set_touched.set(HashSet::new());
    }

    /// Restores `values` to the latest clean baseline (updated by
    /// [`mark_clean`](Self::mark_clean)) and clears `errors`, `touched`, and
    /// `is_submitting`.
    pub fn reset(&self) {
        self.set_values.set(self.baseline.get_untracked());
        self.set_errors.set(FieldErrors::new());
        self.set_touched.set(HashSet::new());
        self.set_is_submitting.set(false);
    }

    pub fn is_valid(&self) -> bool {
        self.errors.with(|errors| errors.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validation::ValidationCollector;

    fn make_validator() -> ValidatorFn<String> {
        Arc::new(|value: &String| {
            let mut v = ValidationCollector::new();
            v.check("name", value.trim().len() >= 3, "too short");
            v.finish()
        })
    }

    #[test]
    fn mark_clean_updates_baseline_without_clobbering_newer_edits() {
        let owner = Owner::new();
        owner.set();

        let form = FormContext::new("Ada".to_string());
        assert!(!form.is_dirty.get_untracked());

        form.set_values.set("Grace".to_string());
        assert!(form.is_dirty.get_untracked());

        // User kept typing while "Grace" was saving in flight.
        form.set_values.set("Grace Hopper".to_string());
        form.mark_clean("Grace".to_string());
        assert!(form.is_dirty.get_untracked());
        assert_eq!(form.values.get_untracked(), "Grace Hopper");

        // Reset returns to the committed baseline, not the original initial value.
        form.reset();
        assert_eq!(form.values.get_untracked(), "Grace");
        assert!(!form.is_dirty.get_untracked());

        // Matching the saved snapshot flips `is_dirty` straight to `false`.
        form.set_values.set("Margaret".to_string());
        form.mark_clean("Margaret".to_string());
        assert!(!form.is_dirty.get_untracked());
    }

    #[test]
    fn replace_values_preserves_baseline_and_clears_stale_errors() {
        let owner = Owner::new();
        owner.set();

        let form = FormContext::new("Ada".to_string()).with_validator(make_validator());
        form.set_values.set("A".to_string());
        assert!(form.validate_all().is_err());
        assert!(form.get_field_error("name").is_some());

        form.replace_values("Grace".to_string());
        assert!(form.is_dirty.get_untracked());
        assert!(form.errors.with_untracked(FieldErrors::is_empty));
        assert!(form.touched.with_untracked(HashSet::is_empty));
        assert_eq!(form.get_field_error("name"), None);

        // Restoring a snapshot equal to the baseline stays clean.
        form.replace_values("Ada".to_string());
        assert!(!form.is_dirty.get_untracked());
    }

    #[test]
    fn check_valid_does_not_touch_fields_or_record_errors() {
        let owner = Owner::new();
        owner.set();

        let unvalidated = FormContext::new(String::new());
        assert!(unvalidated.check_valid());

        let form = FormContext::new("A".to_string()).with_validator(make_validator());
        assert!(!form.check_valid());
        assert!(form.errors.with_untracked(FieldErrors::is_empty));
        assert!(form.touched.with_untracked(HashSet::is_empty));
        assert_eq!(form.get_field_error("name"), None);

        form.set_values.set("Ada".to_string());
        assert!(form.check_valid());
    }

    #[test]
    fn mark_clean_is_a_noop_after_owner_disposal() {
        let owner = Owner::new();
        let form = owner.with(|| FormContext::new("Ada".to_string()));
        owner.cleanup();
        form.mark_clean("Grace".to_string());
    }
}
