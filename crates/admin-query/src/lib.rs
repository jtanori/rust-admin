//! # admin-query
//!
//! TanStack-Query-style stale-while-revalidate cache, optimistic mutations
//! with atomic rollback, and an in-WASM foreign-key batching loader.

pub mod cache;
pub mod dataloader;

pub use cache::*;
pub use dataloader::*;
