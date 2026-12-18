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
//! `format` (`date`), `title`, `description`, `minLength`, `maxLength`,
//! `minimum`, `maximum`, `default`. Unsupported property types or non-string
//! `enum` values are reported in [`JsonSchema::problems`] rather than falling
//! back silently.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Property types this generator understands.
pub const SUPPORTED_TYPES: [&str; 5] = ["string", "number", "integer", "boolean", "array"];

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

const EXTRA_PROBLEMS_KEY: &str = "x-rust-admin-problems";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchemaProperty {
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(rename = "enum", default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(rename = "minLength", default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<usize>,
    #[serde(rename = "maxLength", default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximum: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JsonSchema {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required: Vec<String>,
    #[serde(default)]
    pub properties: BTreeMap<String, SchemaProperty>,
    /// Keywords found in the document that this subset does not implement.
    #[serde(skip)]
    pub unsupported: Vec<String>,
    /// Structural schema errors (unsupported `type`, non-string `enum`, ...).
    #[serde(
        rename = "x-rust-admin-problems",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    extra_problems: Vec<String>,
}

impl<'de> Deserialize<'de> for JsonSchema {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        schema_from_value(value).map_err(<D::Error as serde::de::Error>::custom)
    }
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
    pub title: Option<String>,
    pub label: String,
    pub widget: FieldWidget,
    pub required: bool,
    pub description: Option<String>,
    pub default: Option<Value>,
    pub min_length: Option<usize>,
    pub max_length: Option<usize>,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct RawJsonSchema {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    required: Vec<String>,
    #[serde(default)]
    properties: BTreeMap<String, RawSchemaProperty>,
}

#[derive(Debug, Deserialize)]
struct RawSchemaProperty {
    #[serde(
        rename = "type",
        default,
        deserialize_with = "deserialize_present_value"
    )]
    kind: Option<Value>,
    #[serde(
        rename = "enum",
        default,
        deserialize_with = "deserialize_present_value"
    )]
    values: Option<Value>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(rename = "minLength", default)]
    min_length: Option<usize>,
    #[serde(rename = "maxLength", default)]
    max_length: Option<usize>,
    #[serde(default)]
    minimum: Option<f64>,
    #[serde(default)]
    maximum: Option<f64>,
    #[serde(default)]
    default: Option<Value>,
    #[serde(default, deserialize_with = "deserialize_present_value")]
    items: Option<Value>,
}

fn deserialize_present_value<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

fn validate_array_items(key: &str, items: &Value, problems: &mut Vec<String>) {
    match items {
        Value::Object(items) => match items.get("type") {
            Some(Value::String(kind)) if kind == "string" => {}
            Some(Value::String(kind)) => problems.push(format!(
                "property '{key}' has unsupported array item type '{kind}'"
            )),
            Some(_) => problems.push(format!("property '{key}' has a non-string array item type")),
            None => problems.push(format!(
                "property '{key}' has an unsupported array item schema"
            )),
        },
        _ => problems.push(format!(
            "property '{key}' has an unsupported array item schema"
        )),
    }
}

impl RawSchemaProperty {
    fn into_property(self, key: &str, problems: &mut Vec<String>) -> SchemaProperty {
        let kind = match self.kind {
            Some(Value::String(kind)) => {
                if !SUPPORTED_TYPES.contains(&kind.as_str()) {
                    problems.push(format!("property '{key}' has unsupported type '{kind}'"));
                }
                Some(kind)
            }
            Some(_) => {
                problems.push(format!("property '{key}' has a non-string type"));
                None
            }
            None => None,
        };

        if kind.as_deref() == Some("array") {
            if let Some(items) = &self.items {
                validate_array_items(key, items, problems);
            }
        }

        let values = match self.values {
            Some(Value::Array(items)) => {
                let mut values = Vec::with_capacity(items.len());
                let mut has_non_string = false;
                for item in items {
                    match item {
                        Value::String(value) => values.push(value),
                        _ => has_non_string = true,
                    }
                }
                if has_non_string {
                    problems.push(format!("property '{key}' enum values must be strings"));
                }
                values
            }
            Some(_) => {
                problems.push(format!("property '{key}' enum must be an array of strings"));
                Vec::new()
            }
            None => Vec::new(),
        };

        SchemaProperty {
            kind,
            values,
            title: self.title,
            format: self.format,
            description: self.description,
            min_length: self.min_length,
            max_length: self.max_length,
            minimum: self.minimum,
            maximum: self.maximum,
            default: self.default,
        }
    }
}

