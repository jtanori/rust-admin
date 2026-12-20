use admin_guesser::*;
use serde_json::{json, Value};

#[test]
fn inference_is_order_independent_and_keeps_presence_separate() {
    let mut rows = [
        json!({"literal.key": true, "id": 1, "owner_id": 7, "nullable": null, "unknown": null}),
        json!({"nullable": "x", "unknown": null, "id": 1}),
        json!({"id": 2}),
    ];
    let resource = infer_resource("sample_rows", &rows, &FieldOverrides::new()).unwrap();
    assert_eq!(
        resource
            .fields
            .iter()
            .map(|f| f.key.as_str())
            .collect::<Vec<_>>(),
        ["id", "literal.key", "nullable", "owner_id", "unknown"]
    );
    rows.reverse();
    assert_eq!(
        infer_resource("sample_rows", &rows, &FieldOverrides::new()).unwrap(),
        resource
    );
    assert_eq!(resource.field("literal.key").unwrap().label, "Literal.key");
    let nullable = resource.field("nullable").unwrap();
    assert_eq!(
        nullable.observations,
        Some(SampleObservations {
            missing: 1,
            null: 1,
            non_null: 1
        })
    );
    assert_eq!(nullable.declarations, FieldDeclarations::default());
    assert_eq!(
        resource.field("unknown").unwrap().evidence,
        Evidence::Unknown
    );
    assert_eq!(
        resource.field("id").unwrap().name_hint,
        Some(NameHint::IdCandidate)
    );
    let owner = resource.field("owner_id").unwrap();
    assert_eq!(owner.name_hint, Some(NameHint::ReferenceCandidate));
    assert_eq!(owner.declarations.reference_target, None);
    assert_eq!(
        resource.diagnostics,
        [Diagnostic {
            field: "unknown".into(),
            code: DiagnosticCode::NullOnly
        }]
    );
}

#[test]
fn widens_incompatible_shapes_without_rounding_json_numbers() {
    let huge: Value = serde_json::from_str("18446744073709551616000001").unwrap();
    let cases = [
        (vec![huge.clone(), huge], FieldKind::Integer, None),
        (vec![json!(1), json!(2.125)], FieldKind::Number, None),
        (
            vec![json!(1), json!(false)],
            FieldKind::Json,
            Some(DiagnosticCode::MixedTypes),
        ),
        (
            vec![json!([]), json!(["a"])],
            FieldKind::Array(Box::new(FieldKind::String)),
            None,
        ),
        (
            vec![json!([])],
            FieldKind::Array(Box::new(FieldKind::Unknown)),
            Some(DiagnosticCode::EmptyArrays),
        ),
        (
            vec![json!(["a", 7])],
            FieldKind::Json,
            Some(DiagnosticCode::UnsupportedShape),
        ),
        (
            vec![json!({"nested": {"ignored": true}})],
            FieldKind::Json,
            Some(DiagnosticCode::UnsupportedShape),
        ),
    ];
    for (values, kind, code) in cases {
        let rows: Vec<_> = values.iter().map(|v| json!({"field": v})).collect();
        let inferred = infer_resource("records", &rows, &FieldOverrides::new()).unwrap();
        assert_eq!(inferred.fields[0].kind, kind, "{values:?}");
        assert_eq!(inferred.diagnostics.first().map(|d| d.code), code);
    }
}

#[test]
fn formats_require_consensus_and_reject_common_false_positives() {
    let cases = [
        ("2024-02-29", "2020-12-01", Some(FieldFormat::Date)),
        ("2024-02-29", "2025-02-29", None),
        (
            "2024-01-01T12:05:00.5+02:00",
            "2025-01-01T23:59:59Z",
            Some(FieldFormat::DateTime),
        ),
        ("2024-01-01T12:05:00Z", "2025-01-01T24:00:00Z", None),
        (
            "user@example.org",
            "other+test@example.com",
            Some(FieldFormat::Email),
        ),
        ("user@example.org", "user@-example.org", None),
        (
            "https://example.org/a",
            "http://example.com",
            Some(FieldFormat::Url),
        ),
        (
            "HTTPS://example.org/a",
            "HtTp://example.com",
            Some(FieldFormat::Url),
        ),
        ("HTTPS://example.org/a", "HTTPS:///example.org", None),
        ("https://example.org/a", "https://", None),
        ("https://example.org/a", "https:///example.org", None),
        (
            "https://example.org/a",
            "https://example.org/has space",
            None,
        ),
        ("user@example.org", "not an email", None),
    ];
    for (a, b, expected) in cases {
        let rows = [
            json!({"field": a}),
            json!({"field": null}),
            json!({"field": b}),
        ];
        let resource = infer_resource("records", &rows, &FieldOverrides::new()).unwrap();
        assert_eq!(resource.fields[0].kind, FieldKind::String);
        assert_eq!(resource.fields[0].format, expected, "{a}, {b}");
    }
}

