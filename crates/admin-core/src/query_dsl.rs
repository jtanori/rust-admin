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
//! * quoted values        → `name:"Ada Lovelace"` keeps spaces in one token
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

/// Splits a query into `(token, was_quoted)` pairs.
///
/// Whitespace separates tokens unless it is inside double quotes; `\"` and
/// `\\` are accepted inside quotes. An unterminated quote is not an error — the
/// rest of the input becomes the final token — because a partially typed query
/// should still filter, not reset the grid.
fn tokenize(raw: &str) -> Vec<(String, bool)> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut in_quotes = false;
    let mut escaped = false;

    for ch in raw.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => {
                in_quotes = !in_quotes;
                // A quote only marks the token as quoted if it opens or closes
                // one; `a"b` still counts as quoted content.
                quoted = true;
            }
            ch if ch.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push((std::mem::take(&mut current), quoted));
                }
                quoted = false;
            }
            ch => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push((current, quoted));
    }
    tokens
}

/// One point-and-click filter, rendered back into the DSL text.
///
/// The visual builder and the query bar share this representation, so a filter
/// created by clicking is the same token the user could have typed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterExpression {
    pub field: String,
    pub op: ComparisonOp,
    pub value: String,
}

impl FilterExpression {
    pub fn new(field: impl Into<String>, op: ComparisonOp, value: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            op,
            value: value.into(),
        }
    }

    /// Renders this filter as one DSL token, quoting the value when it would
    /// otherwise be split or misread as an operator.
    pub fn to_dsl(&self) -> String {
        let (prefix, value) = match self.op {
            ComparisonOp::Equals => ("", quote_if_needed(&self.value, false)),
            ComparisonOp::NotEquals => ("-", quote_if_needed(&self.value, false)),
            ComparisonOp::GreaterThan => (">", quote_if_needed(&self.value, false)),
            ComparisonOp::LessThan => ("<", quote_if_needed(&self.value, false)),
            ComparisonOp::Contains => ("~", quote_if_needed(&self.value, true)),
        };
        format!("{}:{prefix}{value}", self.field)
    }

    /// Converts to the predicate the parser would produce, so the builder can
    /// compare drafts with what is already in the query bar.
    pub fn to_predicate(&self) -> FieldPredicate {
        FieldPredicate {
            field: self.field.to_lowercase(),
            op: self.op.clone(),
            value: self.value.clone(),
        }
    }
}

fn quote_if_needed(value: &str, is_contains: bool) -> String {
    let needs_quotes = value.is_empty()
        || value.chars().any(char::is_whitespace)
        || value.starts_with(['-', '>', '<', '~', '"'])
        || (is_contains && value.starts_with('"'));
    if needs_quotes {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        value.to_string()
    }
}

/// Appends `expression` to `query`, returning the new query text.
///
/// Duplicate predicates are ignored: clicking "Add filter" twice for the same
/// field/op/value should not create a no-op second token.
pub fn push_expression(query: &str, expression: &FilterExpression) -> String {
    let parsed = ParsedSmartQuery::parse(query);
    if parsed.predicates.contains(&expression.to_predicate()) {
        return query.to_string();
    }
    let token = expression.to_dsl();
    let trimmed = query.trim();
    if trimmed.is_empty() {
        token
    } else {
        format!("{trimmed} {token}")
    }
}

/// Removes the predicate at `index` from the typed query, keeping free text and
/// the other predicates intact.
pub fn remove_predicate_at(query: &str, index: usize) -> String {
    let parsed = ParsedSmartQuery::parse(query);
    let mut parts: Vec<String> = parsed.free_text_terms.clone();
    for (position, predicate) in parsed.predicates.iter().enumerate() {
        if position == index {
            continue;
        }
        parts.push(FilterExpression::new(
            predicate.field.clone(),
            predicate.op.clone(),
            predicate.value.clone(),
        )
        .to_dsl());
    }
    parts.join(" ")
}

impl ParsedSmartQuery {
    pub fn parse(raw_query: &str) -> Self {
        let mut predicates = Vec::new();
        let mut free_text_terms = Vec::new();

        for (token, quoted) in tokenize(raw_query) {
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
            } else if quoted {
                // A quoted value is literal: `_` stays an underscore.
                (ComparisonOp::Equals, raw_val.to_string())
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
    fn quoted_values_keep_their_spaces() {
        let q = ParsedSmartQuery::parse("name:\"Ada Lovelace\" status:Active");
        assert_eq!(q.predicates.len(), 2);
        assert_eq!(q.predicates[0].field, "name");
        assert_eq!(q.predicates[0].value, "Ada Lovelace");
        assert_eq!(q.predicates[1].value, "Active");
        assert!(q.free_text_terms.is_empty());
    }

    #[test]
    fn quoted_values_are_literal_underscores_and_all_operators() {
        let q = ParsedSmartQuery::parse("sku:\"AB_12\" -status:\"On Hold\" amount:>5000 name:~\"Annual Renewal\"");
        assert_eq!(q.predicates[0].value, "AB_12");
        assert_eq!(q.predicates[1].op, ComparisonOp::NotEquals);
        assert_eq!(q.predicates[1].value, "On Hold");
        assert_eq!(q.predicates[2].op, ComparisonOp::GreaterThan);
        assert_eq!(q.predicates[3].op, ComparisonOp::Contains);
        assert_eq!(q.predicates[3].value, "Annual Renewal");
    }

    #[test]
    fn unquoted_underscores_become_spaces() {
        let q = ParsedSmartQuery::parse("status:On_Hold");
        assert_eq!(q.predicates[0].value, "On Hold");
    }

    #[test]
    fn builder_output_round_trips_through_the_parser() {
        let cases = vec![
            FilterExpression::new("status", ComparisonOp::Equals, "Active"),
            FilterExpression::new("amount", ComparisonOp::GreaterThan, "5000"),
            FilterExpression::new("status", ComparisonOp::NotEquals, "On Hold"),
            FilterExpression::new("name", ComparisonOp::Contains, "Annual Renewal"),
            FilterExpression::new("sku", ComparisonOp::Equals, "AB_12"),
        ];
        for expression in cases {
            let dsl = expression.to_dsl();
            let parsed = ParsedSmartQuery::parse(&dsl);
            assert_eq!(parsed.predicates.len(), 1, "{dsl}");
            assert_eq!(parsed.predicates[0], expression.to_predicate(), "{dsl}");
        }
    }

    #[test]
    fn push_and_remove_filters_preserve_free_text() {
        let query = push_expression("acme", &FilterExpression::new("status", ComparisonOp::Equals, "Active"));
        assert_eq!(query, "acme status:Active");
        // Adding the same filter twice is a no-op.
        let again = push_expression(&query, &FilterExpression::new("status", ComparisonOp::Equals, "Active"));
        assert_eq!(again, query);

        let with_two = push_expression(&query, &FilterExpression::new("amount", ComparisonOp::GreaterThan, "1000"));
        let removed_first = remove_predicate_at(&with_two, 0);
        assert_eq!(removed_first, "acme amount:>1000");
        let removed_second = remove_predicate_at(&with_two, 1);
        assert_eq!(removed_second, "acme status:Active");
    }

    #[test]
    fn quotes_and_backslashes_survive_the_round_trip() {
        let expression = FilterExpression::new("note", ComparisonOp::Equals, "say \"hi\" \\ bye");
        let parsed = ParsedSmartQuery::parse(&expression.to_dsl());
        assert_eq!(parsed.predicates[0].value, "say \"hi\" \\ bye");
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
