//! Per-column aggregations for the grid footer.
//!
//! Aggregations run over the rows the grid is showing (the current page or the
//! whole filtered set, depending on the caller). Values are the same
//! `field_value` strings the grid renders, so currency prefixes and thousands
//! separators are handled before parsing instead of being silently dropped.

use crate::calendar::CivilDate;
use crate::resource::AdminResource;
use crate::trash::is_soft_deleted;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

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

/// Default maximum number of chronological buckets returned by [`compute_aggregate`].
pub const DEFAULT_AGGREGATE_BUCKETS: usize = 30;

/// Hard upper bound on chronological buckets returned by [`compute_aggregate`].
pub const MAX_AGGREGATE_BUCKETS: usize = 366;

/// Hard upper bound on distinct categorical groups returned by [`compute_aggregate`].
pub const MAX_AGGREGATE_GROUPS: usize = 50;

/// Granularity for chronological time-series bucketing in [`AggregateQuery`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeBucket {
    #[default]
    Day,
    Week,
    Month,
}

impl TimeBucket {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "day" => Ok(Self::Day),
            "week" => Ok(Self::Week),
            "month" => Ok(Self::Month),
            other => Err(format!(
                "invalid aggregate bucket '{other}': expected day, week, or month"
            )),
        }
    }
}

/// One bucket in a grouped count or chronological time-series aggregate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AggregateBucket {
    /// Group value (or ISO bucket label such as `"2026-12-14"` / `"2026-12"`).
    pub key: String,
    /// Number of active records in this bucket.
    pub count: u64,
    /// Sum of `sum_field` across parseable finite values in this bucket.
    ///
    /// For contiguous zero-count gap buckets in a time-series, this is
    /// `Some(0.0)` when the overall resource had at least one parseable value
    /// for `sum_field`, and `None` when `sum_field` was omitted or had no
    /// parseable numeric values (never fabricating zeros for non-numeric text).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sum: Option<f64>,
}

/// Request describing server-side or provider-side aggregation over a
/// resource's active (non-soft-deleted) records.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AggregateQuery {
    /// Optional declared column to group by (e.g. `"status"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_by: Option<String>,
    /// Optional declared date column for a chronological series (e.g. `"placed_on"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_field: Option<String>,
    /// Time-series bucket granularity (defaults to [`TimeBucket::Day`]).
    #[serde(default)]
    pub bucket: TimeBucket,
    /// Optional declared numeric column to sum overall, per group, and per time bucket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sum_field: Option<String>,
    /// Maximum number of trailing time buckets to return (defaults to
    /// [`DEFAULT_AGGREGATE_BUCKETS`], clamped to [`MAX_AGGREGATE_BUCKETS`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl AggregateQuery {
    pub fn with_group_by(mut self, field: impl Into<String>) -> Self {
        self.group_by = normalize_opt_field(field.into());
        self
    }

    pub fn with_time_series(mut self, date_field: impl Into<String>, bucket: TimeBucket) -> Self {
        self.date_field = normalize_opt_field(date_field.into());
        self.bucket = bucket;
        self
    }

    pub fn with_sum_field(mut self, field: impl Into<String>) -> Self {
        self.sum_field = normalize_opt_field(field.into());
        self
    }

    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }

    /// Encodes this query into URL query pairs shared by `admin-rest` and `admin-axum`.
    pub fn to_query_pairs(&self) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        if let Some(group_by) = self.group_by.as_deref().and_then(non_empty_trimmed) {
            pairs.push(("group_by".to_string(), group_by.to_string()));
        }
        if let Some(date_field) = self.date_field.as_deref().and_then(non_empty_trimmed) {
            pairs.push(("date_field".to_string(), date_field.to_string()));
            pairs.push(("bucket".to_string(), self.bucket.as_str().to_string()));
        }
        if let Some(sum_field) = self.sum_field.as_deref().and_then(non_empty_trimmed) {
            pairs.push(("sum_field".to_string(), sum_field.to_string()));
        }
        if let Some(limit) = self.limit {
            pairs.push(("limit".to_string(), limit.to_string()));
        }
        pairs
    }

    /// Decodes URL query pairs produced by [`Self::to_query_pairs`], rejecting
    /// malformed `bucket` or `limit` parameters.
    pub fn from_query_pairs(pairs: &[(String, String)]) -> Result<Self, String> {
        let mut query = Self::default();
        for (key, value) in pairs {
            match key.as_str() {
                "group_by" => query.group_by = normalize_opt_field(value.clone()),
                "date_field" => query.date_field = normalize_opt_field(value.clone()),
                "bucket" if !value.trim().is_empty() => {
                    query.bucket = TimeBucket::parse(value)?;
                }
                "sum_field" => query.sum_field = normalize_opt_field(value.clone()),
                "limit" if !value.trim().is_empty() => {
                    let parsed = value.trim().parse::<usize>().map_err(|_| {
                        format!(
                            "invalid aggregate limit '{}': expected a non-negative integer",
                            value.trim()
                        )
                    })?;
                    query.limit = Some(parsed);
                }
                _ => {}
            }
        }
        Ok(query)
    }
}