#[test]
fn invalid_inputs_and_overrides_have_context() {
    let mut rules = FieldOverrides::new();
    assert_eq!(
        infer_resource("records", &[], &rules),
        Err(InferenceError::EmptySample)
    );
    assert_eq!(
        infer_resource("records", &[json!({}), json!(null)], &rules),
        Err(InferenceError::NonObjectRecord { index: 1 })
    );
    let rows = [json!({"custom": "test@example.org"})];
    rules.insert(
        "missing".into(),
        FieldOverride {
            kind: FieldKind::Boolean,
            format: None,
        },
    );
    assert_eq!(
        infer_resource("records", &rows, &rules),
        Err(InferenceError::UnknownOverride {
            field: "missing".into()
        })
    );
    rules.clear();
    rules.insert(
        "custom".into(),
        FieldOverride {
            kind: FieldKind::Boolean,
            format: Some(FieldFormat::Email),
        },
    );
    assert_eq!(
        infer_resource("records", &rows, &rules),
        Err(InferenceError::InvalidOverride {
            field: "custom".into()
        })
    );
    rules.get_mut("custom").unwrap().format = None;
    let result = infer_resource("records", &rows, &rules).unwrap();
    assert_eq!(result.fields[0].kind, FieldKind::Boolean);
    assert_eq!(result.fields[0].format, None);
    assert_eq!(result.fields[0].evidence, Evidence::Override);
}

#[test]
fn all_projections_respect_declarations_and_require_form_confirmation() {
    let rows = [json!({"id": 1, "email": "user@example.org", "secret": "hidden"})];
    let mut resource = infer_resource("records", &rows, &FieldOverrides::new()).unwrap();
    resource.fields[1].declarations.read_only = Some(true);
    resource.fields[2].declarations.write_only = Some(true);
    for view in [
        ListGuesser::new(&resource).build(),
        ShowGuesser::new(&resource).build(),
    ] {
        assert_eq!(
            view.fields
                .iter()
                .map(|f| f.field.key.as_str())
                .collect::<Vec<_>>(),
            ["email", "id"]
        );
        assert_eq!(view.fields[0].hint, WidgetHint::Email);
        assert!(view.fields.iter().all(|f| !f.editable));
    }
    for view in [
        EditGuesser::new(&resource).build(),
        CreateGuesser::new(&resource).build(),
    ] {
        assert_eq!(view.write_policy, WritePolicy::ReadOnlyUntilConfirmed);
        assert_eq!(view.warning, Some(ViewWarning::WritesNotConfirmed));
        assert!(view.fields.iter().all(|f| !f.editable));
    }
    for view in [
        EditGuesser::new(&resource).confirm_writes().build(),
        CreateGuesser::new(&resource).confirm_writes().build(),
    ] {
        assert_eq!(view.write_policy, WritePolicy::Confirmed);
        assert_eq!(view.warning, None);
        assert_eq!(
            view.fields.iter().map(|f| f.editable).collect::<Vec<_>>(),
            [true, false, true]
        );
    }
}

#[test]
fn descriptor_wire_fixture_round_trips() {
    let resource =
        infer_resource("records", &[json!({"owner_id": 1})], &FieldOverrides::new()).unwrap();
    let fixture = json!({
        "name": "records", "label": "Records", "diagnostics": [],
        "fields": [{"key": "owner_id", "label": "Owner Id", "description": null, "format": null,
            "kind": {"type": "integer"}, "evidence": "sample", "name_hint": "reference_candidate",
            "observations": {"missing": 0, "null": 0, "non_null": 1},
            "declarations": {"required": null, "nullable": null, "read_only": null,
                "write_only": null, "options": [], "reference_target": null}}]
    });
    assert_eq!(serde_json::to_value(&resource).unwrap(), fixture);
    assert_eq!(
        serde_json::from_value::<ResourceDescriptor>(fixture).unwrap(),
        resource
    );
}
