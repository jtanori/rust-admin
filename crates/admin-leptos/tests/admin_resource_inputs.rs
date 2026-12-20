//! End-to-end compile and runtime reflection tests for `#[derive(AdminResource)]`
//! with relational references, multi-select tags, repeatable string arrays,
//! booleans / nullable booleans, and specialized date/time/color inputs.

use admin_core::{AdminResource, RecordId, ReferenceFieldMeta};
use admin_macros::AdminResource;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, AdminResource)]
#[admin(resource = "tickets", label = "Tickets")]
pub struct Ticket {
    #[admin(id, readonly, label = "ID", sortable)]
    pub id: u64,

    #[admin(label = "Title", required, searchable)]
    pub title: String,

    #[admin(
        label = "Customer",
        reference = "customers",
        reference_label = "name",
        required
    )]
    pub customer_id: u64,

    #[admin(label = "Assignee", reference = "users")]
    pub assignee_id: Option<u64>,

    #[admin(label = "External Org", reference = "orgs", reference_label = "slug")]
    pub org_id: Option<String>,

    #[admin(label = "Parent Ticket", reference = "tickets")]
    pub parent_ticket: Option<::admin_core::RecordId>,

    #[admin(label = "Escalated")]
    pub escalated: bool,

    #[admin(label = "Approved")]
    pub approved: Option<bool>,

    #[admin(label = "Tags", required)]
    pub tags: Vec<String>,

    #[admin(label = "Channels", select = "email:Email,chat:Chat,phone:Phone")]
    pub channels: Vec<String>,

    #[admin(label = "Checklist", input = "array")]
    pub checklist: Vec<String>,

    #[admin(label = "Due Date", input = "date")]
    pub due_date: String,

    #[admin(label = "Reminder Time", input = "time")]
    pub reminder_time: String,

    #[admin(label = "Scheduled At", input = "datetime")]
    pub scheduled_at: String,

    #[admin(label = "Badge Color", input = "color")]
    pub badge_color: String,
}

#[test]
fn derived_openapi_keeps_wire_types_separate_from_admin_hints() {
    let document = admin_core::typed_openapi_document(
        "Tests",
        "1",
        &[admin_core::typed_resource_documentation::<Ticket>()],
    );
    let schema = &document["components"]["schemas"]["Tickets"];
    let fields = &schema["properties"];
    assert_eq!(fields["id"]["readOnly"], true);
    assert_eq!(fields["customer_id"]["type"], "integer");
    assert_eq!(fields["customer_id"]["x-rust-admin-reference"], "customers");
    assert_eq!(fields["parent_ticket"]["anyOf"][1]["type"], "null");
    assert_eq!(fields["approved"]["anyOf"][0]["type"], "boolean");
    assert_eq!(fields["due_date"]["format"], "date");
    assert_eq!(fields["channels"]["items"]["enum"][0], "email");
    assert_eq!(
        schema["required"],
        serde_json::json!(["title", "customer_id", "tags"])
    );
}

#[test]
fn reference_fields_and_columns_reflect_metadata() {
    let refs = Ticket::reference_fields();
    assert_eq!(
        refs,
        vec![
            ReferenceFieldMeta {
                key: "customer_id",
                label: "Customer",
                target_resource: "customers",
                label_field: Some("name"),
            },
            ReferenceFieldMeta {
                key: "assignee_id",
                label: "Assignee",
                target_resource: "users",
                label_field: None,
            },
            ReferenceFieldMeta {
                key: "org_id",
                label: "External Org",
                target_resource: "orgs",
                label_field: Some("slug"),
            },
            ReferenceFieldMeta {
                key: "parent_ticket",
                label: "Parent Ticket",
                target_resource: "tickets",
                label_field: None,
            },
        ]
    );

    // Multi-select `Vec<String>` fields must not be exposed as single-value selects or badges,
    // and list columns stay read-only in the grid to prevent comma-splitting on inline edits.
    assert!(Ticket::editable_select_fields().is_empty());
    let channels_col = Ticket::columns()
        .into_iter()
        .find(|col| col.key == "channels")
        .expect("channels column present");
    assert!(!channels_col.is_badge);
    assert!(channels_col.readonly);
    let tags_col = Ticket::columns()
        .into_iter()
        .find(|col| col.key == "tags")
        .expect("tags column present");
    assert!(tags_col.readonly);
    // Typed `RecordId` / `Option<RecordId>` references also stay read-only in
    // the plain-text grid so numeric-looking strings are never reparsed into
    // `RecordId::Number` on inline edit; edit them via the form picker instead.
    let parent_col = Ticket::columns()
        .into_iter()
        .find(|col| col.key == "parent_ticket")
        .expect("parent_ticket column present");
    assert!(parent_col.readonly);
    let customer_col = Ticket::columns()
        .into_iter()
        .find(|col| col.key == "customer_id")
        .expect("customer_id column present");
    assert!(!customer_col.readonly);
}

