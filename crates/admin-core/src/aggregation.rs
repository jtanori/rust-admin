//! Per-column aggregations for the grid footer.
//!
//! Aggregations run over the rows the grid is showing (the current page or the
//! whole filtered set, depending on the caller). Values are the same
//! `field_value` strings the grid renders, so currency prefixes and thousands
//! separators are handled before parsing instead of being silently dropped.

use crate::resource::AdminResource;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AggregationKind {
    #[default]
    None,
    Count,
    Sum,
    Average,
    Min,
    Max,
    Median,
    Unique,
}

impl AggregationKind {
    pub const ALL: [AggregationKind; 8] = [
        AggregationKind::None,
        AggregationKind::Count,
        AggregationKind::Sum,
        AggregationKind::Average,
        AggregationKind::Min,
        AggregationKind::Max,
        AggregationKind::Median,
        AggregationKind::Unique,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Count => "Count",
            Self::Sum => "Sum",
            Self::Average => "Average",
            Self::Min => "Min",
            Self::Max => "Max",
            Self::Median => "Median",
            Self::Unique => "Unique values",
        }
    }

    /// True when the aggregation needs parseable numbers.
    pub fn needs_numbers(&self) -> bool {
        matches!(
            self,
            Self::Sum | Self::Average | Self::Min | Self::Max | Self::Median
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum AggregationValue {
    Count(u64),
    Number(f64),
    Text(String),
}

impl AggregationValue {
    pub fn display(&self) -> String {
        match self {
            Self::Count(count) => count.to_string(),
            Self::Number(number) => {
                if number.fract().abs() < f64::EPSILON {
                    format!("{number:.0}")
                } else {
                    format!("{number:.2}")
                }
            }
            Self::Text(text) => text.clone(),
        }
    }
}

/// Parses a grid projection into a number, tolerating `$`, `€`, `£`, `#`,
/// `%`, thousands separators and surrounding whitespace.
pub fn parse_number(raw: &str) -> Option<f64> {
    let cleaned: String = raw
        .trim()
        .trim_end_matches('%')
        .trim_start_matches(['$', '#', '€', '£'])
        .replace([',', '_'], "")
        .trim()
        .to_string();
    if cleaned.is_empty() {
        return None;
    }
    cleaned.parse::<f64>().ok()
}

/// Aggregates string values. Returns `None` when the input has nothing usable
/// (e.g. summing a column of names), never a fabricated zero.
pub fn aggregate(kind: AggregationKind, values: &[String]) -> Option<AggregationValue> {
    match kind {
        AggregationKind::None => None,
        AggregationKind::Count => Some(AggregationValue::Count(values.len() as u64)),
        AggregationKind::Unique => {
            let distinct: HashSet<&str> = values
                .iter()
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
                .collect();
            Some(AggregationValue::Count(distinct.len() as u64))
        }
        AggregationKind::Sum | AggregationKind::Average | AggregationKind::Median => {
            let mut numbers: Vec<f64> = values.iter().filter_map(|v| parse_number(v)).collect();
            if numbers.is_empty() {
                return None;
            }
            match kind {
                AggregationKind::Sum => Some(AggregationValue::Number(numbers.iter().sum())),
                AggregationKind::Average => {
                    let total: f64 = numbers.iter().sum();
                    Some(AggregationValue::Number(total / numbers.len() as f64))
                }
                _ => {
                    numbers.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                    let middle = numbers.len() / 2;
                    let median = if numbers.len().is_multiple_of(2) {
                        (numbers[middle - 1] + numbers[middle]) / 2.0
                    } else {
                        numbers[middle]
                    };
                    Some(AggregationValue::Number(median))
                }
            }
        }
        AggregationKind::Min | AggregationKind::Max => {
            // Prefer numeric comparison when every non-empty value parses;
            // otherwise fall back to lexical order (ISO dates sort correctly).
            let non_empty: Vec<&String> = values
                .iter()
                .filter(|value| !value.trim().is_empty())
                .collect();
            if non_empty.is_empty() {
                return None;
            }
            let all_numeric = non_empty.iter().all(|value| parse_number(value).is_some());
            if all_numeric {
                let mut numbers: Vec<f64> = non_empty
                    .iter()
                    .filter_map(|value| parse_number(value))
                    .collect();
                numbers.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let picked = match kind {
                    AggregationKind::Min => numbers.first(),
                    _ => numbers.last(),
                };
                return picked.map(|number| AggregationValue::Number(*number));
            }
            let picked = match kind {
                AggregationKind::Min => non_empty.iter().min(),
                _ => non_empty.iter().max(),
            };
            picked.map(|value| AggregationValue::Text(value.to_string()))
        }
    }
}

/// Aggregates several columns over a slice of records in one pass.
pub fn aggregate_records<T: AdminResource>(
    rows: &[T],
    kinds: &HashMap<String, AggregationKind>,
) -> HashMap<String, Option<AggregationValue>> {
    let mut results = HashMap::new();
    for (field, kind) in kinds {
        if *kind == AggregationKind::None {
            continue;
        }
        let values: Vec<String> = rows.iter().map(|row| row.field_value(field)).collect();
        results.insert(field.clone(), aggregate(*kind, &values));
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::ColumnDef;
    use crate::types::RecordId;

    #[derive(Clone)]
    struct Row {
        id: u64,
        amount: String,
        status: String,
    }

    impl AdminResource for Row {
        const RESOURCE_NAME: &'static str = "rows";
        const RESOURCE_LABEL: &'static str = "Rows";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn columns() -> Vec<ColumnDef> {
            vec![ColumnDef {
                key: "amount",
                label: "Amount",
                sortable: true,
                searchable: false,
                is_badge: false,
                readonly: false,
            }]
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "amount" => self.amount.clone(),
                "status" => self.status.clone(),
                _ => String::new(),
            }
        }
    }

    fn values(raw: &[&str]) -> Vec<String> {
        raw.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn parses_currency_and_percentages() {
        assert_eq!(parse_number("$1,200.50"), Some(1200.5));
        assert_eq!(parse_number(" 42 "), Some(42.0));
        assert_eq!(parse_number("75%"), Some(75.0));
        assert_eq!(parse_number("n/a"), None);
        assert_eq!(parse_number(""), None);
    }

    #[test]
    fn numeric_aggregations() {
        let amounts = values(&["$1,000.00", "$500.00", "$2,000.00"]);
        assert_eq!(
            aggregate(AggregationKind::Sum, &amounts),
            Some(AggregationValue::Number(3500.0))
        );
        assert_eq!(
            aggregate(AggregationKind::Average, &amounts),
            Some(AggregationValue::Number(3500.0 / 3.0))
        );
        assert_eq!(
            aggregate(AggregationKind::Median, &amounts),
            Some(AggregationValue::Number(1000.0))
        );
        assert_eq!(
            aggregate(AggregationKind::Min, &amounts),
            Some(AggregationValue::Number(500.0))
        );
        assert_eq!(
            aggregate(AggregationKind::Max, &amounts),
            Some(AggregationValue::Number(2000.0))
        );
    }

    #[test]
    fn counts_and_uniques() {
        let statuses = values(&["Active", "Pending", "Active", "", "Paused"]);
        assert_eq!(
            aggregate(AggregationKind::Count, &statuses),
            Some(AggregationValue::Count(5))
        );
        assert_eq!(
            aggregate(AggregationKind::Unique, &statuses),
            Some(AggregationValue::Count(3))
        );
    }

    #[test]
    fn text_columns_fall_back_to_lexical_min_max() {
        let dates = values(&["2026-02-01", "2025-12-31", "2026-01-15"]);
        assert_eq!(
            aggregate(AggregationKind::Min, &dates),
            Some(AggregationValue::Text("2025-12-31".into()))
        );
        assert_eq!(
            aggregate(AggregationKind::Max, &dates),
            Some(AggregationValue::Text("2026-02-01".into()))
        );
    }

    #[test]
    fn useless_aggregations_return_none_instead_of_zero() {
        let names = values(&["Acme", "Globex"]);
        assert_eq!(aggregate(AggregationKind::Sum, &names), None);
        assert_eq!(aggregate(AggregationKind::Average, &names), None);
        assert_eq!(aggregate(AggregationKind::None, &names), None);
        assert_eq!(aggregate(AggregationKind::Sum, &[]), None);
    }

    #[test]
    fn aggregates_whole_records() {
        let rows = vec![
            Row {
                id: 1,
                amount: "$100".into(),
                status: "Active".into(),
            },
            Row {
                id: 2,
                amount: "$250".into(),
                status: "Active".into(),
            },
            Row {
                id: 3,
                amount: "$50".into(),
                status: "Paused".into(),
            },
        ];
        let mut kinds = HashMap::new();
        kinds.insert("amount".to_string(), AggregationKind::Sum);
        kinds.insert("status".to_string(), AggregationKind::Unique);
        kinds.insert("id".to_string(), AggregationKind::None);

        let results = aggregate_records(&rows, &kinds);
        assert_eq!(
            results.get("amount").cloned().flatten(),
            Some(AggregationValue::Number(400.0))
        );
        assert_eq!(
            results.get("status").cloned().flatten(),
            Some(AggregationValue::Count(2))
        );
        assert!(!results.contains_key("id"), "None kinds are skipped");
    }

    #[test]
    fn display_formats_numbers_for_the_footer() {
        assert_eq!(AggregationValue::Number(3500.0).display(), "3500");
        assert_eq!(AggregationValue::Number(12.345).display(), "12.35");
        assert_eq!(AggregationValue::Count(7).display(), "7");
        assert_eq!(AggregationValue::Text("Active".into()).display(), "Active");
    }
}
