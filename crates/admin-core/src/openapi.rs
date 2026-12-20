//! OpenAPI document generation from resource metadata. Unknown wire fields
//! remain unspecified in the open object schema.

use crate::resource::{AdminResource, ColumnDef, FieldSchema, SchemaFieldType};
use serde_json::{json, Map, Value};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq)]
pub struct ResourceDocumentation {
    pub name: &'static str,
    pub label: &'static str,
    pub columns: Vec<ColumnDef>,
}

pub fn resource_documentation<T: AdminResource>() -> ResourceDocumentation {
    ResourceDocumentation {
        name: T::RESOURCE_NAME,
        label: T::RESOURCE_LABEL,
        columns: T::columns(),
    }
}

/// Builds the OpenAPI 3.1 document for a set of resources.
pub fn openapi_document(title: &str, version: &str, resources: &[ResourceDocumentation]) -> Value {
    build_document(
        title,
        version,
        resources.iter().map(|resource| (resource, &[][..])),
    )
}

/// Typed counterpart to [`ResourceDocumentation`], without changing its public shape.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedResourceDocumentation {
    pub resource: ResourceDocumentation,
    pub fields: Vec<FieldSchema>,
}

pub fn typed_resource_documentation<T: AdminResource>() -> TypedResourceDocumentation {
    TypedResourceDocumentation {
        resource: resource_documentation::<T>(),
        fields: T::field_schemas(),
    }
}

pub fn typed_openapi_document(
    title: &str,
    version: &str,
    resources: &[TypedResourceDocumentation],
) -> Value {
    build_document(
        title,
        version,
        resources.iter().map(|r| (&r.resource, r.fields.as_slice())),
    )
}

fn wire_schema(kind: &SchemaFieldType) -> Value {
    match kind {
        SchemaFieldType::String => json!({"type": "string"}),
        SchemaFieldType::Integer => json!({"type": "integer"}),
        SchemaFieldType::Number => json!({"type": "number"}),
        SchemaFieldType::Boolean => json!({"type": "boolean"}),
        SchemaFieldType::RecordId => {
            json!({"anyOf": [{"type": "string"}, {"type": "integer", "minimum": 0}]})
        }
        SchemaFieldType::Array(item) => json!({"type": "array", "items": wire_schema(item)}),
        SchemaFieldType::Nullable(inner) => {
            json!({"anyOf": [wire_schema(inner), {"type": "null"}]})
        }
    }
}

fn field_schema(field: &FieldSchema) -> Value {
    let mut kind = &field.kind;
    let mut nullable = false;
    while let SchemaFieldType::Nullable(inner) = kind {
        nullable = true;
        kind = inner;
    }
    let mut schema = wire_schema(kind);
    if *kind == SchemaFieldType::String {
        if let Some(format) = field.format {
            schema["format"] = json!(format);
        }
        if !field.options.is_empty() {
            schema["enum"] = json!(field.options);
        }
    } else if matches!(kind, SchemaFieldType::Array(item) if **item == SchemaFieldType::String)
        && !field.options.is_empty()
    {
        schema["items"]["enum"] = json!(field.options);
    }
    if nullable {
        schema = json!({"anyOf": [schema, {"type": "null"}]});
    }
    schema["title"] = json!(field.label);
    if field.readonly {
        schema["readOnly"] = json!(true);
    }
    if let Some(reference) = field.reference {
        schema["x-rust-admin-reference"] = json!(reference);
    }
    schema
}