#[test]
fn field_value_and_set_field_value_round_trip_new_types() {
    let mut ticket = Ticket::default();

    assert!(ticket.set_field_value("title", "Outage"));
    assert!(ticket.set_field_value("customer_id", "42"));
    assert!(!ticket.set_field_value("customer_id", "nope"));

    assert!(ticket.set_field_value("assignee_id", "7"));
    assert_eq!(ticket.assignee_id, Some(7));
    assert_eq!(ticket.field_value("assignee_id"), "7");
    assert!(ticket.set_field_value("assignee_id", "  "));
    assert_eq!(ticket.assignee_id, None);
    assert_eq!(ticket.field_value("assignee_id"), "");
    assert!(!ticket.set_field_value("assignee_id", "abc"));

    assert!(ticket.set_field_value("org_id", "acme"));
    assert_eq!(ticket.org_id.as_deref(), Some("acme"));
    assert!(ticket.set_field_value("org_id", ""));
    assert_eq!(ticket.org_id, None);

    // Untyped `RecordId` / `Option<RecordId>` references reject plain-text
    // `set_field_value` writes so numeric-looking strings cannot lose their
    // `RecordId::String` variant; `field_value` still formats the existing ID.
    ticket.parent_ticket = Some(RecordId::String("0042".to_string()));
    assert_eq!(ticket.field_value("parent_ticket"), "0042");
    for raw in ["0042", "99", "ext-abc", ""] {
        assert!(!ticket.set_field_value("parent_ticket", raw));
        assert_eq!(ticket.parent_ticket, Some(RecordId::String("0042".into())));
    }
    ticket.parent_ticket = None;

    assert!(ticket.set_field_value("escalated", "true"));
    assert!(ticket.escalated);
    assert_eq!(ticket.field_value("escalated"), "true");

    assert!(ticket.set_field_value("approved", "yes"));
    assert_eq!(ticket.approved, Some(true));
    assert!(ticket.set_field_value("approved", "false"));
    assert_eq!(ticket.approved, Some(false));
    assert!(ticket.set_field_value("approved", ""));
    assert_eq!(ticket.approved, None);
    assert!(!ticket.set_field_value("approved", "maybe"));

    assert!(ticket.set_field_value("tags", " urgent, billing , , p1 "));
    assert_eq!(ticket.tags, vec!["urgent", "billing", "p1"]);
    assert_eq!(ticket.field_value("tags"), "urgent, billing, p1");
    // Required list setter rejects empty/blank-only updates without mutating.
    assert!(!ticket.set_field_value("tags", " ,  "));
    assert_eq!(ticket.tags, vec!["urgent", "billing", "p1"]);

    assert!(ticket.set_field_value("channels", "email, chat"));
    assert_eq!(ticket.channels, vec!["email", "chat"]);
    // Select-constrained list setter rejects unknown options without mutating.
    assert!(!ticket.set_field_value("channels", "email, pigeon"));
    assert_eq!(ticket.channels, vec!["email", "chat"]);

    assert!(ticket.set_field_value("checklist", "step 1, step 2"));
    assert_eq!(ticket.checklist, vec!["step 1", "step 2"]);

    assert!(Ticket::validate_resource(&ticket).is_ok());
}

