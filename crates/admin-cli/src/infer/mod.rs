//! `cargo admin infer`: build a standalone `#[derive(AdminResource)]` module from
//! a JSON sample, an OpenAPI document, or a live HTTP endpoint.
//!
//! The command reads data only. It never registers a resource, patches workspace
//! files, mutates a backend, or infers write permission — the generated module is
//! a reviewable starting point.
//!
//! ## Contract
//!
//! * Exactly one input source (`--sample`, `--schema`, `--api`) and exactly one
//!   output mode (`--dry-run`, `--generate`). Invalid combinations are rejected
//!   before any file is read, fetched, or written.
//! * `--generate` requires `--out`; `--force` is valid only in generate mode and
//!   only replaces the file named by `--out`.
//! * Dry-run source goes to stdout; every diagnostic goes to stderr.
//! * Failures never leave a partial destination behind (see [`publish`]).

mod codegen;
mod http;
mod publish;

use codegen::CodegenError;
use http::{build_api_url, HttpLoader, JsonLoader};

use admin_guesser::{import_openapi_resource, infer_resource, FieldOverrides, ResourceDescriptor};
use serde_json::Value;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// Largest JSON source (sample, schema, or API body) the CLI will load.
pub const MAX_SOURCE_BYTES: u64 = 8 * 1024 * 1024;

/// Where descriptors come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceSpec {
    /// Local JSON sample: a record array, a single record, or `{"data": [...]}`.
    Sample(PathBuf),
    /// Local OpenAPI 3.0/3.1 JSON document.
    Schema(PathBuf),
    /// Base URL of a running admin API; the CLI reads `{base}/api/{resource}`.
    Api(String),
}

/// What to do with the generated module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputMode {
    DryRun,
    Generate { out: PathBuf, force: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferRequest {
    pub name: String,
    pub source: SourceSpec,
    pub output: OutputMode,
    pub id_field: Option<String>,
}

impl InferRequest {
    /// Validates the command line before any I/O happens.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        name: &str,
        sample: Option<PathBuf>,
        schema: Option<PathBuf>,
        api: Option<String>,
        dry_run: bool,
        generate: bool,
        out: Option<PathBuf>,
        force: bool,
        id_field: Option<&str>,
    ) -> Result<Self, InferError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(InferError::Usage(
                "resource name must not be blank".to_string(),
            ));
        }

        let provided = [sample.is_some(), schema.is_some(), api.is_some()]
            .into_iter()
            .filter(|present| *present)
            .count();
        let source = match (provided, sample, schema, api) {
            (0, ..) => {
                return Err(InferError::Usage(
                    "one of --sample <file>, --schema <file>, or --api <base-url> is required"
                        .to_string(),
                ))
            }
            (1, Some(sample), _, _) => SourceSpec::Sample(sample),
            (1, _, Some(schema), _) => SourceSpec::Schema(schema),
            (1, _, _, Some(api)) => SourceSpec::Api(api),
            _ => {
                return Err(InferError::Usage(
                    "only one of --sample, --schema, or --api may be given".to_string(),
                ))
            }
        };
        if let SourceSpec::Api(base) = &source {
            if base.trim().is_empty() {
                return Err(InferError::Usage(
                    "--api base URL must not be blank".to_string(),
                ));
            }
        }

        let output = match (dry_run, generate) {
            (true, true) => {
                return Err(InferError::Usage(
                    "give exactly one of --dry-run or --generate".to_string(),
                ))
            }
            (false, false) => {
                return Err(InferError::Usage(
                    "give exactly one of --dry-run or --generate".to_string(),
                ))
            }
            (true, false) => {
                if out.is_some() {
                    return Err(InferError::Usage(
                        "--out is only valid with --generate".to_string(),
                    ));
                }
                OutputMode::DryRun
            }
            (false, true) => {
                let Some(out) = out else {
                    return Err(InferError::Usage(
                        "--generate requires --out <file>".to_string(),
                    ));
                };
                OutputMode::Generate { out, force }
            }
        };
        if force && !generate {
            return Err(InferError::Usage(
                "--force is only valid with --generate".to_string(),
            ));
        }

        let id_field = match id_field.map(str::trim) {
            Some("") => {
                return Err(InferError::Usage(
                    "--id-field must not be blank".to_string(),
                ))
            }
            Some(field) => Some(field.to_string()),
            None => None,
        };

        Ok(Self {
            name: name.to_string(),
            source,
            output,
            id_field,
        })
    }
}

