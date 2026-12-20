//! Bounded, data-only import of an OpenAPI 3.0/3.1 JSON subset into runtime
//! resource descriptors. Import never fetches references or grants write access.

use crate::{
    ColumnMetadata, Diagnostic, DiagnosticCode, Evidence, FieldDeclarations, FieldDescriptor,
    FieldFormat, FieldKind, ResourceDescriptor,
};
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

const MAX_REF_DEPTH: usize = 64;
const MAX_SCHEMA_VISITS: usize = 10_000;
const MAX_MATERIALIZED_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenApiImportError {
    #[error("expected an OpenAPI 3.0.x or 3.1.x document, found version {version:?}")]
    UnsupportedVersion { version: Option<String> },
    #[error("OpenAPI document is missing object {pointer}")]
    MissingObject { pointer: String },
    #[error("resource {resource:?} was not found by route or component selection")]
    ResourceNotFound { resource: String },
    #[error("resource {resource:?} is ambiguous; candidates: {candidates:?}")]
    AmbiguousResource {
        resource: String,
        candidates: Vec<String>,
    },
    #[error("resource {resource:?} at {pointer}: {message}")]
    MalformedDocument {
        resource: String,
        pointer: String,
        message: String,
    },
    #[error("resource {resource:?} has no supported JSON schema at {pointer}")]
    MissingSchema { resource: String, pointer: String },
    #[error(
        "resource {resource:?} uses unsupported external reference {reference:?} at {pointer}"
    )]
    ExternalReference {
        resource: String,
        pointer: String,
        reference: String,
    },
    #[error("resource {resource:?} uses unsupported local reference {reference:?} at {pointer}")]
    UnsupportedReference {
        resource: String,
        pointer: String,
        reference: String,
    },
    #[error("resource {resource:?} has missing reference {reference:?} at {pointer}")]
    MissingReference {
        resource: String,
        pointer: String,
        reference: String,
    },
    #[error("resource {resource:?} has cyclic reference {reference:?} at {pointer}")]
    CyclicReference {
        resource: String,
        pointer: String,
        reference: String,
    },
    #[error("resource {resource:?} exceeded the reference depth limit at {pointer}")]
    ReferenceDepthExceeded { resource: String, pointer: String },
    #[error("resource {resource:?} exceeded the schema traversal limit at {pointer}")]
    TraversalLimitExceeded { resource: String, pointer: String },
    #[error("resource {resource:?} has conflicting successful response schemas at {pointer}: {candidates:?}")]
    ConflictingResponseSchemas {
        resource: String,
        pointer: String,
        candidates: Vec<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenApiVersion {
    V30,
    V31,
}

impl OpenApiVersion {
    fn parse(document: &Value) -> Result<Self, OpenApiImportError> {
        let version = document
            .get("openapi")
            .and_then(Value::as_str)
            .map(str::to_owned);
        match version.as_deref() {
            Some(value) if value.starts_with("3.0.") => Ok(Self::V30),
            Some(value) if value.starts_with("3.1.") => Ok(Self::V31),
            _ => Err(OpenApiImportError::UnsupportedVersion { version }),
        }
    }
}

/// Import all resources discoverable from collection routes of the form
/// `/api/{resource}`. Resources are returned in lexical order. A malformed
/// discovered resource fails the whole import rather than being silently
/// omitted.
pub fn import_openapi(document: &Value) -> Result<Vec<ResourceDescriptor>, OpenApiImportError> {
    let version = OpenApiVersion::parse(document)?;
    let paths = match document.get("paths") {
        None => None,
        Some(Value::Object(paths)) => Some(paths),
        Some(_) => {
            return Err(OpenApiImportError::MissingObject {
                pointer: "/paths".into(),
            });
        }
    };
    let budget = Rc::new(RefCell::new(ImportBudget::default()));
    let mut names = BTreeSet::new();
    if let Some(paths) = paths {
        for (path, item) in paths {
            budget
                .borrow_mut()
                .charge_work(1, "<document>", &format!("/paths/{path}"))?;
            if path_item_has_get_candidate(item) {
                if let Some(name) = api_resource_name(path) {
                    names.insert(name.to_owned());
                }
            }
        }
    }
    names
        .into_iter()
        .map(|name| import_resource(document, version, &name, Rc::clone(&budget)))
        .collect()
}

/// Import one resource. The selector first matches `/api/{resource}` and then,
/// for documents without a recognized route, matches an exact or conventional
/// PascalCase component schema name.
pub fn import_openapi_resource(
    document: &Value,
    resource_name: &str,
) -> Result<ResourceDescriptor, OpenApiImportError> {
    let version = OpenApiVersion::parse(document)?;
    import_resource(
        document,
        version,
        resource_name,
        Rc::new(RefCell::new(ImportBudget::default())),
    )
}

fn path_item_has_get_candidate(item: &Value) -> bool {
    match item.as_object() {
        Some(path_item) => path_item.contains_key("get"),
        None => true,
    }
}

fn api_resource_name(path: &str) -> Option<&str> {
    let tail = path.strip_prefix("/api/")?;
    if tail.is_empty() {
        return None;
    }
    if !tail.contains('/') {
        return (!tail.contains(['{', '}'])).then_some(tail);
    }
    let (resource, suffix) = tail.split_once('/')?;
    if resource.is_empty() || resource.contains(['{', '}']) || suffix != "{id}" {
        return None;
    }
    Some(resource)
}

#[derive(Clone)]
struct ResourceSource {
    item_path: Option<String>,
    collection_path: Option<String>,
    component: Option<String>,
}

fn get_route_path(paths: Option<&Map<String, Value>>, path: String) -> Option<String> {
    let item = paths?.get(&path)?;
    match item.as_object() {
        Some(path_item) if path_item.contains_key("get") => Some(path),
        None => Some(path),
        _ => None,
    }
}

fn find_source(
    document: &Value,
    resource: &str,
    budget: &Rc<RefCell<ImportBudget>>,
) -> Result<ResourceSource, OpenApiImportError> {
    let paths = match document.get("paths") {
        None => None,
        Some(Value::Object(paths)) => Some(paths),
        Some(_) => {
            return Err(OpenApiImportError::MissingObject {
                pointer: "/paths".into(),
            });
        }
    };
    let collection_path = format!("/api/{resource}");
    let route_selector_is_valid = api_resource_name(&collection_path) == Some(resource);
    let collection_path = route_selector_is_valid
        .then(|| get_route_path(paths, collection_path))
        .flatten();
    let item_path = route_selector_is_valid
        .then(|| get_route_path(paths, format!("/api/{resource}/{{id}}")))
        .flatten();
    if collection_path.is_some() || item_path.is_some() {
        return Ok(ResourceSource {
            item_path,
            collection_path,
            component: None,
        });
    }

    let schemas = document
        .pointer("/components/schemas")
        .and_then(Value::as_object)
        .ok_or_else(|| OpenApiImportError::ResourceNotFound {
            resource: resource.to_owned(),
        })?;
    if schemas.contains_key(resource) {
        return Ok(ResourceSource {
            item_path: None,
            collection_path: None,
            component: Some(resource.to_owned()),
        });
    }
    budget
        .borrow_mut()
        .charge_work(schemas.len(), resource, "/components/schemas")?;
    let conventional = pascal_case(resource);
    let mut candidates: Vec<_> = schemas
        .keys()
        .filter(|key| pascal_case(key) == conventional)
        .cloned()
        .collect();
    candidates.sort();
    candidates.dedup();
    match candidates.as_slice() {
        [component] => Ok(ResourceSource {
            item_path: None,
            collection_path: None,
            component: Some(component.clone()),
        }),
        [] => Err(OpenApiImportError::ResourceNotFound {
            resource: resource.to_owned(),
        }),
        _ => Err(OpenApiImportError::AmbiguousResource {
            resource: resource.to_owned(),
            candidates,
        }),
    }
}

fn pascal_case(raw: &str) -> String {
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

fn import_resource(
    document: &Value,
    version: OpenApiVersion,
    resource: &str,
    budget: Rc<RefCell<ImportBudget>>,
) -> Result<ResourceDescriptor, OpenApiImportError> {
    let source = find_source(document, resource, &budget)?;
    let mut resolver = Resolver::new(document, version, budget);
    let (schema, schema_pointer, mismatch) = if let Some(component) = source.component {
        let pointer = format!("/components/schemas/{}", escape_pointer(&component));
        let value =
            document
                .pointer(&pointer)
                .ok_or_else(|| OpenApiImportError::MissingReference {
                    resource: resource.to_owned(),
                    pointer: pointer.clone(),
                    reference: format!("#/components/schemas/{component}"),
                })?;
        let schema = resolver.dereference(value, resource, &pointer)?;
        (schema, pointer, false)
    } else {
        let item = match source.item_path.as_deref() {
            Some(path) => response_schema(document, resource, path, "item", &mut resolver)?,
            None => None,
        };
        let collection = match source.collection_path.as_deref() {
            Some(path) => response_schema(document, resource, path, "collection", &mut resolver)?,
            None => None,
        };
        let collection_item = collection
            .map(|mut located| {
                located.value = resolver.dereference(&located.value, resource, &located.pointer)?;
                Ok::<_, OpenApiImportError>(located)
            })
            .transpose()?;
        let mismatch = match (&item, &collection_item) {
            (Some(item), Some(collection)) => item.value != collection.value,
            _ => false,
        };
        match (item, collection_item) {
            (Some(item), _) => (item.value, item.pointer, mismatch),
            (None, Some(collection)) => (collection.value, collection.pointer, mismatch),
            (None, None) => {
                return Err(OpenApiImportError::MissingSchema {
                    resource: resource.to_owned(),
                    pointer: format!("/paths/~1api~1{resource}"),
                });
            }
        }
    };

    let mut diagnostics = Vec::new();
    if mismatch {
        diagnostics.push(Diagnostic {
            field: "$schema".into(),
            code: DiagnosticCode::SchemaMismatch,
        });
    }
    let mut descriptor = schema_to_resource(&schema, resource, &schema_pointer, &mut resolver)?;
    descriptor.name = resource.to_owned();
    if let Some(title) = schema.get("title").and_then(Value::as_str) {
        descriptor.label = title.to_owned();
    } else if descriptor.label.is_empty() {
        descriptor.label = humanize(resource);
    }
    diagnostics.append(&mut descriptor.diagnostics);
    descriptor.diagnostics = diagnostics;
    Ok(descriptor)
}

#[derive(Clone)]
struct LocatedSchema {
    value: Value,
    pointer: String,
}

fn response_schema(
    document: &Value,
    resource: &str,
    path: &str,
    role: &str,
    resolver: &mut Resolver<'_>,
) -> Result<Option<LocatedSchema>, OpenApiImportError> {
    let path_pointer = format!("/paths/{}", escape_pointer(path));
    let path_item = document.pointer(&path_pointer);
    let Some(path_item_value) = path_item else {
        return Ok(None);
    };
    let Some(path_item) = path_item_value.as_object() else {
        return Err(OpenApiImportError::MalformedDocument {
            resource: resource.to_owned(),
            pointer: path_pointer,
            message: "path item must be an object".into(),
        });
    };
    let Some(operation_value) = path_item.get("get") else {
        return Ok(None);
    };
    let Some(operation) = operation_value.as_object() else {
        return Err(OpenApiImportError::MalformedDocument {
            resource: resource.to_owned(),
            pointer: format!("{path_pointer}/get"),
            message: "GET operation must be an object".into(),
        });
    };
    let base = format!("/paths/{}/get", escape_pointer(path));
    resolve_parameter_refs(
        path_item.get("parameters"),
        resource,
        &format!("/paths/{}/parameters", escape_pointer(path)),
        resolver,
    )?;
    resolve_parameter_refs(
        operation.get("parameters"),
        resource,
        &format!("{base}/parameters"),
        resolver,
    )?;
    let Some(responses) = operation.get("responses").and_then(Value::as_object) else {
        return Ok(None);
    };

    let mut success_responses: Vec<_> = responses
        .iter()
        .filter(|(code, _)| code.starts_with('2'))
        .collect();
    success_responses.sort_by_key(|(code, _)| ((*code).as_str() != "200", (*code).clone()));
    let mut alternatives = Vec::<(String, LocatedSchema)>::new();
    for (response_code, response) in success_responses {
        let response_pointer = format!("{base}/responses/{response_code}");
        resolver.visit(resource, &response_pointer)?;
        let Some(response) = response.as_object() else {
            return Err(OpenApiImportError::MalformedDocument {
                resource: resource.to_owned(),
                pointer: response_pointer,
                message: "success response must be an object".into(),
            });
        };
        let Some(content) = response.get("content").and_then(Value::as_object) else {
            continue;
        };
        for (media_type, media) in content {
            resolver.visit(
                resource,
                &format!("{response_pointer}/content/{}", escape_pointer(media_type)),
            )?;
            if !is_json_media_type(media_type) {
                continue;
            }
            let pointer = format!(
                "{response_pointer}/content/{}/schema",
                escape_pointer(media_type)
            );
            let schema = media
                .get("schema")
                .ok_or_else(|| OpenApiImportError::MissingSchema {
                    resource: resource.to_owned(),
                    pointer: pointer.clone(),
                })?;
            let schema = resolver.dereference(schema, resource, &pointer)?;
            let located = if role == "collection" {
                collection_item_schema(&schema, resource, &pointer, resolver)?
            } else {
                LocatedSchema {
                    value: schema,
                    pointer: pointer.clone(),
                }
            };
            let normalized = normalize_schema_for_comparison(
                &located.value,
                resource,
                &located.pointer,
                resolver,
                &mut BTreeSet::new(),
                0,
            )?;
            alternatives.push((
                format!("{response_code} {media_type}"),
                LocatedSchema {
                    value: normalized,
                    pointer: located.pointer,
                },
            ));
        }
    }
    let Some((_, selected)) = alternatives.first().cloned() else {
        return Ok(None);
    };
    if alternatives
        .iter()
        .any(|(_, schema)| schema.value != selected.value)
    {
        return Err(OpenApiImportError::ConflictingResponseSchemas {
            resource: resource.to_owned(),
            pointer: base,
            candidates: alternatives
                .into_iter()
                .map(|(candidate, _)| candidate)
                .collect(),
        });
    }
    Ok(Some(selected))
}

fn normalize_schema_for_comparison(
    schema: &Value,
    resource: &str,
    pointer: &str,
    resolver: &mut Resolver<'_>,
    active_refs: &mut BTreeSet<String>,
    depth: usize,
) -> Result<Value, OpenApiImportError> {
    if depth > MAX_REF_DEPTH {
        return Err(OpenApiImportError::ReferenceDepthExceeded {
            resource: resource.to_owned(),
            pointer: pointer.to_owned(),
        });
    }
    let reference = schema
        .get("$ref")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(reference) = &reference {
        if !active_refs.insert(reference.clone()) {
            return Err(OpenApiImportError::CyclicReference {
                resource: resource.to_owned(),
                pointer: pointer.to_owned(),
                reference: reference.clone(),
            });
        }
    }
    let result = normalize_schema_value(schema, resource, pointer, resolver, active_refs, depth);
    if let Some(reference) = reference {
        active_refs.remove(&reference);
    }
    result
}

fn normalize_schema_value(
    schema: &Value,
    resource: &str,
    pointer: &str,
    resolver: &mut Resolver<'_>,
    active_refs: &mut BTreeSet<String>,
    depth: usize,
) -> Result<Value, OpenApiImportError> {
    let mut normalized = resolver.dereference(schema, resource, pointer)?;
    let Some(object) = normalized.as_object_mut() else {
        return Ok(normalized);
    };

    if let Some(Value::Object(properties)) = object.get_mut("properties") {
        for (key, value) in properties {
            let child_pointer = format!("{pointer}/properties/{}", escape_pointer(key));
            *value = normalize_schema_for_comparison(
                value,
                resource,
                &child_pointer,
                resolver,
                active_refs,
                depth + 1,
            )?;
        }
    }
    if let Some(items) = object.get_mut("items") {
        *items = normalize_schema_for_comparison(
            items,
            resource,
            &format!("{pointer}/items"),
            resolver,
            active_refs,
            depth + 1,
        )?;
    }
    if let Some(additional) = object.get_mut("additionalProperties") {
        if additional.is_object() {
            *additional = normalize_schema_for_comparison(
                additional,
                resource,
                &format!("{pointer}/additionalProperties"),
                resolver,
                active_refs,
                depth + 1,
            )?;
        }
    }
    for composition in ["allOf", "anyOf", "oneOf"] {
        if let Some(Value::Array(branches)) = object.get_mut(composition) {
            for (index, branch) in branches.iter_mut().enumerate() {
                *branch = normalize_schema_for_comparison(
                    branch,
                    resource,
                    &format!("{pointer}/{composition}/{index}"),
                    resolver,
                    active_refs,
                    depth + 1,
                )?;
            }
        }
    }
    Ok(normalized)
}

fn resolve_parameter_refs(
    parameters: Option<&Value>,
    resource: &str,
    pointer: &str,
    resolver: &mut Resolver<'_>,
) -> Result<(), OpenApiImportError> {
    let Some(parameters) = parameters else {
        return Ok(());
    };
    let parameters =
        parameters
            .as_array()
            .ok_or_else(|| OpenApiImportError::MalformedDocument {
                resource: resource.to_owned(),
                pointer: pointer.to_owned(),
                message: "parameters must be an array".into(),
            })?;
    if parameters.len() > MAX_SCHEMA_VISITS {
        return Err(OpenApiImportError::TraversalLimitExceeded {
            resource: resource.to_owned(),
            pointer: pointer.to_owned(),
        });
    }
    for (index, parameter) in parameters.iter().enumerate() {
        resolver.visit(resource, &format!("{pointer}/{index}"))?;
        let parameter_pointer = format!("{pointer}/{index}");
        if parameter.get("$ref").is_some() {
            let parameter = resolver.dereference(parameter, resource, &parameter_pointer)?;
            let object =
                parameter
                    .as_object()
                    .ok_or_else(|| OpenApiImportError::MalformedDocument {
                        resource: resource.to_owned(),
                        pointer: parameter_pointer.clone(),
                        message: "referenced parameter must be an object".into(),
                    })?;
            if let Some(schema) = object.get("schema") {
                resolver.dereference(schema, resource, &format!("{parameter_pointer}/schema"))?;
            }
        }
    }
    Ok(())
}

fn is_json_media_type(media_type: &str) -> bool {
    media_type == "application/json"
        || media_type
            .strip_prefix("application/")
            .is_some_and(|suffix| suffix.ends_with("+json"))
}

fn collection_item_schema(
    schema: &Value,
    resource: &str,
    pointer: &str,
    resolver: &mut Resolver<'_>,
) -> Result<LocatedSchema, OpenApiImportError> {
    if schema.get("type").and_then(Value::as_str) == Some("array") {
        let items = schema
            .get("items")
            .ok_or_else(|| OpenApiImportError::MissingSchema {
                resource: resource.to_owned(),
                pointer: format!("{pointer}/items"),
            })?;
        return Ok(LocatedSchema {
            value: resolver.clone_value(items, resource, &format!("{pointer}/items"))?,
            pointer: format!("{pointer}/items"),
        });
    }

    // Only unwrap the page envelope produced by admin-core. An arbitrary
    // resource object may legitimately have a property named `data`.
    let object = schema.as_object();
    let properties = object
        .and_then(|object| object.get("properties"))
        .and_then(Value::as_object);
    let required = object
        .and_then(|object| object.get("required"))
        .and_then(Value::as_array);
    let required_page_keys = required.is_some_and(|required| {
        ["data", "total"].iter().all(|key| {
            required
                .iter()
                .any(|required| required.as_str() == Some(key))
        })
    });

    if required_page_keys {
        if let (Some(data), Some(total)) = (
            properties.and_then(|properties| properties.get("data")),
            properties.and_then(|properties| properties.get("total")),
        ) {
            let data_pointer = format!("{pointer}/properties/data");
            let data = resolver.dereference(data, resource, &data_pointer)?;
            // A `data` property with any other shape is an ordinary resource
            // field, even if the object also happens to require `total`.
            if data.get("type").and_then(Value::as_str) == Some("array") {
                let total_pointer = format!("{pointer}/properties/total");
                let total = resolver.dereference(total, resource, &total_pointer)?;
                if total.get("type").and_then(Value::as_str) == Some("integer") {
                    let items =
                        data.get("items")
                            .ok_or_else(|| OpenApiImportError::MissingSchema {
                                resource: resource.to_owned(),
                                pointer: format!("{data_pointer}/items"),
                            })?;
                    return Ok(LocatedSchema {
                        value: resolver.clone_value(
                            items,
                            resource,
                            &format!("{data_pointer}/items"),
                        )?,
                        pointer: format!("{data_pointer}/items"),
                    });
                }
            }
        }
    }

    // Some APIs describe a collection route using the item object directly.
    Ok(LocatedSchema {
        value: resolver.clone_value(schema, resource, pointer)?,
        pointer: pointer.to_owned(),
    })
}

fn schema_to_resource(
    schema: &Value,
    resource: &str,
    pointer: &str,
    resolver: &mut Resolver<'_>,
) -> Result<ResourceDescriptor, OpenApiImportError> {
    let schema = resolver.dereference(schema, resource, pointer)?;
    let object = schema
        .as_object()
        .ok_or_else(|| OpenApiImportError::MalformedDocument {
            resource: resource.to_owned(),
            pointer: pointer.to_owned(),
            message: "resource schema must be an object".into(),
        })?;
    match object.get("type") {
        None => {}
        Some(Value::String(ty)) if ty == "object" => {}
        Some(Value::Array(types)) if types.iter().any(|ty| ty.as_str() == Some("object")) => {}
        Some(_) => {
            return Err(OpenApiImportError::MalformedDocument {
                resource: resource.to_owned(),
                pointer: format!("{pointer}/type"),
                message: "resource schema must describe an object".into(),
            });
        }
    }
    let mut has_unsupported_composition = false;
    for composition in ["allOf", "oneOf", "anyOf"] {
        if let Some(value) = object.get(composition) {
            if !value.is_array() {
                return Err(OpenApiImportError::MalformedDocument {
                    resource: resource.to_owned(),
                    pointer: format!("{pointer}/{composition}"),
                    message: "composition must be an array".into(),
                });
            }
            has_unsupported_composition = true;
        }
    }
    let properties = if has_unsupported_composition {
        None
    } else {
        match object.get("properties") {
            Some(Value::Object(properties)) => Some(properties),
            Some(_) => {
                return Err(OpenApiImportError::MalformedDocument {
                    resource: resource.to_owned(),
                    pointer: format!("{pointer}/properties"),
                    message: "properties must be an object".into(),
                });
            }
            None => None,
        }
    };
    let required: BTreeSet<String> = match object.get("required") {
        None => BTreeSet::new(),
        Some(Value::Array(items)) if items.len() <= MAX_SCHEMA_VISITS => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_owned).ok_or_else(|| {
                    OpenApiImportError::MalformedDocument {
                        resource: resource.to_owned(),
                        pointer: format!("{pointer}/required"),
                        message: "required entries must be strings".into(),
                    }
                })
            })
            .collect::<Result<_, _>>()?,
        Some(Value::Array(_)) => {
            return Err(OpenApiImportError::TraversalLimitExceeded {
                resource: resource.to_owned(),
                pointer: format!("{pointer}/required"),
            });
        }
        Some(_) => {
            return Err(OpenApiImportError::MalformedDocument {
                resource: resource.to_owned(),
                pointer: format!("{pointer}/required"),
                message: "required must be an array".into(),
            });
        }
    };
    let parsed_columns = parse_columns(object.get("x-rust-admin-columns"), resource, pointer)?;
    let columns = parsed_columns.hints;
    let mut diagnostics: Vec<_> = parsed_columns
        .duplicates
        .into_iter()
        .map(|field| Diagnostic {
            field,
            code: DiagnosticCode::ExtensionConflict,
        })
        .collect();
    if has_unsupported_composition {
        diagnostics.push(Diagnostic {
            field: "$schema".into(),
            code: DiagnosticCode::UnsupportedShape,
        });
    }
    let mut fields = BTreeMap::<String, FieldDescriptor>::new();

    if let Some(properties) = properties {
        for (key, property_schema) in properties {
            let property_pointer = format!("{pointer}/properties/{}", escape_pointer(key));
            let property_schema =
                resolver.dereference(property_schema, resource, &property_pointer)?;
            let mut field = parse_field(
                key,
                &property_schema,
                required.contains(key),
                &property_pointer,
                resource,
                resolver,
                &mut diagnostics,
            )?;
            if let Some(column) = columns.get(key) {
                if let Some(label) = &column.label {
                    field.label = label.clone();
                }
                if let (Some(schema_readonly), Some(column_readonly)) =
                    (field.declarations.read_only, column.metadata.readonly)
                {
                    if schema_readonly != column_readonly {
                        diagnostics.push(Diagnostic {
                            field: key.clone(),
                            code: DiagnosticCode::ExtensionConflict,
                        });
                    }
                }
                field.column = Some(column.metadata.clone());
            }
            fields.insert(key.clone(), field);
        }
    }

    // Column hints on untyped #73 resources are useful to list views, but do
    // not imply a JSON property type or a permission declaration.
    for (key, column) in columns {
        fields
            .entry(key.clone())
            .or_insert_with(|| FieldDescriptor {
                key: key.clone(),
                label: column.label.clone().unwrap_or_else(|| humanize(&key)),
                description: None,
                kind: FieldKind::Unknown,
                format: None,
                evidence: Evidence::Unknown,
                observations: None,
                declarations: FieldDeclarations::default(),
                name_hint: None,
                column: Some(column.metadata),
            });
    }

    let label = object
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| humanize(resource));
    Ok(ResourceDescriptor {
        name: resource.to_owned(),
        label,
        fields: fields.into_values().collect(),
        diagnostics,
    })
}

