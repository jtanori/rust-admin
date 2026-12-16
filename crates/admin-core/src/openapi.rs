//! OpenAPI document generation from resource metadata.
//!
//! What this can know: resource names, operations, the `id` path parameter, and
//! the column list. What it cannot know: field **types**, because
//! `AdminResource::columns` carries labels, sortability and editability but no
//! Rust types. Rather than guess `string` for everything and call it a schema,
//! the generated document declares an open object and publishes the columns as
//! an `x-rust-admin-columns` extension. The audit repeats this limitation.

use crate::resource::{AdminResource, ColumnDef};
use serde_json::{json, Map, Value};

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
    let mut paths: Map<String, Value> = Map::new();
    let mut schemas: Map<String, Value> = Map::new();

    for resource in resources {
        let collection = format!("/api/{}", resource.name);
        let item = format!("/api/{}/{{id}}", resource.name);
        let schema_ref = format!("#/components/schemas/{}", pascal_case(resource.name));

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

        schemas.insert(
            pascal_case(resource.name),
            json!({
                "type": "object",
                "description": format!(
                    "{} records. Field types are not exposed by AdminResource; see x-rust-admin-columns.",
                    resource.label
                ),
                "additionalProperties": true,
                "x-rust-admin-columns": resource.columns.iter().map(|column| json!({
                    "key": column.key,
                    "label": column.label,
                    "sortable": column.sortable,
                    "searchable": column.searchable,
                    "readonly": column.readonly,
                })).collect::<Vec<_>>(),
            }),
        );
    }

    json!({
        "openapi": "3.1.0",
        "info": {
            "title": title,
            "version": version,
            "description": "Generated from #[derive(AdminResource)]. Field types are not available, so object schemas are open and columns are published under x-rust-admin-columns.",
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
