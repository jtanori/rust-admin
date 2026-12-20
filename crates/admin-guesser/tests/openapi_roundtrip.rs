use admin_core::{
    typed_openapi_document, AdminResource, ColumnDef, FieldSchema, SchemaFieldType, RecordId,
    TypedResourceDocumentation,
};
use admin_guesser::{import_openapi, Evidence, FieldFormat, FieldKind};

#[derive(Clone)]
struct Customer;

impl AdminResource for Customer {
    const RESOURCE_NAME: &'static str = "customers";
    const RESOURCE_LABEL: &'static str = "Customers";
    const RESOURCE_ICON: &'static str = "users";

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
                key: "email",
                label: "Email address",
                sortable: true,
                searchable: true,
                is_badge: false,
                readonly: false,
            },
        ]
    }

    fn field_schemas() -> Vec<FieldSchema> {
        vec![
            FieldSchema {
                key: "id",
                label: "ID",
                kind: SchemaFieldType::Integer,
                required: true,
                readonly: true,
                format: None,
                reference: None,
                options: vec![],
            },
            FieldSchema {
                key: "email",
                label: "Email address",
                kind: SchemaFieldType::String,
                required: true,
                readonly: false,
                format: Some("email"),
                reference: None,
                options: vec![],
            },
        ]
    }

    fn field_value(&self, _key: &str) -> String {
        String::new()
    }
}

#[test]
fn admin_core_typed_and_untyped_31_fixtures_import_without_inventing_types() {
    let typed: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/admin-core-typed-31.json")).unwrap();
    let typed = import_openapi(&typed).unwrap();
    let widget = &typed[0];
    assert_eq!(widget.field("id").unwrap().kind, FieldKind::Integer);
    assert_eq!(widget.field("name").unwrap().kind, FieldKind::String);
    assert_eq!(
        widget.field("name").unwrap().format,
        Some(FieldFormat::Email)
    );
    assert_eq!(
        widget
            .field("id")
            .unwrap()
            .column
            .as_ref()
            .unwrap()
            .sortable,
        Some(true)
    );

    let untyped: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/admin-core-untyped-31.json")).unwrap();
    let untyped = import_openapi(&untyped).unwrap();
    assert_eq!(untyped.len(), 1);
    assert_eq!(untyped[0].fields.len(), 2);
    assert!(untyped[0]
        .fields
        .iter()
        .all(|field| field.kind == FieldKind::Unknown));
    assert!(untyped[0].field("name").unwrap().column.is_some());
}

#[test]
fn independently_authored_openapi_30_fixture_preserves_keys_and_declarations() {
    let document: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/independent-openapi-30.json")).unwrap();
    let invoice = import_openapi(&document).unwrap().remove(0);
    assert_eq!(invoice.name, "invoices");
    assert_eq!(invoice.field("invoice-id").unwrap().key, "invoice-id");
    assert_eq!(
        invoice.field("invoice-id").unwrap().declarations.required,
        Some(true)
    );
    assert_eq!(
        invoice.field("invoice-id").unwrap().declarations.read_only,
        Some(true)
    );
    assert_eq!(
        invoice.field("memo").unwrap().declarations.nullable,
        Some(true)
    );
    assert_eq!(
        invoice.field("memo").unwrap().declarations.write_only,
        Some(true)
    );
    assert_eq!(
        invoice.field("state").unwrap().declarations.options,
        ["open", "paid"]
    );
}

#[test]
fn generated_admin_core_openapi_document_imports_back_to_declared_metadata() {
    let document = typed_openapi_document(
        "Fixture",
        "1.0.0",
        &[TypedResourceDocumentation {
            resource: admin_core::resource_documentation::<Customer>(),
            fields: Customer::field_schemas(),
        }],
    );
    let imported = import_openapi(&document).unwrap();
    assert_eq!(imported.len(), 1);

    let customer = &imported[0];
    assert_eq!(customer.name, "customers");
    assert_eq!(customer.label, "Customers");
    assert_eq!(customer.fields.len(), 2);

    let id = customer.field("id").unwrap();
    assert_eq!(id.kind, FieldKind::Integer);
    assert_eq!(id.evidence, Evidence::Declared);
    assert_eq!(id.declarations.required, Some(true));
    assert_eq!(id.declarations.read_only, Some(true));
    assert_eq!(id.column.as_ref().unwrap().sortable, Some(true));

    let email = customer.field("email").unwrap();
    assert_eq!(email.kind, FieldKind::String);
    assert_eq!(email.format, Some(FieldFormat::Email));
    assert_eq!(email.declarations.required, Some(true));
    assert_eq!(email.label, "Email address");
    assert_eq!(email.column.as_ref().unwrap().searchable, Some(true));
}