#[derive(Default)]
struct ColumnHint {
    label: Option<String>,
    metadata: ColumnMetadata,
}

struct ParsedColumns {
    hints: BTreeMap<String, ColumnHint>,
    duplicates: BTreeSet<String>,
}

fn parse_columns(
    value: Option<&Value>,
    resource: &str,
    pointer: &str,
) -> Result<ParsedColumns, OpenApiImportError> {
    let Some(value) = value else {
        return Ok(ParsedColumns {
            hints: BTreeMap::new(),
            duplicates: BTreeSet::new(),
        });
    };
    let entries = value
        .as_array()
        .ok_or_else(|| OpenApiImportError::MalformedDocument {
            resource: resource.to_owned(),
            pointer: format!("{pointer}/x-rust-admin-columns"),
            message: "column extension must be an array".into(),
        })?;
    if entries.len() > MAX_SCHEMA_VISITS {
        return Err(OpenApiImportError::TraversalLimitExceeded {
            resource: resource.to_owned(),
            pointer: format!("{pointer}/x-rust-admin-columns"),
        });
    }
    let mut columns = BTreeMap::new();
    let mut duplicates = BTreeSet::new();
    for (index, entry) in entries.iter().enumerate() {
        let entry_pointer = format!("{pointer}/x-rust-admin-columns/{index}");
        let object = entry
            .as_object()
            .ok_or_else(|| OpenApiImportError::MalformedDocument {
                resource: resource.to_owned(),
                pointer: entry_pointer.clone(),
                message: "column entry must be an object".into(),
            })?;
        let key = object
            .get("key")
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty())
            .ok_or_else(|| OpenApiImportError::MalformedDocument {
                resource: resource.to_owned(),
                pointer: format!("{entry_pointer}/key"),
                message: "column key must be a non-empty string".into(),
            })?
            .to_owned();
        let label = match object.get("label") {
            None => None,
            Some(Value::String(label)) => Some(label.clone()),
            Some(_) => {
                return Err(OpenApiImportError::MalformedDocument {
                    resource: resource.to_owned(),
                    pointer: format!("{entry_pointer}/label"),
                    message: "column label must be a string".into(),
                });
            }
        };
        let metadata = ColumnMetadata {
            sortable: optional_bool(object, "sortable", resource, &entry_pointer)?,
            searchable: optional_bool(object, "searchable", resource, &entry_pointer)?,
            readonly: optional_bool(object, "readonly", resource, &entry_pointer)?,
        };
        if let std::collections::btree_map::Entry::Vacant(entry) = columns.entry(key.clone()) {
            entry.insert(ColumnHint { label, metadata });
        } else {
            // Keep the first declaration; only report the conflicting key.
            duplicates.insert(key);
        }
    }
    Ok(ParsedColumns {
        hints: columns,
        duplicates,
    })
}

