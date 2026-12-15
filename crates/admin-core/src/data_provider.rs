//! The `DataProvider` contract.
//!
//! The trait itself is **dyn-compatible**: every method exchanges
//! `serde_json::Value` so it can be stored as `Rc<dyn DataProvider>` in Leptos
//! context. Strongly typed helpers live on the blanket [`DataProviderExt`]
//! extension trait, which keeps call sites ergonomic:
//!
//! ```ignore
//! let provider: Rc<dyn DataProvider> = /* context */;
//! let page = provider.get_list::<Customer>("customers", params).await?;
//! ```

use crate::types::*;
use async_trait::async_trait;
use serde::{de::DeserializeOwned, Serialize};
use std::sync::Arc;
use thiserror::Error;

/// Type-erased, thread-safe provider stored in Leptos context.
///
/// `Send + Sync` is required because callbacks and derived signals in Leptos
/// 0.8 must be `Send + Sync`.
pub type SharedProvider = Arc<dyn DataProvider + Send + Sync>;

#[derive(Error, Debug, Clone, PartialEq, Eq)]
pub enum DataError {
    #[error("Resource not found: {0}")]
    NotFound(String),
    #[error("Unauthorized access to: {0}")]
    Unauthorized(String),
    #[error("Network/Transport error: {0}")]
    Network(String),
    #[error("Serialization error: {0}")]
    Serialization(String),
    #[error("Custom provider error: {0}")]
    Custom(String),
}

impl DataError {
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, DataError::Unauthorized(_))
    }

    pub fn message(&self) -> String {
        self.to_string()
    }
}

/// The universal interface for data access.
///
/// Implement it for REST, GraphQL, gRPC-Web, SQLx or pure in-memory stores.
/// All payloads cross the boundary as JSON, which is what makes the trait
/// object safe while still supporting arbitrary record types.
#[async_trait(?Send)]
pub trait DataProvider: 'static {
    async fn get_list_raw(
        &self,
        resource: &str,
        params: GetListParams,
    ) -> Result<GetListResult<serde_json::Value>, DataError>;

    async fn get_one_raw(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<serde_json::Value, DataError>;

    async fn create_raw(
        &self,
        resource: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError>;

    async fn update_raw(
        &self,
        resource: &str,
        id: &RecordId,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError>;

    async fn delete(&self, resource: &str, id: &RecordId) -> Result<(), DataError>;

    /// Batched fetch used by the in-WASM `DataLoader` to kill N+1 waterfalls.
    /// The default implementation degrades to sequential `get_one_raw` calls.
    async fn get_many_raw(
        &self,
        resource: &str,
        ids: &[RecordId],
    ) -> Result<Vec<serde_json::Value>, DataError> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.push(self.get_one_raw(resource, id).await?);
        }
        Ok(out)
    }

    /// Monotonic identifier of the active backing store or session (for
    /// example, bumped whenever a resilient provider switches between remote
    /// HTTP and an in-memory fallback). Single-store providers return `0`.
    fn source_epoch(&self) -> u64 {
        0
    }

    /// Atomic bulk delete. The default implementation loops `delete`.
    async fn delete_many(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
    ) -> Result<usize, DataError> {
        for id in &req.ids {
            self.delete(resource, id).await?;
        }
        Ok(req.ids.len())
    }

    /// Like [`Self::delete_many`], but rejects the request if the active
    /// backing store no longer matches `expected_epoch`. Multi-store providers
    /// must also refuse to silently fail over to a different store when the
    /// expected store becomes unreachable.
    async fn delete_many_in_epoch(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        if self.source_epoch() != expected_epoch {
            return Err(DataError::Custom(
                "The active data source changed before the bulk delete ran.".to_string(),
            ));
        }
        self.delete_many(resource, req).await
    }

    /// Atomic bulk field update. Overridden by REST/HTTP providers.
    async fn update_many(
        &self,
        _resource: &str,
        req: &BatchUpdateRequest,
    ) -> Result<usize, DataError> {
        Ok(req.ids.len())
    }
}

