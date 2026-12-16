//! Document-database query translators.
//!
//! These turn the shared [`RestListQuery`] into the query **documents** that
//! MongoDB and Firestore expect.
//!
//! They are translators, not adapters: no MongoDB or Firestore driver is linked
//! into this build, so there is no `StorageBackend` implementation for either
//! driver. The `audit/` report marks both adapters `MISSING`. Shipping the
//! translators is still useful because the query semantics (search → `$regex`,
//! operators → `$gt`/`$lt`, trash → field predicates, sort → `$orderby`) are
//! defined once, here, and covered by tests.
//!
//! Anything Firestore genuinely cannot express (free-text substring search) is
//! reported as an error instead of being silently dropped.

use admin_core::{RestListQuery, SortOrder, TrashFilter};
use serde_json::{json, Map, Value};

/// Escapes the characters that are special inside a regular expression so a
/// search term cannot accidentally become a pattern.
pub fn regex_escape(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for character in raw.chars() {
        if "\\.^$|?*+()[]{}".contains(character) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn contains_regex(term: &str) -> Value {
    json!({ "$regex": regex_escape(term), "$options": "i" })
}

fn numeric_or_text(raw: &str) -> Value {
    let cleaned = raw
        .trim()
        .trim_start_matches(['$', '#', '€', '£'])
        .replace(',', "");
    match cleaned.parse::<f64>() {
        Ok(number) => json!(number),
        Err(_) => json!(raw.trim()),
    }
}

/// Translates one structured filter pair into a Mongo predicate.
///
/// Mirrors `admin_core::querying::field_matches`, including the `~`, `>`, `<`,
/// `__empty__` and `__not_empty__` operator prefixes.
pub fn mongo_field_predicate(field: &str, value: &Value) -> Value {
    match value {
        Value::Null => json!({ field: { "$in": [null, ""] } }),
        Value::Bool(flag) => json!({ field: flag }),
        Value::Number(_) => json!({ field: value }),
        Value::String(raw) => {
            // `\…` literal escape (mirrors `admin_core::querying::field_matches`):
            // exact equality with the decoded text — no operators, sentinels,
            // numeric coercion or trimming.
            if let Some(literal) = raw.strip_prefix('\\') {
                return json!({ field: literal.replace("\\\\", "\\") });
            }
            if raw == "__empty__" {
                json!({ field: { "$in": [null, ""] } })
            } else if raw == "__not_empty__" {
                json!({ field: { "$nin": [null, ""] } })
            } else if let Some(needle) = raw.strip_prefix('~') {
                json!({ field: contains_regex(needle) })
            } else if let Some(bound) = raw.strip_prefix('>') {
                json!({ field: { "$gt": numeric_or_text(bound) } })
            } else if let Some(bound) = raw.strip_prefix('<') {
                json!({ field: { "$lt": numeric_or_text(bound) } })
            } else {
                json!({ field: numeric_or_text(raw) })
            }
        }
        Value::Array(_) | Value::Object(_) => json!({ field: value }),
    }
}

/// MongoDB filter document for a list query.
///
/// `search_fields` are the searchable column keys from `T::columns()`;
/// MongoDB has no schema to introspect, so the caller passes them.
pub fn mongo_filter(query: &RestListQuery, search_fields: &[&str]) -> Value {
    let mut clauses: Vec<Value> = Vec::new();

    if let Some(term) = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|term| !term.is_empty())
    {
        if !search_fields.is_empty() {
            clauses.push(json!({
                "$or": search_fields
                    .iter()
                    .map(|field| json!({ *field: contains_regex(term) }))
                    .collect::<Vec<_>>()
            }));
        }
    }

    for (field, value) in &query.filters {
        clauses.push(mongo_field_predicate(field, value));
    }

    match query.trash {
        TrashFilter::All => {}
        TrashFilter::ActiveOnly => clauses.push(json!({
            "$or": [
                { "deleted_at": { "$exists": false } },
                { "deleted_at": null },
                { "deleted_at": "" }
            ]
        })),
        TrashFilter::DeletedOnly => clauses.push(json!({
            "deleted_at": { "$exists": true, "$nin": [null, ""] }
        })),
    }

    if clauses.is_empty() {
        json!({})
    } else if clauses.len() == 1 {
        clauses.remove(0)
    } else {
        json!({ "$and": clauses })
    }
}

/// Full MongoDB find command (`filter` + `sort` + `skip` + `limit`).
pub fn mongo_find_command(query: &RestListQuery, search_fields: &[&str]) -> Value {
    let mut command = Map::new();
    command.insert("filter".into(), mongo_filter(query, search_fields));

    // Single-key sort by contract: `Value::Object` is a BTreeMap here
    // (serde_json runs without `preserve_order`), so a multi-key document
    // would be alphabetized and silently reorder the requested priority.
    // This translator is a non-linked utility — no driver in this build,
    // `audit/` marks the adapter MISSING — so the integration is explicitly
    // limited to the primary key; SQL and Firestore emit the full chain.
    if let Some(field) = query.sort_field.as_ref() {
        let direction = match query.sort_order.unwrap_or_default() {
            SortOrder::Asc => 1,
            SortOrder::Desc => -1,
        };
        command.insert("sort".into(), json!({ field: direction }));
    }

    let page = query.page.unwrap_or(1).max(1);
    let per_page = query.per_page.unwrap_or(25).clamp(1, 100_000);
    command.insert("skip".into(), json!((page - 1) * per_page));
    command.insert("limit".into(), json!(per_page));

    Value::Object(command)
}

fn firestore_value(raw: &str) -> Value {
    let trimmed = raw.trim();
    match trimmed.parse::<i64>() {
        Ok(number) => json!({ "integerValue": number.to_string() }),
        Err(_) => json!({ "stringValue": trimmed }),
    }
}

fn firestore_literal(value: &Value) -> Value {
    match value {
        Value::Bool(flag) => json!({ "booleanValue": flag }),
        Value::Number(number) if number.is_i64() || number.is_u64() => {
            json!({ "integerValue": number.to_string() })
        }
        Value::Number(number) => json!({ "doubleValue": number }),
        Value::Null => json!({ "nullValue": null }),
        Value::String(text) => json!({ "stringValue": text }),
        other => json!({ "stringValue": other.to_string() }),
    }
}

/// Firestore REST `StructuredQuery` for a list query.
///
/// Returns `Err` for features Firestore cannot express, rather than emitting a
/// query that quietly ignores them:
///
/// * free-text `search` (no substring operator),
/// * `~contains` filters (same reason).
///
/// Range filters (`>5`, `<5`), equality, `__empty__`/`__not_empty__`, trash,
/// sort and pagination are all supported.
pub fn firestore_structured_query(
    query: &RestListQuery,
    collection_id: &str,
) -> Result<Value, String> {
    if let Some(term) = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|term| !term.is_empty())
    {
        return Err(format!(
            "Firestore cannot express free-text search '{term}'; \
             use equality/range filters instead"
        ));
    }

    let mut filters: Vec<Value> = Vec::new();

    for (field, value) in &query.filters {
        let (op, operand) = match value {
            // `\…` literal escape (mirrors `admin_core::querying::field_matches`):
            // exact equality with the decoded text — no operators, sentinels,
            // numeric coercion or trimming.
            Value::String(raw) if raw.starts_with('\\') => {
                let literal = raw[1..].replace("\\\\", "\\");
                ("EQUAL", json!({ "stringValue": literal }))
            }
            Value::String(raw) if raw == "__not_empty__" => {
                ("NOT_EQUAL", json!({ "stringValue": "" }))
            }
            Value::String(raw) if raw == "__empty__" => ("EQUAL", json!({ "stringValue": "" })),
            Value::String(raw) if raw.starts_with('>') => {
                ("GREATER_THAN", firestore_value(&raw[1..]))
            }
            Value::String(raw) if raw.starts_with('<') => ("LESS_THAN", firestore_value(&raw[1..])),
            Value::String(raw) if raw.starts_with('~') => {
                return Err(format!(
                    "Firestore cannot express a substring filter on '{field}'"
                ));
            }
            other => ("EQUAL", firestore_literal(other)),
        };
        filters.push(json!({
            "fieldFilter": {
                "field": { "fieldPath": field },
                "op": op,
                "value": operand
            }
        }));
    }

    match query.trash {
        TrashFilter::All => {}
        TrashFilter::ActiveOnly => filters.push(json!({
            "fieldFilter": {
                "field": { "fieldPath": "deleted_at" },
                "op": "EQUAL",
                "value": { "nullValue": null }
            }
        })),
        TrashFilter::DeletedOnly => filters.push(json!({
            "fieldFilter": {
                "field": { "fieldPath": "deleted_at" },
                "op": "NOT_EQUAL",
                "value": { "nullValue": null }
            }
        })),
    }

    let where_clause = if filters.is_empty() {
        Value::Null
    } else {
        json!({ "compositeFilter": { "op": "AND", "filters": filters } })
    };

    let page = query.page.unwrap_or(1).max(1);
    let per_page = query.per_page.unwrap_or(25).clamp(1, 100_000);

    let chain = query.sort_chain();
    let order_by = if chain.is_empty() {
        Value::Null
    } else {
        json!(chain
            .iter()
            .map(|sort| {
                let direction = match sort.order {
                    SortOrder::Asc => "ASCENDING",
                    SortOrder::Desc => "DESCENDING",
                };
                json!({ "field": { "fieldPath": sort.field }, "direction": direction })
            })
            .collect::<Vec<_>>())
    };

    Ok(json!({
        "structuredQuery": {
            "from": [{ "collectionId": collection_id }],
            "where": where_clause,
            "orderBy": order_by,
            "offset": (page - 1) * per_page,
            "limit": per_page
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_regex_metacharacters() {
        assert_eq!(regex_escape("a.b*c"), r"a\.b\*c");
        assert_eq!(regex_escape("acme"), "acme");
    }

    #[test]
    fn operator_prefixes_become_mongo_operators() {
        assert_eq!(
            mongo_field_predicate("amount", &json!(">5000")),
            json!({ "amount": { "$gt": 5000.0 } })
        );
        assert_eq!(
            mongo_field_predicate("name", &json!("~acme")),
            json!({ "name": { "$regex": "acme", "$options": "i" } })
        );
        assert_eq!(
            mongo_field_predicate("status", &json!("__empty__")),
            json!({ "status": { "$in": [null, ""] } })
        );
    }

    #[test]
    fn literal_escape_bypasses_operators_in_builders() {
        // Mongo: `\~Acme` is exact equality with "~Acme", not a $regex.
        assert_eq!(
            mongo_field_predicate("customer_name", &json!("\\~Acme")),
            json!({ "customer_name": "~Acme" })
        );
        // No numeric coercion or trimming for literals.
        assert_eq!(
            mongo_field_predicate("amount", &json!("\\>5000")),
            json!({ "amount": ">5000" })
        );
        // Escaped sentinels are plain strings.
        assert_eq!(
            mongo_field_predicate("note", &json!("\\__empty__")),
            json!({ "note": "__empty__" })
        );

        // Firestore: an escaped value is an EQUAL string filter even when the
        // unescaped form would be a range op or an unsupported substring.
        let mut query = RestListQuery::default();
        query
            .filters
            .insert("customer_name".into(), json!("\\~Acme"));
        query.filters.insert("amount".into(), json!("\\>5000"));
        let value = firestore_structured_query(&query, "customers")
            .expect("literal filters are expressible");
        let text = value.to_string();
        assert!(text.contains("\"stringValue\":\"~Acme\""), "{text}");
        assert!(text.contains("\":\">5000\""), "{text}");
        assert!(!text.contains("GREATER_THAN"), "{text}");
        assert!(!text.contains("$regex"), "{text}");
    }

    #[test]
    fn default_query_hides_soft_deleted_rows() {
        let filter = mongo_filter(&RestListQuery::default(), &[]);
        assert!(
            filter.to_string().contains("deleted_at"),
            "default must exclude the recycle bin: {filter}"
        );
    }

    #[test]
    fn search_is_translated_over_the_searchable_fields() {
        let query = RestListQuery {
            search: Some("acme".into()),
            ..Default::default()
        };
        let filter = mongo_filter(&query, &["name", "email"]).to_string();
        assert!(filter.contains("\"name\""), "{filter}");
        assert!(filter.contains("\"email\""), "{filter}");
        assert!(filter.contains("$regex"), "{filter}");
    }

    #[test]
    fn firestore_order_by_follows_the_chain() {
        let query = RestListQuery {
            sorts: vec![
                admin_core::Sort {
                    field: "status".into(),
                    order: SortOrder::Asc,
                },
                admin_core::Sort {
                    field: "id".into(),
                    order: SortOrder::Desc,
                },
            ],
            ..Default::default()
        };

        let structured = firestore_structured_query(&query, "customers").unwrap();
        let order_by = structured["structuredQuery"]["orderBy"]
            .as_array()
            .expect("orderBy array");
        assert_eq!(order_by.len(), 2);
        assert_eq!(order_by[0]["field"]["fieldPath"], "status");
        assert_eq!(order_by[0]["direction"], "ASCENDING");
        assert_eq!(order_by[1]["field"]["fieldPath"], "id");
        assert_eq!(order_by[1]["direction"], "DESCENDING");
    }

    #[test]
    fn filters_and_pagination_are_translated() {
        let mut query = RestListQuery {
            page: Some(2),
            per_page: Some(10),
            sort_field: Some("name".into()),
            sort_order: Some(SortOrder::Desc),
            ..Default::default()
        };
        query.filters.insert("status".into(), json!("Active"));

        let command = mongo_find_command(&query, &["name"]);
        assert_eq!(command["skip"], 10);
        assert_eq!(command["limit"], 10);
        assert_eq!(command["sort"]["name"], -1);
        let text = command["filter"].to_string();
        assert!(text.contains("\"status\":\"Active\""), "{text}");
    }

    #[test]
    fn firestore_builds_a_structured_query() {
        let mut query = RestListQuery {
            per_page: Some(5),
            ..Default::default()
        };
        query.filters.insert("status".into(), json!("Active"));

        let structured = firestore_structured_query(&query, "customers").unwrap();
        assert_eq!(
            structured["structuredQuery"]["from"][0]["collectionId"],
            "customers"
        );
        assert_eq!(structured["structuredQuery"]["limit"], 5);
        let text = structured.to_string();
        assert!(text.contains("status"), "{text}");
        assert!(
            text.contains("deleted_at"),
            "must filter the recycle bin: {text}"
        );
    }

    #[test]
    fn firestore_refuses_what_it_cannot_express() {
        let search = RestListQuery {
            search: Some("acme".into()),
            ..Default::default()
        };
        assert!(firestore_structured_query(&search, "customers").is_err());

        let mut contains = RestListQuery::default();
        contains.filters.insert("name".into(), json!("~acme"));
        assert!(firestore_structured_query(&contains, "customers").is_err());
    }

    #[test]
    fn deleted_only_selects_soft_deleted_rows() {
        let query = RestListQuery {
            trash: TrashFilter::DeletedOnly,
            ..Default::default()
        };
        let mongo = mongo_filter(&query, &[]).to_string();
        assert!(mongo.contains("$nin"), "{mongo}");
        let firestore = firestore_structured_query(&query, "customers")
            .unwrap()
            .to_string();
        assert!(firestore.contains("NOT_EQUAL"), "{firestore}");
    }
}