fn optional_bool(
    object: &Map<String, Value>,
    key: &str,
    resource: &str,
    pointer: &str,
) -> Result<Option<bool>, OpenApiImportError> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(OpenApiImportError::MalformedDocument {
            resource: resource.to_owned(),
            pointer: format!("{pointer}/{key}"),
            message: "column metadata must be boolean".into(),
        }),
    }
}

fn parse_field(
    key: &str,
    schema: &Value,
    required: bool,
    pointer: &str,
    resource: &str,
    resolver: &mut Resolver<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<FieldDescriptor, OpenApiImportError> {
    let schema = resolver.dereference(schema, resource, pointer)?;
    let mut read_only = schema_bool(&schema, "readOnly", resource, pointer)?;
    let mut write_only = schema_bool(&schema, "writeOnly", resource, pointer)?;
    if let Some(branch_access) = nullable_branch_access(&schema, resource, pointer, resolver)? {
        read_only = restrictive_access_flag(read_only, branch_access.read_only);
        write_only = restrictive_access_flag(write_only, branch_access.write_only);
    }
    let shape = parse_shape(&schema, resource, pointer, resolver, 0)?;
    if shape.unsupported {
        diagnostics.push(Diagnostic {
            field: key.to_owned(),
            code: DiagnosticCode::UnsupportedShape,
        });
    }
    let evidence = if shape.kind == FieldKind::Unknown {
        Evidence::Unknown
    } else {
        Evidence::Declared
    };
    Ok(FieldDescriptor {
        key: key.to_owned(),
        label: schema
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| humanize(key)),
        description: schema
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_owned),
        kind: shape.kind,
        format: shape.format,
        evidence,
        observations: None,
        declarations: FieldDeclarations {
            required: Some(required),
            nullable: shape.nullable,
            read_only,
            write_only,
            options: shape.options,
            reference_target: None,
        },
        name_hint: None,
        column: None,
    })
}

fn schema_bool(
    schema: &Value,
    name: &str,
    resource: &str,
    pointer: &str,
) -> Result<Option<bool>, OpenApiImportError> {
    match schema.get(name) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(OpenApiImportError::MalformedDocument {
            resource: resource.to_owned(),
            pointer: format!("{pointer}/{name}"),
            message: format!("{name} must be a boolean"),
        }),
    }
}

#[derive(Default)]
struct SchemaAccess {
    read_only: Option<bool>,
    write_only: Option<bool>,
}

fn nullable_branch_access(
    schema: &Value,
    resource: &str,
    pointer: &str,
    resolver: &mut Resolver<'_>,
) -> Result<Option<SchemaAccess>, OpenApiImportError> {
    nullable_branch_access_inner(schema, resource, pointer, resolver, 0)
}

