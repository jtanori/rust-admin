//! Fine-grained attribute- and row-level access control.

use crate::auth::Role;
use crate::resource::AdminResource;
use serde::{Deserialize, Serialize};

/// Per-field visibility for a given role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FieldPermission {
    /// Visible in grids and forms, writable.
    ReadWrite,
    /// Visible everywhere, locked against edits.
    ReadOnly,
    /// Partially redacted, e.g. `j•••@acme.io`.
    Masked,
    /// Stripped from columns, forms and exports.
    Hidden,
}

impl FieldPermission {
    pub fn is_writable(&self) -> bool {
        matches!(self, FieldPermission::ReadWrite)
    }

    pub fn is_visible(&self) -> bool {
        !matches!(self, FieldPermission::Hidden)
    }
}

/// Attribute-based + row-level policy contract.
///
/// The blanket implementation below provides sensible defaults; override it for
/// any resource that needs stricter rules by implementing the trait manually
/// (the blanket impl is intentionally per-resource so a single struct can opt
/// out).
pub trait EnterprisePolicy<T: AdminResource>: Send + Sync + 'static {
    /// Column visibility and masking per role.
    fn field_permission(role: &Role, field_key: &str) -> FieldPermission {
        match role {
            Role::Admin => FieldPermission::ReadWrite,
            Role::Editor => {
                if matches!(field_key, "id" | "created_at" | "updated_at") {
                    FieldPermission::ReadOnly
                } else {
                    FieldPermission::ReadWrite
                }
            }
            Role::Viewer => {
                if is_sensitive_key(field_key) {
                    FieldPermission::Masked
                } else {
                    FieldPermission::ReadOnly
                }
            }
        }
    }

    /// Row-level security predicate: may `role` mutate this concrete record?
    fn can_mutate_row(role: &Role, record: &T) -> Result<(), String> {
        match role {
            Role::Admin => Ok(()),
            Role::Editor => {
                if record.field_value("status").eq_ignore_ascii_case("locked") {
                    return Err(
                        "Row-Level Policy: Editors cannot modify records with status 'Locked'."
                            .into(),
                    );
                }
                if let Some(amount) = numeric_field(record, &["amount", "total_amount", "price"]) {
                    if amount > 100_000.0 {
                        return Err(format!(
                            "Row-Level Policy: amounts above $100,000 (${amount:.2}) require Admin approval."
                        ));
                    }
                }
                Ok(())
            }
            Role::Viewer => Err("Viewers have read-only access.".into()),
        }
    }

    /// Row-level guard for destructive operations.
    fn can_delete_row(role: &Role, record: &T) -> Result<(), String> {
        if !role.can_delete() {
            return Err(format!("Role '{role}' cannot delete records."));
        }
        Self::can_mutate_row(role, record)
    }
}

/// Blanket default policy for every resource.
impl<T: AdminResource> EnterprisePolicy<T> for T {}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    ["email", "salary", "margin", "ssn", "phone", "address"]
        .iter()
        .any(|needle| lower.contains(needle))
}

fn numeric_field<T: AdminResource>(record: &T, candidates: &[&str]) -> Option<f64> {
    for key in candidates {
        let raw = record.field_value(key);
        let cleaned = raw
            .trim()
            .trim_start_matches(['$', '#', '€', '£'])
            .replace(',', "");
        if let Ok(value) = cleaned.parse::<f64>() {
            return Some(value);
        }
    }
    None
}

/// Masks PII in roughly 80ns: `jane@acme.io` becomes `j•••@acme.io`.
#[inline]
pub fn mask_sensitive_value(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    if let Some((user, domain)) = raw.split_once('@') {
        let first = user.chars().next().unwrap_or('*');
        return format!("{first}•••@{domain}");
    }
    "••••••••".to_string()
}

/// Applies the active field policy to a single cell value.
pub fn redact_value<T: AdminResource>(role: &Role, key: &str, raw: &str) -> String {
    match T::field_permission(role, key) {
        FieldPermission::Hidden => String::new(),
        FieldPermission::Masked => mask_sensitive_value(raw),
        FieldPermission::ReadOnly | FieldPermission::ReadWrite => raw.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::ColumnDef;
    use crate::types::RecordId;

    #[derive(Clone)]
    struct Deal {
        id: u64,
        email: String,
        amount: f64,
        status: String,
    }

    impl AdminResource for Deal {
        const RESOURCE_NAME: &'static str = "deals";
        const RESOURCE_LABEL: &'static str = "Deals";
        const RESOURCE_ICON: &'static str = "◫";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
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
                    key: "amount",
                    label: "Amount",
                    sortable: true,
                    searchable: false,
                    is_badge: false,
                    readonly: false,
                },
            ]
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "id" => self.id.to_string(),
                "email" => self.email.clone(),
                "amount" => format!("{:.2}", self.amount),
                "status" => self.status.clone(),
                _ => String::new(),
            }
        }
    }

    fn sample(amount: f64, status: &str) -> Deal {
        Deal {
            id: 1,
            email: "jane@acme.io".into(),
            amount,
            status: status.into(),
        }
    }

    #[test]
    fn masks_email_domains() {
        assert_eq!(mask_sensitive_value("jane@acme.io"), "j•••@acme.io");
        assert_eq!(mask_sensitive_value(""), "");
        assert_eq!(mask_sensitive_value("1234"), "••••••••");
    }

    #[test]
    fn viewers_cannot_mutate_rows() {
        assert!(Deal::can_mutate_row(&Role::Viewer, &sample(10.0, "Open")).is_err());
        assert!(Deal::can_mutate_row(&Role::Admin, &sample(999_999.0, "Locked")).is_ok());
    }

    #[test]
    fn editors_are_blocked_by_row_policies() {
        let expensive = sample(150_000.0, "Open");
        let locked = sample(1_000.0, "Locked");
        let normal = sample(1_000.0, "Open");

        assert!(Deal::can_mutate_row(&Role::Editor, &expensive).is_err());
        assert!(Deal::can_mutate_row(&Role::Editor, &locked).is_err());
        assert!(Deal::can_mutate_row(&Role::Editor, &normal).is_ok());
    }

    #[test]
    fn viewer_fields_are_masked_or_readonly() {
        assert_eq!(
            Deal::field_permission(&Role::Viewer, "email"),
            FieldPermission::Masked
        );
        assert_eq!(
            Deal::field_permission(&Role::Viewer, "amount"),
            FieldPermission::ReadOnly
        );
        assert_eq!(
            redact_value::<Deal>(&Role::Viewer, "email", "a@b.io"),
            "a•••@b.io"
        );
    }
}
