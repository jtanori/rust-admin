use crate::{
    formats, Diagnostic, DiagnosticCode, Evidence, FieldDeclarations, FieldDescriptor, FieldFormat,
    FieldKind, NameHint, ResourceDescriptor, SampleObservations,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub type FieldOverrides = BTreeMap<String, FieldOverride>;

/// Replace the inferred kind and format for an existing key. With no format,
/// an override clears the inferred hint rather than retaining a stale one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldOverride {
    pub kind: FieldKind,
    pub format: Option<FieldFormat>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InferenceError {
    #[error("resource name must not be blank")]
    BlankResourceName,
    #[error("expected at least one sample record")]
    EmptySample,
    #[error("sample record at index {index} is not a JSON object")]
    NonObjectRecord { index: usize },
    #[error("override refers to an unknown field {field:?}")]
    UnknownOverride { field: String },
    #[error("format override requires string kind for field {field:?}")]
    InvalidOverride { field: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Shape {
    String,
    Integer,
    Number,
    Boolean,
    EmptyArray,
    StringArray,
    Other,
}

#[derive(Default)]
struct Observed {
    null: usize,
    non_null: usize,
    shapes: BTreeSet<Shape>,
    string_hint: Option<Option<FieldFormat>>,
}

impl Observed {
    fn observe(&mut self, value: &Value) {
        let shape = match value {
            Value::Null => {
                self.null += 1;
                return;
            }
            Value::String(text) => {
                let hint = formats::hint(text);
                self.string_hint = Some(match self.string_hint {
                    None => hint,
                    Some(previous) if previous == hint => hint,
                    Some(_) => None,
                });
                Shape::String
            }
            Value::Bool(_) => Shape::Boolean,
            // Use the JSON token, not a floating-point conversion or a bounded
            // integer accessor. Exponent/decimal notation counts as Number.
            Value::Number(n) if !n.to_string().contains(['.', 'e', 'E']) => Shape::Integer,
            Value::Number(_) => Shape::Number,
            Value::Array(items) if items.is_empty() => Shape::EmptyArray,
            Value::Array(items) if items.iter().all(Value::is_string) => Shape::StringArray,
            Value::Array(_) | Value::Object(_) => Shape::Other,
        };
        self.non_null += 1;
        self.shapes.insert(shape);
    }

    fn infer_kind(&self) -> (FieldKind, Option<DiagnosticCode>) {
        use DiagnosticCode as D;
        use FieldKind as K;
        use Shape as S;
        let shapes: Vec<_> = self.shapes.iter().copied().collect();
        match shapes.as_slice() {
            [] => (K::Unknown, Some(D::NullOnly)),
            [S::String] => (K::String, None),
            [S::Integer] => (K::Integer, None),
            [S::Number] | [S::Integer, S::Number] => (K::Number, None),
            [S::Boolean] => (K::Boolean, None),
            [S::EmptyArray] => (K::Array(Box::new(K::Unknown)), Some(D::EmptyArrays)),
            [S::StringArray] | [S::EmptyArray, S::StringArray] => {
                (K::Array(Box::new(K::String)), None)
            }
            [S::Other] => (K::Json, Some(D::UnsupportedShape)),
            _ => (K::Json, Some(D::MixedTypes)),
        }
    }
}

/// Infer a descriptor from a non-empty slice of JSON objects. Keys are emitted
/// in lexical order; sample order has no effect. Diagnostics retain field keys
/// and reason codes, never sample values. Overrides change descriptors only.
pub fn infer_resource(
    name: &str,
    records: &[Value],
    overrides: &FieldOverrides,
) -> Result<ResourceDescriptor, InferenceError> {
    if name.trim().is_empty() {
        return Err(InferenceError::BlankResourceName);
    }
    if records.is_empty() {
        return Err(InferenceError::EmptySample);
    }
    let mut observations = BTreeMap::<_, Observed>::new();
    for (index, record) in records.iter().enumerate() {
        let object = record
            .as_object()
            .ok_or(InferenceError::NonObjectRecord { index })?;
        for (key, value) in object {
            observations.entry(key.as_str()).or_default().observe(value);
        }
    }
    for (key, rule) in overrides {
        if !observations.contains_key(key.as_str()) {
            return Err(InferenceError::UnknownOverride { field: key.clone() });
        }
        if rule.format.is_some() && rule.kind != FieldKind::String {
            return Err(InferenceError::InvalidOverride { field: key.clone() });
        }
    }
    let mut diagnostics = Vec::new();
    let fields = observations
        .into_iter()
        .map(|(key, observed)| {
            let (mut kind, diagnostic) = observed.infer_kind();
            if let Some(code) = diagnostic {
                diagnostics.push(Diagnostic {
                    field: key.to_owned(),
                    code,
                });
            }
            let mut evidence = if kind == FieldKind::Unknown {
                Evidence::Unknown
            } else {
                Evidence::Sample
            };
            let mut format = if kind == FieldKind::String {
                observed.string_hint.flatten()
            } else {
                None
            };
            if let Some(rule) = overrides.get(key) {
                kind = rule.kind.clone();
                format = rule.format;
                evidence = Evidence::Override;
            }
            let name_hint = if key == "id" {
                Some(NameHint::IdCandidate)
            } else if key
                .strip_suffix("_id")
                .is_some_and(|prefix| !prefix.is_empty())
            {
                Some(NameHint::ReferenceCandidate)
            } else {
                None
            };
            FieldDescriptor {
                key: key.to_owned(),
                label: label(key),
                description: None,
                kind,
                format,
                evidence,
                declarations: FieldDeclarations::default(),
                name_hint,
                column: None,
                observations: Some(SampleObservations {
                    missing: records.len() - observed.null - observed.non_null,
                    null: observed.null,
                    non_null: observed.non_null,
                }),
            }
        })
        .collect();
    Ok(ResourceDescriptor {
        name: name.to_owned(),
        label: label(name),
        fields,
        diagnostics,
    })
}

fn label(key: &str) -> String {
    let label = key
        .split(['_', '-'])
        .filter(|part| !part.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    if label.is_empty() {
        key.to_owned()
    } else {
        label
    }
}
