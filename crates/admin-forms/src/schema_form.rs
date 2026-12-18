//! Values, validation and coercion for the `admin_core::schema` JSON Schema
//! subset.
//!
//! The headless helpers here are shared by `<JsonSchemaForm />` in `admin-ui`
//! and can also be used by custom form hosts that only need schema-derived
//! validation.

use crate::validation::{FieldErrors, ValidationCollector};
use admin_core::{FieldWidget, JsonSchema, SchemaField};
use serde_json::{Number, Value};
use std::collections::BTreeMap;

/// Form values keyed by schema property name.
pub type SchemaFormValues = BTreeMap<String, Value>;

const MIN_I64_AS_F64: f64 = -9_223_372_036_854_775_808.0;
const MAX_I64_EXCLUSIVE_AS_F64: f64 = 9_223_372_036_854_775_808.0;

/// Seeds a form value map with schema defaults, a definite `false` for
/// boolean toggles without a default, and any caller-provided initial values.
pub fn initial_schema_values(
    schema: &JsonSchema,
    initial_values: Option<&SchemaFormValues>,
) -> SchemaFormValues {
    let mut values = SchemaFormValues::new();
    for field in schema.fields() {
        if let Some(default) = field.default {
            values.insert(field.key.clone(), default);
        }
        if matches!(field.widget, FieldWidget::Boolean) && !values.contains_key(&field.key) {
            values.insert(field.key.clone(), Value::Bool(false));
        }
    }
    if let Some(initial) = initial_values {
        for (key, value) in initial {
            values.insert(key.clone(), value.clone());
        }
    }
    values
}

/// Converts a stored value into the text shown by a controlled input.
pub fn value_as_input_string(values: &SchemaFormValues, key: &str) -> String {
    match values.get(key) {
        Some(Value::String(value)) => value.clone(),
        Some(Value::Number(value)) => value.to_string(),
        Some(Value::Bool(value)) => value.to_string(),
        _ => String::new(),
    }
}

/// Converts a stored value into the checked state of a boolean toggle.
pub fn value_as_bool(values: &SchemaFormValues, key: &str) -> bool {
    matches!(values.get(key), Some(Value::Bool(true)))
}

/// Converts a stored value into the list shown by a string-array input.
pub fn value_as_string_list(values: &SchemaFormValues, key: &str) -> Vec<String> {
    match values.get(key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// Validates form values against the schema's widgets and constraints.
pub fn validate_schema_values(
    schema: &JsonSchema,
    values: &SchemaFormValues,
) -> Result<(), FieldErrors> {
    let mut collector = ValidationCollector::new();
    for field in schema.fields() {
        validate_schema_field(&field, values.get(&field.key), &mut collector);
    }
    collector.finish()
}

/// Coerces valid form values into typed JSON values (numbers, booleans, ...).
///
/// Values that cannot be coerced are left untouched; callers should run
/// [`validate_schema_values`] first and only submit when it succeeds.
pub fn coerce_schema_values(schema: &JsonSchema, values: &SchemaFormValues) -> SchemaFormValues {
    let mut coerced = values.clone();
    for field in schema.fields() {
        let Some(current) = coerced.get(&field.key).cloned() else {
            continue;
        };
        if let Some(next) = coerce_field_value(&field, &current) {
            coerced.insert(field.key, next);
        }
    }
    coerced
}

fn validate_schema_field(
    field: &SchemaField,
    value: Option<&Value>,
    collector: &mut ValidationCollector,
) {
    let value = match value {
        None | Some(Value::Null) => {
            if field.required {
                collector.add(&field.key, "is required");
            }
            return;
        }
        Some(Value::String(text)) if field.required && text.trim().is_empty() => {
            collector.add(&field.key, "is required");
            return;
        }
        Some(value) => value,
    };

    match &field.widget {
        FieldWidget::Text | FieldWidget::Multiline | FieldWidget::Date => {
            let Some(text) = value.as_str() else {
                collector.add(&field.key, "must be text");
                return;
            };
            validate_string_length(field, text, collector);
        }
        FieldWidget::Select(options) => {
            let Some(text) = value.as_str() else {
                collector.add(&field.key, "must be one of the listed options");
                return;
            };
            if !options.iter().any(|option| option == text) {
                collector.add(
                    &field.key,
                    format!("must be one of: {}", options.join(", ")),
                );
                return;
            }
            validate_string_length(field, text, collector);
        }
        FieldWidget::Number { integer } => {
            if *integer {
                let Some(number) = value_as_integer(value) else {
                    if value_as_f64(value).is_some_and(f64::is_finite) {
                        collector.add(&field.key, "must be an integer");
                    } else {
                        collector.add(&field.key, "must be a number");
                    }
                    return;
                };
                if let Some(minimum) = field.minimum {
                    if integer_less_than(number, minimum) {
                        collector.add(&field.key, format!("must be at least {minimum}"));
                    }
                }
                if let Some(maximum) = field.maximum {
                    if integer_greater_than(number, maximum) {
                        collector.add(&field.key, format!("must be at most {maximum}"));
                    }
                }
                return;
            }
            let Some(number) = value_as_f64(value) else {
                collector.add(&field.key, "must be a number");
                return;
            };
            if !number.is_finite() {
                collector.add(&field.key, "must be a number");
                return;
            }
            if let Some(minimum) = field.minimum {
                if number < minimum {
                    collector.add(&field.key, format!("must be at least {minimum}"));
                }
            }
            if let Some(maximum) = field.maximum {
                if number > maximum {
                    collector.add(&field.key, format!("must be at most {maximum}"));
                }
            }
        }
        FieldWidget::Boolean => {
            if !matches!(value, Value::Bool(_)) {
                collector.add(&field.key, "must be true or false");
            }
        }
        FieldWidget::StringArray => match value {
            Value::Array(items) => {
                if field.required && items.is_empty() {
                    collector.add(&field.key, "is required");
                } else if items.iter().any(|item| !item.is_string()) {
                    collector.add(&field.key, "must be a list of text values");
                }
            }
            _ => collector.add(&field.key, "must be a list of text values"),
        },
    }
}

fn validate_string_length(field: &SchemaField, text: &str, collector: &mut ValidationCollector) {
    let length = text.chars().count();
    if let Some(minimum) = field.min_length {
        if length < minimum {
            collector.add(&field.key, format!("must be at least {minimum} characters"));
        }
    }
    if let Some(maximum) = field.max_length {
        if length > maximum {
            collector.add(&field.key, format!("must be at most {maximum} characters"));
        }
    }
}

fn value_as_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn value_as_integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().and_then(|value| i64::try_from(value).ok()))
            .or_else(|| number.as_f64().and_then(float_to_i64)),
        Value::String(text) => parse_i64_exact(text),
        _ => None,
    }
}

