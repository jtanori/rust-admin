//! Compile-level verification of the modules `cargo admin infer` emits.
//!
//! The fixtures under `tests/fixtures/` are byte-for-byte the generator's output
//! for `customers.sample.json` and `invoices.openapi.json`; the unit test
//! `infer::tests::checked_in_fixtures_match_the_generator` fails when they drift.
//! Including them here proves the generated source compiles against the real
//! `#[derive(AdminResource)]` and keeps the documented wire keys.

use admin_core::AdminResource;
use admin_leptos::AdminResource;
use serde::{Deserialize, Serialize};

mod customers {
    use super::*;
    include!("fixtures/generated_customers.rs");
}

mod invoices {
    use super::*;
    include!("fixtures/generated_invoices.rs");
}

#[test]
fn sample_module_preserves_wire_keys_and_identities() {
    let payload = serde_json::json!({
        "id": 7,
        "customerEmail": "ada@example.org",
        "name": "Ada Lovelace",
        "active": true,
        "vip": null,
        "score": 4.5,
        "segment": "smb",
        "tags": ["beta", "eu"],
        "note": null,
        "created_on": "2024-03-01"
    });
    let record: customers::Customers = serde_json::from_value(payload).unwrap();

    assert_eq!(record.record_id(), admin_core::RecordId::Number(7));
    assert_eq!(record.customer_email, "ada@example.org");
    assert_eq!(record.note, None);
    assert_eq!(record.vip, None);
    assert_eq!(
        record.website, "",
        "missing keys default to the field default"
    );
    assert_eq!(record.field_value("customer_email"), "ada@example.org");

    let serialized = serde_json::to_value(&record).unwrap();
    assert_eq!(serialized["customerEmail"], "ada@example.org");
    assert!(serialized.get("customer_email").is_none());
    assert_eq!(serialized["score"], 4.5);
}

#[test]
fn sample_module_reports_columns_and_its_schema_boundary() {
    assert_eq!(customers::Customers::RESOURCE_NAME, "customers");
    assert_eq!(customers::Customers::RESOURCE_LABEL, "Customers");
    assert_eq!(customers::Customers::id_field(), "id");

    let columns = customers::Customers::columns();
    let email = columns
        .iter()
        .find(|column| column.key == "customer_email")
        .expect("column keyed by the Rust identifier");
    assert_eq!(email.label, "Customer Email");
    assert!(columns.iter().any(|column| column.key == "vip"));

    // Documented limitation: the derive omits fields carrying `#[serde]`
    // attributes from `field_schemas()`, so renamed and defaulted fields have no
    // typed OpenAPI entry even though their wire keys are preserved.
    let schema_keys: Vec<&str> = customers::Customers::field_schemas()
        .iter()
        .map(|field| field.key)
        .collect();
    assert!(schema_keys.contains(&"name"));
    assert!(schema_keys.contains(&"score"));
    assert!(!schema_keys.contains(&"customer_email"));
    assert!(!schema_keys.contains(&"website"));
}

#[test]
fn imported_module_keeps_declared_metadata() {
    assert_eq!(invoices::Invoices::RESOURCE_NAME, "invoices");
    assert_eq!(invoices::Invoices::RESOURCE_ICON, "▤");

    let payload = serde_json::json!({
        "id": 1,
        "reference": "INV-1",
        "status": "sent",
        "total": 12.5,
        "memo": null,
        "issued_on": "2025-01-01",
        "created_at": "2025-01-01T10:00:00Z",
        "summary": { "lines": 2 }
    });
    let record: invoices::Invoices = serde_json::from_value(payload).unwrap();
    assert_eq!(record.record_id(), admin_core::RecordId::Number(1));
    assert_eq!(record.memo, None);

    let schemas = invoices::Invoices::field_schemas();
    let find = |key: &str| {
        schemas
            .iter()
            .find(|field| field.key == key)
            .unwrap_or_else(|| panic!("missing schema for {key}"))
    };

    let status = find("status");
    assert_eq!(status.options, vec!["draft", "sent", "paid"]);
    assert!(status.required);
    assert_eq!(status.label, "Status");

    assert!(find("reference").required);
    assert!(find("total").required);
    assert!(find("created_at").readonly);
    assert_eq!(find("issued_on").format, Some("date"));
    // `input = "datetime"` renders a date-time picker, but the derive only maps
    // email/url/date into `FieldSchema::format`, so no wire format is published.
    assert_eq!(find("created_at").format, None);

    // `summary` carries no declared shape, so it stays out of typed metadata.
    assert!(!schemas.iter().any(|field| field.key == "summary"));

    // `x-rust-admin-columns` display hints land on the column metadata.
    let reference = invoices::Invoices::columns()
        .into_iter()
        .find(|column| column.key == "reference")
        .unwrap();
    assert!(reference.sortable);
    assert!(reference.searchable);
    let created = invoices::Invoices::columns()
        .into_iter()
        .find(|column| column.key == "created_at")
        .unwrap();
    assert!(created.readonly);
}
