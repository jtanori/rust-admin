//! Validation primitives shared by generated and hand-written forms.

use std::collections::HashMap;

/// Field name → list of human-readable error messages.
pub type FieldErrors = HashMap<String, Vec<String>>;

pub trait FormValidator<T> {
    fn validate(&self, data: &T) -> Result<(), FieldErrors>;
}

impl<T, F> FormValidator<T> for F
where
    F: Fn(&T) -> Result<(), FieldErrors>,
{
    fn validate(&self, data: &T) -> Result<(), FieldErrors> {
        self(data)
    }
}

/// Accumulates field errors with a fluent API.
///
/// ```
/// use admin_forms::ValidationCollector;
///
/// let mut v = ValidationCollector::new();
/// v.check("name", !"Ada".trim().is_empty(), "Name is required");
/// assert!(v.finish().is_ok());
/// ```
#[derive(Default, Debug, Clone)]
pub struct ValidationCollector {
    errors: FieldErrors,
}

impl ValidationCollector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, field: &str, message: impl Into<String>) {
        self.errors
            .entry(field.to_string())
            .or_default()
            .push(message.into());
    }

    pub fn check(&mut self, field: &str, condition: bool, message: impl Into<String>) {
        if !condition {
            self.add(field, message);
        }
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    pub fn finish(self) -> Result<(), FieldErrors> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(self.errors)
        }
    }
}

/// Returns the first message for a field, if any.
pub fn first_error(errors: &FieldErrors, field: &str) -> Option<String> {
    errors.get(field).and_then(|list| list.first().cloned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_multiple_errors_per_field() {
        let mut v = ValidationCollector::new();
        v.check("email", false, "Email is required");
        v.check("email", false, "Email looks invalid");
        v.check("name", true, "never shown");

        let errors = v.finish().unwrap_err();
        assert_eq!(errors["email"].len(), 2);
        assert!(!errors.contains_key("name"));
    }

    #[test]
    fn closure_validators_implement_the_trait() {
        let validator = |value: &i32| {
            let mut v = ValidationCollector::new();
            v.check("value", *value > 0, "must be positive");
            v.finish()
        };

        assert!(validator.validate(&5).is_ok());
        assert!(validator.validate(&-1).is_err());
    }
}
