//! RFC 4180 CSV import.
//!
//! The exporter in this workspace already emits quoted RFC 4180 CSV with a BOM,
//! so the importer has to parse exactly that: quoted fields, doubled quotes,
//! embedded commas/newlines, CRLF and a UTF-8 BOM. A naive `split(',')` breaks
//! on every one of those, which is why this module exists.

use crate::resource::AdminResource;
use serde_json::{Map, Value};
use std::collections::HashMap;

/// Refuse very large uploads before allocating anything.
pub const MAX_IMPORT_BYTES: usize = 8 * 1024 * 1024;
/// Header rows longer than this are almost certainly a binary file.
pub const MAX_COLUMNS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvRow {
    /// 1-based line the record started on (useful for error messages).
    pub line: usize,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvTable {
    pub headers: Vec<String>,
    pub rows: Vec<CsvRow>,
}

impl CsvTable {
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn column_index(&self, header: &str) -> Option<usize> {
        let wanted = header.trim().to_ascii_lowercase();
        self.headers
            .iter()
            .position(|candidate| candidate.trim().to_ascii_lowercase() == wanted)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CsvError {
    Empty,
    TooLarge {
        bytes: usize,
    },
    TooManyColumns {
        columns: usize,
    },
    UnterminatedQuote {
        line: usize,
    },
    RaggedRow {
        line: usize,
        expected: usize,
        found: usize,
    },
    MissingHeaders,
}

impl std::fmt::Display for CsvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "the file is empty"),
            Self::TooLarge { bytes } => write!(
                f,
                "the file is {bytes} bytes; the import limit is {MAX_IMPORT_BYTES}"
            ),
            Self::TooManyColumns { columns } => {
                write!(
                    f,
                    "the header row has {columns} columns (max {MAX_COLUMNS})"
                )
            }
            Self::UnterminatedQuote { line } => {
                write!(f, "unterminated quoted field starting on line {line}")
            }
            Self::RaggedRow {
                line,
                expected,
                found,
            } => write!(
                f,
                "line {line} has {found} fields but the header has {expected}"
            ),
            Self::MissingHeaders => write!(f, "the first row must contain column names"),
        }
    }
}

impl std::error::Error for CsvError {}

/// Parses RFC 4180 CSV. Accepts `\n` or `\r\n`, tolerates a UTF-8 BOM, and
/// preserves empty trailing fields.
pub fn parse_csv(input: &str) -> Result<CsvTable, CsvError> {
    let bytes = input.len();
    if bytes > MAX_IMPORT_BYTES {
        return Err(CsvError::TooLarge { bytes });
    }
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    if input.trim().is_empty() {
        return Err(CsvError::Empty);
    }

    let mut records: Vec<CsvRow> = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut quote_started_line = 0usize;
    let mut line = 1usize;
    let mut record_line = 1usize;
    let mut chars = input.chars().peekable();

    while let Some(character) = chars.next() {
        if in_quotes {
            match character {
                '"' => {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        field.push('"');
                    } else {
                        in_quotes = false;
                    }
                }
                '\n' => {
                    line += 1;
                    field.push('\n');
                }
                '\r' => {
                    // Preserve CRLF inside quoted fields verbatim.
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                        line += 1;
                        field.push('\r');
                        field.push('\n');
                    } else {
                        field.push('\r');
                    }
                }
                other => field.push(other),
            }
            continue;
        }

        match character {
            '"' => {
                if !field.trim().is_empty() {
                    // A quote in the middle of an unquoted field is literal.
                    field.push('"');
                } else {
                    field.clear();
                    in_quotes = true;
                    quote_started_line = line;
                }
            }
            ',' => {
                fields.push(std::mem::take(&mut field));
            }
            '\r' => {
                // Swallow the LF of a CRLF pair.
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                fields.push(std::mem::take(&mut field));
                records.push(CsvRow {
                    line: record_line,
                    values: std::mem::take(&mut fields),
                });
                line += 1;
                record_line = line;
            }
            '\n' => {
                fields.push(std::mem::take(&mut field));
                records.push(CsvRow {
                    line: record_line,
                    values: std::mem::take(&mut fields),
                });
                line += 1;
                record_line = line;
            }
            other => field.push(other),
        }
    }

    if in_quotes {
        return Err(CsvError::UnterminatedQuote {
            line: quote_started_line,
        });
    }

    // Flush the final record unless the file ended with a newline.
    if !field.is_empty() || !fields.is_empty() {
        fields.push(field);
        records.push(CsvRow {
            line: record_line,
            values: fields,
        });
    }

    let Some(header_row) = records.first().cloned() else {
        return Err(CsvError::Empty);
    };
    if header_row
        .values
        .iter()
        .all(|header| header.trim().is_empty())
    {
        return Err(CsvError::MissingHeaders);
    }
    if header_row.values.len() > MAX_COLUMNS {
        return Err(CsvError::TooManyColumns {
            columns: header_row.values.len(),
        });
    }

    let headers: Vec<String> = header_row
        .values
        .iter()
        .map(|header| header.trim().to_string())
        .collect();

    let mut rows = Vec::with_capacity(records.len().saturating_sub(1));
    for record in records.into_iter().skip(1) {
        if record.values.len() != headers.len() {
            // Allow a completely blank trailing line.
            if record.values.len() == 1 && record.values[0].trim().is_empty() {
                continue;
            }
            return Err(CsvError::RaggedRow {
                line: record.line,
                expected: headers.len(),
                found: record.values.len(),
            });
        }
        rows.push(record);
    }

    Ok(CsvTable { headers, rows })
}