fn float_to_i64(number: f64) -> Option<i64> {
    if number.is_finite()
        && number.fract() == 0.0
        && (MIN_I64_AS_F64..MAX_I64_EXCLUSIVE_AS_F64).contains(&number)
    {
        Some(number as i64)
    } else {
        None
    }
}

/// Parses an integer written in decimal or exponent form without rounding
/// through `f64`, so values beyond 2^53 stay exact and fractions are rejected.
fn parse_i64_exact(raw: &str) -> Option<i64> {
    let text = raw.trim();
    if let Ok(value) = text.parse::<i64>() {
        return Some(value);
    }
    let (negative, body) = match text.as_bytes().first()? {
        b'+' => (false, &text[1..]),
        b'-' => (true, &text[1..]),
        _ => (false, text),
    };
    if body.is_empty() {
        return None;
    }
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(index) => {
            let exponent_text = &body[index + 1..];
            if exponent_text.is_empty() || exponent_text.contains(['e', 'E']) {
                return None;
            }
            let exponent = exponent_text.parse::<i32>().ok()?;
            (&body[..index], exponent)
        }
        None => (body, 0),
    };

    let mut digits = String::new();
    let mut fraction_len: i64 = 0;
    let mut seen_dot = false;
    let mut seen_digit = false;
    for ch in mantissa.chars() {
        match ch {
            '0'..='9' => {
                seen_digit = true;
                digits.push(ch);
                if seen_dot {
                    fraction_len = fraction_len.checked_add(1)?;
                }
            }
            '.' if !seen_dot => seen_dot = true,
            _ => return None,
        }
    }
    if !seen_digit {
        return None;
    }

    let mut digits = digits.trim_start_matches('0').to_string();
    if digits.is_empty() {
        return Some(0);
    }
    let mut shift = i64::from(exponent).checked_sub(fraction_len)?;
    while shift < 0 {
        match digits.pop() {
            Some('0') => shift += 1,
            Some(_) => return None,
            None => return Some(0),
        }
    }
    if digits.is_empty() {
        return Some(0);
    }
    if shift > 19 || digits.len() as i64 + shift > 20 {
        return None;
    }
    digits.reserve(shift as usize);
    for _ in 0..shift {
        digits.push('0');
    }
    let magnitude = digits.parse::<u128>().ok()?;
    if negative {
        if magnitude == (i64::MAX as u128) + 1 {
            Some(i64::MIN)
        } else if magnitude <= i64::MAX as u128 {
            Some(-(magnitude as i64))
        } else {
            None
        }
    } else if magnitude <= i64::MAX as u128 {
        Some(magnitude as i64)
    } else {
        None
    }
}

