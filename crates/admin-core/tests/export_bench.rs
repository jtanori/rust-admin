//! Native micro-benchmarks for the streaming exporters.
//!
//! Run with:
//!
//! ```bash
//! cargo test --release -p admin-core --test export_bench -- --nocapture
//! ```

use admin_core::{serialize_to_csv, AdminResource, ColumnDef, RecordId};
use std::time::Instant;

#[derive(Clone, serde::Serialize)]
struct BenchRow {
    id: u64,
    name: String,
    email: String,
    company: String,
    status: String,
}

impl AdminResource for BenchRow {
    const RESOURCE_NAME: &'static str = "bench";
    const RESOURCE_LABEL: &'static str = "Bench";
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
                key: "email",
                label: "Email",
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
            ColumnDef {
                key: "status",
                label: "Status",
                sortable: true,
                searchable: false,
                is_badge: true,
                readonly: false,
            },
        ]
    }

    fn field_value(&self, key: &str) -> String {
        match key {
            "id" => self.id.to_string(),
            "name" => self.name.clone(),
            "email" => self.email.clone(),
            "company" => self.company.clone(),
            "status" => self.status.clone(),
            _ => String::new(),
        }
    }
}

fn dataset(count: usize) -> Vec<BenchRow> {
    (1..=count)
        .map(|index| BenchRow {
            id: index as u64,
            name: format!("Customer {index:06}"),
            email: format!("user{index:06}@enterprise.io"),
            company: "Stark Industries".to_string(),
            status: "Active".to_string(),
        })
        .collect()
}

#[test]
fn csv_serialization_throughput() {
    // Compare per-row cost instead of imposing a machine-dependent wall-clock
    // ceiling. The 20x size increase would make quadratic work grow ~20x per
    // row; an 8x allowance leaves room for CI noise and allocator/cache effects.
    const MAX_PER_ROW_SCALING: f64 = 8.0;
    let mut per_row_times = Vec::new();

    for count in [5_000usize, 100_000] {
        let rows = dataset(count);

        // Warm up allocator + branch predictor.
        let _ = serialize_to_csv(&rows[..10], true);

        let started = Instant::now();
        let csv = serialize_to_csv(&rows, true);
        let elapsed = started.elapsed();

        let per_row = elapsed.as_secs_f64() * 1_000.0 / count as f64;

        println!(
            "csv export: {count:>7} rows -> {:>9.1} KB in {:>8.3} ms ({per_row:.4} ms/row)",
            csv.len() as f64 / 1024.0,
            elapsed.as_secs_f64() * 1_000.0
        );

        assert!(csv.starts_with('\u{FEFF}'));
        assert_eq!(csv.lines().count(), count + 1);
        per_row_times.push((count, per_row));
    }

    let (small_count, small_per_row) = per_row_times[0];
    let (large_count, large_per_row) = per_row_times[1];
    assert!(
        large_per_row <= small_per_row * MAX_PER_ROW_SCALING,
        "CSV serialization scaled unexpectedly: {small_count} rows took {small_per_row:.4} ms/row, while {large_count} rows took {large_per_row:.4} ms/row (limit: {MAX_PER_ROW_SCALING:.1}x)"
    );
}