/// A leading-zero string such as a phone number or SKU must stay a string.
fn looks_like_identifier(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.len() > 1 && trimmed.starts_with('0') && trimmed.chars().all(|c| c.is_ascii_digit())
}

/// Coerces a CSV cell into the JSON value it most likely represents.
pub fn coerce_value(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Value::Null;
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "true" | "yes" => return Value::Bool(true),
        "false" | "no" => return Value::Bool(false),
        "null" => return Value::Null,
        _ => {}
    }
    if !looks_like_identifier(trimmed) {
        if let Ok(integer) = trimmed.parse::<i64>() {
            return Value::from(integer);
        }
        // Tolerate the formatting the exporter produces: "$1,200.00", "€ 15",
        // "1_000" and "42%". Anything that still fails stays a string.
        let cleaned: String = trimmed
            .trim_end_matches('%')
            .trim_start_matches(['$', '#', '€', '£'])
            .replace([',', '_'], "")
            .trim()
            .to_string();
        if let Ok(number) = cleaned.parse::<f64>() {
            if number.is_finite() {
                return Value::from(number);
            }
        }
    }
    // Dates are kept as ISO strings: the server owns date semantics, and
    // re-serialising them here would silently change time zones.
    Value::String(trimmed.to_string())
}

/// Header → resource column mapping produced by the import dialog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColumnMapping {
    /// CSV header (exact, as parsed) → column key on the resource.
    pub columns: HashMap<String, String>,
}

