use serde::{Deserialize, Serialize};

/// Structural JSON kind, independent of widget or format. The recursive array
/// representation is shared with declared schemas; sample inference only
/// recognizes arrays of strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "items", rename_all = "snake_case")]
pub enum FieldKind {
    Unknown,
    String,
    Integer,
    Number,
    Boolean,
    Array(Box<FieldKind>),
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldFormat {
    Date,
    DateTime,
    Email,
    Url,
}

/// Source of the field's kind/format, not a claim about access or validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Unknown,
    Sample,
    Declared,
    Override,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SampleObservations {
    pub missing: usize,
    pub null: usize,
    pub non_null: usize,
}

/// Declarations supplied by a trusted schema or developer, never by samples.
/// `None` means unspecified rather than inferred false.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldDeclarations {
    pub required: Option<bool>,
    pub nullable: Option<bool>,
    pub read_only: Option<bool>,
    pub write_only: Option<bool>,
    pub options: Vec<String>,
    pub reference_target: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NameHint {
    IdCandidate,
    ReferenceCandidate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldDescriptor {
    /// Original JSON key. Labels and hints never change it.
    pub key: String,
    pub label: String,
    pub description: Option<String>,
    pub kind: FieldKind,
    pub format: Option<FieldFormat>,
    pub evidence: Evidence,
    pub observations: Option<SampleObservations>,
    pub declarations: FieldDeclarations,
    pub name_hint: Option<NameHint>,
    /// Optional display metadata declared by an OpenAPI vendor extension.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<ColumnMetadata>,
}

/// Presentation hints from `x-rust-admin-columns`; these are not access
/// grants and do not replace standard schema declarations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnMetadata {
    pub sortable: Option<bool>,
    pub searchable: Option<bool>,
    pub readonly: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticCode {
    NullOnly,
    EmptyArrays,
    MixedTypes,
    UnsupportedShape,
    SchemaMismatch,
    ExtensionConflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub field: String,
    pub code: DiagnosticCode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceDescriptor {
    pub name: String,
    pub label: String,
    pub fields: Vec<FieldDescriptor>,
    pub diagnostics: Vec<Diagnostic>,
}

impl ResourceDescriptor {
    pub fn field(&self, key: &str) -> Option<&FieldDescriptor> {
        self.fields.iter().find(|field| field.key == key)
    }
}
