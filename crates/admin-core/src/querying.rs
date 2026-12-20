//! Server-side list semantics shared by every storage backend.
//!
//! Trash filtering, free-text search, structured equality filters, sorting and
//! pagination are applied here — **before** pagination — so every backend
//! (in-memory, SQLite, PostgreSQL, the Axum demo router and the WASM fallback)
//! behaves identically.

use crate::resource::AdminResource;
use crate::trash::{is_soft_deleted, TrashFilter};
use crate::types::{GetListResult, RecordId, RestListQuery, Sort, SortOrder};
use serde_json::Value;
use std::cmp::Ordering;

/// Reserved filter key carrying the [`TrashFilter`] inside `QueryFilter.fields`.
pub const TRASH_FILTER_KEY: &str = "__trash";

fn normalize_number(raw: &str) -> Option<f64> {
    raw.trim()
        .trim_start_matches(['$', '#', '€', '£'])
        .replace(',', "")
        .parse::<f64>()
        .ok()
}

/// Numeric-aware comparison: currency/number strings compare numerically,
/// everything else lexically.
pub fn smart_cmp(a: &str, b: &str) -> Ordering {
    match (normalize_number(a), normalize_number(b)) {
        (Some(left), Some(right)) => left.partial_cmp(&right).unwrap_or(Ordering::Equal),
        _ => a.cmp(b),
    }
}

/// A signed integer stored as decimal digits. Sort exponents can be longer
/// than any primitive integer, so exponent arithmetic stays in this form.
#[derive(Clone, Debug, Eq, PartialEq)]
struct SignedInteger {
    negative: bool,
    digits: String,
}

impl SignedInteger {
    fn zero() -> Self {
        Self {
            negative: false,
            digits: "0".to_string(),
        }
    }

    fn is_zero(&self) -> bool {
        self.digits == "0"
    }

    fn parse(raw: &str) -> Option<Self> {
        let (negative, digits) = match raw.as_bytes().first() {
            Some(b'-') => (true, &raw[1..]),
            Some(b'+') => (false, &raw[1..]),
            _ => (false, raw),
        };
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let digits = digits.trim_start_matches('0');
        if digits.is_empty() {
            Some(Self::zero())
        } else {
            Some(Self {
                negative,
                digits: digits.to_string(),
            })
        }
    }

    fn from_usize(value: usize) -> Self {
        Self {
            negative: false,
            digits: value.to_string(),
        }
    }

    fn compare_magnitude(&self, other: &Self) -> Ordering {
        self.digits
            .len()
            .cmp(&other.digits.len())
            .then_with(|| self.digits.cmp(&other.digits))
    }