/// Measured aggregate response over a resource's active (non-soft-deleted) rows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AggregateResult {
    /// Total active (non-soft-deleted) records.
    pub total: u64,
    /// Sum of `sum_field` across active records with parseable finite values,
    /// or `None` when `sum_field` was omitted, had no parseable values, or overflowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sum: Option<f64>,
    /// Count of active records whose `sum_field` parsed to a finite number.
    #[serde(default)]
    pub sum_count: u64,
    /// Top categorical groups (sorted by `count` descending, `key` ascending),
    /// capped at [`MAX_AGGREGATE_GROUPS`].
    #[serde(default)]
    pub groups: Vec<AggregateBucket>,
    /// Number of distinct groups omitted beyond [`MAX_AGGREGATE_GROUPS`].
    #[serde(default)]
    pub groups_truncated: u64,
    /// Contiguous trailing chronological buckets (oldest to newest), capped at
    /// `limit` (default [`DEFAULT_AGGREGATE_BUCKETS`], max [`MAX_AGGREGATE_BUCKETS`]).
    #[serde(default)]
    pub series: Vec<AggregateBucket>,
    /// Active records skipped from `series` because `date_field` did not parse
    /// as a calendar date (`YYYY-MM-DD`).
    #[serde(default)]
    pub unparsed_dates: u64,
}

