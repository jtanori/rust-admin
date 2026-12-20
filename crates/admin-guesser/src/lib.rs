//! Data-only runtime descriptors. These types do not fetch data, render views,
//! choose write identities, or authorize mutations.
//!
//! ```
//! use admin_guesser::{infer_resource, EditGuesser, FieldOverrides, ListGuesser, WritePolicy};
//! use serde_json::json;
//!
//! let records = [json!({"id": 1, "name": "Ada"}), json!({"id": 2, "name": null})];
//! let resource = infer_resource("customers", &records, &FieldOverrides::new())?;
//! assert_eq!(ListGuesser::new(&resource).build().fields.len(), 2);
//! assert_eq!(EditGuesser::new(&resource).build().write_policy,
//!     WritePolicy::ReadOnlyUntilConfirmed);
//! # Ok::<(), admin_guesser::InferenceError>(())
//! ```

mod formats;
mod inference;
mod openapi;
mod projection;
mod schema;

pub use inference::{infer_resource, FieldOverride, FieldOverrides, InferenceError};
pub use openapi::{import_openapi, import_openapi_resource, OpenApiImportError};
pub use projection::*;
pub use schema::*;
