//! CLI syntax parsing: field descriptors → `ResourceSpec`.

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum FieldType {
    U64,
    F64,
    String,
    Bool,
    Select(Vec<String>),
}

impl FieldType {
    pub fn to_rust_type(&self) -> &'static str {
        match self {
            FieldType::U64 => "u64",
            FieldType::F64 => "f64",
            FieldType::Bool => "bool",
            FieldType::String | FieldType::Select(_) => "String",
        }
    }

    pub fn default_expression(&self) -> String {
        match self {
            FieldType::U64 => "0".to_string(),
            FieldType::F64 => "0.0".to_string(),
            FieldType::Bool => "false".to_string(),
            FieldType::String => "String::new()".to_string(),
            FieldType::Select(options) => match options.first() {
                Some(first) => format!("\"{first}\".to_string()"),
                None => "String::new()".to_string(),
            },
        }
    }
}

impl fmt::Display for FieldType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FieldType::U64 => write!(formatter, "u64"),
            FieldType::F64 => write!(formatter, "f64"),
            FieldType::String => write!(formatter, "string"),
            FieldType::Bool => write!(formatter, "bool"),
            FieldType::Select(options) => write!(formatter, "select({})", options.join(",")),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDef {
    pub name: String,
    pub field_type: FieldType,
    pub is_id: bool,
    pub is_required: bool,
    pub is_searchable: bool,
    pub is_sortable: bool,
    pub is_readonly: bool,
    pub min_length: Option<usize>,
}

/// Splits on `separator` while ignoring separators inside parentheses.
fn split_top_level(input: &str, separator: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;

    for ch in input.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth -= 1;
                current.push(ch);
            }
            c if c == separator && depth == 0 => {
                parts.push(current.clone());
                current.clear();
            }
            c => current.push(c),
        }
    }

    if !current.trim().is_empty() {
        parts.push(current);
    }

    parts
}

