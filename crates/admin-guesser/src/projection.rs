use crate::{FieldDescriptor, FieldFormat, FieldKind, ResourceDescriptor};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetHint {
    Text,
    Integer,
    Number,
    Boolean,
    Date,
    DateTime,
    Email,
    Url,
    Select,
    StringArray,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewKind {
    List,
    Show,
    Edit,
    Create,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WritePolicy {
    ReadOnlyUntilConfirmed,
    Confirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewWarning {
    WritesNotConfirmed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ViewField<'a> {
    pub field: &'a FieldDescriptor,
    pub hint: WidgetHint,
    pub editable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ViewDescriptor<'a> {
    pub resource: &'a str,
    pub kind: ViewKind,
    pub fields: Vec<ViewField<'a>>,
    pub write_policy: WritePolicy,
    pub warning: Option<ViewWarning>,
}

fn widget(field: &FieldDescriptor) -> WidgetHint {
    use WidgetHint as W;
    match &field.kind {
        FieldKind::String if !field.declarations.options.is_empty() => W::Select,
        FieldKind::String => match field.format {
            Some(FieldFormat::Date) => W::Date,
            Some(FieldFormat::DateTime) => W::DateTime,
            Some(FieldFormat::Email) => W::Email,
            Some(FieldFormat::Url) => W::Url,
            None => W::Text,
        },
        FieldKind::Integer => W::Integer,
        FieldKind::Number => W::Number,
        FieldKind::Boolean => W::Boolean,
        FieldKind::Array(items) if **items == FieldKind::String => W::StringArray,
        _ => W::Json,
    }
}

fn project(resource: &ResourceDescriptor, kind: ViewKind, confirmed: bool) -> ViewDescriptor<'_> {
    let is_form = matches!(kind, ViewKind::Edit | ViewKind::Create);
    ViewDescriptor {
        resource: &resource.name,
        kind,
        fields: resource
            .fields
            .iter()
            .filter(|field| {
                // Write-only values must not appear in even a read-only form
                // projection. A confirmed form may offer an empty input for them.
                field.declarations.write_only != Some(true)
                    || (is_form && confirmed && field.declarations.read_only != Some(true))
            })
            .map(|field| ViewField {
                hint: widget(field),
                editable: is_form && confirmed && field.declarations.read_only != Some(true),
                field,
            })
            .collect(),
        write_policy: if confirmed {
            WritePolicy::Confirmed
        } else {
            WritePolicy::ReadOnlyUntilConfirmed
        },
        warning: (is_form && !confirmed).then_some(ViewWarning::WritesNotConfirmed),
    }
}

macro_rules! guesser {
    ($name:ident, $kind:ident) => {
        pub struct $name<'a> {
            resource: &'a ResourceDescriptor,
            confirmed: bool,
        }

        impl<'a> $name<'a> {
            pub fn new(resource: &'a ResourceDescriptor) -> Self {
                Self {
                    resource,
                    confirmed: false,
                }
            }

            pub fn build(self) -> ViewDescriptor<'a> {
                project(self.resource, ViewKind::$kind, self.confirmed)
            }
        }
    };
}

guesser!(ListGuesser, List);
guesser!(ShowGuesser, Show);
guesser!(EditGuesser, Edit);
guesser!(CreateGuesser, Create);

macro_rules! confirm {
    ($name:ident) => {
        impl $name<'_> {
            /// Enable editable form hints for this projection only. Does not
            /// authorize writes, choose an identity, or perform any mutation.
            pub fn confirm_writes(mut self) -> Self {
                self.confirmed = true;
                self
            }
        }
    };
}

confirm!(EditGuesser);
confirm!(CreateGuesser);
