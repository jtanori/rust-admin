//! WASM-native file downloads for CSV/Excel and JSON exports.

use admin_core::{
    export_filename, serialize_to_csv, serialize_to_json, AdminResource, ExportFormat,
};
use serde::Serialize;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use web_sys::{Blob, BlobPropertyBag, HtmlAnchorElement, Url};

#[derive(Debug, Clone, PartialEq)]
pub struct ExportMetrics {
    pub row_count: usize,
    pub byte_size: usize,
    pub elapsed_ms: f64,
    pub filename: String,
    pub format: ExportFormat,
}

impl ExportMetrics {
    pub fn kilobyte_size(&self) -> f64 {
        self.byte_size as f64 / 1024.0
    }
}

/// Serializes `records` in WASM memory and triggers a browser download.
pub fn trigger_browser_export<T>(
    records: &[T],
    format: ExportFormat,
) -> Result<ExportMetrics, String>
where
    T: AdminResource + Serialize,
{
    let window = web_sys::window().ok_or("No global window found")?;
    let perf = window.performance().ok_or("Performance API unavailable")?;
    let started = perf.now();

    let payload = match format {
        ExportFormat::CsvExcel => serialize_to_csv(records, true),
        ExportFormat::Json => serialize_to_json(records)?,
    };

    let byte_size = payload.len();
    let filename = export_filename(T::RESOURCE_NAME, records.len(), format);

    let parts = js_sys::Array::new();
    parts.push(&JsValue::from_str(&payload));

    let bag = BlobPropertyBag::new();
    bag.set_type(format.mime_type());

    let blob = Blob::new_with_str_sequence_and_options(&parts, &bag)
        .map_err(|_| "Failed to allocate WASM Blob".to_string())?;

    let object_url = Url::create_object_url_with_blob(&blob)
        .map_err(|_| "Failed to create object URL for Blob".to_string())?;

    let document = window.document().ok_or("No document found")?;
    let anchor: HtmlAnchorElement = document
        .create_element("a")
        .map_err(|_| "Failed to create anchor element".to_string())?
        .dyn_into()
        .map_err(|_| "Failed to cast anchor element".to_string())?;

    anchor.set_href(&object_url);
    anchor.set_download(&filename);
    let _ = anchor.set_attribute("style", "display:none");

    if let Some(body) = document.body() {
        let _ = body.append_child(&anchor);
        anchor.click();
        let _ = body.remove_child(&anchor);
    }

    let _ = Url::revoke_object_url(&object_url);
    let elapsed_ms = perf.now() - started;

    Ok(ExportMetrics {
        row_count: records.len(),
        byte_size,
        elapsed_ms,
        filename,
        format,
    })
}