/// Parses the supported subset. A document that is not a JSON object, or whose
/// `properties` is not an object, is an error.
pub fn parse_schema(raw: &str) -> Result<JsonSchema, SchemaError> {
    let value: Value = serde_json::from_str(raw).map_err(|error| SchemaError {
        message: format!("invalid JSON: {error}"),
    })?;
    schema_from_value(value)
}

fn schema_from_value(value: Value) -> Result<JsonSchema, SchemaError> {
    let object = value.as_object().ok_or_else(|| SchemaError {
        message: "the document must be a JSON object".to_string(),
    })?;
    let stored_problems = object
        .get(EXTRA_PROBLEMS_KEY)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let raw: RawJsonSchema =
        serde_json::from_value(value.clone()).map_err(|error| SchemaError {
            message: format!("not a supported object schema: {error}"),
        })?;

    let mut extra_problems = Vec::new();
    let properties = raw
        .properties
        .into_iter()
        .map(|(key, property)| {
            let converted = property.into_property(&key, &mut extra_problems);
            (key, converted)
        })
        .collect();
    extra_problems.extend(stored_problems);
    extra_problems.sort();
    extra_problems.dedup();

    Ok(JsonSchema {
        title: raw.title,
        description: raw.description,
        required: raw.required,
        properties,
        unsupported: collect_unsupported(object),
        extra_problems,
    })
}