fn nullable_branch_access_inner(
    schema: &Value,
    resource: &str,
    pointer: &str,
    resolver: &mut Resolver<'_>,
    depth: usize,
) -> Result<Option<SchemaAccess>, OpenApiImportError> {
    if depth > MAX_REF_DEPTH {
        return Err(OpenApiImportError::ReferenceDepthExceeded {
            resource: resource.to_owned(),
            pointer: pointer.to_owned(),
        });
    }
    let Some(object) = schema.as_object() else {
        return Ok(None);
    };
    for composition in ["anyOf", "oneOf"] {
        let Some(branches) = object.get(composition) else {
            continue;
        };
        let Some(branches) = branches.as_array() else {
            continue;
        };
        let mut found_null = false;
        let mut non_null = Vec::new();
        for (index, branch) in branches.iter().enumerate() {
            let branch_pointer = format!("{pointer}/{composition}/{index}");
            resolver.visit(resource, &branch_pointer)?;
            let branch = resolver.dereference(branch, resource, &branch_pointer)?;
            if is_null_schema(&branch) {
                found_null = true;
            } else {
                non_null.push((branch, branch_pointer));
            }
        }
        if found_null && non_null.len() == 1 {
            let (branch, branch_pointer) = &non_null[0];
            let nested = nullable_branch_access_inner(
                branch,
                resource,
                branch_pointer,
                resolver,
                depth + 1,
            )?
            .unwrap_or_default();
            return Ok(Some(SchemaAccess {
                read_only: restrictive_access_flag(
                    schema_bool(branch, "readOnly", resource, branch_pointer)?,
                    nested.read_only,
                ),
                write_only: restrictive_access_flag(
                    schema_bool(branch, "writeOnly", resource, branch_pointer)?,
                    nested.write_only,
                ),
            }));
        }
    }
    Ok(None)
}

fn restrictive_access_flag(outer: Option<bool>, branch: Option<bool>) -> Option<bool> {
    if outer == Some(true) || branch == Some(true) {
        Some(true)
    } else if outer.is_some() || branch.is_some() {
        Some(false)
    } else {
        None
    }
}

enum ParsedStringEnum {
    Absent,
    Values(Vec<String>),
    Unsupported,
}

fn parse_string_enum(
    value: Option<&Value>,
    nullable: Option<bool>,
    version: OpenApiVersion,
    resource: &str,
    pointer: &str,
) -> Result<ParsedStringEnum, OpenApiImportError> {
    match value {
        None => Ok(ParsedStringEnum::Absent),
        Some(Value::Array(values)) => {
            let mut options = Vec::new();
            for value in values {
                if let Some(value) = value.as_str() {
                    options.push(value.to_owned());
                } else if value.is_null()
                    && version == OpenApiVersion::V31
                    && nullable == Some(true)
                {
                    // The null enum member is carried by the declaration, not
                    // by the UI's string option list.
                } else {
                    return Ok(ParsedStringEnum::Unsupported);
                }
            }
            Ok(ParsedStringEnum::Values(options))
        }
        Some(_) => Err(OpenApiImportError::MalformedDocument {
            resource: resource.to_owned(),
            pointer: format!("{pointer}/enum"),
            message: "enum must be an array".into(),
        }),
    }
}

struct ShapeInfo {
    kind: FieldKind,
    format: Option<FieldFormat>,
    options: Vec<String>,
    nullable: Option<bool>,
    enum_constrained: bool,
    unsupported: bool,
}

fn parse_shape(
    schema: &Value,
    resource: &str,
    pointer: &str,
    resolver: &mut Resolver<'_>,
    depth: usize,
) -> Result<ShapeInfo, OpenApiImportError> {
    resolver.visit(resource, pointer)?;
    if depth > MAX_REF_DEPTH {
        return Err(OpenApiImportError::ReferenceDepthExceeded {
            resource: resource.to_owned(),
            pointer: pointer.to_owned(),
        });
    }
    let schema = resolver.dereference(schema, resource, pointer)?;
    let object = match &schema {
        Value::Object(object) => object,
        Value::Bool(_) if resolver.version == OpenApiVersion::V31 => {
            return Ok(unsupported_shape(None));
        }
        _ => {
            return Err(OpenApiImportError::MalformedDocument {
                resource: resource.to_owned(),
                pointer: pointer.to_owned(),
                message: "field schema must be an object".into(),
            });
        }
    };
    let mut nullable = match resolver.version {
        OpenApiVersion::V30 => match object.get("nullable") {
            None => None,
            Some(Value::Bool(value)) => Some(*value),
            Some(_) => {
                return Err(OpenApiImportError::MalformedDocument {
                    resource: resource.to_owned(),
                    pointer: format!("{pointer}/nullable"),
                    message: "nullable must be a boolean".into(),
                });
            }
        },
        OpenApiVersion::V31 => None,
    };

    if let Some(all_of) = object.get("allOf") {
        if !all_of.is_array() {
            return Err(OpenApiImportError::MalformedDocument {
                resource: resource.to_owned(),
                pointer: format!("{pointer}/allOf"),
                message: "composition must be an array".into(),
            });
        }
        return Ok(unsupported_shape(nullable));
    }

    for composition in ["anyOf", "oneOf"] {
        if let Some(branches) = object.get(composition) {
            let branches =
                branches
                    .as_array()
                    .ok_or_else(|| OpenApiImportError::MalformedDocument {
                        resource: resource.to_owned(),
                        pointer: format!("{pointer}/{composition}"),
                        message: "composition must be an array".into(),
                    })?;
            let mut non_null = Vec::new();
            for (index, branch) in branches.iter().enumerate() {
                let branch_pointer = format!("{pointer}/{composition}/{index}");
                resolver.visit(resource, &branch_pointer)?;
                let branch = resolver.dereference(branch, resource, &branch_pointer)?;
                if is_null_schema(&branch) {
                    nullable = Some(true);
                } else {
                    non_null.push((index, branch));
                }
            }
            if non_null.len() == 1 && nullable == Some(true) {
                let (index, branch) = &non_null[0];
                let mut shape = parse_shape(
                    branch,
                    resource,
                    &format!("{pointer}/{composition}/{index}"),
                    resolver,
                    depth + 1,
                )?;
                if composition == "oneOf" && shape.nullable == Some(true) {
                    return Ok(unsupported_shape(Some(true)));
                }
                shape.nullable = Some(true);
                if shape.kind == FieldKind::String {
                    if let Some(format) = object
                        .get("format")
                        .and_then(Value::as_str)
                        .and_then(format_hint)
                    {
                        shape.format = Some(format);
                    }
                    match parse_string_enum(
                        object.get("enum"),
                        Some(true),
                        resolver.version,
                        resource,
                        pointer,
                    )? {
                        ParsedStringEnum::Absent => {}
                        ParsedStringEnum::Values(options) => {
                            let outer_has_enum = object.get("enum").is_some();
                            let outer_allows_null = object
                                .get("enum")
                                .and_then(Value::as_array)
                                .is_some_and(|values| values.iter().any(Value::is_null));
                            let branch_has_enum =
                                branch.get("enum").is_some() || shape.enum_constrained;
                            shape.enum_constrained |= outer_has_enum;
                            shape.options = if branch_has_enum {
                                shape
                                    .options
                                    .into_iter()
                                    .filter(|option| options.contains(option))
                                    .collect()
                            } else {
                                options.clone()
                            };
                            if branch_has_enum && shape.options.is_empty() {
                                if outer_allows_null {
                                    return Ok(ShapeInfo {
                                        kind: FieldKind::Unknown,
                                        format: None,
                                        options: options.clone(),
                                        nullable: Some(true),
                                        enum_constrained: true,
                                        unsupported: false,
                                    });
                                }
                                return Ok(unsupported_shape(Some(false)));
                            }
                            if object.get("enum").is_some() && !outer_allows_null {
                                shape.nullable = Some(false);
                            }
                        }
                        ParsedStringEnum::Unsupported => return Ok(unsupported_shape(Some(true))),
                    }
                }
                return Ok(shape);
            }
            return Ok(unsupported_shape(nullable));
        }
    }

    let declared_type = object.get("type");
    let base_type = match declared_type {
        Some(Value::String(ty)) => Some(ty.as_str()),
        Some(Value::Array(types)) => {
            let mut non_null = Vec::new();
            for ty in types {
                let ty = ty
                    .as_str()
                    .ok_or_else(|| OpenApiImportError::MalformedDocument {
                        resource: resource.to_owned(),
                        pointer: format!("{pointer}/type"),
                        message: "type array entries must be strings".into(),
                    })?;
                if ty == "null" {
                    nullable = Some(true);
                } else {
                    non_null.push(ty);
                }
            }
            if non_null.len() == 1 {
                Some(non_null[0])
            } else if non_null.is_empty() {
                let options = match parse_string_enum(
                    object.get("enum"),
                    nullable,
                    resolver.version,
                    resource,
                    pointer,
                )? {
                    ParsedStringEnum::Absent => Vec::new(),
                    ParsedStringEnum::Values(opts) => opts,
                    ParsedStringEnum::Unsupported => return Ok(unsupported_shape(nullable)),
                };
                return Ok(ShapeInfo {
                    kind: FieldKind::Unknown,
                    format: None,
                    options,
                    nullable: Some(true),
                    enum_constrained: object.get("enum").is_some(),
                    unsupported: false,
                });
            } else {
                return Ok(unsupported_shape(nullable));
            }
        }
        Some(_) => {
            return Err(OpenApiImportError::MalformedDocument {
                resource: resource.to_owned(),
                pointer: format!("{pointer}/type"),
                message: "type must be a string or string array".into(),
            });
        }
        None => None,
    };

    if base_type == Some("null") {
        let options = match parse_string_enum(
            object.get("enum"),
            nullable,
            resolver.version,
            resource,
            pointer,
        )? {
            ParsedStringEnum::Absent => Vec::new(),
            ParsedStringEnum::Values(opts) => opts,
            ParsedStringEnum::Unsupported => return Ok(unsupported_shape(nullable)),
        };
        return Ok(ShapeInfo {
            kind: FieldKind::Unknown,
            format: None,
            options,
            nullable: Some(true),
            enum_constrained: object.get("enum").is_some(),
            unsupported: false,
        });
    }

    if base_type.is_none()
        && object.get("type").is_none()
        && resolver.version == OpenApiVersion::V31
        && object
            .get("enum")
            .and_then(Value::as_array)
            .is_some_and(|values| values.iter().any(Value::is_null))
    {
        nullable = Some(true);
    }

    let options = match parse_string_enum(
        object.get("enum"),
        nullable,
        resolver.version,
        resource,
        pointer,
    )? {
        ParsedStringEnum::Absent => Vec::new(),
        ParsedStringEnum::Values(options) => options,
        ParsedStringEnum::Unsupported => return Ok(unsupported_shape(nullable)),
    };
    if resolver.version == OpenApiVersion::V31
        && nullable == Some(true)
        && object.get("enum").is_some()
        && !object
            .get("enum")
            .and_then(Value::as_array)
            .is_some_and(|values| values.iter().any(Value::is_null))
    {
        nullable = Some(false);
    }
    if object.get("enum").is_some() && base_type.is_some_and(|ty| ty != "string") {
        return Ok(unsupported_shape(nullable));
    }
    let base_type = base_type.or_else(|| (!options.is_empty()).then_some("string"));
    let Some(base_type) = base_type else {
        return Ok(ShapeInfo {
            kind: FieldKind::Unknown,
            format: None,
            options,
            nullable,
            enum_constrained: object.get("enum").is_some(),
            unsupported: false,
        });
    };
    nullable.get_or_insert(false);

    let (kind, format, unsupported) = match base_type {
        "string" => (
            FieldKind::String,
            object
                .get("format")
                .and_then(Value::as_str)
                .and_then(format_hint),
            false,
        ),
        "integer" => (FieldKind::Integer, None, false),
        "number" => (FieldKind::Number, None, false),
        "boolean" => (FieldKind::Boolean, None, false),
        "array" => {
            let Some(items) = object.get("items") else {
                return Err(OpenApiImportError::MissingSchema {
                    resource: resource.to_owned(),
                    pointer: format!("{pointer}/items"),
                });
            };
            let item_shape = parse_shape(
                items,
                resource,
                &format!("{pointer}/items"),
                resolver,
                depth + 1,
            )?;
            if item_shape.unsupported
                || item_shape.nullable == Some(true)
                || matches!(
                    item_shape.kind,
                    FieldKind::Unknown | FieldKind::Array(_) | FieldKind::Json
                )
            {
                (FieldKind::Json, None, true)
            } else {
                (FieldKind::Array(Box::new(item_shape.kind)), None, false)
            }
        }
        // Nested objects and unsupported JSON-Schema forms are deliberately
        // not flattened into guessed fields.
        _ => (FieldKind::Json, None, true),
    };
    Ok(ShapeInfo {
        kind,
        format,
        options,
        nullable,
        enum_constrained: object.get("enum").is_some(),
        unsupported,
    })
}