fn non_empty_trimmed(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn normalize_opt_field(raw: String) -> Option<String> {
    non_empty_trimmed(&raw).map(str::to_string)
}

/// Verifies that every field referenced by `query` is a declared column on `T`.
pub fn validate_aggregate_query<T: AdminResource>(query: &AggregateQuery) -> Result<(), String> {
    let columns = T::columns();
    let check = |param: &str, value: Option<&str>| -> Result<(), String> {
        let Some(field) = value.and_then(non_empty_trimmed) else {
            return Ok(());
        };
        if columns.iter().any(|column| column.key == field) {
            Ok(())
        } else {
            Err(format!(
                "unknown aggregate {param} column '{field}' for resource '{}'",
                T::RESOURCE_NAME
            ))
        }
    };
    check("group_by", query.group_by.as_deref())?;
    check("date_field", query.date_field.as_deref())?;
    check("sum_field", query.sum_field.as_deref())?;
    Ok(())
}

#[derive(Default)]
struct BucketAccum {
    count: u64,
    sum: f64,
    sum_count: u64,
}

impl BucketAccum {
    fn add(&mut self, value: Option<f64>) {
        self.count += 1;
        if let Some(number) = value {
            self.sum += number;
            self.sum_count += 1;
        }
    }

    fn finish(self, key: String) -> AggregateBucket {
        let sum = (self.sum_count > 0 && self.sum.is_finite()).then_some(self.sum);
        AggregateBucket {
            key,
            count: self.count,
            sum,
        }
    }
}

fn bucket_index(date: CivilDate, bucket: TimeBucket) -> i64 {
    match bucket {
        TimeBucket::Day => date.days_since_epoch(),
        // 1969-12-29 (days_since_epoch == -3) was a Monday, so every Monday
        // aligns to a multiple of 7 after adding 3.
        TimeBucket::Week => {
            let monday = date.days_since_epoch() - i64::from(date.weekday().index());
            (monday + 3).div_euclid(7)
        }
        TimeBucket::Month => i64::from(date.year) * 12 + i64::from(date.month - 1),
    }
}

fn bucket_label(index: i64, bucket: TimeBucket) -> Option<String> {
    match bucket {
        TimeBucket::Day => CivilDate::from_days_since_epoch(index)
            .ok()
            .map(CivilDate::to_iso),
        TimeBucket::Week => {
            let monday_days = index.checked_mul(7)?.checked_sub(3)?;
            CivilDate::from_days_since_epoch(monday_days)
                .ok()
                .map(CivilDate::to_iso)
        }
        TimeBucket::Month => {
            let year = i32::try_from(index.div_euclid(12)).ok()?;
            let month = u32::try_from(index.rem_euclid(12) + 1).ok()?;
            CivilDate::new(year, month, 1)
                .ok()
                .map(|date| format!("{:04}-{:02}", date.year, date.month))
        }
    }
}

/// Computes totals, optional categorical groups, and an optional contiguous
/// trailing time-series over the active (non-soft-deleted) rows in `rows`.
///
/// Never fabricates zeros when `sum_field` has no parseable finite values, and
/// skips non-finite values (`NaN`, `inf`) so they cannot poison totals or SVG
/// coordinates.
pub fn compute_aggregate<T: AdminResource>(rows: &[T], query: &AggregateQuery) -> AggregateResult {
    let group_field = query.group_by.as_deref().and_then(non_empty_trimmed);
    let date_field = query.date_field.as_deref().and_then(non_empty_trimmed);
    let sum_field = query.sum_field.as_deref().and_then(non_empty_trimmed);
    let soft_delete = T::supports_soft_delete();
    let effective_limit = query
        .limit
        .unwrap_or(DEFAULT_AGGREGATE_BUCKETS)
        .min(MAX_AGGREGATE_BUCKETS);

    let mut total = 0u64;
    let mut sum_total = 0.0f64;
    let mut sum_count = 0u64;
    let mut group_map: HashMap<String, BucketAccum> = HashMap::new();
    let mut series_map: BTreeMap<i64, BucketAccum> = BTreeMap::new();
    let mut unparsed_dates = 0u64;

    for row in rows {
        if soft_delete && is_soft_deleted(row) {
            continue;
        }
        total += 1;

        let numeric = sum_field.and_then(|field| {
            let raw = row.field_value(field);
            parse_number(&raw).filter(|value| value.is_finite())
        });
        if let Some(value) = numeric {
            sum_total += value;
            sum_count += 1;
        }

        if let Some(field) = group_field {
            let key = row.field_value(field).trim().to_string();
            group_map.entry(key).or_default().add(numeric);
        }

        if let Some(field) = date_field {
            let raw = row.field_value(field);
            match CivilDate::try_parse(&raw) {
                Some(date) => {
                    let idx = bucket_index(date, query.bucket);
                    series_map.entry(idx).or_default().add(numeric);
                }
                None => unparsed_dates += 1,
            }
        }
    }

    let sum = (sum_count > 0 && sum_total.is_finite()).then_some(sum_total);

    let mut groups: Vec<AggregateBucket> = group_map
        .into_iter()
        .map(|(key, acc)| acc.finish(key))
        .collect();
    groups.sort_by(|left, right| {
        right
            .count
            .cmp(&left.count)
            .then_with(|| left.key.cmp(&right.key))
    });
    let groups_truncated = if groups.len() > MAX_AGGREGATE_GROUPS {
        let omitted = (groups.len() - MAX_AGGREGATE_GROUPS) as u64;
        groups.truncate(MAX_AGGREGATE_GROUPS);
        omitted
    } else {
        0
    };

    let fill_zero_sum = sum_field.is_some() && sum_count > 0;
    let mut series = Vec::new();
    if effective_limit > 0 {
        if let (Some((&earliest, _)), Some((&latest, _))) =
            (series_map.first_key_value(), series_map.last_key_value())
        {
            let span = (effective_limit - 1) as i64;
            let start = earliest.max(latest.saturating_sub(span));
            for idx in start..=latest {
                let Some(label) = bucket_label(idx, query.bucket) else {
                    continue;
                };
                if let Some(acc) = series_map.remove(&idx) {
                    series.push(acc.finish(label));
                } else {
                    series.push(AggregateBucket {
                        key: label,
                        count: 0,
                        sum: fill_zero_sum.then_some(0.0),
                    });
                }
            }
        }
    }

    AggregateResult {
        total,
        sum,
        sum_count,
        groups,
        groups_truncated,
        series,
        unparsed_dates,
    }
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

    #[derive(Clone)]
    struct DatedRow {
        id: u64,
        amount: String,
        status: String,
        placed_on: String,
        deleted_at: String,
    }

    impl AdminResource for DatedRow {
        const RESOURCE_NAME: &'static str = "dated";
        const RESOURCE_LABEL: &'static str = "Dated";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn supports_soft_delete() -> bool {
            true
        }

        fn columns() -> Vec<ColumnDef> {
            let col = |key| ColumnDef {
                key,
                label: key,
                sortable: false,
                searchable: false,
                is_badge: false,
                readonly: false,
            };
            vec![col("amount"), col("status"), col("placed_on")]
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "amount" => self.amount.clone(),
                "status" => self.status.clone(),
                "placed_on" => self.placed_on.clone(),
                "deleted_at" => self.deleted_at.clone(),
                _ => String::new(),
            }
        }
    }

    #[test]
    fn compute_aggregate_excludes_soft_deleted_and_handles_groups_and_sums() {
        let rows = vec![
            DatedRow {
                id: 1,
                amount: "$100.00".into(),
                status: "Active".into(),
                placed_on: "2026-11-10".into(),
                deleted_at: String::new(),
            },
            DatedRow {
                id: 2,
                amount: "$250.50".into(),
                status: "Pending".into(),
                placed_on: "2026-11-20".into(),
                deleted_at: String::new(),
            },
            DatedRow {
                id: 3,
                amount: "NaN".into(),
                status: "Active".into(),
                placed_on: "not-a-date".into(),
                deleted_at: String::new(),
            },
            DatedRow {
                id: 4,
                amount: "$9,999.00".into(),
                status: "Active".into(),
                placed_on: "2026-12-01".into(),
                deleted_at: "2026-12-02T00:00:00Z".into(),
            },
        ];

        let query = AggregateQuery::default()
            .with_group_by("status")
            .with_time_series("placed_on", TimeBucket::Month)
            .with_sum_field("amount")
            .with_limit(6);
        assert!(validate_aggregate_query::<DatedRow>(&query).is_ok());

        let result = compute_aggregate(&rows, &query);
        assert_eq!(result.total, 3);
        assert_eq!(result.sum_count, 2);
        assert!((result.sum.unwrap() - 350.5).abs() < 0.001);
        assert_eq!(result.unparsed_dates, 1);
        assert_eq!(result.groups.len(), 2);
        assert_eq!(result.groups[0].key, "Active");
        assert_eq!(result.groups[0].count, 2);
        assert_eq!(result.groups[0].sum, Some(100.0));
        assert_eq!(result.groups[1].key, "Pending");
        assert_eq!(result.groups[1].count, 1);
        assert_eq!(result.groups[1].sum, Some(250.5));
        assert_eq!(result.series.len(), 1);
        assert_eq!(result.series[0].key, "2026-11");
        assert_eq!(result.series[0].count, 2);
        assert_eq!(result.series[0].sum, Some(350.5));
    }

    #[test]
    fn compute_aggregate_fills_contiguous_gaps_and_respects_non_numeric_sums() {
        let rows = vec![
            DatedRow {
                id: 1,
                amount: "$10".into(),
                status: "Active".into(),
                placed_on: "2025-11-15".into(),
                deleted_at: String::new(),
            },
            DatedRow {
                id: 2,
                amount: "$20".into(),
                status: "Pending".into(),
                placed_on: "2026-02-01".into(),
                deleted_at: String::new(),
            },
        ];

        // Year rollover across 2025-11 ..= 2026-02.
        let query = AggregateQuery::default()
            .with_time_series("placed_on", TimeBucket::Month)
            .with_sum_field("amount")
            .with_limit(12);
        let result = compute_aggregate(&rows, &query);
        let keys: Vec<&str> = result.series.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(keys, vec!["2025-11", "2025-12", "2026-01", "2026-02"]);
        assert_eq!(result.series[1].count, 0);
        assert_eq!(result.series[1].sum, Some(0.0));

        // Trailing limit keeps the most recent buckets only.
        let limited = compute_aggregate(&rows, &query.clone().with_limit(2));
        let limited_keys: Vec<&str> = limited.series.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(limited_keys, vec!["2026-01", "2026-02"]);

        // Limit 0 returns an empty series.
        let zero = compute_aggregate(&rows, &query.with_limit(0));
        assert!(zero.series.is_empty());

        // Non-numeric sum_field never fabricates zeros on gap buckets.
        let text_sum = compute_aggregate(
            &rows,
            &AggregateQuery::default()
                .with_time_series("placed_on", TimeBucket::Month)
                .with_sum_field("status"),
        );
        assert_eq!(text_sum.sum, None);
        assert!(text_sum.series.iter().all(|b| b.sum.is_none()));
    }

    #[test]
    fn compute_aggregate_buckets_weeks_by_monday_and_truncates_groups() {
        // 2026-12-14 is Monday; 2026-12-20 is Sunday of the same week.
        let mut rows: Vec<DatedRow> = (0..60)
            .map(|i| DatedRow {
                id: i,
                amount: "$1".into(),
                status: format!("grp-{i:02}"),
                placed_on: if i % 2 == 0 {
                    "2026-12-14".into()
                } else {
                    "2026-12-20".into()
                },
                deleted_at: String::new(),
            })
            .collect();
        rows[0].status = "grp-01".into(); // make grp-01 sort first with count 2

        let result = compute_aggregate(
            &rows,
            &AggregateQuery::default()
                .with_group_by("status")
                .with_time_series("placed_on", TimeBucket::Week),
        );
        assert_eq!(result.groups.len(), MAX_AGGREGATE_GROUPS);
        assert_eq!(result.groups_truncated, 59 - MAX_AGGREGATE_GROUPS as u64);
        assert_eq!(result.groups[0].key, "grp-01");
        assert_eq!(result.groups[0].count, 2);
        assert_eq!(result.series.len(), 1);
        assert_eq!(result.series[0].key, "2026-12-14");
        assert_eq!(result.series[0].count, 60);
    }

    #[test]
    fn aggregate_query_validates_columns_and_round_trips_wire_pairs() {
        let query = AggregateQuery::default()
            .with_group_by("status")
            .with_time_series("placed_on", TimeBucket::Week)
            .with_sum_field("amount")
            .with_limit(14);
        let pairs = query.to_query_pairs();
        let decoded = AggregateQuery::from_query_pairs(&pairs).unwrap();
        assert_eq!(decoded, query);

        assert!(AggregateQuery::from_query_pairs(&[("bucket".into(), "year".into())]).is_err());
        assert!(AggregateQuery::from_query_pairs(&[("limit".into(), "-1".into())]).is_err());
        assert!(validate_aggregate_query::<DatedRow>(
            &AggregateQuery::default().with_group_by("deleted_at")
        )
        .is_err());
        assert!(validate_aggregate_query::<DatedRow>(
            &AggregateQuery::default().with_sum_field("unknown")
        )
        .is_err());
    }
}
