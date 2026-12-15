//! # admin-db
//!
//! The storage abstraction behind `admin-axum`.
//!
//! * [`StorageBackend<T>`] — one trait for every store.
//! * [`InMemoryBackend<T>`] — seeded `Vec<T>` behind a `tokio::sync::RwLock`.
//! * [`SqlBackend<T>`] — persistent SQLite / PostgreSQL JSON-row store.
//! * [`ConnectionRegistry`] — connection profiles with **real** ping tests.
//!
//! List semantics (trash filter, search, structured filters, sorting and
//! pagination) are delegated to `admin_core::querying::apply_list_query`, so
//! every backend answers the same query identically.

pub mod backend;
pub mod registry;
pub mod sql;

pub use backend::*;
pub use registry::*;
pub use sql::*;
