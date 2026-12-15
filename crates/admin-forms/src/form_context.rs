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
    pub initial_values: T,
    validator: Option<ValidatorFn<T>>,
}

impl<T: Clone + PartialEq + Send + Sync + 'static> FormContext<T> {
    pub fn new(initial: T) -> Self {
        let (values, set_values) = signal(initial.clone());
        let (errors, set_errors) = signal(FieldErrors::new());
        let (touched, set_touched) = signal(HashSet::new());
        let (is_submitting, set_is_submitting) = signal(false);

        let baseline = initial.clone();
        let is_dirty = Memo::new(move |_| values.get() != baseline);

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

    pub fn reset(&self) {
        self.set_values.set(self.initial_values.clone());
        self.set_errors.set(FieldErrors::new());
        self.set_touched.set(HashSet::new());
        self.set_is_submitting.set(false);
    }

    pub fn is_valid(&self) -> bool {
        self.errors.with(|errors| errors.is_empty())
    }
}