fn build_document<'a>(
    title: &str,
    version: &str,
    resources: impl IntoIterator<Item = (&'a ResourceDocumentation, &'a [FieldSchema])>,
) -> Value {
    let mut paths: Map<String, Value> = Map::new();
    let mut schemas: Map<String, Value> = Map::new();

    let resources: Vec<_> = resources.into_iter().collect();
    let reserved: HashSet<_> = resources.iter().map(|(r, _)| pascal_case(r.name)).collect();
    let mut used = HashSet::new();
    for (resource, fields) in resources {
        let collection = format!("/api/{}", resource.name);
        let item = format!("/api/{}/{{id}}", resource.name);
        let base = pascal_case(resource.name);
        let component = if used.insert(base.clone()) {
            base
        } else {
            (2..)
                .map(|suffix| format!("{base}_{suffix}"))
                .find(|key| !reserved.contains(key) && used.insert(key.clone()))
                .expect("component suffix space exhausted")
        };
        let pointer_key = component.replace('~', "~0").replace('/', "~1");
        let schema_ref = format!("#/components/schemas/{pointer_key}");

        paths.insert(
            collection.clone(),
            json!({
                "get": {
                    "summary": format!("List {}", resource.label),
                    "parameters": [
                        { "name": "page", "in": "query", "schema": { "type": "integer", "minimum": 1 } },
                        { "name": "per_page", "in": "query", "schema": { "type": "integer", "minimum": 1 } },
                        { "name": "search", "in": "query", "schema": { "type": "string" } },
                        { "name": "sort_field", "in": "query", "schema": { "type": "string" } },
                        { "name": "sort_order", "in": "query", "schema": { "type": "string", "enum": ["asc", "desc"] } },
                        { "name": "sort", "in": "query", "description": "Repeated multi-sort key: <field>:<asc|desc>, priority follows pair order", "schema": { "type": "array", "items": { "type": "string" }, "maxItems": 64 }, "style": "form", "explode": true },
                        { "name": "trash", "in": "query", "schema": { "type": "string", "enum": ["active", "deleted", "all"] } }
                    ],
                    "responses": {
                        "200": {
                            "description": "Page of records",
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "object",
                                        "required": ["data", "total"],
                                        "properties": {
                                            "data": { "type": "array", "items": { "$ref": schema_ref } },
                                            "total": { "type": "integer" }
                                        }
                                    }
                                }
                            }
                        },
                        "401": { "description": "Authentication required (session mode)" },
                        "403": { "description": "Role cannot read this resource" }
                    }
                },
                "post": {
                    "summary": format!("Create {}", resource.label),
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": schema_ref } } }
                    },
                    "responses": {
                        "201": { "description": "Created record" },
                        "401": { "description": "Authentication required (session mode)" },
                        "403": { "description": "Role cannot create records" }
                    }
                }
            }),
        );

        paths.insert(
            item.clone(),
            json!({
                "parameters": [
                    { "name": "id", "in": "path", "required": true, "schema": { "type": "string" } }
                ],
                "get": {
                    "summary": format!("Read one {}", resource.label),
                    "responses": {
                        "200": {
                            "description": "The record",
                            "content": { "application/json": { "schema": { "$ref": schema_ref } } }
                        },
                        "404": { "description": "Unknown id" }
                    }
                },
                "put": {
                    "summary": format!("Replace one {}", resource.label),
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": schema_ref } } }
                    },
                    "responses": { "200": { "description": "Updated record" } }
                },
                "delete": {
                    "summary": format!("Delete one {}", resource.label),
                    "responses": {
                        "204": { "description": "Deleted" },
                        "403": { "description": "Role cannot delete records" }
                    }
                }
            }),
        );

        let mut schema = json!({
            "type": "object",
            "description": format!("{} records; column hints are in x-rust-admin-columns.", resource.label),
            "additionalProperties": true,
            "x-rust-admin-columns": resource.columns.iter().map(|column| json!({
                "key": column.key,
                "label": column.label,
                "sortable": column.sortable,
                "searchable": column.searchable,
                "readonly": column.readonly,
            })).collect::<Vec<_>>(),
        });
        if !fields.is_empty() {
            schema["properties"] = Value::Object(
                fields
                    .iter()
                    .map(|field| (field.key.to_owned(), field_schema(field)))
                    .collect(),
            );
            let required: Vec<_> = fields
                .iter()
                .filter(|field| field.required)
                .map(|field| field.key)
                .collect();
            if !required.is_empty() {
                schema["required"] = json!(required);
            }
        }
        schemas.insert(component, schema);
    }

    json!({
        "openapi": "3.1.0",
        "info": {
            "title": title,
            "version": version,
            "description": "Generated from AdminResource metadata. Object schemas remain open; only known field shapes are documented.",
        },
        "paths": paths,
        "components": { "schemas": schemas },
    })
}

