//! Linear/GitHub-style structured query DSL.
//!
//! ```text
//! status:Enterprise amount:>50000 -stage:Lost acme
//! ```
//!
//! * `field:value`      → equality
//! * `-field:value`      → negation
//! * `field:>1000`       → numeric greater-than
//! * `field:<1000`       → numeric less-than
//! * `field:~substring`  → case-insensitive contains
//! * bare words          → free text across `searchable` columns

use crate::resource::AdminResource;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComparisonOp {
    Equals,
    NotEquals,
    GreaterThan,
    LessThan,
    Contains,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldPredicate {
    pub field: String,
    pub op: ComparisonOp,
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedSmartQuery {
    pub predicates: Vec<FieldPredicate>,
    pub free_text_terms: Vec<String>,
}

impl ParsedSmartQuery {
    pub fn parse(raw_query: &str) -> Self {
        let mut predicates = Vec::new();
        let mut free_text_terms = Vec::new();

        for token in raw_query.split_whitespace() {
            let Some((raw_field, raw_val)) = token.split_once(':') else {
                free_text_terms.push(token.to_lowercase());
                continue;
            };

            if raw_field.is_empty() || raw_val.is_empty() {
                free_text_terms.push(token.to_lowercase());
                continue;
            }

            let (field, negated) = match raw_field.strip_prefix('-') {
                Some(stripped) => (stripped.to_lowercase(), true),
                None => (raw_field.to_lowercase(), false),
            };

            let (op, value) = if negated {
                (ComparisonOp::NotEquals, raw_val.to_string())
            } else if let Some(rest) = raw_val.strip_prefix('>') {
                (ComparisonOp::GreaterThan, rest.to_string())
            } else if let Some(rest) = raw_val.strip_prefix('<') {
                (ComparisonOp::LessThan, rest.to_string())
            } else if let Some(rest) = raw_val.strip_prefix('~') {
                (ComparisonOp::Contains, rest.to_string())
            } else {
                (ComparisonOp::Equals, raw_val.replace('_', " "))
            };

            predicates.push(FieldPredicate { field, op, value });
        }

        Self {
            predicates,
            free_text_terms,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.predicates.is_empty() && self.free_text_terms.is_empty()
    }

    /// Evaluates the parsed query against one record.
    #[inline]
    pub fn matches<T: AdminResource>(&self, record: &T) -> bool {
        for pred in &self.predicates {
            let actual = record.field_value(&pred.field);
            let matched = match pred.op {
                ComparisonOp::Equals => values_equal(&actual, &pred.value),
                ComparisonOp::NotEquals => !values_equal(&actual, &pred.value),
                ComparisonOp::Contains => actual
                    .to_ascii_lowercase()
                    .contains(&pred.value.to_ascii_lowercase()),
                ComparisonOp::GreaterThan => compare_numbers(&actual, &pred.value, |a, b| a > b),
                ComparisonOp::LessThan => compare_numbers(&actual, &pred.value, |a, b| a < b),
            };

            if !matched {
                return false;
            }
        }

        if !self.free_text_terms.is_empty() {
            let columns = T::columns();
            for term in &self.free_text_terms {
                let hit = columns.iter().filter(|c| c.searchable).any(|c| {
                    record
                        .field_value(c.key)
                        .to_ascii_lowercase()
                        .contains(term)
                });
                if !hit {
                    return false;
                }
            }
        }

        true
    }

    /// Filters a slice in place, preserving pagination order.
    pub fn filter<T: AdminResource>(&self, rows: &[T]) -> Vec<T> {
        if self.is_empty() {
            return rows.to_vec();
        }
        rows.iter()
            .filter(|row| self.matches(*row))
            .cloned()
            .collect()
    }
}

fn normalize_number(raw: &str) -> Option<f64> {
    raw.trim()
        .trim_start_matches(['$', '#', '€', '£'])
        .replace(',', "")
        .parse::<f64>()
        .ok()
}

fn values_equal(actual: &str, expected: &str) -> bool {
    if let (Some(a), Some(b)) = (normalize_number(actual), normalize_number(expected)) {
        return (a - b).abs() < f64::EPSILON;
    }
    actual.eq_ignore_ascii_case(expected)
}

fn compare_numbers(actual: &str, expected: &str, cmp: impl Fn(f64, f64) -> bool) -> bool {
    match (normalize_number(actual), normalize_number(expected)) {
        (Some(a), Some(b)) => cmp(a, b),
        _ => cmp(actual.len() as f64, expected.len() as f64),
    }
}

/// A persisted filter preset (`localStorage`, workspace presets…).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedViewPreset {
    pub id: String,
    pub name: String,
    pub query_dsl: String,
    pub sort_field: Option<String>,
    pub sort_desc: bool,
}

impl SavedViewPreset {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        query_dsl: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            query_dsl: query_dsl.into(),
            sort_field: None,
            sort_desc: false,
        }
    }

    pub fn sorted(mut self, field: impl Into<String>, desc: bool) -> Self {
        self.sort_field = Some(field.into());
        self.sort_desc = desc;
        self
    }

    pub fn default_presets() -> Vec<Self> {
        // The views bar renders its own "All Records" button, so presets only
        // carry actual filters.
        vec![
            Self::new("active", "Active", "status:Active"),
            Self::new("pending", "Pending", "status:Pending"),
            Self::new("high-value", "High Value > $50k", "amount:>50000"),
        ]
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
        name: String,
        status: String,
        amount: f64,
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
                    key: "name",
                    label: "Name",
                    sortable: true,
                    searchable: true,
                    is_badge: false,
                    readonly: false,
                },
                ColumnDef {
                    key: "status",
                    label: "Status",
                    sortable: true,
                    searchable: false,
                    is_badge: true,
                    readonly: false,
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
                "name" => self.name.clone(),
                "status" => self.status.clone(),
                "amount" => format!("{:.2}", self.amount),
                _ => String::new(),
            }
        }
    }

    fn deal(id: u64, name: &str, status: &str, amount: f64) -> Deal {
        Deal {
            id,
            name: name.into(),
            status: status.into(),
            amount,
        }
    }

    #[test]
    fn parses_smart_query_dsl() {
        let q = ParsedSmartQuery::parse("status:Enterprise amount:>50000 -stage:Lost globex");
        assert_eq!(q.predicates.len(), 3);
        assert_eq!(q.predicates[0].field, "status");
        assert_eq!(q.predicates[0].op, ComparisonOp::Equals);
        assert_eq!(q.predicates[1].op, ComparisonOp::GreaterThan);
        assert_eq!(q.predicates[1].value, "50000");
        assert_eq!(q.predicates[2].op, ComparisonOp::NotEquals);
        assert_eq!(q.free_text_terms, vec!["globex"]);
    }

    #[test]
    fn matches_predicates_and_free_text() {
        let q = ParsedSmartQuery::parse("status:Active amount:>1000 acme");
        assert!(q.matches(&deal(1, "Acme Renewal", "Active", 5_000.0)));
        assert!(!q.matches(&deal(2, "Acme Trial", "Active", 500.0)));
        assert!(!q.matches(&deal(3, "Globex Renewal", "Active", 5_000.0)));
    }

    #[test]
    fn negation_and_contains_work() {
        let q = ParsedSmartQuery::parse("-status:Lost name:~renew");
        assert!(q.matches(&deal(1, "Annual Renewal", "Active", 1.0)));
        assert!(!q.matches(&deal(2, "Annual Renewal", "Lost", 1.0)));
        assert!(!q.matches(&deal(3, "New Logo", "Active", 1.0)));
    }

    #[test]
    fn currency_values_compare_numerically() {
        let q = ParsedSmartQuery::parse("amount:<5000");
        assert!(q.matches(&Deal {
            id: 9,
            name: "x".into(),
            status: "Active".into(),
            amount: 1_250.0,
        }));
    }
}