impl JsonSchema {
    /// Field descriptions in a stable (alphabetical) order.
    pub fn fields(&self) -> Vec<SchemaField> {
        self.properties
            .iter()
            .map(|(key, property)| {
                let widget = widget_for(property);
                let label = property
                    .title
                    .clone()
                    .or_else(|| {
                        property
                            .description
                            .clone()
                            .filter(|description| description.chars().count() <= 40)
                    })
                    .unwrap_or_else(|| humanise(key));
                SchemaField {
                    key: key.clone(),
                    title: property.title.clone(),
                    label,
                    widget,
                    required: self.required.iter().any(|candidate| candidate == key),
                    description: property.description.clone(),
                    default: property.default.clone(),
                    min_length: property.min_length,
                    max_length: property.max_length,
                    minimum: property.minimum,
                    maximum: property.maximum,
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
        problems.extend(self.extra_problems.iter().cloned());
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
    scan_unsupported(object, "", &mut found);
    found
}

fn scan_unsupported(object: &serde_json::Map<String, Value>, path: &str, found: &mut Vec<String>) {
    for keyword in UNSUPPORTED_KEYWORDS {
        if object.contains_key(keyword) {
            let token = join_schema_path(path, keyword);
            if !found.contains(&token) {
                found.push(token);
            }
        }
    }

    if let Some(properties) = object.get("properties").and_then(Value::as_object) {
        for (name, property) in properties {
            if let Some(child) = property.as_object() {
                let child_path = join_schema_path(path, &format!("properties.{name}"));
                scan_unsupported(child, &child_path, found);
            }
        }
    }

    if let Some(items) = object.get("items") {
        match items {
            Value::Object(child) => {
                scan_unsupported(child, &join_schema_path(path, "items"), found);
            }
            Value::Array(entries) => {
                for (index, entry) in entries.iter().enumerate() {
                    if let Some(child) = entry.as_object() {
                        scan_unsupported(
                            child,
                            &join_schema_path(path, &format!("items[{index}]")),
                            found,
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

fn join_schema_path(path: &str, segment: &str) -> String {
    if path.is_empty() {
        segment.to_string()
    } else {
        format!("{path}.{segment}")
    }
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

    #[test]
    fn constraints_and_title_survive_conversion() {
        let raw = r#"{
            "properties": {
                "nickname": {
                    "type": "string",
                    "title": "Nickname",
                    "description": "Shown on your profile",
                    "minLength": 2,
                    "maxLength": 12
                },
                "age": { "type": "integer", "minimum": 0, "maximum": 130 }
            }
        }"#;
        let schema = parse_schema(raw).unwrap();
        let fields = schema.fields();
        let nickname = fields.iter().find(|field| field.key == "nickname").unwrap();
        assert_eq!(nickname.title.as_deref(), Some("Nickname"));
        assert_eq!(nickname.label, "Nickname");
        assert_eq!(nickname.min_length, Some(2));
        assert_eq!(nickname.max_length, Some(12));

        let age = fields.iter().find(|field| field.key == "age").unwrap();
        assert_eq!(age.minimum, Some(0.0));
        assert_eq!(age.maximum, Some(130.0));
    }

    #[test]
    fn nested_properties_and_items_are_scanned_for_unsupported_keywords() {
        let raw = r##"{
            "properties": {
                "address": {
                    "type": "object",
                    "properties": {
                        "street": { "oneOf": [{ "type": "string" }] }
                    }
                },
                "tags": {
                    "type": "array",
                    "items": { "$ref": "#/definitions/tag" }
                }
            }
        }"##;
        let schema = parse_schema(raw).unwrap();
        let problems = schema.problems();
        assert!(problems
            .iter()
            .any(|problem| problem.contains("properties.address.properties.street.oneOf")));
        assert!(problems
            .iter()
            .any(|problem| problem.contains("properties.tags.items.$ref")));
    }

    #[test]
    fn unsupported_types_and_non_string_enums_are_reported() {
        let raw = r#"{
            "properties": {
                "payload": { "type": "object" },
                "status": { "enum": ["Active", 1] },
                "nullable": { "type": ["string", "null"] },
                "nothing": { "type": null }
            }
        }"#;
        let schema = parse_schema(raw).unwrap();
        let problems = schema.problems();
        assert!(problems
            .iter()
            .any(|problem| problem.contains("property 'payload' has unsupported type 'object'")));
        assert!(problems
            .iter()
            .any(|problem| problem.contains("property 'status' enum values must be strings")));
        assert!(problems
            .iter()
            .any(|problem| problem.contains("property 'nullable' has a non-string type")));
        assert!(problems
            .iter()
            .any(|problem| problem.contains("property 'nothing' has a non-string type")));
    }

    #[test]
    fn serde_deserialization_runs_the_same_structural_checks() {
        let raw = r#"{
            "properties": {
                "payload": { "type": "object" },
                "nothing": { "type": null }
            }
        }"#;
        let schema: JsonSchema = serde_json::from_str(raw).unwrap();
        let problems = schema.problems();
        assert!(problems
            .iter()
            .any(|problem| problem.contains("property 'payload' has unsupported type 'object'")));
        assert!(problems
            .iter()
            .any(|problem| problem.contains("property 'nothing' has a non-string type")));
    }

    #[test]
    fn serde_round_trip_preserves_refusal_diagnostics() {
        let raw = r#"{
            "properties": {
                "payload": { "type": "object" },
                "status": { "enum": ["Active", 1] },
                "nullable": { "type": ["string", "null"] },
                "rows": { "type": "array", "items": { "type": "object" } }
            }
        }"#;
        let schema = parse_schema(raw).unwrap();
        let serialized = serde_json::to_value(&schema).unwrap();
        let round_tripped: JsonSchema = serde_json::from_value(serialized).unwrap();
        assert_eq!(round_tripped.problems(), schema.problems());

        let valid = parse_schema(DOCUMENT).unwrap();
        let round_tripped_valid: JsonSchema =
            serde_json::from_value(serde_json::to_value(&valid).unwrap()).unwrap();
        assert!(round_tripped_valid.problems().is_empty());
    }

    #[test]
    fn unsupported_array_item_schemas_are_reported() {
        let raw = r#"{
            "properties": {
                "rows": { "type": "array", "items": { "type": "object" } },
                "tags": { "type": "array", "items": { "type": "string" } },
                "loose": { "type": "array", "items": {} },
                "tuple": { "type": "array" }
            }
        }"#;
        let schema = parse_schema(raw).unwrap();
        let problems = schema.problems();
        assert!(problems
            .iter()
            .any(|problem| problem
                .contains("property 'rows' has unsupported array item type 'object'")));
        assert!(problems.iter().any(
            |problem| problem.contains("property 'loose' has an unsupported array item schema")
        ));
        assert!(!problems.iter().any(|problem| problem.contains("'tags'")));
        assert!(!problems.iter().any(|problem| problem.contains("'tuple'")));
    }
}