/// Result of a successful run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub source: String,
    pub warnings: Vec<String>,
    /// Set when the module was published.
    pub written: Option<PathBuf>,
}

#[derive(Debug)]
pub enum InferError {
    /// Invalid command line; reported with exit code 2.
    Usage(String),
    /// The input could not be read, fetched, or parsed.
    Source(String),
    /// The descriptors cannot be represented faithfully.
    Codegen(CodegenError),
    /// The module could not be published.
    Write(String),
}

impl InferError {
    pub fn is_usage(&self) -> bool {
        matches!(self, InferError::Usage(_))
    }
}

impl fmt::Display for InferError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InferError::Usage(message)
            | InferError::Source(message)
            | InferError::Write(message) => formatter.write_str(message),
            InferError::Codegen(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for InferError {}

/// Runs a validated request against the real network loader.
pub fn run(request: &InferRequest) -> Result<Outcome, InferError> {
    run_with(request, &HttpLoader)
}

/// Runs a validated request with an injected loader (`--api` only).
pub fn run_with(request: &InferRequest, loader: &dyn JsonLoader) -> Result<Outcome, InferError> {
    let (descriptor, records) = load(request, loader)?;
    let generated = codegen::generate(codegen::CodegenInput {
        name: &request.name,
        descriptor: &descriptor,
        id_field: request.id_field.as_deref(),
        records: records.as_deref(),
    })
    .map_err(InferError::Codegen)?;

    let written = match &request.output {
        OutputMode::DryRun => None,
        OutputMode::Generate { out, force } => {
            Some(publish::publish(out, &generated.source, *force).map_err(InferError::Write)?)
        }
    };

    Ok(Outcome {
        source: generated.source,
        warnings: generated.warnings,
        written,
    })
}

fn load(
    request: &InferRequest,
    loader: &dyn JsonLoader,
) -> Result<(ResourceDescriptor, Option<Vec<Value>>), InferError> {
    match &request.source {
        SourceSpec::Sample(path) => {
            let value = read_json(path)?;
            let records = records_from_value(value)?;
            Ok((infer(&request.name, &records)?, Some(records)))
        }
        SourceSpec::Schema(path) => {
            let document = read_json(path)?;
            let descriptor =
                import_openapi_resource(&document, &request.name).map_err(source_error)?;
            Ok((descriptor, None))
        }
        SourceSpec::Api(base) => {
            let url = build_api_url(base, &request.name).map_err(|error| {
                InferError::Source(format!("--api {}: {error}", redacted(base)))
            })?;
            let value = loader
                .fetch_json(&url)
                .map_err(|error| InferError::Source(format!("GET {url}: {error}")))?;
            let records = records_from_value(value)?;
            Ok((infer(&request.name, &records)?, Some(records)))
        }
    }
}

fn infer(name: &str, records: &[Value]) -> Result<ResourceDescriptor, InferError> {
    infer_resource(name, records, &FieldOverrides::new()).map_err(source_error)
}

fn source_error(error: impl fmt::Display) -> InferError {
    InferError::Source(error.to_string())
}

/// Accepts a record array, a single record, or the `{"data": [...]}` list
/// envelope. Pagination is never followed.
fn records_from_value(value: Value) -> Result<Vec<Value>, InferError> {
    match value {
        Value::Array(records) => Ok(records),
        Value::Object(map) => match map.get("data") {
            Some(Value::Array(records)) => Ok(records.clone()),
            _ => Ok(vec![Value::Object(map)]),
        },
        _ => Err(InferError::Source(
            "expected a JSON array of records, a single record object, or a \
             {\"data\": [...]} envelope"
                .to_string(),
        )),
    }
}

fn read_json(path: &Path) -> Result<Value, InferError> {
    let metadata = fs::metadata(path).map_err(|error| {
        InferError::Source(format!("could not read {}: {error}", path.display()))
    })?;
    if metadata.is_dir() {
        return Err(InferError::Source(format!(
            "{} is a directory; pass a JSON file",
            path.display()
        )));
    }
    if metadata.len() > MAX_SOURCE_BYTES {
        return Err(InferError::Source(format!(
            "{} is {} bytes; the limit is {MAX_SOURCE_BYTES}",
            path.display(),
            metadata.len()
        )));
    }
    let bytes = fs::read(path).map_err(|error| {
        InferError::Source(format!("could not read {}: {error}", path.display()))
    })?;
    if bytes.len() as u64 > MAX_SOURCE_BYTES {
        return Err(InferError::Source(format!(
            "{} grew past the {MAX_SOURCE_BYTES}-byte limit while reading",
            path.display()
        )));
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        InferError::Source(format!("{} is not valid JSON: {error}", path.display()))
    })
}