fn unsupported_shape(nullable: Option<bool>) -> ShapeInfo {
    ShapeInfo {
        kind: FieldKind::Json,
        format: None,
        options: Vec::new(),
        nullable,
        enum_constrained: false,
        unsupported: true,
    }
}

fn is_null_schema(schema: &Value) -> bool {
    match schema.get("type") {
        Some(Value::String(ty)) => ty == "null",
        Some(Value::Array(types)) => types.len() == 1 && types[0].as_str() == Some("null"),
        _ => false,
    }
}

fn format_hint(format: &str) -> Option<FieldFormat> {
    match format {
        "date" => Some(FieldFormat::Date),
        "date-time" => Some(FieldFormat::DateTime),
        "email" => Some(FieldFormat::Email),
        "uri" => Some(FieldFormat::Url),
        _ => None,
    }
}

fn humanize(value: &str) -> String {
    let label = value
        .split(['_', '-'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    if label.is_empty() {
        value.to_owned()
    } else {
        label
    }
}

fn escape_pointer(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

#[derive(Default)]
struct ImportBudget {
    work: usize,
    materialized_bytes: usize,
}

impl ImportBudget {
    fn charge_work(
        &mut self,
        amount: usize,
        resource: &str,
        pointer: &str,
    ) -> Result<(), OpenApiImportError> {
        self.work = self.work.saturating_add(amount);
        if self.work > MAX_SCHEMA_VISITS {
            return Err(OpenApiImportError::TraversalLimitExceeded {
                resource: resource.to_owned(),
                pointer: pointer.to_owned(),
            });
        }
        Ok(())
    }

    fn charge_materialization(
        &mut self,
        value: &Value,
        resource: &str,
        pointer: &str,
    ) -> Result<(), OpenApiImportError> {
        enum Frame<'a> {
            Value(&'a Value),
            Array(std::slice::Iter<'a, Value>),
            Object(serde_json::map::Iter<'a>),
        }

        let mut stack = vec![Frame::Value(value)];
        let mut bytes = 0usize;
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Value(Value::Null) | Frame::Value(Value::Bool(_)) => {
                    self.charge_work(1, resource, pointer)?;
                    bytes = bytes.saturating_add(8);
                }
                Frame::Value(Value::Number(_)) => {
                    self.charge_work(1, resource, pointer)?;
                    bytes = bytes.saturating_add(32);
                }
                Frame::Value(Value::String(value)) => {
                    self.charge_work(1, resource, pointer)?;
                    bytes = bytes.saturating_add(value.len().saturating_add(2));
                }
                Frame::Value(Value::Array(values)) => {
                    self.charge_work(1, resource, pointer)?;
                    bytes = bytes.saturating_add(2);
                    stack.push(Frame::Array(values.iter()));
                }
                Frame::Value(Value::Object(values)) => {
                    self.charge_work(1, resource, pointer)?;
                    bytes = bytes.saturating_add(2);
                    stack.push(Frame::Object(values.iter()));
                }
                Frame::Array(mut values) => {
                    if let Some(value) = values.next() {
                        self.charge_work(1, resource, pointer)?;
                        stack.push(Frame::Array(values));
                        stack.push(Frame::Value(value));
                    }
                }
                Frame::Object(mut values) => {
                    if let Some((key, value)) = values.next() {
                        self.charge_work(1, resource, pointer)?;
                        bytes = bytes.saturating_add(key.len().saturating_add(3));
                        stack.push(Frame::Object(values));
                        stack.push(Frame::Value(value));
                    }
                }
            }
            if self.materialized_bytes.saturating_add(bytes) > MAX_MATERIALIZED_BYTES {
                return Err(OpenApiImportError::TraversalLimitExceeded {
                    resource: resource.to_owned(),
                    pointer: pointer.to_owned(),
                });
            }
        }
        self.materialized_bytes = self.materialized_bytes.saturating_add(bytes);
        Ok(())
    }
}

struct Resolver<'a> {
    document: &'a Value,
    version: OpenApiVersion,
    stack: Vec<String>,
    budget: Rc<RefCell<ImportBudget>>,
}

impl<'a> Resolver<'a> {
    fn new(
        document: &'a Value,
        version: OpenApiVersion,
        budget: Rc<RefCell<ImportBudget>>,
    ) -> Self {
        Self {
            document,
            version,
            stack: Vec::new(),
            budget,
        }
    }

    fn visit(&mut self, resource: &str, pointer: &str) -> Result<(), OpenApiImportError> {
        self.budget.borrow_mut().charge_work(1, resource, pointer)
    }

    fn clone_value(
        &mut self,
        value: &Value,
        resource: &str,
        pointer: &str,
    ) -> Result<Value, OpenApiImportError> {
        self.budget
            .borrow_mut()
            .charge_materialization(value, resource, pointer)?;
        Ok(value.clone())
    }

    fn dereference(
        &mut self,
        schema: &Value,
        resource: &str,
        pointer: &str,
    ) -> Result<Value, OpenApiImportError> {
        let Some(reference) = schema.get("$ref") else {
            self.budget
                .borrow_mut()
                .charge_materialization(schema, resource, pointer)?;
            return Ok(schema.clone());
        };
        let Some(reference) = reference.as_str() else {
            return Err(OpenApiImportError::MalformedDocument {
                resource: resource.to_owned(),
                pointer: format!("{pointer}/$ref"),
                message: "$ref must be a string".into(),
            });
        };
        self.visit(resource, pointer)?;
        if !reference.starts_with('#') {
            return Err(OpenApiImportError::ExternalReference {
                resource: resource.to_owned(),
                pointer: pointer.to_owned(),
                reference: reference.to_owned(),
            });
        }
        let supported = reference.starts_with("#/components/schemas/")
            || reference.starts_with("#/components/parameters/");
        if !supported {
            return Err(OpenApiImportError::UnsupportedReference {
                resource: resource.to_owned(),
                pointer: pointer.to_owned(),
                reference: reference.to_owned(),
            });
        }
        if self.stack.iter().any(|active| active == reference) {
            return Err(OpenApiImportError::CyclicReference {
                resource: resource.to_owned(),
                pointer: pointer.to_owned(),
                reference: reference.to_owned(),
            });
        }
        if self.stack.len() >= MAX_REF_DEPTH {
            return Err(OpenApiImportError::ReferenceDepthExceeded {
                resource: resource.to_owned(),
                pointer: pointer.to_owned(),
            });
        }
        let Some(json_pointer) = reference.strip_prefix('#') else {
            return Err(OpenApiImportError::UnsupportedReference {
                resource: resource.to_owned(),
                pointer: pointer.to_owned(),
                reference: reference.to_owned(),
            });
        };
        let target = self.document.pointer(json_pointer).ok_or_else(|| {
            OpenApiImportError::MissingReference {
                resource: resource.to_owned(),
                pointer: pointer.to_owned(),
                reference: reference.to_owned(),
            }
        })?;
        self.stack.push(reference.to_owned());
        let resolved = self.dereference(target, resource, reference);
        self.stack.pop();
        let mut resolved = resolved?;
        if self.version == OpenApiVersion::V31 {
            if let (Some(target), Some(siblings)) = (resolved.as_object_mut(), schema.as_object()) {
                for (key, value) in siblings {
                    if key == "$ref" {
                        continue;
                    }
                    let annotation_sibling = matches!(
                        key.as_str(),
                        "title"
                            | "description"
                            | "summary"
                            | "example"
                            | "examples"
                            | "deprecated"
                            | "default"
                            | "externalDocs"
                    );
                    if !annotation_sibling
                        && target
                            .get(key)
                            .is_some_and(|referenced| referenced != value)
                    {
                        return Err(OpenApiImportError::MalformedDocument {
                            resource: resource.to_owned(),
                            pointer: format!("{pointer}/{key}"),
                            message: format!(
                                "OpenAPI 3.1 reference sibling conflicts with referenced schema keyword {key:?}"
                            ),
                        });
                    }
                    self.budget.borrow_mut().charge_materialization(
                        value,
                        resource,
                        &format!("{pointer}/{key}"),
                    )?;
                    target.insert(key.clone(), value.clone());
                }
            }
        }
        Ok(resolved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DiagnosticCode, Evidence};
    use serde_json::json;

    fn document(version: &str, paths: Value, schemas: Value) -> Value {
        json!({
            "openapi": version,
            "info": {"title": "fixture", "version": "1"},
            "paths": paths,
            "components": {"schemas": schemas}
        })
    }

    fn generated_schema() -> Value {
        json!({
            "type":"object",
            "properties": {
                "id": {"type":"integer", "readOnly":true, "title":"Identifier"},
                "display_name": {"type":"string", "format":"email", "description":"Primary contact", "enum":["a@example.test","b@example.test"]},
                "tags": {"type":"array", "items":{"type":"string"}},
                "maybe": {"anyOf":[{"type":"string"},{"type":"null"}]}
            },
            "required":["id","display_name"],
            "x-rust-admin-columns":[
                {"key":"id","label":"ID","sortable":true,"searchable":false,"readonly":true},
                {"key":"display_name","label":"Contact","sortable":true,"searchable":true,"readonly":false},
                {"key":"tags","label":"Tags","sortable":false,"searchable":false,"readonly":false},
                {"key":"actions","label":"Actions","sortable":false,"searchable":false,"readonly":true}
            ]
        })
    }

    fn get_route(schema: Value) -> Value {
        json!({"get":{"responses":{"200":{"content":{"application/json":{"schema":schema}}}}}})
    }

    fn get_route_with_response(code: &str, schema: Value) -> Value {
        let mut route = get_route(schema);
        let responses = route["get"]["responses"].as_object_mut().unwrap();
        let response = responses.remove("200").unwrap();
        responses.insert(code.to_owned(), response);
        route
    }

    fn routes(item: Value, collection: Value) -> Value {
        json!({
            "/api/widgets": get_route(collection),
            "/api/widgets/{id}": get_route(item)
        })
    }

    #[test]
    fn imports_generated_31_catalog_with_types_requiredness_and_column_hints() {
        let schema = generated_schema();
        let doc = document(
            "3.1.0",
            routes(
                json!({"$ref":"#/components/schemas/Widgets"}),
                json!({
                    "type":"object",
                    "required":["data","total"],
                    "properties": {
                        "data":{"type":"array","items":{"$ref":"#/components/schemas/Widgets"}},
                        "total":{"type":"integer"}
                    }
                }),
            ),
            json!({"Widgets":schema}),
        );
        let all = import_openapi(&doc).unwrap();
        assert_eq!(all.len(), 1);
        let descriptor = &all[0];
        assert_eq!(descriptor.name, "widgets");
        assert_eq!(descriptor.label, "Widgets");
        assert_eq!(descriptor.fields.len(), 5);
        let id = descriptor.field("id").unwrap();
        assert_eq!(id.kind, FieldKind::Integer);
        assert_eq!(id.declarations.required, Some(true));
        assert_eq!(id.declarations.read_only, Some(true));
        assert_eq!(id.column.as_ref().unwrap().sortable, Some(true));
        assert_eq!(id.label, "ID");
        let email = descriptor.field("display_name").unwrap();
        assert_eq!(email.kind, FieldKind::String);
        assert_eq!(email.format, Some(FieldFormat::Email));
        assert_eq!(
            email.declarations.options,
            ["a@example.test", "b@example.test"]
        );
        assert_eq!(email.declarations.required, Some(true));
        assert_eq!(email.label, "Contact");
        assert_eq!(email.description.as_deref(), Some("Primary contact"));
        assert_eq!(
            descriptor.field("tags").unwrap().kind,
            FieldKind::Array(Box::new(FieldKind::String))
        );
        assert_eq!(
            descriptor.field("maybe").unwrap().declarations.nullable,
            Some(true)
        );
        let actions = descriptor.field("actions").unwrap();
        assert_eq!(actions.kind, FieldKind::Unknown);
        assert_eq!(actions.evidence, Evidence::Unknown);
        assert_eq!(actions.name_hint, None);
        assert_eq!(actions.label, "Actions");
        assert_eq!(actions.declarations, FieldDeclarations::default());
    }

    #[test]
    fn imports_30_refs_formats_enum_arrays_and_access_flags() {
        let doc = document(
            "3.0.3",
            json!({"/api/orders": get_route(json!({
                "type":"array", "items":{"$ref":"#/components/schemas/Order~1Item"}
            }))}),
            json!({
                "Order/Item": {
                    "type":"object", "required":["id"],
                    "properties": {
                        "id":{"type":"integer"},
                        "created":{"type":"string","format":"date-time","readOnly":true},
                        "kind":{"type":"string","enum":["new","paid"]},
                        "labels":{"type":"array","items":{"type":"string"}},
                        "secret":{"type":"string","writeOnly":true},
                        "nullable":{"type":"string","nullable":true}
                    }
                }
            }),
        );
        let imported = import_openapi(&doc).unwrap();
        assert_eq!(imported[0].name, "orders");
        assert_eq!(
            imported[0].field("created").unwrap().format,
            Some(FieldFormat::DateTime)
        );
        assert_eq!(
            imported[0].field("created").unwrap().declarations.read_only,
            Some(true)
        );
        assert_eq!(
            imported[0].field("kind").unwrap().declarations.options,
            ["new", "paid"]
        );
        assert_eq!(
            imported[0].field("labels").unwrap().kind,
            FieldKind::Array(Box::new(FieldKind::String))
        );
        assert_eq!(
            imported[0].field("secret").unwrap().declarations.write_only,
            Some(true)
        );
        assert_eq!(
            imported[0].field("nullable").unwrap().declarations.nullable,
            Some(true)
        );
    }

    #[test]
    fn bulk_discovery_ignores_post_only_routes() {
        let doc = document(
            "3.1.0",
            json!({
                "/api/login":{"post":{"responses":{"200":{"description":"ok"}}}},
                "/api/items":get_route(json!({"type":"object","properties":{"id":{"type":"integer"}}}))
            }),
            json!({}),
        );
        let imported = import_openapi(&doc).unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].name, "items");
    }

    #[test]
    fn component_selection_works_when_openapi_31_omits_paths() {
        let doc = json!({
            "openapi":"3.1.0",
            "info":{"title":"fixture","version":"1"},
            "components":{"schemas":{"Account":{"type":"object","properties":{"active":{"type":"boolean"}}}}}
        });
        let selected = import_openapi_resource(&doc, "Account").unwrap();
        assert_eq!(selected.field("active").unwrap().kind, FieldKind::Boolean);
        assert!(import_openapi(&doc).unwrap().is_empty());

        let malformed = json!({"openapi":"3.1.0","paths":false,"components":{"schemas":{"Account":{"type":"object"}}}});
        assert!(matches!(
            import_openapi_resource(&malformed, "Account"),
            Err(OpenApiImportError::MissingObject { .. })
        ));
    }

    #[test]
    fn explicit_selection_uses_bulk_route_grammar_before_component_fallback() {
        let doc = document(
            "3.1.0",
            json!({"/api/items/extra":get_route(json!({
                "type":"object","properties":{"route_field":{"type":"string"}}
            }))}),
            json!({"items/extra":{"type":"object","properties":{"component_field":{"type":"boolean"}}}}),
        );
        let selected = import_openapi_resource(&doc, "items/extra").unwrap();
        assert!(selected.field("route_field").is_none());
        assert_eq!(
            selected.field("component_field").unwrap().kind,
            FieldKind::Boolean
        );

        let no_component = document(
            "3.1.0",
            json!({"/api/items/extra":get_route(json!({"type":"object"}))}),
            json!({"Other":{"type":"object"}}),
        );
        assert!(matches!(
            import_openapi_resource(&no_component, "items/extra"),
            Err(OpenApiImportError::ResourceNotFound { .. })
        ));
    }

    #[test]
    fn direct_collection_object_with_data_property_is_not_mistaken_for_an_envelope() {
        let doc = document(
            "3.1.0",
            json!({"/api/items":get_route(json!({
                "type":"object","required":["data","total"],"properties":{"data":{"type":"string"},"total":{"type":"integer"},"id":{"type":"integer"}}
            }))}),
            json!({}),
        );
        let imported = import_openapi(&doc).unwrap();
        assert_eq!(imported[0].field("data").unwrap().kind, FieldKind::String);
        assert_eq!(imported[0].field("id").unwrap().kind, FieldKind::Integer);
    }

    #[test]
    fn conflicting_success_response_schemas_return_contextual_error() {
        let mut route = get_route(json!({
            "type":"object","properties":{"first":{"type":"string"}}
        }));
        route["get"]["responses"]["206"] = json!({
            "content":{"application/json":{"schema":{
                "type":"object","properties":{"second":{"type":"integer"}}
            }}}
        });
        let doc = document("3.1.0", json!({"/api/items":route}), json!({}));
        assert!(matches!(
            import_openapi(&doc),
            Err(OpenApiImportError::ConflictingResponseSchemas { .. })
        ));

        let schema = json!({"type":"object","properties":{"first":{"type":"string"}}});
        let mut equivalent_route = get_route(schema.clone());
        equivalent_route["get"]["responses"]["206"] = json!({
            "content":{"application/json":{"schema":schema}}
        });
        let equivalent = document("3.1.0", json!({"/api/items":equivalent_route}), json!({}));
        assert_eq!(
            import_openapi(&equivalent).unwrap()[0]
                .field("first")
                .unwrap()
                .kind,
            FieldKind::String
        );
    }

    #[test]
    fn equivalent_success_responses_resolve_nested_schema_references() {
        let mut route = get_route(json!({
            "type":"object","properties":{"id":{"$ref":"#/components/schemas/Id"}}
        }));
        route["get"]["responses"]["206"] = json!({
            "content":{"application/json":{"schema":{
                "type":"object","properties":{"id":{"type":"integer"}}
            }}}
        });
        let doc = document(
            "3.1.0",
            json!({"/api/items":route}),
            json!({"Id":{"type":"integer"}}),
        );
        let imported = import_openapi(&doc).unwrap();
        assert_eq!(imported[0].field("id").unwrap().kind, FieldKind::Integer);
    }

    #[test]
    fn conflicting_json_media_schemas_are_reported() {
        let mut route = get_route(json!({
            "type":"object","properties":{"first":{"type":"string"}}
        }));
        route["get"]["responses"]["200"]["content"]["application/problem+json"] = json!({
            "schema":{"type":"object","properties":{"second":{"type":"integer"}}}
        });
        let doc = document("3.1.0", json!({"/api/items":route}), json!({}));
        assert!(matches!(
            import_openapi(&doc),
            Err(OpenApiImportError::ConflictingResponseSchemas { .. })
        ));
    }

    #[test]
    fn page_envelope_detection_resolves_referenced_total_schema() {
        let doc = document(
            "3.1.0",
            json!({"/api/items":get_route(json!({
                "type":"object","required":["data","total"],"properties":{
                    "data":{"type":"array","items":{"type":"object","properties":{"id":{"type":"integer"}}}},
                    "total":{"$ref":"#/components/schemas/Count"}
                }
            }))}),
            json!({"Count":{"type":"integer"}}),
        );
        let imported = import_openapi(&doc).unwrap();
        assert!(imported[0].field("id").is_some());
        assert!(imported[0].field("data").is_none());
        assert!(imported[0].field("total").is_none());
    }

    #[test]
    fn unsupported_resource_compositions_keep_only_unknown_column_hints() {
        let doc = document(
            "3.1.0",
            json!({"/health":{"get":{"responses":{}}}}),
            json!({"Account":{
                "allOf":[{"type":"object","properties":{"id":{"type":"integer"}}}],
                "x-rust-admin-columns":[{"key":"id","label":"ID","sortable":true}]
            }}),
        );
        let resource = import_openapi_resource(&doc, "Account").unwrap();
        let id = resource.field("id").unwrap();
        assert_eq!(id.kind, FieldKind::Unknown);
        assert_eq!(id.column.as_ref().unwrap().sortable, Some(true));
        assert!(resource.diagnostics.contains(&Diagnostic {
            field: "$schema".into(),
            code: DiagnosticCode::UnsupportedShape,
        }));
    }

    #[test]
    fn boolean_schemas_are_unknown_in_31_and_invalid_in_30() {
        let v31 = document(
            "3.1.0",
            json!({"/api/items":get_route(json!({"type":"object","properties":{"payload":true}}))}),
            json!({}),
        );
        let field = import_openapi(&v31).unwrap().remove(0).fields.remove(0);
        assert_eq!(field.kind, FieldKind::Json);
        assert!(field.evidence == Evidence::Declared);

        let v30 = document(
            "3.0.3",
            json!({"/api/items":get_route(json!({"type":"object","properties":{"payload":true}}))}),
            json!({}),
        );
        assert!(matches!(
            import_openapi(&v30),
            Err(OpenApiImportError::MalformedDocument { .. })
        ));
    }

    #[test]
    fn null_unions_preserve_outer_formats_and_branch_access_flags() {
        let doc = document(
            "3.1.0",
            json!({"/api/items":get_route(json!({"type":"object","properties":{
                "email":{"anyOf":[{"type":"string"},{"type":"null"}],"format":"email"},
                "secret":{"anyOf":[{"type":"string","writeOnly":true},{"type":"null"}]},
                "internal":{"oneOf":[{"$ref":"#/components/schemas/PrivateText"},{"type":"null"}]},
                "nested_access":{"anyOf":[{"anyOf":[{"type":"string","readOnly":true},{"type":"null"}]},{"type":"null"}]},
                "union_enum":{"anyOf":[{"type":"string"},{"type":"null"}],"enum":["active","paused",null]},
                "non_null_enum":{"anyOf":[{"type":"string"},{"type":"null"}],"enum":["active","paused"]},
                "intersected_enum":{"anyOf":[{"type":"string","enum":["active"]},{"type":"null"}],"enum":["active","paused",null]},
                "null_only_enum":{"anyOf":[{"type":"string","enum":["active"]},{"type":"null"}],"enum":["paused",null]},
                "nested_enum":{"anyOf":[{"anyOf":[{"type":"string","enum":["active"]},{"type":"null"}]},{"type":"null"}],"enum":["active","paused",null]},
                "nested_one_enum":{"oneOf":[{"type":"string","enum":["active"]},{"type":"null"}],"enum":["active","paused",null]},
                "triple_nested_enum":{"anyOf":[{"anyOf":[{"anyOf":[{"type":"string"},{"type":"null"}],"enum":["active",null]},{"type":"null"}]},{"type":"null"}],"enum":["active","paused",null]},
                "empty_nested_constraint":{"anyOf":[{"anyOf":[{"anyOf":[{"type":"string"},{"type":"null"}],"enum":["active",null]},{"type":"null"}]},{"type":"null"}],"enum":["paused",null]},
                "null_enum":{"enum":[null]},
                "overlapping_one_of":{"oneOf":[{"enum":["active",null]},{"type":"null"}]},
                "empty_nested_enum":{"anyOf":[{"anyOf":[{"type":"string","enum":["active"]},{"type":"null"}]},{"type":"null"}],"enum":["paused"]}
            }}))}),
            json!({"PrivateText":{"type":"string","readOnly":true}}),
        );
        let item = import_openapi(&doc).unwrap().remove(0);
        assert_eq!(
            item.field("email").unwrap().format,
            Some(FieldFormat::Email)
        );
        assert_eq!(
            item.field("secret").unwrap().declarations.write_only,
            Some(true)
        );
        assert_eq!(
            item.field("internal").unwrap().declarations.read_only,
            Some(true)
        );
        assert_eq!(
            item.field("nested_access").unwrap().declarations.read_only,
            Some(true)
        );
        assert_eq!(
            item.field("union_enum").unwrap().declarations.options,
            ["active", "paused"]
        );
        assert_eq!(
            item.field("non_null_enum").unwrap().declarations.nullable,
            Some(false)
        );
        assert_eq!(
            item.field("intersected_enum").unwrap().declarations.options,
            ["active"]
        );
        assert_eq!(
            item.field("null_only_enum").unwrap().kind,
            FieldKind::Unknown
        );
        assert_eq!(
            item.field("null_only_enum").unwrap().declarations.nullable,
            Some(true)
        );
        for key in ["nested_enum", "nested_one_enum", "triple_nested_enum"] {
            assert_eq!(item.field(key).unwrap().declarations.options, ["active"]);
        }
        assert_eq!(
            item.field("empty_nested_constraint").unwrap().kind,
            FieldKind::Unknown
        );
        assert_eq!(item.field("null_enum").unwrap().kind, FieldKind::Unknown);
        assert_eq!(
            item.field("null_enum").unwrap().declarations.nullable,
            Some(true)
        );
        assert!(!item
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.field == "null_enum"));
        assert_eq!(
            item.field("overlapping_one_of").unwrap().kind,
            FieldKind::Json
        );
        assert!(item.diagnostics.iter().any(|diagnostic| {
            diagnostic.field == "overlapping_one_of"
                && diagnostic.code == DiagnosticCode::UnsupportedShape
        }));
        assert_eq!(
            item.field("empty_nested_enum").unwrap().kind,
            FieldKind::Json
        );
        assert!(item.diagnostics.iter().any(|diagnostic| {
            diagnostic.field == "empty_nested_enum"
                && diagnostic.code == DiagnosticCode::UnsupportedShape
        }));
    }

    #[test]
    fn nullable_string_enum_filters_its_null_value_and_null_only_type_is_nullable() {
        let doc = document(
            "3.1.0",
            json!({"/api/items":get_route(json!({"type":"object","properties":{
                "state":{"type":["string","null"],"enum":["active","paused",null]},
                "only_null":{"type":"null"},
                "invalid_enum":{"type":"string","enum":["active",null]}
            }}))}),
            json!({}),
        );
        let item = import_openapi(&doc).unwrap().remove(0);
        let state = item.field("state").unwrap();
        assert_eq!(state.kind, FieldKind::String);
        assert_eq!(state.declarations.nullable, Some(true));
        assert_eq!(state.declarations.options, ["active", "paused"]);
        let null = item.field("only_null").unwrap();
        assert_eq!(null.kind, FieldKind::Unknown);
        assert_eq!(null.declarations.nullable, Some(true));
        assert_eq!(item.field("invalid_enum").unwrap().kind, FieldKind::Json);
    }

    #[test]
    fn openapi_31_reference_siblings_conflict_instead_of_overriding_targets() {
        let conflict = document(
            "3.1.0",
            json!({"/api/items":get_route(json!({"type":"object","properties":{
                "text":{"$ref":"#/components/schemas/Text","type":"integer","readOnly":false}
            }}))}),
            json!({"Text":{"type":"string","readOnly":true}}),
        );
        assert!(matches!(
            import_openapi(&conflict),
            Err(OpenApiImportError::MalformedDocument { .. })
        ));

        let compatible = document(
            "3.1.0",
            json!({"/api/items":get_route(json!({"type":"object","properties":{
                "text":{"$ref":"#/components/schemas/Text","type":"string","format":"email"},
                "overridden":{"$ref":"#/components/schemas/DescribedText","description":"Contact"}
            }}))}),
            json!({
                "Text":{"type":"string"},
                "DescribedText":{"type":"string","description":"Base"}
            }),
        );
        let fields = import_openapi(&compatible).unwrap().remove(0).fields;
        let field = fields.iter().find(|field| field.key == "text").unwrap();
        assert_eq!(field.kind, FieldKind::String);
        assert_eq!(field.format, Some(FieldFormat::Email));
        assert_eq!(
            fields
                .iter()
                .find(|field| field.key == "overridden")
                .unwrap()
                .description
                .as_deref(),
            Some("Contact")
        );
    }

    #[test]
    fn openapi_30_reference_siblings_do_not_override_the_target() {
        let doc = document(
            "3.0.3",
            json!({"/api/items":get_route(json!({"type":"object","properties":{
                "text":{"$ref":"#/components/schemas/Text","type":"integer","readOnly":false}
            }}))}),
            json!({"Text":{"type":"string","readOnly":true}}),
        );
        let field = import_openapi(&doc).unwrap().remove(0).fields.remove(0);
        assert_eq!(field.kind, FieldKind::String);
        assert_eq!(field.declarations.read_only, Some(true));
    }

    #[test]
    fn bulk_import_shares_its_work_budget_across_resources() {
        let make_resource = || {
            let properties: Map<String, Value> = (0..300)
                .map(|index| (format!("field_{index}"), json!({"type":"string"})))
                .collect();
            get_route(json!({"type":"object","properties":properties}))
        };
        let doc = document(
            "3.1.0",
            json!({"/api/alpha":make_resource(),"/api/beta":make_resource()}),
            json!({}),
        );
        assert!(import_openapi_resource(&doc, "alpha").is_ok());
        assert!(matches!(
            import_openapi(&doc),
            Err(OpenApiImportError::TraversalLimitExceeded { .. })
        ));
    }

    #[test]
    fn explicit_component_selection_works_without_a_recognized_route() {
        let doc = document(
            "3.1.0",
            json!({"/health":{"get":{"responses":{}}}}),
            json!({"BillingAccount":{"type":"object","properties":{"active":{"type":"boolean"}}}}),
        );
        let resource = import_openapi_resource(&doc, "billing_account").unwrap();
        assert_eq!(resource.name, "billing_account");
        assert_eq!(resource.fields[0].key, "active");
        assert_eq!(resource.fields[0].kind, FieldKind::Boolean);
        assert!(import_openapi(&doc).unwrap().is_empty());
    }

    #[test]
    fn mismatched_collection_and_item_schemas_use_item_and_report_diagnostic() {
        let doc = document(
            "3.1.0",
            routes(
                json!({"type":"object","properties":{"id":{"type":"integer"}}}),
                json!({"type":"array","items":{"type":"object","properties":{"name":{"type":"string"}}}}),
            ),
            json!({}),
        );
        let resource = import_openapi_resource(&doc, "widgets").unwrap();
        assert!(resource.field("id").is_some());
        assert!(resource.field("name").is_none());
        assert!(resource.diagnostics.contains(&Diagnostic {
            field: "$schema".into(),
            code: DiagnosticCode::SchemaMismatch,
        }));
    }

    #[test]
    fn supports_both_nullable_encodings_and_keeps_non_nullable_required_distinct() {
        let item = json!({
            "type":"object","properties":{
                "a":{"type":["string","null"]},
                "b":{"anyOf":[{"$ref":"#/components/schemas/Text"},{"type":"null"}]},
                "c":{"type":"string"}
            }
        });
        let doc = document(
            "3.1.0",
            json!({"/api/items":get_route(item)}),
            json!({"Text":{"type":"string","format":"email"}}),
        );
        let resource = import_openapi_resource(&doc, "items").unwrap();
        assert_eq!(
            resource.field("a").unwrap().declarations.nullable,
            Some(true)
        );
        assert_eq!(
            resource.field("b").unwrap().format,
            Some(FieldFormat::Email)
        );
        assert_eq!(
            resource.field("b").unwrap().declarations.nullable,
            Some(true)
        );
        assert_eq!(
            resource.field("c").unwrap().declarations.nullable,
            Some(false)
        );
    }

    #[test]
    fn unsupported_compositions_and_nested_shapes_are_unknown_json_with_diagnostics() {
        let item = json!({
            "type":"object","properties":{
                "variant":{"oneOf":[{"type":"string"},{"type":"integer"}]},
                "nested":{"type":"object","properties":{"name":{"type":"string"}}},
                "nested_array":{"type":"array","items":{"type":"array","items":{"type":"string"}}},
                "untyped_array":{"type":"array","items":{}},
                "all_of":{"allOf":[{"type":"string"}]},
                "integer_enum":{"type":"integer","enum":["one","two"]}
            }
        });
        let doc = document("3.1.0", json!({"/api/items":get_route(item)}), json!({}));
        let resource = import_openapi(&doc).unwrap().remove(0);
        for key in [
            "variant",
            "nested",
            "nested_array",
            "untyped_array",
            "all_of",
            "integer_enum",
        ] {
            assert_eq!(resource.field(key).unwrap().kind, FieldKind::Json);
            assert!(resource
                .diagnostics
                .iter()
                .any(|d| d.field == key && d.code == DiagnosticCode::UnsupportedShape));
        }
    }

    #[test]
    fn reports_missing_cyclic_external_escaped_and_unsupported_references() {
        let cases = [
            (json!({"$ref":"#/components/schemas/Missing"}), "missing"),
            (json!({"$ref":"#/components/schemas/A"}), "cycle"),
            (
                json!({"$ref":"https://example.test/schema.json"}),
                "external",
            ),
            (json!({"$ref":"#/components/responses/Bad"}), "unsupported"),
        ];
        for (schema, expected) in cases {
            let mut schemas = json!({"Root":{"type":"object","properties":{"value":schema}}});
            if expected == "cycle" {
                schemas["A"] = json!({"$ref":"#/components/schemas/B"});
                schemas["B"] = json!({"$ref":"#/components/schemas/A"});
            }
            let doc = document(
                "3.1.0",
                json!({"/api/items":get_route(json!({"$ref":"#/components/schemas/Root"}))}),
                schemas,
            );
            let error = import_openapi(&doc).unwrap_err();
            match (expected, error) {
                ("missing", OpenApiImportError::MissingReference { .. })
                | ("cycle", OpenApiImportError::CyclicReference { .. })
                | ("external", OpenApiImportError::ExternalReference { .. })
                | ("unsupported", OpenApiImportError::UnsupportedReference { .. }) => {}
                (_, other) => panic!("unexpected error: {other:?}"),
            }
        }
        let escaped = document(
            "3.1.0",
            json!({"/api/items":get_route(json!({"$ref":"#/components/schemas/A~1B"}))}),
            json!({"A/B":{"type":"object","properties":{"value":{"type":"string"}}}}),
        );
        assert_eq!(import_openapi(&escaped).unwrap()[0].fields[0].key, "value");
    }

    #[test]
    fn malformed_inputs_and_ambiguous_selection_return_typed_errors() {
        assert!(matches!(
            import_openapi(&json!({"openapi":"3.2.0","paths":{},"components":{"schemas":{}}})),
            Err(OpenApiImportError::UnsupportedVersion { .. })
        ));
        let missing_items = document(
            "3.1.0",
            json!({"/api/items":get_route(json!({"type":"array"}))}),
            json!({}),
        );
        assert!(matches!(
            import_openapi(&missing_items),
            Err(OpenApiImportError::MissingSchema { .. })
        ));
        let ambiguous = document(
            "3.1.0",
            json!({"/health":{}}),
            json!({"UserProfile":{"type":"object"},"User_Profile":{"type":"object"}}),
        );
        assert!(matches!(
            import_openapi_resource(&ambiguous, "user_profile"),
            Err(OpenApiImportError::AmbiguousResource { .. })
        ));
        let malformed = document(
            "3.1.0",
            json!({"/api/items":get_route(json!({"type":"object","properties":[]}))}),
            json!({}),
        );
        assert!(matches!(
            import_openapi(&malformed),
            Err(OpenApiImportError::MalformedDocument { .. })
        ));
    }

    #[test]
    fn extension_hints_never_override_standard_access_metadata_and_report_conflicts() {
        let schema = json!({
            "type":"object",
            "properties":{"secret":{"type":"string","readOnly":true}},
            "x-rust-admin-columns":[{"key":"secret","label":"Safe label","readonly":false}]
        });
        let doc = document("3.1.0", json!({"/api/items":get_route(schema)}), json!({}));
        let resource = import_openapi(&doc).unwrap().remove(0);
        let field = resource.field("secret").unwrap();
        assert_eq!(field.declarations.read_only, Some(true));
        assert_eq!(field.label, "Safe label");
        assert_eq!(field.column.as_ref().unwrap().readonly, Some(false));
        assert!(resource.diagnostics.contains(&Diagnostic {
            field: "secret".into(),
            code: DiagnosticCode::ExtensionConflict,
        }));
    }

    #[test]
    fn discovers_item_only_routes_and_resolves_parameter_component_refs() {
        let route = get_route_with_response("206", json!({"$ref":"#/components/schemas/Account"}));
        let mut route = route;
        route["get"]["parameters"] = json!([
            {"$ref":"#/components/parameters/AccountId"}
        ]);
        let doc = document(
            "3.1.0",
            json!({"/api/accounts/{id}":route}),
            json!({
                "Account":{"type":"object","properties":{"id":{"type":"integer"}}},
                "Identifier":{"type":"integer"}
            }),
        );
        let mut doc = doc;
        doc["components"]["parameters"] = json!({
            "AccountId":{"name":"id","in":"path","required":true,"schema":{"$ref":"#/components/schemas/Identifier"}}
        });
        let imported = import_openapi(&doc).unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].name, "accounts");
        assert_eq!(imported[0].field("id").unwrap().kind, FieldKind::Integer);
    }

    #[test]
    fn materialization_byte_budget_rejects_expanded_copies() {
        let mut budget = ImportBudget {
            work: 0,
            materialized_bytes: MAX_MATERIALIZED_BYTES - 1,
        };
        assert!(matches!(
            budget.charge_materialization(&json!("x"), "items", "/schema"),
            Err(OpenApiImportError::TraversalLimitExceeded { .. })
        ));
    }

    #[test]
    fn bounds_reference_depth_and_schema_traversal() {
        let mut schemas = serde_json::Map::new();
        for index in 0..=MAX_REF_DEPTH + 1 {
            let schema = if index == MAX_REF_DEPTH + 1 {
                json!({"type":"string"})
            } else {
                json!({"$ref":format!("#/components/schemas/S{}", index + 1)})
            };
            schemas.insert(format!("S{index}"), schema);
        }
        let deep = document(
            "3.1.0",
            json!({"/api/items":get_route(json!({"type":"object","properties":{"value":{"$ref":"#/components/schemas/S0"}}}))}),
            Value::Object(schemas),
        );
        assert!(matches!(
            import_openapi(&deep),
            Err(OpenApiImportError::ReferenceDepthExceeded { .. })
        ));

        let properties = (0..=MAX_SCHEMA_VISITS)
            .map(|index| (format!("field_{index:05}"), json!({"type":"string"})))
            .collect();
        let wide = document(
            "3.1.0",
            json!({"/api/items":get_route(json!({"type":"object","properties":Value::Object(properties)}))}),
            json!({}),
        );
        assert!(matches!(
            import_openapi(&wide),
            Err(OpenApiImportError::TraversalLimitExceeded { .. })
        ));
    }

    #[test]
    fn preserves_unknown_schema_nullability_as_unspecified() {
        let doc = document(
            "3.1.0",
            json!({"/api/items":get_route(json!({"type":"object","properties":{"unknown":{"description":"schema omitted"}}}))}),
            json!({}),
        );
        let field = import_openapi(&doc).unwrap().remove(0).fields.remove(0);
        assert_eq!(field.kind, FieldKind::Unknown);
        assert_eq!(field.declarations.nullable, None);
    }

    #[test]
    fn bulk_import_preserves_deterministic_resource_and_field_order() {
        let schema =
            json!({"type":"object","properties":{"z":{"type":"boolean"},"a":{"type":"string"}}});
        let empty_schema = json!({"type":"object","properties":{}});
        let doc = document(
            "3.1.0",
            json!({
                "/api/zeta":{"get":{"responses":{"200":{"content":{"application/json":{"schema":empty_schema}}}}}},
                "/api/alpha":{"get":{"responses":{"200":{"content":{"application/json":{"schema":schema}}}}}}
            }),
            json!({}),
        );
        let names: Vec<_> = import_openapi(&doc)
            .unwrap()
            .into_iter()
            .map(|resource| resource.name)
            .collect();
        assert_eq!(names, ["alpha", "zeta"]);
    }
}
