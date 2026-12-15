//! A documented subset of JSON Schema, turned into form field descriptions.
//!
//! The point is not to implement JSON Schema. It is to accept the part that maps
//! onto this framework's inputs and to **refuse** the rest loudly: `oneOf`,
//! `$ref`, `allOf` and friends are reported as unsupported keywords rather than
//! silently dropped, because a form that quietly ignores half a schema is worse
//! than one that says it cannot render it.
//!
//! Supported: object `properties`, `required`, and per-property `type`
//! (`string`, `number`, `integer`, `boolean`, `array` of strings), `enum`,
//! `format` (`date`), `description`, `minLength`, `maxLength`, `minimum`,
//! `maximum`, `default`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Keywords this generator deliberately does not interpret.
pub const UNSUPPORTED_KEYWORDS: [&str; 8] = [
    "oneOf",
    "anyOf",
    "allOf",
    "$ref",
    "if",
    "then",
    "else",
    "patternProperties",
];

#[derive(Debug, Clone, PartialEq)]
pub struct SchemaError {
    pub message: String,
}

impl std::fmt::Display for SchemaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for SchemaError {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchemaProperty {
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(rename = "enum", default)]
    pub values: Vec<String>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(rename = "minLength", default)]
    pub min_length: Option<usize>,
    #[serde(rename = "maxLength", default)]
    pub max_length: Option<usize>,
    #[serde(default)]
    pub minimum: Option<f64>,
    #[serde(default)]
    pub maximum: Option<f64>,
    #[serde(default)]
    pub default: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonSchema {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub required: Vec<String>,
    #[serde(default)]
    pub properties: BTreeMap<String, SchemaProperty>,
    /// Keywords found in the document that this subset does not implement.
    #[serde(skip)]
    pub unsupported: Vec<String>,
}

/// The input a property maps to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldWidget {
    Text,
    Multiline,
    Number { integer: bool },
    Boolean,
    Select(Vec<String>),
    Date,
    StringArray,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SchemaField {
    pub key: String,
    pub label: String,
    pub widget: FieldWidget,
    pub required: bool,
    pub description: Option<String>,
    pub default: Option<Value>,
}

/// Parses the supported subset. A document that is not a JSON object, or whose
/// `properties` is not an object, is an error.
pub fn parse_schema(raw: &str) -> Result<JsonSchema, SchemaError> {
    let value: Value = serde_json::from_str(raw).map_err(|error| SchemaError {
        message: format!("invalid JSON: {error}"),
    })?;
    let object = value.as_object().ok_or_else(|| SchemaError {
        message: "the document must be a JSON object".to_string(),
    })?;

    let mut schema: JsonSchema = serde_json::from_value(value.clone()).map_err(|error| {
        SchemaError {
            message: format!("not a supported object schema: {error}"),
        }
    })?;

    schema.unsupported = collect_unsupported(object);
    Ok(schema)
}

impl JsonSchema {
    /// Field descriptions in a stable (alphabetical) order.
    pub fn fields(&self) -> Vec<SchemaField> {
        self.properties
            .iter()
            .map(|(key, property)| {
                let widget = widget_for(property);
                let label = property
                    .description
                    .clone()
                    .filter(|description| description.chars().count() <= 40)
                    .unwrap_or_else(|| humanise(key));
                SchemaField {
                    key: key.clone(),
                    label,
                    widget,
                    required: self.required.iter().any(|candidate| candidate == key),
                    description: property.description.clone(),
                    default: property.default.clone(),
                }
            })
            .collect()
    }

    /// Properties that reference a missing definition or use unsupported
    /// keywords. The caller should refuse to render rather than drop them.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if !self.unsupported.is_empty() {
            problems.push(format!(
                "unsupported keyword(s): {}",
                self.unsupported.join(", ")
            ));
        }
        for key in &self.required {
            if !self.properties.contains_key(key) {
                problems.push(format!("required property '{key}' is not declared"));
            }
        }
        problems
    }
}

fn collect_unsupported(object: &serde_json::Map<String, Value>) -> Vec<String> {
    let mut found = Vec::new();
    for keyword in UNSUPPORTED_KEYWORDS {
        if object.contains_key(keyword) {
            found.push(keyword.to_string());
        }
    }
    for property in object
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|properties| properties.values())
    {
        if let Some(object) = property.as_object() {
            for keyword in UNSUPPORTED_KEYWORDS {
                if object.contains_key(keyword) {
                    let token = format!("properties.*.{keyword}");
                    if !found.contains(&token) {
                        found.push(token);
                    }
                }
            }
        }
    }
    found
}