/// Keeps a user-supplied URL out of error text when it carries credentials.
fn redacted(base: &str) -> String {
    match url::Url::parse(base.trim()) {
        Ok(url) if !url.username().is_empty() || url.password().is_some() => {
            "<credentials removed>".to_string()
        }
        _ => base.trim().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infer::http::LoadError;
    use serde_json::json;

    fn sample_request(path: &Path) -> InferRequest {
        InferRequest::new(
            "customers",
            Some(path.to_path_buf()),
            None,
            None,
            true,
            false,
            None,
            false,
            None,
        )
        .unwrap()
    }

    fn write(directory: &Path, name: &str, body: &str) -> PathBuf {
        let path = directory.join(name);
        fs::write(&path, body).unwrap();
        path
    }

    struct FakeLoader {
        response: Result<Value, LoadError>,
    }

    impl Default for FakeLoader {
        fn default() -> Self {
            Self {
                response: Err(LoadError::Connect("unused".to_string())),
            }
        }
    }

    impl JsonLoader for FakeLoader {
        fn fetch_json(&self, _url: &url::Url) -> Result<Value, LoadError> {
            self.response.clone()
        }
    }

    #[test]
    fn rejects_missing_sources_and_output_modes() {
        let error = InferRequest::new(
            "customers",
            None,
            None,
            None,
            true,
            false,
            None,
            false,
            None,
        )
        .unwrap_err();
        assert!(error.is_usage());
        assert!(error.to_string().contains("--sample"));

        let error = InferRequest::new(
            "customers",
            Some(PathBuf::from("a.json")),
            Some(PathBuf::from("b.json")),
            None,
            true,
            false,
            None,
            false,
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("only one of"));

        let error = InferRequest::new(
            "customers",
            Some(PathBuf::from("a.json")),
            None,
            None,
            false,
            false,
            None,
            false,
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("--dry-run or --generate"));

        let error = InferRequest::new(
            "customers",
            Some(PathBuf::from("a.json")),
            None,
            None,
            true,
            true,
            None,
            false,
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("exactly one"));
    }

    #[test]
    fn generate_requires_out_and_force_requires_generate() {
        let error = InferRequest::new(
            "customers",
            Some(PathBuf::from("a.json")),
            None,
            None,
            false,
            true,
            None,
            false,
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("requires --out"));

        let error = InferRequest::new(
            "customers",
            Some(PathBuf::from("a.json")),
            None,
            None,
            true,
            false,
            None,
            true,
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("--force is only valid"));

        let error = InferRequest::new(
            "customers",
            Some(PathBuf::from("a.json")),
            None,
            None,
            true,
            false,
            Some(PathBuf::from("out.rs")),
            false,
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("--out is only valid"));
    }

    #[test]
    fn rejects_blank_names_urls_and_id_fields() {
        assert!(InferRequest::new(
            "  ",
            Some(PathBuf::from("a.json")),
            None,
            None,
            true,
            false,
            None,
            false,
            None
        )
        .unwrap_err()
        .to_string()
        .contains("blank"));
        assert!(InferRequest::new(
            "customers",
            None,
            None,
            Some("  ".into()),
            true,
            false,
            None,
            false,
            None
        )
        .unwrap_err()
        .to_string()
        .contains("base URL"));
        assert!(InferRequest::new(
            "customers",
            Some(PathBuf::from("a.json")),
            None,
            None,
            true,
            false,
            None,
            false,
            Some("  "),
        )
        .unwrap_err()
        .to_string()
        .contains("--id-field"));
    }

    #[test]
    fn dry_run_prints_nothing_to_disk() {
        let directory = tempfile::tempdir().unwrap();
        let sample = write(
            directory.path(),
            "sample.json",
            r#"[{"id":1,"customerEmail":"ada@example.org","active":true}]"#,
        );
        let outcome = run(&sample_request(&sample)).unwrap();
        assert!(outcome.written.is_none());
        assert!(outcome.source.contains("pub struct Customers {"));
        assert!(outcome
            .source
            .contains("#[serde(rename = \"customerEmail\")]"));
        assert_eq!(
            fs::read_dir(directory.path()).unwrap().count(),
            1,
            "dry run must not create files"
        );
    }

    #[test]
    fn accepts_single_records_and_data_envelopes() {
        let directory = tempfile::tempdir().unwrap();
        for (name, body) in [
            ("single.json", r#"{"id":1,"name":"Ada"}"#),
            ("envelope.json", r#"{"data":[{"id":1,"name":"Ada"}]}"#),
        ] {
            let path = write(directory.path(), name, body);
            let outcome = run(&sample_request(&path)).unwrap();
            assert!(outcome.source.contains("pub name: String,"), "{name}");
        }
    }

    #[test]
    fn rejects_malformed_and_unsupported_samples() {
        let directory = tempfile::tempdir().unwrap();
        let path = write(directory.path(), "broken.json", "{not json");
        let error = run(&sample_request(&path)).unwrap_err();
        assert!(error.to_string().contains("not valid JSON"));

        let path = write(directory.path(), "scalar.json", "42");
        let error = run(&sample_request(&path)).unwrap_err();
        assert!(error.to_string().contains("expected a JSON array"));

        let path = write(directory.path(), "empty.json", "[]");
        let error = run(&sample_request(&path)).unwrap_err();
        assert!(error.to_string().contains("at least one sample record"));

        let path = write(directory.path(), "non-object.json", r#"[{"id":1},2]"#);
        let error = run(&sample_request(&path)).unwrap_err();
        assert!(error.to_string().contains("not a JSON object"));

        let error = run(&sample_request(&directory.path().join("missing.json"))).unwrap_err();
        assert!(error.to_string().contains("could not read"));
    }

    #[test]
    fn generates_into_an_explicit_output_and_respects_force() {
        let directory = tempfile::tempdir().unwrap();
        let sample = write(
            directory.path(),
            "sample.json",
            r#"[{"id":1,"name":"Ada"}]"#,
        );
        let out = directory.path().join("generated.rs");
        let request = InferRequest::new(
            "customers",
            Some(sample.clone()),
            None,
            None,
            false,
            true,
            Some(out.clone()),
            false,
            None,
        )
        .unwrap();
        let outcome = run(&request).unwrap();
        assert_eq!(outcome.written.as_deref(), Some(out.as_path()));
        assert_eq!(fs::read_to_string(&out).unwrap(), outcome.source);
        assert!(outcome.source.ends_with("}\n"));

        let error = run(&request).unwrap_err();
        assert!(error.to_string().contains("already exists"));

        let forced = InferRequest::new(
            "customers",
            Some(sample),
            None,
            None,
            false,
            true,
            Some(out.clone()),
            true,
            None,
        )
        .unwrap();
        run(&forced).unwrap();
        assert_eq!(fs::read_to_string(&out).unwrap(), outcome.source);
        assert_eq!(
            fs::read_dir(directory.path()).unwrap().count(),
            2,
            "only the sample and the module should exist"
        );
    }

    #[test]
    fn imports_openapi_documents() {
        let directory = tempfile::tempdir().unwrap();
        let schema = write(
            directory.path(),
            "openapi.json",
            r##"{
                "openapi": "3.1.0",
                "paths": {"/api/customers": {"get": {"responses": {"200": {
                    "description": "ok",
                    "content": {"application/json": {"schema": {"type": "array", "items": {
                        "$ref": "#/components/schemas/Customer"
                    }}}}
                }}}}},
                "components": {"schemas": {"Customer": {
                    "type": "object",
                    "required": ["id", "email"],
                    "properties": {
                        "id": {"type": "integer"},
                        "email": {"type": "string", "format": "email"},
                        "status": {"type": "string", "enum": ["active", "archived"]},
                        "note": {"type": ["string", "null"]}
                    }
                }}}
            }"##,
        );
        let request = InferRequest::new(
            "customers",
            None,
            Some(schema),
            None,
            true,
            false,
            None,
            false,
            None,
        )
        .unwrap();
        let outcome = run(&request).unwrap();
        assert!(outcome.source.contains("pub id: u64,"));
        assert!(outcome.source.contains("pub email: String,"));
        assert!(outcome
            .source
            .contains("#[admin(required, input = \"email\", label = \"Email\")]"));
        assert!(outcome
            .source
            .contains("#[admin(select = \"active,archived\", label = \"Status\")]"));
        assert!(outcome.source.contains("pub note: Option<String>,"));
        assert!(outcome.written.is_none());
    }

    #[test]
    fn missing_openapi_resources_are_reported() {
        let directory = tempfile::tempdir().unwrap();
        let schema = write(
            directory.path(),
            "openapi.json",
            r#"{"openapi":"3.1.0","paths":{},"components":{"schemas":{}}}"#,
        );
        let request = InferRequest::new(
            "customers",
            None,
            Some(schema),
            None,
            true,
            false,
            None,
            false,
            None,
        )
        .unwrap();
        let error = run(&request).unwrap_err();
        assert!(error.to_string().contains("not found"));
    }

    #[test]
    fn api_mode_builds_the_documented_url_and_unwraps_envelopes() {
        let request = InferRequest::new(
            "customers",
            None,
            None,
            Some("http://localhost:3000/".into()),
            true,
            false,
            None,
            false,
            None,
        )
        .unwrap();
        let loader = FakeLoader {
            response: Ok(json!({"data": [{"id": 1, "name": "Ada"}], "total": 1})),
        };
        let outcome = run_with(&request, &loader).unwrap();
        assert!(outcome.source.contains("pub name: String,"));

        let loader = FakeLoader {
            response: Err(LoadError::Status {
                code: 401,
                reason: "Unauthorized".into(),
            }),
        };
        let error = run_with(&request, &loader).unwrap_err();
        assert!(error
            .to_string()
            .contains("GET http://localhost:3000/api/customers"));
        assert!(error.to_string().contains("HTTP 401"));
    }

    #[test]
    fn api_mode_rejects_https_and_credential_urls() {
        for base in ["https://example.com", "http://user:hunter2@example.com"] {
            let request = InferRequest::new(
                "customers",
                None,
                None,
                Some(base.into()),
                true,
                false,
                None,
                false,
                None,
            )
            .unwrap();
            let error = run_with(&request, &FakeLoader::default()).unwrap_err();
            assert!(!error.to_string().contains("hunter2"), "{error}");
        }
    }

    #[test]
    fn checked_in_fixtures_match_the_generator() {
        let directory = tempfile::tempdir().unwrap();

        let sample = write(
            directory.path(),
            "customers.sample.json",
            include_str!("../../tests/fixtures/customers.sample.json"),
        );
        let outcome = run(&sample_request(&sample)).unwrap();
        assert_eq!(
            outcome.source,
            include_str!("../../tests/fixtures/generated_customers.rs"),
            "regenerate crates/admin-cli/tests/fixtures/generated_customers.rs"
        );

        let schema = write(
            directory.path(),
            "invoices.openapi.json",
            include_str!("../../tests/fixtures/invoices.openapi.json"),
        );
        let request = InferRequest::new(
            "invoices",
            None,
            Some(schema),
            None,
            true,
            false,
            None,
            false,
            None,
        )
        .unwrap();
        let outcome = run(&request).unwrap();
        assert_eq!(
            outcome.source,
            include_str!("../../tests/fixtures/generated_invoices.rs"),
            "regenerate crates/admin-cli/tests/fixtures/generated_invoices.rs"
        );
    }

    #[test]
    fn id_field_overrides_the_identity() {
        let directory = tempfile::tempdir().unwrap();
        let sample = write(
            directory.path(),
            "uuid.json",
            r#"[{"uuid":"a1","name":"Ada"}]"#,
        );
        let error = run(&sample_request(&sample)).unwrap_err();
        assert!(error.to_string().contains("--id-field"));

        let request = InferRequest::new(
            "customers",
            Some(sample),
            None,
            None,
            true,
            false,
            None,
            false,
            Some("uuid"),
        )
        .unwrap();
        let outcome = run(&request).unwrap();
        assert!(outcome.source.contains("pub uuid: String,"));
    }
}