fn integer_less_than(value: i64, bound: f64) -> bool {
    if !bound.is_finite() {
        return bound.is_sign_positive();
    }
    if bound.fract() == 0.0 && (MIN_I64_AS_F64..MAX_I64_EXCLUSIVE_AS_F64).contains(&bound) {
        value < bound as i64
    } else {
        (value as f64) < bound
    }
}

fn integer_greater_than(value: i64, bound: f64) -> bool {
    if !bound.is_finite() {
        return bound.is_sign_negative();
    }
    if bound.fract() == 0.0 && (MIN_I64_AS_F64..MAX_I64_EXCLUSIVE_AS_F64).contains(&bound) {
        value > bound as i64
    } else {
        (value as f64) > bound
    }
}

fn coerce_field_value(field: &SchemaField, value: &Value) -> Option<Value> {
    match &field.widget {
        FieldWidget::Number { integer: true } => coerce_integer(value),
        FieldWidget::Number { integer: false } => coerce_number(value),
        FieldWidget::Boolean => match value {
            Value::Bool(_) => Some(value.clone()),
            Value::String(text) if text.eq_ignore_ascii_case("true") => Some(Value::Bool(true)),
            Value::String(text) if text.eq_ignore_ascii_case("false") => Some(Value::Bool(false)),
            _ => None,
        },
        FieldWidget::StringArray => match value {
            Value::Array(items) if items.iter().all(Value::is_string) => Some(value.clone()),
            _ => None,
        },
        FieldWidget::Text | FieldWidget::Multiline | FieldWidget::Date | FieldWidget::Select(_) => {
            match value {
                Value::String(_) => Some(value.clone()),
                Value::Number(number) => Some(Value::String(number.to_string())),
                Value::Bool(boolean) => Some(Value::String(boolean.to_string())),
                _ => None,
            }
        }
    }
}

fn coerce_integer(value: &Value) -> Option<Value> {
    value_as_integer(value).map(|number| Value::Number(Number::from(number)))
}

