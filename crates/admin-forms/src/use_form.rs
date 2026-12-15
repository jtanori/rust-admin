//! `use_form` — the entry point for every generated form.

use crate::form_context::{FormContext, ValidatorFn};
use crate::validation::{FieldErrors, FormValidator};
use leptos::prelude::*;
use std::sync::Arc;

#[derive(Clone)]
pub struct UseFormReturn<T: Clone + PartialEq + Send + Sync + 'static> {
    pub form: FormContext<T>,
    /// Submit handler: validates, then invokes the supplied "on valid" callback.
    pub handle_submit: Callback<Callback<T>>,
}

/// Creates a form context plus a validating submit handler.
///
/// ```
/// # use admin_forms::*;
/// # use leptos::prelude::*;
/// # let owner = Owner::new();
/// let form = use_form(42i32, Some(|value: &i32| {
///     let mut v = ValidationCollector::new();
///     v.check("value", *value > 0, "must be positive");
///     v.finish()
/// }));
/// assert_eq!(form.form.values.get_untracked(), 42);
/// ```
pub fn use_form<T, V>(initial_values: T, validator: Option<V>) -> UseFormReturn<T>
where
    T: Clone + PartialEq + Send + Sync + 'static,
    V: FormValidator<T> + Send + Sync + 'static,
{
    let validator_fn: Option<ValidatorFn<T>> = validator.map(|validator| {
        let validator = Arc::new(validator);
        Arc::new(move |data: &T| validator.validate(data)) as ValidatorFn<T>
    });

    let mut form = FormContext::new(initial_values);
    if let Some(validator) = validator_fn {
        form = form.with_validator(validator);
    }

    let form_for_submit = form.clone();
    let handle_submit = Callback::new(move |on_valid: Callback<T>| {
        form_for_submit.set_is_submitting.set(true);

        match form_for_submit.validate_all() {
            Ok(validated) => {
                form_for_submit.set_is_submitting.set(false);
                on_valid.run(validated);
            }
            Err(errors) => {
                form_for_submit.set_is_submitting.set(false);
                on_valid_ignored(&errors);
            }
        }
    });

    UseFormReturn {
        form,
        handle_submit,
    }
}

fn on_valid_ignored(_errors: &FieldErrors) {}

/// Variant for forms that intentionally have no validator.
pub fn use_form_unvalidated<T>(initial_values: T) -> UseFormReturn<T>
where
    T: Clone + PartialEq + Send + Sync + 'static,
{
    use_form::<T, fn(&T) -> Result<(), FieldErrors>>(initial_values, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validation::ValidationCollector;

    #[test]
    fn submit_only_calls_on_valid_when_clean() {
        let owner = Owner::new();
        owner.set();

        let engine = use_form(
            "ab".to_string(),
            Some(|value: &String| {
                let mut v = ValidationCollector::new();
                v.check("value", value.len() >= 3, "too short");
                v.finish()
            }),
        );

        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_clone = hits.clone();
        engine
            .handle_submit
            .run(Callback::new(move |_value: String| {
                hits_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }));

        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(engine.form.get_field_error("value").is_some());
    }
}