fn widget_for(property: &SchemaProperty) -> FieldWidget {
    if !property.values.is_empty() {
        return FieldWidget::Select(property.values.clone());
    }
    match property.kind.as_deref() {
        Some("integer") => FieldWidget::Number { integer: true },
        Some("number") => FieldWidget::Number { integer: false },
        Some("boolean") => FieldWidget::Boolean,
        Some("array") => FieldWidget::StringArray,
        Some("string") if property.format.as_deref() == Some("date") => FieldWidget::Date,
        Some("string") if property.max_length.is_some_and(|max| max > 255) => {
            FieldWidget::Multiline
        }
        _ => FieldWidget::Text,
    }
}

fn humanise(key: &str) -> String {
    let mut out = String::new();
    for (index, ch) in key.chars().enumerate() {
        if ch == '_' || ch == '-' {
            out.push(' ');
        } else if index == 0 {
            out.extend(ch.to_uppercase());
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCUMENT: &str = r#"{
        "title": "Customer",
        "required": ["name", "email"],
        "properties": {
            "name": { "type": "string", "description": "Full name" },
            "email": { "type": "string" },
            "age": { "type": "integer", "minimum": 0, "maximum": 130 },
            "balance": { "type": "number" },
            "active": { "type": "boolean", "default": true },
            "born_on": { "type": "string", "format": "date" },
            "status": { "enum": ["Active", "Pending"] },
            "tags": { "type": "array" },
            "bio": { "type": "string", "maxLength": 2000 }
        }
    }"#;

    #[test]
    fn maps_types_to_widgets() {
        let schema = parse_schema(DOCUMENT).unwrap();
        let widgets: BTreeMap<String, FieldWidget> = schema
            .fields()
            .into_iter()
            .map(|field| (field.key, field.widget))
            .collect();
        assert_eq!(widgets["name"], FieldWidget::Text);
        assert_eq!(widgets["age"], FieldWidget::Number { integer: true });
        assert_eq!(widgets["balance"], FieldWidget::Number { integer: false });
        assert_eq!(widgets["active"], FieldWidget::Boolean);
        assert_eq!(widgets["born_on"], FieldWidget::Date);
        assert_eq!(
            widgets["status"],
            FieldWidget::Select(vec!["Active".to_string(), "Pending".to_string()])
        );
        assert_eq!(widgets["tags"], FieldWidget::StringArray);
        assert_eq!(widgets["bio"], FieldWidget::Multiline);
    }

    #[test]
    fn required_and_labels_come_from_the_document() {
        let schema = parse_schema(DOCUMENT).unwrap();
        let fields = schema.fields();
        let name = fields.iter().find(|field| field.key == "name").unwrap();
        assert!(name.required);
        assert_eq!(name.label, "Full name");
        let age = fields.iter().find(|field| field.key == "age").unwrap();
        assert!(!age.required);
        assert_eq!(age.label, "Age");
        assert!(schema.problems().is_empty());
    }

    #[test]
    fn defaults_survive_parsing() {
        let schema = parse_schema(DOCUMENT).unwrap();
        let active = schema
            .fields()
            .into_iter()
            .find(|field| field.key == "active")
            .unwrap();
        assert_eq!(active.default, Some(Value::Bool(true)));
    }

    #[test]
    fn unsupported_keywords_are_reported_not_ignored() {
        let raw = r##"{
            "oneOf": [{ "type": "string" }, { "type": "number" }],
            "properties": {
                "id": { "$ref": "#/definitions/id" }
            }
        }"##;
        let schema = parse_schema(raw).unwrap();
        let problems = schema.problems();
        assert!(problems.iter().any(|problem| problem.contains("oneOf")));
        assert!(problems.iter().any(|problem| problem.contains("$ref")));
    }

    #[test]
    fn required_without_a_property_is_a_problem() {
        let raw = r#"{ "required": ["ghost"], "properties": {} }"#;
        let schema = parse_schema(raw).unwrap();
        assert!(schema
            .problems()
            .iter()
            .any(|problem| problem.contains("ghost")));
    }

    #[test]
    fn non_objects_are_rejected() {
        assert!(parse_schema("[1, 2, 3]").is_err());
        assert!(parse_schema("not json").is_err());
        let empty = parse_schema("{}").unwrap();
        assert!(empty.fields().is_empty());
    }

    #[test]
    fn field_order_is_stable() {
        let schema = parse_schema(DOCUMENT).unwrap();
        let keys: Vec<String> = schema.fields().into_iter().map(|field| field.key).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
    }
}