/// `customers` → `Customers`; `audit_log` → `AuditLog`.
pub fn pascal_case(raw: &str) -> String {
    raw.split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::RecordId;

    #[derive(Clone)]
    struct Widget;

    impl AdminResource for Widget {
        const RESOURCE_NAME: &'static str = "widgets";
        const RESOURCE_LABEL: &'static str = "Widgets";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(1)
        }

        fn columns() -> Vec<ColumnDef> {
            vec![
                ColumnDef {
                    key: "id",
                    label: "ID",
                    sortable: true,
                    searchable: false,
                    is_badge: false,
                    readonly: true,
                },
                ColumnDef {
                    key: "name",
                    label: "Name",
                    sortable: true,
                    searchable: true,
                    is_badge: false,
                    readonly: false,
                },
            ]
        }

        fn field_value(&self, _key: &str) -> String {
            String::new()
        }
    }

    #[test]
    fn emits_collection_and_item_operations() {
        let document = openapi_document("Test", "1.0.0", &[resource_documentation::<Widget>()]);
        let paths = document["paths"].as_object().unwrap();
        assert!(paths.contains_key("/api/widgets"));
        assert!(paths.contains_key("/api/widgets/{id}"));
        assert!(paths["/api/widgets"]["get"].is_object());
        assert!(paths["/api/widgets"]["post"].is_object());
        assert!(paths["/api/widgets/{id}"]["delete"].is_object());
    }

    #[test]
    fn schemas_publish_columns_and_stay_open_about_types() {
        let document = openapi_document("Test", "1.0.0", &[resource_documentation::<Widget>()]);
        let schema = &document["components"]["schemas"]["Widgets"];
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], true);
        let columns = schema["x-rust-admin-columns"].as_array().unwrap();
        assert_eq!(columns.len(), 2);
        assert_eq!(columns[0]["key"], "id");
        assert_eq!(columns[0]["readonly"], true);
        // No fabricated per-property types.
        assert!(schema.get("properties").is_none());
    }

    #[test]
    fn typed_document_preserves_declared_constraints_and_wire_shapes() {
        let mut resource = typed_resource_documentation::<Widget>();
        let mut choice = FieldSchema {
            key: "choice",
            label: "Choice",
            kind: SchemaFieldType::Nullable(Box::new(SchemaFieldType::Nullable(Box::new(
                SchemaFieldType::String,
            )))),
            required: true,
            readonly: false,
            format: Some("email"),
            reference: None,
            options: vec!["a@example.org"],
        };
        resource.fields.push(choice.clone());
        choice.key = "owner";
        choice.kind = SchemaFieldType::RecordId;
        choice.required = false;
        choice.readonly = true;
        choice.reference = Some("users");
        resource.fields.push(choice);
        let document = typed_openapi_document("Test", "1", &[resource]);
        let schema = &document["components"]["schemas"]["Widgets"];
        assert_eq!(schema["additionalProperties"], true);
        assert_eq!(schema["required"], json!(["choice"]));
        let properties = &schema["properties"];
        assert_eq!(properties["choice"]["anyOf"][0]["format"], "email");
        assert_eq!(
            properties["choice"]["anyOf"][0]["enum"],
            json!(["a@example.org"])
        );
        assert_eq!(properties["choice"]["anyOf"][1]["type"], "null");
        assert_eq!(properties["owner"]["anyOf"][1]["type"], "integer");
        assert_eq!(properties["owner"]["x-rust-admin-reference"], "users");
        assert_eq!(properties["owner"]["readOnly"], true);
        assert!(properties["owner"].get("format").is_none());
    }

    #[test]
    fn colliding_component_names_keep_distinct_paths_and_schemas() {
        let mut first = resource_documentation::<Widget>();
        first.name = "audit_log";
        first.label = "First";
        let mut second = first.clone();
        second.name = "audit-log";
        second.label = "Second";
        let document = openapi_document("Test", "1", &[first, second]);
        for (path, key, label) in [
            ("/api/audit_log/{id}", "AuditLog", "First"),
            ("/api/audit-log/{id}", "AuditLog_2", "Second"),
        ] {
            assert_eq!(
                document["paths"][path]["get"]["responses"]["200"]["content"]["application/json"]
                    ["schema"]["$ref"],
                format!("#/components/schemas/{key}")
            );
            assert!(document["components"]["schemas"][key]["description"]
                .as_str()
                .unwrap()
                .starts_with(label));
        }
    }

    #[test]
    fn pascal_case_handles_separators() {
        assert_eq!(pascal_case("customers"), "Customers");
        assert_eq!(pascal_case("audit_log"), "AuditLog");
        assert_eq!(pascal_case("a-b_c"), "ABC");
        assert_eq!(pascal_case(""), "");
    }

    #[test]
    fn document_is_valid_json_round_trip() {
        let document = openapi_document("Test", "2.0.0", &[resource_documentation::<Widget>()]);
        let text = serde_json::to_string(&document).unwrap();
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["openapi"], "3.1.0");
        assert_eq!(parsed["info"]["version"], "2.0.0");
    }
}