    fn compare(&self, other: &Self) -> Ordering {
        if self.negative != other.negative {
            return if self.negative {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let ordering = self.compare_magnitude(other);
        if self.negative {
            ordering.reverse()
        } else {
            ordering
        }
    }

    fn add(self, other: Self) -> Self {
        let other_negative = other.negative;
        self.add_with_sign(other, other_negative)
    }

    fn sub(self, other: Self) -> Self {
        let other_negative = !other.negative;
        self.add_with_sign(other, other_negative)
    }

    fn add_with_sign(mut self, other: Self, other_negative: bool) -> Self {
        if other.is_zero() {
            return self;
        }
        if self.is_zero() {
            self.negative = other_negative;
            self.digits = other.digits;
            return self;
        }
        if self.negative == other_negative {
            self.digits = add_magnitudes(&self.digits, &other.digits);
            return self;
        }
        match self.compare_magnitude(&other) {
            Ordering::Equal => Self::zero(),
            Ordering::Greater => {
                self.digits = subtract_magnitudes(&self.digits, &other.digits);
                self
            }
            Ordering::Less => {
                self.negative = other_negative;
                self.digits = subtract_magnitudes(&other.digits, &self.digits);
                self
            }
        }
    }
}

fn add_magnitudes(left: &str, right: &str) -> String {
    let left = left.as_bytes();
    let right = right.as_bytes();
    let (mut left_index, mut right_index) = (left.len(), right.len());
    let mut carry = 0u32;
    let mut reversed = Vec::with_capacity(left.len().max(right.len()) + 1);
    while left_index > 0 || right_index > 0 || carry != 0 {
        let mut sum = carry;
        if left_index > 0 {
            left_index -= 1;
            sum += u32::from(left[left_index] - b'0');
        }
        if right_index > 0 {
            right_index -= 1;
            sum += u32::from(right[right_index] - b'0');
        }
        reversed.push(b'0' + (sum % 10) as u8);
        carry = sum / 10;
    }
    if reversed.is_empty() {
        return "0".to_string();
    }
    reversed.reverse();
    reversed.into_iter().map(char::from).collect()
}

/// Subtract `right` from `left`, where `left >= right`.
fn subtract_magnitudes(left: &str, right: &str) -> String {
    let left = left.as_bytes();
    let right = right.as_bytes();
    let (mut left_index, mut right_index) = (left.len(), right.len());
    let mut borrow = 0i32;
    let mut reversed = Vec::with_capacity(left.len());
    while left_index > 0 {
        left_index -= 1;
        let mut digit = i32::from(left[left_index] - b'0') - borrow;
        if right_index > 0 {
            right_index -= 1;
            digit -= i32::from(right[right_index] - b'0');
        }
        if digit < 0 {
            digit += 10;
            borrow = 1;
        } else {
            borrow = 0;
        }
        reversed.push(b'0' + digit as u8);
    }
    debug_assert_eq!(borrow, 0);
    while reversed.last() == Some(&b'0') {
        reversed.pop();
    }
    if reversed.is_empty() {
        return "0".to_string();
    }
    reversed.reverse();
    reversed.into_iter().map(char::from).collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct DecimalSortKey {
    negative: bool,
    /// Significant digits with leading and trailing zeroes removed.
    digits: String,
    /// Base-10 magnitude of the normalized value, without a machine-integer
    /// bound: `digits * 10^(magnitude - digits.len())`.
    magnitude: SignedInteger,
}

impl DecimalSortKey {
    fn zero() -> Self {
        Self {
            negative: false,
            digits: "0".to_string(),
            magnitude: SignedInteger::zero(),
        }
    }

    fn is_zero(&self) -> bool {
        self.digits == "0"
    }
}

/// Parse a finite decimal into a canonical, arbitrary-precision sort key.
/// The represented value is `digits * 10^exponent`; `magnitude` is retained
/// so comparison does not need to allocate or use floating point.
fn parse_decimal_sort_key(raw: &str) -> Option<DecimalSortKey> {
    let cleaned = raw
        .trim()
        .trim_start_matches(['$', '#', '€', '£'])
        .replace(',', "");
    let (negative, unsigned) = match cleaned.as_bytes().first() {
        Some(b'-') => (true, &cleaned[1..]),
        Some(b'+') => (false, &cleaned[1..]),
        _ => (false, cleaned.as_str()),
    };
    let (mantissa, explicit_exponent) = match unsigned.find(['e', 'E']) {
        Some(index) => (&unsigned[..index], Some(&unsigned[index + 1..])),
        None => (unsigned, None),
    };
    // Validate the exponent even for zero, but do not require it to fit in
    // i64. Zero has one canonical key regardless of its exponent.
    let exponent = SignedInteger::parse(explicit_exponent.unwrap_or("0"))?;
    let mut parts = mantissa.split('.');
    let whole = parts.next().unwrap_or_default();
    let fraction = parts.next().unwrap_or_default();
    if parts.next().is_some()
        || (whole.is_empty() && fraction.is_empty())
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }

    let mut digits = String::with_capacity(whole.len() + fraction.len());
    digits.push_str(whole);
    digits.push_str(fraction);
    let Some(first_nonzero) = digits.find(|character| character != '0') else {
        return Some(DecimalSortKey::zero());
    };
    digits.drain(..first_nonzero);
    let significant_len = digits.trim_end_matches('0').len();
    let trailing_zeroes = digits.len() - significant_len;
    digits.truncate(significant_len);

    // value = digits * 10^(explicit_exponent - fraction_len + trailing_zeroes)
    // magnitude = exponent + significant_len. Apply each input-length
    // adjustment with the same arbitrary-precision signed integer type.
    let exponent = exponent
        .sub(SignedInteger::from_usize(fraction.len()))
        .add(SignedInteger::from_usize(trailing_zeroes));
    let magnitude = exponent.add(SignedInteger::from_usize(significant_len));
    Some(DecimalSortKey {
        negative,
        digits,
        magnitude,
    })
}

fn compare_decimal_sort_keys(left: &DecimalSortKey, right: &DecimalSortKey) -> Ordering {
    match (left.is_zero(), right.is_zero()) {
        (true, true) => return Ordering::Equal,
        (true, false) => {
            return if right.negative {
                Ordering::Greater
            } else {
                Ordering::Less
            };
        }
        (false, true) => {
            return if left.negative {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        (false, false) => {}
    }
    if left.negative != right.negative {
        return if left.negative {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }

    let mut ordering = left.magnitude.compare(&right.magnitude);
    if ordering.is_eq() {
        let length = left.digits.len().max(right.digits.len());
        for index in 0..length {
            let left_digit = left.digits.as_bytes().get(index).copied().unwrap_or(b'0');
            let right_digit = right.digits.as_bytes().get(index).copied().unwrap_or(b'0');
            ordering = left_digit.cmp(&right_digit);
            if !ordering.is_eq() {
                break;
            }
        }
    }
    if left.negative {
        ordering.reverse()
    } else {
        ordering
    }
}

enum IdSortKey {
    Number(DecimalSortKey),
    Text(String),
}

fn id_sort_key(id: &RecordId) -> IdSortKey {
    let raw = id.to_string();
    match parse_decimal_sort_key(&raw) {
        Some(number) => IdSortKey::Number(number),
        None => IdSortKey::Text(raw),
    }
}

fn compare_id_sort_keys(left: &IdSortKey, right: &IdSortKey) -> Ordering {
    match (left, right) {
        (IdSortKey::Number(left), IdSortKey::Number(right)) => {
            compare_decimal_sort_keys(left, right)
        }
        (IdSortKey::Text(left), IdSortKey::Text(right)) => left.cmp(right),
        // Numeric keys precede text keys, giving mixed representations one
        // consistent order as well as numeric-aware ordering within numbers.
        (IdSortKey::Number(_), IdSortKey::Text(_)) => Ordering::Less,
        (IdSortKey::Text(_), IdSortKey::Number(_)) => Ordering::Greater,
    }
}

struct RecordIdSortKey {
    id: RecordId,
    key: IdSortKey,
}

impl RecordIdSortKey {
    fn new(id: RecordId) -> Self {
        let key = id_sort_key(&id);
        Self { id, key }
    }

    fn compare(&self, other: &Self) -> Ordering {
        compare_record_id_keys(&self.id, &self.key, &other.id, &other.key)
    }
}

fn compare_record_id_keys(
    left: &RecordId,
    left_key: &IdSortKey,
    right: &RecordId,
    right_key: &IdSortKey,
) -> Ordering {
    let ordering = compare_id_sort_keys(left_key, right_key);
    if ordering.is_eq() {
        left.cmp(right)
    } else {
        ordering
    }
}

/// Compare IDs through one canonical key per representation. Exact decimal
/// comparison avoids `f64` ties; the original identity breaks ties between
/// equivalent representations such as `"1"` and `"1.0"`.
fn compare_record_ids(left: &RecordId, right: &RecordId) -> Ordering {
    let left_key = id_sort_key(left);
    let right_key = id_sort_key(right);
    compare_record_id_keys(left, &left_key, right, &right_key)
}

fn compare_rows<T: AdminResource>(
    left: &T,
    right: &T,
    sort_chain: &[Sort],
    id_field: &str,
    left_id: Option<&RecordIdSortKey>,
    right_id: Option<&RecordIdSortKey>,
) -> Ordering {
    for sort in sort_chain {
        let ordering = if sort.field.as_str() == id_field {
            match (left_id, right_id) {
                (Some(left), Some(right)) => left.compare(right),
                _ => compare_record_ids(&left.record_id(), &right.record_id()),
            }
        } else {
            smart_cmp(
                &left.field_value(&sort.field),
                &right.field_value(&sort.field),
            )
        };
        let ordering = if matches!(sort.order, SortOrder::Desc) {
            ordering.reverse()
        } else {
            ordering
        };
        if !ordering.is_eq() {
            return ordering;
        }
    }
    Ordering::Equal
}

/// Evaluates one structured filter value against a field's string projection.
///
/// String values support a tiny operator prefix so the visual filter builder
/// can express more than equality:
///
/// | value            | meaning                          |
/// | :--------------- | :------------------------------- |
/// | `"Active"`       | equality (numeric-aware)         |
/// | `"~acme"`        | case-insensitive contains        |
/// | `">5000"`        | numeric greater-than             |
/// | `"<5000"`        | numeric less-than                |
/// | `"__empty__"`    | field is empty                   |
/// | `"__not_empty__"`| field is non-empty               |
/// | `"\~acme"`       | literal: compare against `~acme` exactly (escape with a leading `\`; operators, sentinels and case-folding are skipped) |
///
/// The literal escape is what [`crate::DataProvider::get_many_reference_raw`]
/// applies to the parent id, so a parent named `~Acme` or `__empty__` can never
/// be read as an operator and match other parents' children.
pub fn field_matches(actual: &str, expected: &Value) -> bool {
    match expected {
        Value::Null => actual.is_empty(),
        Value::Bool(flag) => actual.eq_ignore_ascii_case(&flag.to_string()),
        Value::Number(number) => match (normalize_number(actual), number.as_f64()) {
            (Some(left), Some(right)) => (left - right).abs() < f64::EPSILON,
            _ => false,
        },
        Value::String(raw) => {
            // `\…` escapes: an exact, case-sensitive comparison with the
            // unescaped text — no operators, no sentinels, no folding.
            if let Some(literal) = raw.strip_prefix('\\') {
                return actual == literal.replace("\\\\", "\\");
            }
            if raw == "__empty__" {
                return actual.trim().is_empty();
            }
            if raw == "__not_empty__" {
                return !actual.trim().is_empty();
            }
            if let Some(needle) = raw.strip_prefix('~') {
                return actual.to_lowercase().contains(&needle.to_lowercase());
            }
            if let Some(bound) = raw.strip_prefix('>') {
                return match (normalize_number(actual), normalize_number(bound)) {
                    (Some(left), Some(right)) => left > right,
                    _ => actual > raw.as_str(),
                };
            }
            if let Some(bound) = raw.strip_prefix('<') {
                return match (normalize_number(actual), normalize_number(bound)) {
                    (Some(left), Some(right)) => left < right,
                    _ => actual < raw.as_str(),
                };
            }
            match (normalize_number(actual), normalize_number(raw)) {
                (Some(left), Some(right)) => (left - right).abs() < f64::EPSILON,
                _ => actual.eq_ignore_ascii_case(raw),
            }
        }
        _ => false,
    }
}

fn trash_matches<T: AdminResource>(record: &T, filter: TrashFilter) -> bool {
    match filter {
        TrashFilter::All => true,
        TrashFilter::ActiveOnly => !is_soft_deleted(record),
        TrashFilter::DeletedOnly => is_soft_deleted(record),
    }
}

/// Applies trash/search/filter/sort/pagination to a resource slice,
/// **borrowing** the page rows.
///
/// This is the hot path: in-memory stores serve requests of up to 100k rows
/// and often only read or serialize the page (see `paginate`), so they use
/// this helper to avoid cloning every selected record. Consumers that need
/// owned records go through [`apply_list_query`].
pub fn apply_list_query_refs<'a, T: AdminResource>(
    rows: &'a [T],
    query: &RestListQuery,
) -> GetListResult<&'a T> {
    let searchable: Vec<&'static str> = T::columns()
        .into_iter()
        .filter(|column| column.searchable)
        .map(|column| column.key)
        .collect();

    let needle = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|term| !term.is_empty())
        .map(str::to_lowercase);

    let mut filtered: Vec<&T> = rows
        .iter()
        .filter(|row| {
            if !trash_matches(*row, query.trash) {
                return false;
            }
            if let Some(term) = &needle {
                let hit = searchable
                    .iter()
                    .any(|key| row.field_value(key).to_lowercase().contains(term));
                if !hit {
                    return false;
                }
            }
            query
                .filters
                .iter()
                .all(|(field, expected)| field_matches(&row.field_value(field), expected))
        })
        .collect();

    // Multi-sort: compare by the first key, break ties with the second, and
    // so on down the chain. An empty chain leaves the provider order alone.
    let sort_chain = query.sort_chain();
    if !sort_chain.is_empty() {
        let id_field = T::id_field();
        if sort_chain
            .iter()
            .any(|sort| sort.field.as_str() == id_field)
        {
            // ID keys are comparatively expensive to parse. Build each row's
            // original identity and canonical key once, then reuse them for
            // every comparison in this query.
            let mut keyed: Vec<(&T, RecordIdSortKey)> = filtered
                .into_iter()
                .map(|row| (row, RecordIdSortKey::new(row.record_id())))
                .collect();
            keyed.sort_by(|(left, left_key), (right, right_key)| {
                compare_rows(
                    *left,
                    *right,
                    &sort_chain,
                    id_field,
                    Some(left_key),
                    Some(right_key),
                )
            });
            filtered = keyed.into_iter().map(|(row, _)| row).collect();
        } else {
            filtered.sort_by(|left, right| {
                compare_rows(*left, *right, &sort_chain, id_field, None, None)
            });
        }
    }

    let total = filtered.len() as u64;
    let per_page = query.per_page.unwrap_or(100_000).clamp(1, 100_000);
    let page = query.page.unwrap_or(1).max(1);
    let start = (page - 1).saturating_mul(per_page) as usize;
    let end = start.saturating_add(per_page as usize).min(filtered.len());
    let data = if start < filtered.len() {
        filtered[start..end].to_vec()
    } else {
        Vec::new()
    };

    GetListResult { data, total }
}

/// Applies trash/search/filter/sort/pagination to a resource slice and
/// clones the selected page out. Use [`apply_list_query_refs`] when the
/// page is only read or serialized.
pub fn apply_list_query<T: AdminResource>(rows: &[T], query: &RestListQuery) -> GetListResult<T> {
    let borrowed = apply_list_query_refs(rows, query);
    GetListResult {
        data: borrowed.data.into_iter().cloned().collect(),
        total: borrowed.total,
    }
}

/// Encodes a [`RestListQuery`] as URL query pairs (shared by `admin-rest` and
/// the Axum server so both sides always agree).
pub fn list_query_to_pairs(query: &RestListQuery) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    pairs.push(("page".to_string(), query.page.unwrap_or(1).to_string()));
    pairs.push((
        "per_page".to_string(),
        query.per_page.unwrap_or(25).to_string(),
    ));
    if let Some(field) = &query.sort_field {
        pairs.push(("sort_field".to_string(), field.clone()));
    }
    if let Some(order) = query.sort_order {
        pairs.push(("sort_order".to_string(), order.as_str().to_string()));
    }
    // Multi-sort rides on repeated `sort=<field>:<asc|desc>` pairs, emitted
    // only when the chain exceeds one key so single-sort URLs stay
    // byte-identical to the legacy contract. The legacy pair above keeps
    // older servers applying at least the primary key.
    let chain = query.sort_chain();
    if chain.len() > 1 {
        for sort in chain {
            let order = match sort.order {
                SortOrder::Asc => "asc",
                SortOrder::Desc => "desc",
            };
            pairs.push(("sort".to_string(), format!("{}:{}", sort.field, order)));
        }
    }
    if let Some(search) = &query.search {
        if !search.trim().is_empty() {
            pairs.push(("search".to_string(), search.clone()));
        }
    }
    if query.trash != TrashFilter::ActiveOnly {
        pairs.push(("trash".to_string(), query.trash.key().to_string()));
    }
    for (field, value) in &query.filters {
        let encoded = match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        pairs.push((format!("f_{field}"), encoded));
    }
    pairs
}

/// Parses the pairs produced by [`list_query_to_pairs`] (also tolerates missing
/// keys, which is what URL forms produce).
/// Maximum number of sort keys a list query may carry. The Axum backend
/// rejects longer chains with HTTP 400, the OpenAPI document publishes the
/// same bound (`maxItems`), and the grid refuses to grow a chain past it,
/// so an interactive user can never commit a request the server refuses.
pub const MAX_SORT_CHAIN: usize = 64;

pub fn list_query_from_pairs<I, K, V>(pairs: I) -> RestListQuery
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    let mut query = RestListQuery::default();
    // Repeated `sort=` pairs carry the multi-sort chain in priority order,
    // so they are collected separately (the input may be an unordered map
    // for single-sort queries, where legacy pairs alone are enough).
    let mut sort_pairs: Vec<Sort> = Vec::new();
    for (key, value) in pairs {
        let key = key.as_ref();
        let value = value.as_ref();
        match key {
            "page" => query.page = value.parse().ok(),
            "per_page" => query.per_page = value.parse().ok(),
            "sort_field" => {
                if !value.is_empty() {
                    query.sort_field = Some(value.to_string());
                }
            }
            "sort_order" => query.sort_order = Some(SortOrder::from_str_loose(value)),
            "sort" => {
                // `<field>`, `<field>:asc` or `<field>:desc`; blank fields
                // are ignored rather than producing a sort on "".
                // Split on the LAST colon: direction is the trailing token,
                // everything before it is the field (fields like `meta:score`
                // keep their own colons intact).
                let (field, order) = match value.rsplit_once(':') {
                    Some((field, order)) => (field, SortOrder::from_str_loose(order)),
                    None => (value, SortOrder::Asc),
                };
                if !field.trim().is_empty() {
                    sort_pairs.push(Sort {
                        field: field.to_string(),
                        order,
                    });
                }
            }
            "search" => {
                if !value.is_empty() {
                    query.search = Some(value.to_string());
                }
            }
            "trash" => {
                if let Some(trash) = TrashFilter::from_key(value) {
                    query.trash = trash;
                }
            }
            other => {
                if let Some(field) = other.strip_prefix("f_") {
                    if !field.is_empty() {
                        query
                            .filters
                            .insert(field.to_string(), Value::String(value.to_string()));
                    }
                }
            }
        }
    }
    // An explicit `sort` chain wins over the legacy pair; `set_sorts` then
    // re-mirrors the primary key into `sort_field`/`sort_order`.
    if !sort_pairs.is_empty() {
        query.set_sorts(sort_pairs);
    }
    query
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::ColumnDef;
    use crate::types::RecordId;