fn coerce_number(value: &Value) -> Option<Value> {
    match value {
        Value::Number(_) => Some(value.clone()),
        Value::String(text) => {
            let parsed = text.trim().parse::<f64>().ok()?;
            if !parsed.is_finite() {
                return None;
            }
            Number::from_f64(parsed).map(Value::Number)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::parse_schema;
    use serde_json::json;

    const SCHEMA: &str = r#"{
        "required": ["name", "age", "status", "active", "tags"],
        "properties": {
            "name": { "type": "string", "minLength": 3, "maxLength": 5 },
            "age": { "type": "integer", "minimum": 0, "maximum": 120 },
            "score": { "type": "number", "minimum": 0.5, "maximum": 1.5 },
            "status": { "enum": ["Active", "Pending"], "default": "Pending" },
            "active": { "type": "boolean" },
            "tags": { "type": "array", "default": ["starter"] }
        }
    }"#;

    fn valid_values() -> SchemaFormValues {
        BTreeMap::from([
            ("name".to_string(), json!("Ada")),
            ("age".to_string(), json!("42")),
            ("score".to_string(), json!("1.25")),
            ("status".to_string(), json!("Active")),
            ("active".to_string(), json!(true)),
            ("tags".to_string(), json!(["starter"])),
        ])
    }

    #[test]
    fn initial_values_include_defaults_and_override_them() {
        let schema = parse_schema(SCHEMA).unwrap();
        let initial = BTreeMap::from([("name".to_string(), json!("Grace"))]);
        let values = initial_schema_values(&schema, Some(&initial));

        assert_eq!(values["name"], json!("Grace"));
        assert_eq!(values["status"], json!("Pending"));
        assert_eq!(values["active"], json!(false));
        assert_eq!(values["tags"], json!(["starter"]));
        assert!(!values.contains_key("age"));
    }

    #[test]
    fn valid_values_pass_and_are_coerced_to_typed_json() {
        let schema = parse_schema(SCHEMA).unwrap();
        let values = valid_values();
        assert!(validate_schema_values(&schema, &values).is_ok());

        let coerced = coerce_schema_values(&schema, &values);
        assert_eq!(coerced["age"], json!(42));
        assert_eq!(coerced["score"], json!(1.25));
        assert_eq!(coerced["active"], json!(true));
    }

    #[test]
    fn required_and_length_constraints_are_enforced() {
        let schema = parse_schema(SCHEMA).unwrap();
        let mut values = valid_values();
        values.insert("name".to_string(), json!("Al"));
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert!(errors["name"][0].contains("at least 3 characters"));

        values.insert("name".to_string(), json!("Alexander"));
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert!(errors["name"][0].contains("at most 5 characters"));

        values.remove("name");
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert!(errors["name"][0].contains("is required"));

        values.insert("name".to_string(), json!("   "));
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert!(errors["name"][0].contains("is required"));
    }

    #[test]
    fn numeric_constraints_reject_non_numbers_fractions_and_bounds() {
        let schema = parse_schema(SCHEMA).unwrap();
        let mut values = valid_values();

        values.insert("age".to_string(), json!("not-a-number"));
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert_eq!(errors["age"][0], "must be a number");

        values.insert("age".to_string(), json!("1.5"));
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert_eq!(errors["age"][0], "must be an integer");

        values.insert("age".to_string(), json!("-1"));
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert!(errors["age"][0].contains("at least 0"));

        values.insert("age".to_string(), json!("121"));
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert!(errors["age"][0].contains("at most 120"));

        values.insert("age".to_string(), json!("42"));
        values.insert("score".to_string(), json!("0.25"));
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert!(errors["score"][0].contains("at least 0.5"));

        values.insert("score".to_string(), json!("NaN"));
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert_eq!(errors["score"][0], "must be a number");
    }

    #[test]
    fn enum_boolean_and_array_values_are_validated() {
        let schema = parse_schema(SCHEMA).unwrap();
        let mut values = valid_values();

        values.insert("status".to_string(), json!("Archived"));
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert!(errors["status"][0].contains("must be one of"));

        values.insert("status".to_string(), json!("Active"));
        values.insert("active".to_string(), json!("yes"));
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert_eq!(errors["active"][0], "must be true or false");

        values.insert("active".to_string(), json!(true));
        values.insert("tags".to_string(), json!(["ok", 3]));
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert_eq!(errors["tags"][0], "must be a list of text values");

        values.insert("tags".to_string(), json!([]));
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert_eq!(errors["tags"][0], "is required");
    }

    #[test]
    fn integer_validation_and_coercion_are_exact_beyond_f64_precision() {
        let schema = parse_schema(r#"{"properties":{"id":{"type":"integer"}}}"#).unwrap();
        let mut values = BTreeMap::from([("id".to_string(), json!("9007199254740993.0"))]);
        assert!(validate_schema_values(&schema, &values).is_ok());
        assert_eq!(
            coerce_schema_values(&schema, &values)["id"],
            json!(9_007_199_254_740_993_i64)
        );

        values.insert("id".to_string(), json!("9223372036854775807"));
        assert!(validate_schema_values(&schema, &values).is_ok());
        assert_eq!(
            coerce_schema_values(&schema, &values)["id"],
            json!(i64::MAX)
        );

        values.insert("id".to_string(), json!("-9223372036854775808"));
        assert!(validate_schema_values(&schema, &values).is_ok());
        assert_eq!(
            coerce_schema_values(&schema, &values)["id"],
            json!(i64::MIN)
        );

        values.insert("id".to_string(), json!("1e3"));
        assert_eq!(coerce_schema_values(&schema, &values)["id"], json!(1000));

        values.insert("id".to_string(), json!("9007199254740993.5"));
        assert_eq!(
            validate_schema_values(&schema, &values).unwrap_err()["id"][0],
            "must be an integer"
        );

        values.insert("id".to_string(), json!("9223372036854775808"));
        assert!(validate_schema_values(&schema, &values).is_err());
    }

    #[test]
    fn integer_bounds_compare_exactly_without_f64_rounding() {
        let schema =
            parse_schema(r#"{"properties":{"id":{"type":"integer","maximum":9007199254740992}}}"#)
                .unwrap();
        let values = BTreeMap::from([("id".to_string(), json!("9007199254740993"))]);
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert!(errors["id"][0].contains("at most"));
    }

    #[test]
    fn optional_whitespace_strings_are_still_validated() {
        let schema =
            parse_schema(r#"{"properties":{"nickname":{"type":"string","minLength":3}}}"#).unwrap();
        let values = BTreeMap::from([("nickname".to_string(), json!(" "))]);
        let errors = validate_schema_values(&schema, &values).unwrap_err();
        assert!(errors["nickname"][0].contains("at least 3 characters"));
    }

    #[test]
    fn input_helpers_convert_stored_values_for_controls() {
        let values = BTreeMap::from([
            ("text".to_string(), json!("hello")),
            ("number".to_string(), json!(12)),
            ("flag".to_string(), json!(true)),
            ("list".to_string(), json!(["a", "b"])),
        ]);
        assert_eq!(value_as_input_string(&values, "text"), "hello");
        assert_eq!(value_as_input_string(&values, "number"), "12");
        assert_eq!(value_as_input_string(&values, "missing"), "");
        assert!(value_as_bool(&values, "flag"));
        assert!(!value_as_bool(&values, "missing"));
        assert_eq!(value_as_string_list(&values, "list"), vec!["a", "b"]);
        assert!(value_as_string_list(&values, "missing").is_empty());
    }
}