/// Strongly typed sugar over the erased [`DataProvider`] contract.
#[async_trait(?Send)]
pub trait DataProviderExt: DataProvider {
    async fn get_list<T: DeserializeOwned + 'static>(
        &self,
        resource: &str,
        params: GetListParams,
    ) -> Result<GetListResult<T>, DataError> {
        let raw = self.get_list_raw(resource, params).await?;
        let data = serde_json::from_value::<Vec<T>>(serde_json::Value::Array(raw.data))
            .map_err(|e| DataError::Serialization(e.to_string()))?;
        Ok(GetListResult {
            data,
            total: raw.total,
        })
    }

    async fn get_one<T: DeserializeOwned + 'static>(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<T, DataError> {
        let raw = self.get_one_raw(resource, id).await?;
        serde_json::from_value(raw).map_err(|e| DataError::Serialization(e.to_string()))
    }

    async fn create<T: Serialize + DeserializeOwned + 'static>(
        &self,
        resource: &str,
        data: &T,
    ) -> Result<T, DataError> {
        let payload =
            serde_json::to_value(data).map_err(|e| DataError::Serialization(e.to_string()))?;
        let raw = self.create_raw(resource, payload).await?;
        serde_json::from_value(raw).map_err(|e| DataError::Serialization(e.to_string()))
    }

    async fn update<T: Serialize + DeserializeOwned + 'static>(
        &self,
        resource: &str,
        id: &RecordId,
        data: &T,
    ) -> Result<T, DataError> {
        let payload =
            serde_json::to_value(data).map_err(|e| DataError::Serialization(e.to_string()))?;
        let raw = self.update_raw(resource, id, payload).await?;
        serde_json::from_value(raw).map_err(|e| DataError::Serialization(e.to_string()))
    }

    async fn get_many<T: DeserializeOwned + 'static>(
        &self,
        resource: &str,
        ids: &[RecordId],
    ) -> Result<Vec<T>, DataError> {
        let raw = self.get_many_raw(resource, ids).await?;
        raw.into_iter()
            .map(|value| {
                serde_json::from_value(value).map_err(|e| DataError::Serialization(e.to_string()))
            })
            .collect()
    }
}

impl<P: DataProvider + ?Sized> DataProviderExt for P {}

#[async_trait(?Send)]
impl<P: DataProvider + ?Sized> DataProvider for std::rc::Rc<P> {
    async fn get_list_raw(
        &self,
        resource: &str,
        params: GetListParams,
    ) -> Result<GetListResult<serde_json::Value>, DataError> {
        (**self).get_list_raw(resource, params).await
    }

    async fn get_one_raw(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<serde_json::Value, DataError> {
        (**self).get_one_raw(resource, id).await
    }

    async fn create_raw(
        &self,
        resource: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        (**self).create_raw(resource, payload).await
    }

    async fn update_raw(
        &self,
        resource: &str,
        id: &RecordId,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        (**self).update_raw(resource, id, payload).await
    }

    async fn delete(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        (**self).delete(resource, id).await
    }

    async fn get_many_raw(
        &self,
        resource: &str,
        ids: &[RecordId],
    ) -> Result<Vec<serde_json::Value>, DataError> {
        (**self).get_many_raw(resource, ids).await
    }

    fn source_epoch(&self) -> u64 {
        (**self).source_epoch()
    }

    async fn delete_many(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
    ) -> Result<usize, DataError> {
        (**self).delete_many(resource, req).await
    }

    async fn delete_many_in_epoch(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        (**self)
            .delete_many_in_epoch(resource, req, expected_epoch)
            .await
    }

    async fn update_many(
        &self,
        resource: &str,
        req: &BatchUpdateRequest,
    ) -> Result<usize, DataError> {
        (**self).update_many(resource, req).await
    }
}

#[async_trait(?Send)]
impl<P: DataProvider + ?Sized> DataProvider for std::sync::Arc<P> {
    async fn get_list_raw(
        &self,
        resource: &str,
        params: GetListParams,
    ) -> Result<GetListResult<serde_json::Value>, DataError> {
        (**self).get_list_raw(resource, params).await
    }

    async fn get_one_raw(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<serde_json::Value, DataError> {
        (**self).get_one_raw(resource, id).await
    }

    async fn create_raw(
        &self,
        resource: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        (**self).create_raw(resource, payload).await
    }

    async fn update_raw(
        &self,
        resource: &str,
        id: &RecordId,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        (**self).update_raw(resource, id, payload).await
    }

    async fn delete(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        (**self).delete(resource, id).await
    }

    async fn get_many_raw(
        &self,
        resource: &str,
        ids: &[RecordId],
    ) -> Result<Vec<serde_json::Value>, DataError> {
        (**self).get_many_raw(resource, ids).await
    }

    fn source_epoch(&self) -> u64 {
        (**self).source_epoch()
    }

    async fn delete_many(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
    ) -> Result<usize, DataError> {
        (**self).delete_many(resource, req).await
    }

    async fn delete_many_in_epoch(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        (**self)
            .delete_many_in_epoch(resource, req, expected_epoch)
            .await
    }

    async fn update_many(
        &self,
        resource: &str,
        req: &BatchUpdateRequest,
    ) -> Result<usize, DataError> {
        (**self).update_many(resource, req).await
    }
}