    #[derive(Clone, Debug, PartialEq)]
    struct Item {
        id: u64,
        name: String,
        status: String,
        amount: String,
        company_id: u64,
        deleted_at: String,
    }

    impl AdminResource for Item {
        const RESOURCE_NAME: &'static str = "items";
        const RESOURCE_LABEL: &'static str = "Items";
        const RESOURCE_ICON: &'static str = "▤";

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
                "amount" => self.amount.clone(),
                "company_id" => self.company_id.to_string(),
                "deleted_at" => self.deleted_at.clone(),
                _ => String::new(),
            }
        }

        fn set_field_value(&mut self, key: &str, value: &str) -> bool {
            match key {
                "name" => {
                    self.name = value.to_string();
                    true
                }
                "deleted_at" => {
                    self.deleted_at = value.to_string();
                    true
                }
                _ => false,
            }
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    struct CustomIdItem {
        sku: u64,
        deleted_at: String,
    }

    impl AdminResource for CustomIdItem {
        const RESOURCE_NAME: &'static str = "custom_id_items";
        const RESOURCE_LABEL: &'static str = "Custom ID items";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.sku)
        }

        fn id_field() -> &'static str {
            "sku"
        }

        fn columns() -> Vec<ColumnDef> {
            Vec::new()
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "sku" => self.sku.to_string(),
                "deleted_at" => self.deleted_at.clone(),
                _ => String::new(),
            }
        }
    }

    fn rows() -> Vec<Item> {
        vec![
            Item {
                id: 1,
                name: "Acme Corp".into(),
                status: "Active".into(),
                amount: "$1,200.00".into(),
                company_id: 7,
                deleted_at: String::new(),
            },
            Item {
                id: 2,
                name: "Globex".into(),
                status: "Pending".into(),
                amount: "$900.00".into(),
                company_id: 7,
                deleted_at: String::new(),
            },
            Item {
                id: 3,
                name: "Acme Europe".into(),
                status: "Active".into(),
                amount: "$50,000.00".into(),
                company_id: 8,
                deleted_at: String::new(),
            },
            Item {
                id: 4,
                name: "Deleted Co".into(),
                status: "Active".into(),
                amount: "$10.00".into(),
                company_id: 7,
                deleted_at: "2026-01-01T00:00:00Z".into(),
            },
        ]
    }

    #[test]
    fn active_only_is_the_default_and_hides_soft_deleted_rows() {
        let result = apply_list_query(&rows(), &RestListQuery::default());
        assert_eq!(result.total, 3);
        assert!(result.data.iter().all(|row| row.deleted_at.is_empty()));
    }

    #[test]
    fn deleted_only_and_all_return_the_bin() {
        let deleted = RestListQuery {
            trash: TrashFilter::DeletedOnly,
            ..Default::default()
        };
        assert_eq!(apply_list_query(&rows(), &deleted).total, 1);

        let all = RestListQuery {
            trash: TrashFilter::All,
            ..Default::default()
        };
        assert_eq!(apply_list_query(&rows(), &all).total, 4);
    }

    #[test]
    fn structured_filters_apply_before_pagination() {
        let mut query = RestListQuery {
            page: Some(1),
            per_page: Some(1),
            ..Default::default()
        };
        // get_many_reference: company_id == 7, page size of 1 must still report both matches.
        query
            .filters
            .insert("company_id".into(), Value::String("7".into()));

        let result = apply_list_query(&rows(), &query);
        assert_eq!(result.data.len(), 1);
        assert_eq!(result.total, 2, "filter must run before pagination");
        assert_eq!(result.data[0].id, 1);
    }

    #[test]
    fn backslash_escapes_are_compared_literally() {
        // A parent id that looks like an operator or sentinel must not be
        // parsed as one — this is what `get_many_reference_raw` relies on.
        assert!(field_matches("~Acme", &Value::String("\\~Acme".into())));
        assert!(!field_matches("~ Globex", &Value::String("\\~Acme".into())));
        assert!(field_matches(
            "__empty__",
            &Value::String("\\__empty__".into())
        ));
        assert!(!field_matches("Acme", &Value::String("\\acme".into())));
        assert!(field_matches(">5000", &Value::String("\\>5000".into())));
        assert!(!field_matches(
            "$5,001.00",
            &Value::String("\\>5000".into())
        ));
        // An escaped backslash round-trips.
        assert!(field_matches(r"a\b", &Value::String("\\a\\\\b".into())));
        // Unescaped values keep their operator semantics.
        assert!(field_matches("Acme Europe", &Value::String("~acme".into())));
    }

    #[test]
    fn operator_prefixes_work() {
        let mut query = RestListQuery::default();
        query
            .filters
            .insert("amount".into(), Value::String(">5000".into()));
        let result = apply_list_query(&rows(), &query);
        assert_eq!(result.total, 1);
        assert_eq!(result.data[0].id, 3);

        let mut contains = RestListQuery::default();
        contains
            .filters
            .insert("name".into(), Value::String("~acme".into()));
        assert_eq!(apply_list_query(&rows(), &contains).total, 2);

        let mut not_empty = RestListQuery::default();
        not_empty
            .filters
            .insert("name".into(), Value::String("__not_empty__".into()));
        assert_eq!(apply_list_query(&rows(), &not_empty).total, 3);
    }

    #[test]
    fn numeric_sorting_handles_currency_strings() {
        let query = RestListQuery {
            sort_field: Some("amount".into()),
            sort_order: Some(SortOrder::Asc),
            ..Default::default()
        };
        let ids: Vec<u64> = apply_list_query(&rows(), &query)
            .data
            .iter()
            .map(|row| row.id)
            .collect();
        assert_eq!(ids, vec![2, 1, 3]);
    }

    #[test]
    fn id_sorting_uses_custom_field_and_exact_large_ids() {
        let base = 9_007_199_254_740_992u64;
        let rows = vec![
            CustomIdItem {
                sku: base + 1,
                deleted_at: String::new(),
            },
            CustomIdItem {
                sku: base,
                deleted_at: String::new(),
            },
            CustomIdItem {
                sku: 1_000_000_000_000_000_000,
                deleted_at: String::new(),
            },
            CustomIdItem {
                sku: 999_999_999_999_999_999,
                deleted_at: String::new(),
            },
        ];
        let query = RestListQuery {
            sort_field: Some("sku".into()),
            sort_order: Some(SortOrder::Asc),
            ..Default::default()
        };
        let ids: Vec<u64> = apply_list_query(&rows, &query)
            .data
            .into_iter()
            .map(|row| row.sku)
            .collect();
        assert_eq!(
            ids,
            vec![
                base,
                base + 1,
                999_999_999_999_999_999,
                1_000_000_000_000_000_000,
            ]
        );

        // Keep the existing numeric-aware ordering for string IDs, while
        // resolving large and mixed numeric representations exactly.
        assert!(compare_record_ids(
            &RecordId::String("2".into()),
            &RecordId::String("10".into()),
        )
        .is_lt());
        assert!(compare_record_ids(
            &RecordId::String("1.2".into()),
            &RecordId::String("1.19".into()),
        )
        .is_gt());
        assert!(compare_record_ids(
            &RecordId::String("-10".into()),
            &RecordId::String("-2".into()),
        )
        .is_lt());
        let lower = RecordId::Number(base);
        let higher = RecordId::String((base + 1).to_string());
        assert!(compare_record_ids(&higher, &lower).is_gt());
        assert!(!compare_record_ids(
            &RecordId::String("01".into()),
            &RecordId::String("1".into()),
        )
        .is_eq());

        // These values all collapse to one f64. A canonical key must not
        // choose different fallbacks for different pairs and create a cycle.
        let a = RecordId::String("999999999999999999".into());
        let b = RecordId::String("1000000000000000000".into());
        let c = RecordId::String("1000000000000000000.0".into());
        let mut ids = vec![c.clone(), a.clone(), b.clone()];
        ids.sort_by(compare_record_ids);
        assert_eq!(ids, vec![a, b, c]);
    }

    #[test]
    fn id_ordering_is_transitive_for_mixed_representations() {
        let ids = [
            "2",
            "10",
            "1x",
            "999999999999999999",
            "1000000000000000000",
            "1000000000000000000.0",
            "1.2",
            "1.19",
            "-2",
            "0",
            "0e99999999999999999999",
            "0e-99999999999999999999",
            "1e99999999999999999999",
            "9e99999999999999999998",
            "1e-99999999999999999999",
            "1e-100000000000000000000",
            "1.0e99999999999999999999",
            "abc",
        ]
        .into_iter()
        .map(|raw| RecordId::String(raw.into()))
        .collect::<Vec<_>>();

        for left in &ids {
            for right in &ids {
                assert_eq!(
                    compare_record_ids(left, right),
                    compare_record_ids(right, left).reverse()
                );
                for third in &ids {
                    let left_right = compare_record_ids(left, right);
                    let right_third = compare_record_ids(right, third);
                    let left_third = compare_record_ids(left, third);
                    if left_right != Ordering::Greater && right_third != Ordering::Greater {
                        assert!(
                            left_third != Ordering::Greater,
                            "ordering cycle: {left} <= {right} <= {third}, but {left} > {third}"
                        );
                    }
                    if left_right != Ordering::Less && right_third != Ordering::Less {
                        assert!(
                            left_third != Ordering::Less,
                            "ordering cycle: {left} >= {right} >= {third}, but {left} < {third}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn signed_integer_arithmetic_handles_unbounded_exponents() {
        let huge = SignedInteger::parse("99999999999999999999").unwrap();
        assert_eq!(
            huge.add(SignedInteger::from_usize(1)).digits,
            "100000000000000000000"
        );

        let negative = SignedInteger::parse("-99999999999999999999").unwrap();
        let incremented = negative.add(SignedInteger::from_usize(1));
        assert!(incremented.negative);
        assert_eq!(incremented.digits, "99999999999999999998");

        let crossed_zero = SignedInteger::parse("-5")
            .unwrap()
            .add(SignedInteger::from_usize(10));
        assert!(!crossed_zero.negative);
        assert_eq!(crossed_zero.digits, "5");
        let crossed_zero = SignedInteger::parse("5")
            .unwrap()
            .sub(SignedInteger::from_usize(10));
        assert!(crossed_zero.negative);
        assert_eq!(crossed_zero.digits, "5");
    }

    #[test]
    fn id_ordering_handles_unbounded_decimal_exponents() {
        let id = |raw: &str| RecordId::String(raw.to_string());
        let zero = id("0e99999999999999999999");
        assert!(compare_record_ids(&zero, &id("1")).is_lt());
        assert!(compare_record_ids(&zero, &id("-1")).is_gt());

        assert!(
            compare_record_ids(&id("1e99999999999999999999"), &id("9e99999999999999999998"),)
                .is_gt()
        );
        assert!(compare_record_ids(
            &id("1e-99999999999999999999"),
            &id("1e-99999999999999999998"),
        )
        .is_lt());
        assert!(compare_record_ids(
            &id("1e100000000000000000000"),
            &id("1e99999999999999999999"),
        )
        .is_gt());
        assert!(compare_record_ids(
            &id("1e-99999999999999999999"),
            &id("1e-100000000000000000000"),
        )
        .is_gt());
        assert!(compare_record_ids(
            &id("1.0e99999999999999999999"),
            &id("9e99999999999999999998"),
        )
        .is_gt());

        let mut ids = vec![
            id("1e-100000000000000000000"),
            id("0e99999999999999999999"),
            id("1e99999999999999999999"),
            id("9e99999999999999999998"),
            id("1e-99999999999999999999"),
        ];
        ids.sort_by(compare_record_ids);
        assert_eq!(
            ids,
            vec![
                id("0e99999999999999999999"),
                id("1e-100000000000000000000"),
                id("1e-99999999999999999999"),
                id("9e99999999999999999998"),
                id("1e99999999999999999999"),
            ]
        );
    }

    #[test]
    fn pairs_round_trip_full_query() {
        let mut query = RestListQuery {
            page: Some(3),
            per_page: Some(50),
            sort_field: Some("name".into()),
            sort_order: Some(SortOrder::Desc),
            search: Some("acme".into()),
            trash: TrashFilter::DeletedOnly,
            ..Default::default()
        };
        query
            .filters
            .insert("company_id".into(), Value::String("7".into()));

        let pairs = list_query_to_pairs(&query);
        let decoded = list_query_from_pairs(pairs);

        assert_eq!(decoded.page, Some(3));
        assert_eq!(decoded.per_page, Some(50));
        assert_eq!(decoded.sort_field.as_deref(), Some("name"));
        assert_eq!(decoded.sort_order, Some(SortOrder::Desc));
        assert_eq!(decoded.search.as_deref(), Some("acme"));
        assert_eq!(decoded.trash, TrashFilter::DeletedOnly);
        assert_eq!(
            decoded.filters.get("company_id"),
            Some(&Value::String("7".into()))
        );
    }

    #[test]
    fn multi_sort_applies_keys_in_priority_order() {
        // `status` ties for the two Active rows; the secondary `id:desc`
        // key must break the tie (3 before 1) after the primary orders
        // Active before Pending.
        let mut query = RestListQuery::default();
        query.set_sorts(vec![Sort::asc("status"), Sort::desc("id")]);
        let ids: Vec<u64> = apply_list_query(&rows(), &query)
            .data
            .iter()
            .map(|row| row.id)
            .collect();
        assert_eq!(ids, vec![3, 1, 2]);
    }

    #[test]
    fn sort_pairs_round_trip_multi_sort() {
        let mut query = RestListQuery::default();
        query.set_sorts(vec![
            Sort::asc("status"),
            Sort::desc("name"),
            Sort::asc("id"),
        ]);
        assert_eq!(
            query.sort_field.as_deref(),
            Some("status"),
            "primary mirrored"
        );

        let pairs = list_query_to_pairs(&query);
        assert!(
            !pairs.is_empty(),
            "multi-sort emits pairs; single-sort URLs stay legacy-only"
        );
        let decoded = list_query_from_pairs(pairs);
        assert_eq!(decoded.sort_chain(), query.sort_chain());
        assert_eq!(decoded.sort_field.as_deref(), Some("status"));
        assert_eq!(decoded.sort_order, Some(SortOrder::Asc));
        assert_eq!(decoded.sorts.len(), 3);

        // Single-sort queries keep the legacy contract: no `sort` pairs.
        let single = RestListQuery {
            sort_field: Some("name".into()),
            sort_order: Some(SortOrder::Desc),
            ..Default::default()
        };
        let pairs = list_query_to_pairs(&single);
        assert!(!pairs.iter().any(|(key, _)| key == "sort"));
        let decoded = list_query_from_pairs(pairs);
        assert_eq!(decoded.sort_chain(), single.sort_chain());
        assert!(decoded.sorts.is_empty());
    }

    #[test]
    fn sort_pairs_keep_positional_priority_from_ordered_input() {
        // Priority follows pair position, even interleaved with other keys.
        let decoded = list_query_from_pairs(vec![
            ("page", "1"),
            ("sort", "status:asc"),
            ("per_page", "25"),
            ("sort", "id:desc"),
        ]);
        assert_eq!(
            decoded.sort_chain(),
            vec![Sort::asc("status"), Sort::desc("id")]
        );
        // Explicit `sort` pairs win over a conflicting legacy primary.
        let decoded = list_query_from_pairs(vec![
            ("sort_field", "name"),
            ("sort_order", "Desc"),
            ("sort", "status:asc"),
        ]);
        assert_eq!(decoded.sort_chain(), vec![Sort::asc("status")]);
        assert_eq!(decoded.sort_field.as_deref(), Some("status"));
    }

    #[test]
    fn repeated_sort_field_names_may_contain_colons() {
        let query =
            list_query_from_pairs(vec![("sort".to_string(), "meta:score:desc".to_string())]);
        assert_eq!(
            query.sort_chain(),
            vec![Sort {
                field: "meta:score".into(),
                order: SortOrder::Desc,
            }]
        );
        // Single-key chain lands in the legacy primary fields (canonical
        // single-sort invariant); the colon survives into the field name.
        assert_eq!(query.sort_field.as_deref(), Some("meta:score"));
        assert!(query.sorts.is_empty());
    }
}