fn parse_select(raw: &str) -> Option<Vec<String>> {
    let lower = raw.to_lowercase();
    if !lower.starts_with("select(") || !raw.ends_with(')') {
        return None;
    }

    Some(
        raw[7..raw.len() - 1]
            .split(',')
            .map(str::trim)
            .filter(|option| !option.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

impl FieldDef {
    /// Parses `name:type[:flag][:min_length=N][:select(A,B)]`.
    pub fn parse(input: &str) -> Result<Self, String> {
        let parts = split_top_level(input, ':');
        let Some(raw_name) = parts.first().map(|part| part.trim()) else {
            return Err("Field definition cannot be empty".to_string());
        };
        if raw_name.is_empty() {
            return Err("Field definition cannot be empty".to_string());
        }

        let name = heck::ToSnakeCase::to_snake_case(raw_name);
        let raw_type = parts.get(1).map(|part| part.trim()).unwrap_or("string");

        let mut field_type = parse_select(raw_type).map_or_else(
            || match raw_type.to_lowercase().as_str() {
                "u64" | "id" | "int" | "integer" => FieldType::U64,
                "f64" | "float" | "number" | "money" => FieldType::F64,
                "bool" | "boolean" => FieldType::Bool,
                _ => FieldType::String,
            },
            FieldType::Select,
        );

        let mut is_id = name == "id" || raw_type == "id";
        let mut is_required = false;
        let mut is_searchable = false;
        let mut is_sortable = false;
        let mut is_readonly = is_id;
        let mut min_length = None;

        for flag in parts.iter().skip(2) {
            let flag = flag.trim();
            match flag {
                "id" => {
                    is_id = true;
                    is_readonly = true;
                }
                "required" => is_required = true,
                "searchable" => is_searchable = true,
                "sortable" => is_sortable = true,
                "readonly" => is_readonly = true,
                other => {
                    if let Some(value) = other.strip_prefix("min_length=") {
                        if let Ok(parsed) = value.parse::<usize>() {
                            min_length = Some(parsed);
                        }
                    } else if let Some(options) = parse_select(other) {
                        field_type = FieldType::Select(options);
                    }
                }
            }
        }

        Ok(Self {
            name,
            field_type,
            is_id,
            is_required,
            is_searchable,
            is_sortable,
            is_readonly,
            min_length,
        })
    }
}

#[derive(Debug, Clone)]
pub struct ResourceSpec {
    pub name: String,
    pub plural: String,
    pub endpoint: String,
    pub icon: String,
    pub fields: Vec<FieldDef>,
}

impl ResourceSpec {
    pub fn new(name: &str, raw_fields: &str, icon_override: Option<&str>) -> Result<Self, String> {
        let pascal_name = heck::ToPascalCase::to_pascal_case(name);
        if pascal_name.is_empty() {
            return Err("Resource name cannot be empty".to_string());
        }

        let plural = format!("{}s", pascal_name);
        let endpoint = heck::ToKebabCase::to_kebab_case(plural.as_str());
        let icon = icon_override.unwrap_or("▤").to_string();

        let mut fields = Vec::new();
        let mut has_id = false;

        for raw_field in split_top_level(raw_fields, ',') {
            let trimmed = raw_field.trim();
            if trimmed.is_empty() {
                continue;
            }
            let definition = FieldDef::parse(trimmed)?;
            if definition.is_id {
                has_id = true;
            }
            fields.push(definition);
        }

        if fields.is_empty() {
            return Err("At least one field is required".to_string());
        }

        if !has_id {
            fields.insert(
                0,
                FieldDef {
                    name: "id".to_string(),
                    field_type: FieldType::U64,
                    is_id: true,
                    is_required: false,
                    is_searchable: false,
                    is_sortable: true,
                    is_readonly: true,
                    min_length: None,
                },
            );
        }

        Ok(Self {
            name: pascal_name,
            plural,
            endpoint,
            icon,
            fields,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_resource_spec() {
        let spec = ResourceSpec::new(
            "Invoice",
            "title:string:required:searchable,amount:f64:sortable,status:select(Draft,Sent,Paid)",
            Some("Receipt"),
        )
        .unwrap();

        assert_eq!(spec.name, "Invoice");
        assert_eq!(spec.plural, "Invoices");
        assert_eq!(spec.endpoint, "invoices");
        assert_eq!(spec.icon, "Receipt");
        assert_eq!(spec.fields.len(), 4);
        assert!(spec.fields[0].is_id);
        assert_eq!(spec.fields[1].name, "title");
        assert!(spec.fields[1].is_searchable);
        assert!(spec.fields[1].is_required);
    }

    #[test]
    fn select_options_may_contain_commas() {
        let spec = ResourceSpec::new(
            "Deal",
            "stage:select(Discovery,Proposal,Closed Won,Closed Lost),amount:f64",
            None,
        )
        .unwrap();

        let stage = spec
            .fields
            .iter()
            .find(|field| field.name == "stage")
            .unwrap();
        match &stage.field_type {
            FieldType::Select(options) => {
                assert_eq!(options.len(), 4);
                assert_eq!(options[2], "Closed Won");
            }
            other => panic!("expected select, found {other:?}"),
        }
    }

    #[test]
    fn parses_min_length_flag() {
        let field = FieldDef::parse("name:string:required:min_length=3").unwrap();
        assert_eq!(field.min_length, Some(3));
        assert!(field.is_required);
    }

    #[test]
    fn id_is_prepended_when_missing() {
        let spec = ResourceSpec::new("Widget", "label:string", None).unwrap();
        assert!(spec.fields[0].is_id);
        assert_eq!(spec.fields.len(), 2);
    }

    #[test]
    fn empty_fields_are_rejected() {
        assert!(ResourceSpec::new("Widget", "   ", None).is_err());
    }

    #[test]
    fn snake_cases_field_names() {
        let spec =
            ResourceSpec::new("Client", "CustomerEmail:string,AnnualRevenue:f64", None).unwrap();
        assert_eq!(spec.fields[1].name, "customer_email");
        assert_eq!(spec.fields[2].name, "annual_revenue");
    }
}