impl ColumnMapping {
    /// Identity mapping for headers that match a column key exactly.
    pub fn identity<T: AdminResource>(table: &CsvTable) -> Self {
        let columns = T::columns();
        let mut mapping = HashMap::new();
        for header in &table.headers {
            if let Some(column) = columns
                .iter()
                .find(|column| column.key.eq_ignore_ascii_case(header.trim()))
            {
                mapping.insert(header.clone(), column.key.to_string());
            }
        }
        Self { columns: mapping }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPlan {
    /// Headers with no matching column; their values are skipped, not guessed.
    pub ignored_headers: Vec<String>,
    /// Read-only columns the file tries to write.
    pub readonly_violations: Vec<String>,
    pub mapped_fields: Vec<String>,
}

/// Validates a mapping against the resource before a single row is written.
pub fn plan_import<T: AdminResource>(table: &CsvTable, mapping: &ColumnMapping) -> ImportPlan {
    let columns = T::columns();
    let mut ignored_headers = Vec::new();
    let mut readonly_violations = Vec::new();
    let mut mapped_fields = Vec::new();

    for header in &table.headers {
        match mapping.columns.get(header) {
            None => ignored_headers.push(header.clone()),
            Some(key) => match columns.iter().find(|column| column.key == key) {
                None => ignored_headers.push(header.clone()),
                Some(column) if column.readonly => readonly_violations.push(column.key.to_string()),
                Some(column) => mapped_fields.push(column.key.to_string()),
            },
        }
    }

    ImportPlan {
        ignored_headers,
        readonly_violations,
        mapped_fields,
    }
}

/// Builds the JSON payloads for the mapped rows.
///
/// The first returned error is `(line, reason)` so the UI can point at the
/// offending row instead of failing the whole import silently.
pub fn rows_to_payloads(
    table: &CsvTable,
    mapping: &ColumnMapping,
) -> (Vec<Value>, Vec<(usize, String)>) {
    let mut payloads = Vec::with_capacity(table.rows.len());
    let mut errors = Vec::new();

    for row in &table.rows {
        let mut object = Map::new();
        for (index, header) in table.headers.iter().enumerate() {
            let Some(key) = mapping.columns.get(header) else {
                continue;
            };
            let raw = row.values.get(index).map(String::as_str).unwrap_or("");
            object.insert(key.clone(), coerce_value(raw));
        }
        if object.is_empty() {
            errors.push((row.line, "no mapped columns on this row".to_string()));
            continue;
        }
        payloads.push(Value::Object(object));
    }

    (payloads, errors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::ColumnDef;
    use crate::types::RecordId;

    #[derive(Clone)]
    struct Customer {
        id: u64,
        name: String,
        email: String,
    }

    impl AdminResource for Customer {
        const RESOURCE_NAME: &'static str = "customers";
        const RESOURCE_LABEL: &'static str = "Customers";
        const RESOURCE_ICON: &'static str = "◍";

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
                    key: "email",
                    label: "Email",
                    sortable: false,
                    searchable: true,
                    is_badge: false,
                    readonly: false,
                },
            ]
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "id" => self.id.to_string(),
                "name" => self.name.clone(),
                "email" => self.email.clone(),
                _ => String::new(),
            }
        }
    }

    #[test]
    fn parses_quoted_commas_and_escaped_quotes() {
        let csv = "name,notes\n\"Acme, Inc.\",\"He said \"\"hi\"\"\"\n";
        let table = parse_csv(csv).unwrap();
        assert_eq!(table.headers, vec!["name", "notes"]);
        assert_eq!(table.rows.len(), 1);
        assert_eq!(table.rows[0].values[0], "Acme, Inc.");
        assert_eq!(table.rows[0].values[1], "He said \"hi\"");
    }

    #[test]
    fn handles_crlf_bom_and_embedded_newlines() {
        let csv = "\u{feff}id,name\r\n1,\"Line one\nLine two\"\r\n2,Plain\r\n";
        let table = parse_csv(csv).unwrap();
        assert_eq!(table.headers, vec!["id", "name"]);
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[0].values[1], "Line one\nLine two");
        assert_eq!(table.rows[1].values[1], "Plain");
        // Physical line 4: the header is line 1, the first record spans 2-3
        // because of the embedded newline, and the second record starts on 4.
        assert_eq!(table.rows[1].line, 4);
    }

    #[test]
    fn keeps_empty_trailing_fields() {
        let table = parse_csv("a,b,c\n1,,\n").unwrap();
        assert_eq!(table.rows[0].values, vec!["1", "", ""]);
    }

    #[test]
    fn rejects_ragged_rows_with_the_line_number() {
        let error = parse_csv("a,b\n1,2\n3\n").unwrap_err();
        assert_eq!(
            error,
            CsvError::RaggedRow {
                line: 3,
                expected: 2,
                found: 1
            }
        );
    }

    #[test]
    fn rejects_unterminated_quotes() {
        let error = parse_csv("a,b\n1,\"never closed\n").unwrap_err();
        assert_eq!(error, CsvError::UnterminatedQuote { line: 2 });
    }

    #[test]
    fn rejects_empty_files() {
        assert_eq!(parse_csv(""), Err(CsvError::Empty));
        assert_eq!(parse_csv("   \n"), Err(CsvError::Empty));
    }

    #[test]
    fn coerces_cell_types_conservatively() {
        assert_eq!(coerce_value("42"), Value::from(42));
        assert_eq!(coerce_value("-7.5"), Value::from(-7.5));
        assert_eq!(coerce_value("$1,200"), Value::from(1200.0));
        assert_eq!(coerce_value("€ 15"), Value::from(15.0));
        assert_eq!(coerce_value("42%"), Value::from(42.0));
        assert_eq!(coerce_value("1_000"), Value::from(1000.0));
        assert_eq!(coerce_value("true"), Value::Bool(true));
        assert_eq!(coerce_value("No"), Value::Bool(false));
        assert_eq!(coerce_value(""), Value::Null);
        assert_eq!(coerce_value("007"), Value::String("007".into()));
        assert_eq!(
            coerce_value("2026-01-31"),
            Value::String("2026-01-31".into())
        );
    }

    #[test]
    fn plans_against_resource_columns() {
        let table = parse_csv("ID,Name,Unknown\n1,Ada,x\n").unwrap();
        let mapping = ColumnMapping::identity::<Customer>(&table);
        let plan = plan_import::<Customer>(&table, &mapping);
        assert_eq!(plan.mapped_fields, vec!["name"]);
        assert_eq!(plan.readonly_violations, vec!["id"]);
        assert_eq!(plan.ignored_headers, vec!["Unknown"]);
    }

    #[test]
    fn builds_typed_payloads() {
        let table = parse_csv("name,email\nAda,ada@example.com\n").unwrap();
        let mapping = ColumnMapping::identity::<Customer>(&table);
        let (payloads, errors) = rows_to_payloads(&table, &mapping);
        assert!(errors.is_empty());
        assert_eq!(
            payloads[0],
            serde_json::json!({ "name": "Ada", "email": "ada@example.com" })
        );
    }

    #[test]
    fn header_lookup_is_case_insensitive() {
        let table = parse_csv("Name,EMAIL\nAda,a@b.co\n").unwrap();
        assert_eq!(table.column_index("name"), Some(0));
        assert_eq!(table.column_index("email"), Some(1));
        assert_eq!(table.column_index("missing"), None);
    }
}
