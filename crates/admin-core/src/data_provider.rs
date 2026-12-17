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

use crate::aggregation::{AggregateQuery, AggregateResult};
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

/// Verified identity the server passes into custom-action dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcCaller {
    /// The role the router authenticated for this request — session mode
    /// reads it from the signed session, never from a client assertion.
    pub role: crate::auth::Role,
    /// Session user id when signed sessions identified the caller;
    /// `None` in development-header mode.
    pub subject: Option<String>,
}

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
    #[error("Conflict: {0}")]
    Conflict(String),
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

    /// Master-detail fetch: rows of `resource` whose `target_field` equals
    /// `target_id` (e.g. all orders with `customer_name = "Customer 000001"`).
    ///
    /// The default implementation folds the predicate into
    /// [`crate::types::QueryFilter::fields`] and delegates to `get_list_raw`,
    /// so **filtering runs before pagination** in every backend: a reference
    /// page reports the true total of matching children, never one page
    /// post-filtered on the client. HTTP transports encode the pair as
    /// `f_<field>=<value>` through `list_query_to_pairs`, which is what
    /// `admin-rest` sends and `admin-axum` decodes.
    ///
    /// The id is inserted with the `\` literal escape understood by
    /// [`crate::querying::field_matches`], so parent ids that look like filter
    /// operators (`~text`, `>5000`, `__empty__`, differing only in case) are
    /// compared exactly instead of over-matching other parents' children.
    async fn get_many_reference_raw(
        &self,
        resource: &str,
        target_field: &str,
        target_id: &RecordId,
        params: GetListParams,
    ) -> Result<GetListResult<serde_json::Value>, DataError> {
        // An empty reference id must match nothing: field projections fold
        // null foreign keys to "", so filtering on "" would return rows
        // whose FK is null (e.g. root categories) as if they were children.
        if matches!(target_id, RecordId::String(id) if id.is_empty()) {
            return Ok(GetListResult::new(Vec::new(), 0));
        }
        let mut params = params;
        let literal = target_id.to_string().replace('\\', "\\\\");
        params.filter.fields.insert(
            target_field.to_string(),
            serde_json::Value::String(format!("\\{literal}")),
        );
        self.get_list_raw(resource, params).await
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
            return Err(source_epoch_mismatch_error());
        }
        self.delete_many(resource, req).await
    }

    /// Like [`Self::delete`], but rejects the request if the active backing
    /// store no longer matches `expected_epoch`. Multi-store providers must
    /// not silently fail over to a different store on transport failure.
    async fn delete_in_epoch(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<(), DataError> {
        if self.source_epoch() != expected_epoch {
            return Err(source_epoch_mismatch_for("delete"));
        }
        self.delete(resource, id).await
    }

    /// Restores a soft-deleted record from the recycle bin, returning the
    /// restored record payload.
    ///
    /// Providers that do not support soft delete return [`DataError::Custom`].
    async fn restore_raw(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<serde_json::Value, DataError> {
        let _ = (resource, id);
        Err(DataError::Custom(
            "restore is not supported by this provider".to_string(),
        ))
    }

    /// Like [`Self::restore_raw`], but rejects the request if the active
    /// backing store no longer matches `expected_epoch`. Multi-store providers
    /// must not silently fail over to a different store on transport failure.
    async fn restore_in_epoch_raw(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<serde_json::Value, DataError> {
        if self.source_epoch() != expected_epoch {
            return Err(source_epoch_mismatch_for("restore"));
        }
        self.restore_raw(resource, id).await
    }

    /// Restores multiple soft-deleted records, returning the count restored.
    /// The default implementation deduplicates `ids` and calls
    /// [`Self::restore_raw`] sequentially.
    async fn restore_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        let mut seen = std::collections::HashSet::with_capacity(ids.len());
        let mut restored = 0usize;
        for id in ids {
            if seen.insert(id.clone()) {
                self.restore_raw(resource, id).await?;
                restored += 1;
            }
        }
        Ok(restored)
    }

    /// Like [`Self::restore_many`], guarded by `expected_epoch` without silent
    /// failover across stores.
    async fn restore_many_in_epoch(
        &self,
        resource: &str,
        ids: &[RecordId],
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        if self.source_epoch() != expected_epoch {
            return Err(source_epoch_mismatch_for("restore"));
        }
        if ids.is_empty() {
            return Ok(0);
        }
        self.restore_many(resource, ids).await
    }

    /// Permanently removes a soft-deleted record from the recycle bin.
    ///
    /// Providers that support soft delete should refuse to purge an active
    /// record (returning [`DataError::Conflict`]).
    async fn purge(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        let _ = (resource, id);
        Err(DataError::Custom(
            "purge is not supported by this provider".to_string(),
        ))
    }

    /// Like [`Self::purge`], guarded by `expected_epoch` without silent
    /// failover across stores.
    async fn purge_in_epoch(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<(), DataError> {
        if self.source_epoch() != expected_epoch {
            return Err(source_epoch_mismatch_for("purge"));
        }
        self.purge(resource, id).await
    }

    /// Permanently removes multiple soft-deleted records, returning the count
    /// purged. The default implementation deduplicates `ids` and calls
    /// [`Self::purge`] sequentially.
    async fn purge_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        let mut seen = std::collections::HashSet::with_capacity(ids.len());
        let mut purged = 0usize;
        for id in ids {
            if seen.insert(id.clone()) {
                self.purge(resource, id).await?;
                purged += 1;
            }
        }
        Ok(purged)
    }

    /// Like [`Self::purge_many`], guarded by `expected_epoch` without silent
    /// failover across stores.
    async fn purge_many_in_epoch(
        &self,
        resource: &str,
        ids: &[RecordId],
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        if self.source_epoch() != expected_epoch {
            return Err(source_epoch_mismatch_for("purge"));
        }
        if ids.is_empty() {
            return Ok(0);
        }
        self.purge_many(resource, ids).await
    }

    /// Atomic bulk field update. Overridden by REST/HTTP providers.
    async fn update_many(
        &self,
        _resource: &str,
        req: &BatchUpdateRequest,
    ) -> Result<usize, DataError> {
        Ok(req.ids.len())
    }

    /// Dispatches a custom, provider-defined RPC action (for example
    /// `"orders.refund"` or `"search.reindex"`).
    ///
    /// The default implementation rejects every action with
    /// [`DataError::Custom`]. Because RPC actions may trigger non-idempotent
    /// side effects, multi-store wrappers should not silently fail over to a
    /// fallback store after a transport failure.
    async fn invoke_rpc_raw(
        &self,
        action: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        let _ = payload;
        Err(DataError::Custom(format!(
            "RPC action '{action}' is not supported by this provider"
        )))
    }

    /// Like [`DataProvider::invoke_rpc_raw`], but receives the verified
    /// caller identity the router authenticated for the request.
    ///
    /// Providers that expose role- or user-scoped actions should override
    /// this and enforce `caller` themselves; the default forwards to
    /// [`DataProvider::invoke_rpc_raw`] without identity so existing
    /// implementations keep working unchanged.
    async fn invoke_rpc_as(
        &self,
        action: &str,
        payload: serde_json::Value,
        caller: RpcCaller,
    ) -> Result<serde_json::Value, DataError> {
        let _ = caller;
        self.invoke_rpc_raw(action, payload).await
    }

    /// Computes totals, grouped counts/sums, and an optional chronological
    /// time-series over the active (non-soft-deleted) rows of `resource`.
    async fn aggregate(
        &self,
        resource: &str,
        query: AggregateQuery,
    ) -> Result<AggregateResult, DataError> {
        let _ = query;
        Err(DataError::Custom(format!(
            "aggregate is not supported by this provider for '{resource}'"
        )))
    }
}

pub(crate) fn source_epoch_mismatch_error() -> DataError {
    source_epoch_mismatch_for("bulk delete")
}

/// Canonical error returned when an epoch-guarded mutation observes a different
/// [`DataProvider::source_epoch`] than expected.
pub fn source_epoch_mismatch_for(operation: &str) -> DataError {
    DataError::Custom(format!(
        "The active data source changed before the {operation} ran."
    ))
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

    /// Typed sugar for [`DataProvider::get_many_reference_raw`]: same
    /// before-pagination guarantee, deserialized into `T`.
    async fn get_many_reference<T: DeserializeOwned + 'static>(
        &self,
        resource: &str,
        target_field: &str,
        target_id: &RecordId,
        params: GetListParams,
    ) -> Result<GetListResult<T>, DataError> {
        let raw = self
            .get_many_reference_raw(resource, target_field, target_id, params)
            .await?;
        let data = serde_json::from_value::<Vec<T>>(serde_json::Value::Array(raw.data))
            .map_err(|error| DataError::Serialization(error.to_string()))?;
        Ok(GetListResult {
            data,
            total: raw.total,
        })
    }

    /// Typed sugar for [`DataProvider::restore_raw`].
    async fn restore<T: DeserializeOwned + 'static>(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<T, DataError> {
        let raw = self.restore_raw(resource, id).await?;
        serde_json::from_value(raw).map_err(|e| DataError::Serialization(e.to_string()))
    }

    /// Typed sugar for [`DataProvider::restore_in_epoch_raw`].
    async fn restore_in_epoch<T: DeserializeOwned + 'static>(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<T, DataError> {
        let raw = self
            .restore_in_epoch_raw(resource, id, expected_epoch)
            .await?;
        serde_json::from_value(raw).map_err(|e| DataError::Serialization(e.to_string()))
    }

    /// Strongly typed sugar over [`DataProvider::invoke_rpc_raw`].
    async fn invoke_rpc<Req, Res>(&self, action: &str, payload: &Req) -> Result<Res, DataError>
    where
        Req: Serialize + ?Sized,
        Res: DeserializeOwned + 'static,
    {
        let raw_payload =
            serde_json::to_value(payload).map_err(|e| DataError::Serialization(e.to_string()))?;
        let raw_response = self.invoke_rpc_raw(action, raw_payload).await?;
        serde_json::from_value(raw_response).map_err(|e| DataError::Serialization(e.to_string()))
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

    async fn get_many_reference_raw(
        &self,
        resource: &str,
        target_field: &str,
        target_id: &RecordId,
        params: GetListParams,
    ) -> Result<GetListResult<serde_json::Value>, DataError> {
        (**self)
            .get_many_reference_raw(resource, target_field, target_id, params)
            .await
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

    async fn delete_in_epoch(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<(), DataError> {
        (**self).delete_in_epoch(resource, id, expected_epoch).await
    }

    async fn restore_raw(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<serde_json::Value, DataError> {
        (**self).restore_raw(resource, id).await
    }

    async fn restore_in_epoch_raw(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<serde_json::Value, DataError> {
        (**self)
            .restore_in_epoch_raw(resource, id, expected_epoch)
            .await
    }

    async fn restore_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        (**self).restore_many(resource, ids).await
    }

    async fn restore_many_in_epoch(
        &self,
        resource: &str,
        ids: &[RecordId],
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        (**self)
            .restore_many_in_epoch(resource, ids, expected_epoch)
            .await
    }

    async fn purge(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        (**self).purge(resource, id).await
    }

    async fn purge_in_epoch(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<(), DataError> {
        (**self).purge_in_epoch(resource, id, expected_epoch).await
    }

    async fn purge_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        (**self).purge_many(resource, ids).await
    }

    async fn purge_many_in_epoch(
        &self,
        resource: &str,
        ids: &[RecordId],
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        (**self)
            .purge_many_in_epoch(resource, ids, expected_epoch)
            .await
    }

    async fn update_many(
        &self,
        resource: &str,
        req: &BatchUpdateRequest,
    ) -> Result<usize, DataError> {
        (**self).update_many(resource, req).await
    }

    async fn invoke_rpc_raw(
        &self,
        action: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        (**self).invoke_rpc_raw(action, payload).await
    }

    async fn invoke_rpc_as(
        &self,
        action: &str,
        payload: serde_json::Value,
        caller: RpcCaller,
    ) -> Result<serde_json::Value, DataError> {
        (**self).invoke_rpc_as(action, payload, caller).await
    }

    async fn aggregate(
        &self,
        resource: &str,
        query: AggregateQuery,
    ) -> Result<AggregateResult, DataError> {
        (**self).aggregate(resource, query).await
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

    async fn get_many_reference_raw(
        &self,
        resource: &str,
        target_field: &str,
        target_id: &RecordId,
        params: GetListParams,
    ) -> Result<GetListResult<serde_json::Value>, DataError> {
        (**self)
            .get_many_reference_raw(resource, target_field, target_id, params)
            .await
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

    async fn delete_in_epoch(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<(), DataError> {
        (**self).delete_in_epoch(resource, id, expected_epoch).await
    }

    async fn restore_raw(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<serde_json::Value, DataError> {
        (**self).restore_raw(resource, id).await
    }

    async fn restore_in_epoch_raw(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<serde_json::Value, DataError> {
        (**self)
            .restore_in_epoch_raw(resource, id, expected_epoch)
            .await
    }

    async fn restore_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        (**self).restore_many(resource, ids).await
    }

    async fn restore_many_in_epoch(
        &self,
        resource: &str,
        ids: &[RecordId],
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        (**self)
            .restore_many_in_epoch(resource, ids, expected_epoch)
            .await
    }

    async fn purge(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        (**self).purge(resource, id).await
    }

    async fn purge_in_epoch(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<(), DataError> {
        (**self).purge_in_epoch(resource, id, expected_epoch).await
    }

    async fn purge_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        (**self).purge_many(resource, ids).await
    }

    async fn purge_many_in_epoch(
        &self,
        resource: &str,
        ids: &[RecordId],
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        (**self)
            .purge_many_in_epoch(resource, ids, expected_epoch)
            .await
    }

    async fn update_many(
        &self,
        resource: &str,
        req: &BatchUpdateRequest,
    ) -> Result<usize, DataError> {
        (**self).update_many(resource, req).await
    }

    async fn invoke_rpc_raw(
        &self,
        action: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        (**self).invoke_rpc_raw(action, payload).await
    }

    async fn invoke_rpc_as(
        &self,
        action: &str,
        payload: serde_json::Value,
        caller: RpcCaller,
    ) -> Result<serde_json::Value, DataError> {
        (**self).invoke_rpc_as(action, payload, caller).await
    }

    async fn aggregate(
        &self,
        resource: &str,
        query: AggregateQuery,
    ) -> Result<AggregateResult, DataError> {
        (**self).aggregate(resource, query).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    /// The test provider never does real I/O, so one poll with a noop waker is
    /// enough — no runtime needed.
    fn block_on_ready<F: Future>(future: F) -> F::Output {
        let mut future = Box::pin(future);
        match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("test provider futures must be immediately ready"),
        }
    }

    #[derive(Debug, serde::Deserialize)]
    struct Child {
        id: u64,
        customer_name: String,
    }

    /// Records every `get_list_raw` call so tests can inspect the params the
    /// reference default produced.
    struct RecordingProvider {
        seen: std::sync::Mutex<Vec<GetListParams>>,
        rows: Vec<serde_json::Value>,
    }

    #[async_trait(?Send)]
    impl DataProvider for RecordingProvider {
        async fn get_list_raw(
            &self,
            _resource: &str,
            params: GetListParams,
        ) -> Result<GetListResult<serde_json::Value>, DataError> {
            let total = params.filter.fields.len() as u64;
            self.seen.lock().unwrap().push(params);
            Ok(GetListResult {
                data: self.rows.clone(),
                total,
            })
        }

        async fn get_one_raw(
            &self,
            _resource: &str,
            id: &RecordId,
        ) -> Result<serde_json::Value, DataError> {
            Err(DataError::NotFound(id.to_string()))
        }

        async fn create_raw(
            &self,
            _resource: &str,
            _payload: serde_json::Value,
        ) -> Result<serde_json::Value, DataError> {
            Err(DataError::Custom("not used in tests".into()))
        }

        async fn update_raw(
            &self,
            _resource: &str,
            _id: &RecordId,
            _payload: serde_json::Value,
        ) -> Result<serde_json::Value, DataError> {
            Err(DataError::Custom("not used in tests".into()))
        }

        async fn delete(&self, _resource: &str, _id: &RecordId) -> Result<(), DataError> {
            Ok(())
        }
    }

    fn provider(rows: Vec<serde_json::Value>) -> RecordingProvider {
        RecordingProvider {
            seen: std::sync::Mutex::new(Vec::new()),
            rows,
        }
    }

    #[test]
    fn get_many_reference_raw_injects_the_target_filter_before_delegating() {
        let provider = provider(Vec::new());
        let mut params = GetListParams::new(3, 25).with_search("acme");

        // Simulate a partially built query; the reference predicate must be
        // merged in, not replace what the caller already set.
        params.filter.fields.insert(
            "stage".to_string(),
            serde_json::Value::String("Open".into()),
        );

        let result = block_on_ready(provider.get_many_reference_raw(
            "orders",
            "customer_name",
            &RecordId::Number(7),
            params,
        ));
        assert!(result.is_ok());

        let seen = provider.seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "must delegate to exactly one get_list_raw");
        let forwarded = &seen[0];
        // The reference predicate rides in QueryFilter.fields, literal-escaped
        // so a parent id like "~7" or "__empty__" can never be parsed as an
        // operator by `field_matches`.
        assert_eq!(
            forwarded.filter.fields.get("customer_name"),
            Some(&serde_json::Value::String("\\7".into()))
        );
        // …without dropping the caller's own filters, search or pagination.
        assert_eq!(
            forwarded.filter.fields.get("stage"),
            Some(&serde_json::Value::String("Open".into()))
        );
        assert_eq!(forwarded.filter.search.as_deref(), Some("acme"));
        assert_eq!(forwarded.pagination.page, 3);
        assert_eq!(forwarded.pagination.per_page, 25);

        // On the wire the same pair is what `f_<field>=<value>` encodes.
        let wire = crate::types::RestListQuery::from(forwarded);
        let pairs = crate::querying::list_query_to_pairs(&wire);
        assert!(pairs
            .iter()
            .any(|(key, value)| key == "f_customer_name" && value == "\\7"));
    }

    #[test]
    fn get_many_reference_raw_accepts_string_targets() {
        let provider = provider(Vec::new());
        let result = block_on_ready(provider.get_many_reference_raw(
            "orders",
            "customer_name",
            &RecordId::String("Customer 000001".into()),
            GetListParams::new(1, 10),
        ));
        assert!(result.is_ok());
        let seen = provider.seen.lock().unwrap();
        assert_eq!(
            seen[0].filter.fields.get("customer_name"),
            Some(&serde_json::Value::String("\\Customer 000001".into()))
        );
    }

    #[test]
    fn typed_get_many_reference_deserializes_the_page() {
        let provider = provider(vec![
            serde_json::json!({ "id": 1, "customer_name": "Acme" }),
            serde_json::json!({ "id": 2, "customer_name": "Acme" }),
        ]);
        let page = block_on_ready(provider.get_many_reference::<Child>(
            "orders",
            "customer_name",
            &RecordId::String("Acme".into()),
            GetListParams::new(1, 10),
        ))
        .expect("typed reference fetch");

        assert_eq!(page.data.len(), 2);
        assert_eq!(page.data[0].id, 1);
        assert_eq!(page.data[0].customer_name, "Acme");
        // The mock reports the number of injected filters as its "total".
        assert_eq!(page.total, 1);
    }

    #[test]
    fn get_many_reference_raw_with_empty_id_matches_nothing() {
        let provider = provider(Vec::new());
        let result = block_on_ready(provider.get_many_reference_raw(
            "categories",
            "parent_id",
            &RecordId::String(String::new()),
            GetListParams::new(1, 10),
        ));
        let page = result.expect("empty reference is a valid empty page");
        assert_eq!(page.total, 0);
        assert!(page.data.is_empty());
        // No query is issued at all: a null foreign key projects to "" and
        // would otherwise be returned as a "child".
        assert!(provider.seen.lock().unwrap().is_empty());
    }

    struct RpcProvider;

    #[async_trait(?Send)]
    impl DataProvider for RpcProvider {
        async fn get_list_raw(
            &self,
            _resource: &str,
            _params: GetListParams,
        ) -> Result<GetListResult<serde_json::Value>, DataError> {
            Ok(GetListResult::new(Vec::new(), 0))
        }

        async fn get_one_raw(
            &self,
            _resource: &str,
            id: &RecordId,
        ) -> Result<serde_json::Value, DataError> {
            Err(DataError::NotFound(id.to_string()))
        }

        async fn create_raw(
            &self,
            _resource: &str,
            payload: serde_json::Value,
        ) -> Result<serde_json::Value, DataError> {
            Ok(payload)
        }

        async fn update_raw(
            &self,
            _resource: &str,
            _id: &RecordId,
            payload: serde_json::Value,
        ) -> Result<serde_json::Value, DataError> {
            Ok(payload)
        }

        async fn delete(&self, _resource: &str, _id: &RecordId) -> Result<(), DataError> {
            Ok(())
        }

        async fn invoke_rpc_raw(
            &self,
            action: &str,
            payload: serde_json::Value,
        ) -> Result<serde_json::Value, DataError> {
            match action {
                "orders.refund" => Ok(serde_json::json!({ "refunded": payload["id"] })),
                "search.reindex" => Ok(serde_json::Value::Null),
                "admin.secret" => Err(DataError::Unauthorized(action.to_string())),
                other => Err(DataError::Custom(format!("unknown action: {other}"))),
            }
        }

        async fn aggregate(
            &self,
            resource: &str,
            query: AggregateQuery,
        ) -> Result<AggregateResult, DataError> {
            Ok(AggregateResult {
                total: (resource.len() + query.limit.unwrap_or(0)) as u64,
                ..Default::default()
            })
        }
    }

    #[derive(Serialize)]
    struct RefundReq {
        id: u64,
    }

    #[derive(Debug, PartialEq, Eq, serde::Deserialize)]
    struct RefundRes {
        refunded: u64,
    }

    #[test]
    fn default_invoke_rpc_raw_returns_unsupported_custom_error() {
        let provider = provider(Vec::new());
        let err = block_on_ready(provider.invoke_rpc_raw("orders.refund", serde_json::json!({})))
            .expect_err("default implementation must reject RPC");
        assert!(
            matches!(&err, DataError::Custom(msg) if msg.contains("orders.refund")),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn invoke_rpc_typed_helper_and_pointer_forwarding() {
        let rc: std::rc::Rc<dyn DataProvider> = std::rc::Rc::new(RpcProvider);
        let shared: SharedProvider = Arc::new(RpcProvider);

        let from_rc: RefundRes =
            block_on_ready(rc.invoke_rpc("orders.refund", &RefundReq { id: 42 }))
                .expect("Rc forwards invoke_rpc_raw");
        assert_eq!(from_rc, RefundRes { refunded: 42 });

        let from_arc: RefundRes =
            block_on_ready(shared.invoke_rpc("orders.refund", &RefundReq { id: 7 }))
                .expect("Arc forwards invoke_rpc_raw");
        assert_eq!(from_arc, RefundRes { refunded: 7 });

        let (): () = block_on_ready(shared.invoke_rpc("search.reindex", &serde_json::json!({})))
            .expect("unit response deserializes from null");

        let unauth =
            block_on_ready(shared.invoke_rpc::<_, RefundRes>("admin.secret", &RefundReq { id: 1 }))
                .expect_err("provider error propagates");
        assert_eq!(unauth, DataError::Unauthorized("admin.secret".into()));

        // Response shape mismatch maps to Serialization.
        let bad_res = block_on_ready(
            shared.invoke_rpc::<_, RefundRes>("search.reindex", &RefundReq { id: 1 }),
        )
        .expect_err("null cannot deserialize as RefundRes");
        assert!(matches!(bad_res, DataError::Serialization(_)));

        // Non-string map key fails request serialization before dispatching.
        let mut non_string_map = std::collections::HashMap::new();
        non_string_map.insert(vec![1u8, 2u8], "v");
        let bad_req = block_on_ready(shared.invoke_rpc::<_, ()>("admin.secret", &non_string_map))
            .expect_err("invalid JSON map key fails before RPC dispatch");
        assert!(matches!(bad_req, DataError::Serialization(_)));
    }

    #[test]
    fn aggregate_default_and_pointer_forwarding() {
        let base = provider(Vec::new());
        let err = block_on_ready(base.aggregate("orders", AggregateQuery::default()))
            .expect_err("default implementation must reject aggregate");
        assert!(matches!(&err, DataError::Custom(msg) if msg.contains("orders")));

        let rc: std::rc::Rc<dyn DataProvider> = std::rc::Rc::new(RpcProvider);
        let shared: SharedProvider = Arc::new(RpcProvider);
        let from_rc =
            block_on_ready(rc.aggregate("orders", AggregateQuery::default().with_limit(4)))
                .expect("Rc forwards aggregate");
        let from_arc =
            block_on_ready(shared.aggregate("orders", AggregateQuery::default().with_limit(9)))
                .expect("Arc forwards aggregate");
        assert_eq!(from_rc.total, 10);
        assert_eq!(from_arc.total, 15);
    }
}
