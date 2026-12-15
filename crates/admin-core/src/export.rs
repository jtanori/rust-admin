//! Zero-dependency RFC 4180 CSV / JSON serializers.
//!
//! Pre-allocates the output buffer so exporting 5,000 rows stays in the low
//! milliseconds inside WebAssembly.

use crate::resource::AdminResource;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// RFC 4180 CSV prefixed with a UTF-8 BOM so Excel decodes accents.
    CsvExcel,
    /// Pretty-printed JSON array.
    Json,
}

impl ExportFormat {
    pub fn mime_type(&self) -> &'static str {
        match self {
            ExportFormat::CsvExcel => "text/csv;charset=utf-8;",
            ExportFormat::Json => "application/json;charset=utf-8;",
        }
    }

    pub fn extension(&self) -> &'static str {
        match self {
            ExportFormat::CsvExcel => "csv",
            ExportFormat::Json => "json",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            ExportFormat::CsvExcel => "CSV / Excel",
            ExportFormat::Json => "JSON",
        }
    }
}

/// Escapes one CSV cell per RFC 4180: quote when the value contains a comma,
/// quote, CR or LF, and double any embedded quotes.
#[inline]
pub fn escape_csv_cell(val: &str, out: &mut String) {
    let needs_quotes = val
        .bytes()
        .any(|b| b == b',' || b == b'"' || b == b'\n' || b == b'\r');

    if !needs_quotes {
        out.push_str(val);
        return;
    }

    out.push('"');
    for ch in val.chars() {
        if ch == '"' {
            out.push_str("\"\"");
        } else {
            out.push(ch);
        }
    }
    out.push('"');
}

/// Serializes any resource slice to CSV (optionally with the Excel BOM).
pub fn serialize_to_csv<T: AdminResource>(records: &[T], include_utf8_bom: bool) -> String {
    let columns = T::columns();
    let estimated = (records.len() + 1) * (columns.len().max(1) * 24) + 3;
    let mut out = String::with_capacity(estimated);

    if include_utf8_bom {
        out.push('\u{FEFF}');
    }

    for (idx, col) in columns.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        escape_csv_cell(col.label, &mut out);
    }
    out.push_str("\r\n");

    for record in records {
        for (idx, col) in columns.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let value = record.field_value(col.key);
            escape_csv_cell(&value, &mut out);
        }
        out.push_str("\r\n");
    }

    out
}

/// Serializes records to pretty-printed JSON.
pub fn serialize_to_json<T: Serialize>(records: &[T]) -> Result<String, String> {
    serde_json::to_string_pretty(records).map_err(|e| e.to_string())
}

/// Builds the download filename, e.g. `customers-export-5000rows.csv`.
pub fn export_filename(resource: &str, rows: usize, format: ExportFormat) -> String {
    format!("{resource}-export-{rows}rows.{}", format.extension())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::ColumnDef;
    use crate::types::RecordId;

    #[derive(Clone, serde::Serialize)]
    struct Row {
        id: u64,
        name: String,
        company: String,
    }

    impl AdminResource for Row {
        const RESOURCE_NAME: &'static str = "rows";
        const RESOURCE_LABEL: &'static str = "Rows";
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
                    key: "company",
                    label: "Company",
                    sortable: true,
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
                "company" => self.company.clone(),
                _ => String::new(),
            }
        }
    }

    #[test]
    fn escapes_rfc4180_cells() {
        let mut buf = String::new();
        escape_csv_cell("Simple", &mut buf);
        assert_eq!(buf, "Simple");

        buf.clear();
        escape_csv_cell("Acme, Inc.", &mut buf);
        assert_eq!(buf, "\"Acme, Inc.\"");

        buf.clear();
        escape_csv_cell("He said \"Hello\"", &mut buf);
        assert_eq!(buf, "\"He said \"\"Hello\"\"\"");

        buf.clear();
        escape_csv_cell("line\nbreak", &mut buf);
        assert_eq!(buf, "\"line\nbreak\"");
    }

    #[test]
    fn csv_includes_bom_and_crlf() {
        let rows = vec![Row {
            id: 1,
            name: "Ada".into(),
            company: "Acme, Inc.".into(),
        }];

        let csv = serialize_to_csv(&rows, true);
        assert!(csv.starts_with('\u{FEFF}'));
        assert!(csv.contains("ID,Name,Company\r\n"));
        assert!(csv.contains("1,Ada,\"Acme, Inc.\"\r\n"));
    }

    #[test]
    fn json_export_is_parseable() {
        let rows = vec![Row {
            id: 2,
            name: "Grace".into(),
            company: "Navy".into(),
        }];
        let json = serialize_to_json(&rows).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed[0]["name"], "Grace");
    }

    #[test]
    fn filename_shape_matches_docs() {
        assert_eq!(
            export_filename("customers", 5000, ExportFormat::CsvExcel),
            "customers-export-5000rows.csv"
        );
    }
}