#[test]
fn validate_resource_checks_required_refs_and_string_list_options() {
    let mut ticket = Ticket::default();
    let errors = Ticket::validate_resource(&ticket).expect_err("default ticket is invalid");
    assert!(errors.contains_key("title"));
    assert!(errors.contains_key("customer_id"));
    assert!(errors.contains_key("tags"));

    ticket.title = "Valid".into();
    ticket.customer_id = 1;
    // Blank-only draft rows do not satisfy `required`.
    ticket.tags = vec!["   ".into(), "".into()];
    let errors = Ticket::validate_resource(&ticket).expect_err("blank tags should fail");
    assert!(errors.contains_key("tags"));

    ticket.tags = vec!["ops".into()];
    ticket.channels = vec!["email".into(), "pigeon".into()];
    let errors = Ticket::validate_resource(&ticket).expect_err("invalid channel should fail");
    assert!(errors.contains_key("channels"));
    assert_eq!(errors.len(), 1);
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, AdminResource)]
#[admin(resource = "approvals", label = "Approvals")]
pub struct Approval {
    #[admin(id, readonly)]
    pub id: u64,
    #[admin(label = "Decision", required)]
    pub decision: Option<bool>,
    #[admin(label = "Reviewer", reference = "users", required)]
    pub reviewer_id: Option<u64>,
    #[admin(label = "Org", reference = "orgs", required)]
    pub org_slug: Option<String>,
    #[admin(label = "Target", reference = "tickets", required)]
    pub target_ref: Option<RecordId>,
    #[admin(label = "Steps", input = "array", required, min_length = 2)]
    pub steps: Vec<String>,
}

#[test]
fn validate_and_setter_enforce_required_nullable_bool_and_nonblank_min_length() {
    let mut approval = Approval::default();
    let errors = Approval::validate_resource(&approval).expect_err("unset decision + empty steps");
    assert!(errors.contains_key("decision"));
    assert!(errors.contains_key("reviewer_id"));
    assert!(errors.contains_key("org_slug"));
    assert!(errors.contains_key("target_ref"));
    assert!(errors.contains_key("steps"));

    approval.decision = Some(false);
    approval.reviewer_id = Some(9);
    approval.org_slug = Some("acme".into());
    approval.target_ref = Some(RecordId::String("t-1".into()));
    approval.steps = vec!["one".into(), "   ".into(), "".into()];
    let errors = Approval::validate_resource(&approval).expect_err("only 1 nonblank step");
    assert!(!errors.contains_key("decision"));
    assert!(!errors.contains_key("reviewer_id"));
    assert!(!errors.contains_key("org_slug"));
    assert!(!errors.contains_key("target_ref"));
    assert!(errors.contains_key("steps"));

    // Batch/setter rejects clearing required nullable fields without mutating.
    for clear in ["", "   ", "none", "null", "unset"] {
        assert!(!approval.set_field_value("decision", clear));
        assert_eq!(approval.decision, Some(false));
    }
    assert!(approval.set_field_value("decision", "true"));
    assert_eq!(approval.decision, Some(true));
    assert!(approval.set_field_value("decision", "false"));
    assert_eq!(approval.decision, Some(false));

    assert!(!approval.set_field_value("reviewer_id", ""));
    assert!(!approval.set_field_value("reviewer_id", "   "));
    assert_eq!(approval.reviewer_id, Some(9));
    assert!(approval.set_field_value("reviewer_id", "12"));
    assert_eq!(approval.reviewer_id, Some(12));

    assert!(!approval.set_field_value("org_slug", "  "));
    assert_eq!(approval.org_slug.as_deref(), Some("acme"));
    assert!(approval.set_field_value("org_slug", "beta"));
    assert_eq!(approval.org_slug.as_deref(), Some("beta"));

    // Required `Option<RecordId>` rejects blank string IDs while accepting `Number(0)`.
    approval.target_ref = Some(RecordId::String("   ".into()));
    let blank_ref_errors =
        Approval::validate_resource(&approval).expect_err("blank RecordId string should fail");
    assert!(blank_ref_errors.contains_key("target_ref"));
    approval.target_ref = Some(RecordId::Number(0));
    let zero_ref_errors = Approval::validate_resource(&approval).expect_err("steps still invalid");
    assert!(!zero_ref_errors.contains_key("target_ref"));
    approval.target_ref = Some(RecordId::String("t-1".into()));

    // Untyped `Option<RecordId>` rejects all plain-text `set_field_value` writes.
    for raw in ["  ", "t-2", "0042"] {
        assert!(!approval.set_field_value("target_ref", raw));
        assert_eq!(approval.target_ref, Some(RecordId::String("t-1".into())));
    }

    // Required non-optional `u64` reference also rejects clearing to `0`.
    let mut ticket = Ticket {
        customer_id: 5,
        ..Ticket::default()
    };
    assert!(!ticket.set_field_value("customer_id", "0"));
    assert_eq!(ticket.customer_id, 5);

    // Setter enforces `min_length = 2` before mutating.
    assert!(!approval.set_field_value("steps", "only-one, "));
    assert_eq!(approval.steps, vec!["one", "   ", ""]);
    assert!(approval.set_field_value("steps", "first, second"));
    assert!(Approval::validate_resource(&approval).is_ok());
}
