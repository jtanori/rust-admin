//! Composable lifecycle middleware around any [`DataProvider`].
//!
//! [`LifecycleDataProvider`] wraps a `DataProvider` and runs registered
//! synchronous hooks in FIFO (registration) order around reads and writes:
//!
//! | Hook | Methods covered | Ordering / short-circuiting |
//! | :--- | :--- | :--- |
//! | `before_create` | `create_raw` | FIFO before `inner`; first `Err` aborts before calling `inner`. |
//! | `after_read` | `get_one_raw`, `get_list_raw`, `get_many_raw`, `get_many_reference_raw` | FIFO once per returned record; first `Err` aborts. Does **not** run on `create_raw` or `update_raw` responses. |
//! | `before_update` | `update_raw` | FIFO before `inner`; first `Err` aborts before calling `inner`. Does **not** run on `update_many`, because [`BatchUpdateRequest`] carries a single `(field, value)` patch rather than per-record JSON payloads. |
//! | `before_delete` | `delete`, `delete_in_epoch`, `delete_many`, `delete_many_in_epoch`, `purge`, `purge_in_epoch`, `purge_many`, `purge_many_in_epoch` | FIFO per ID before `inner`; for bulk operations, every ID is checked before calling `inner` so a failure aborts the whole batch. `*_in_epoch` checks `source_epoch()` before running hooks. |
//!
//! `source_epoch`, `aggregate`, `update_many`, `restore*`, and `invoke_rpc_raw`
//! delegate directly to the wrapped provider (`after_read` does not run on
//! `aggregate` or `restore*`).
//!
//! Hooks are synchronous closures (`Send + Sync + 'static`) so wrapping a
//! `Send + Sync` provider still yields a [`crate::SharedProvider`], and large
//! list reads avoid allocating a boxed future per row.

use crate::data_provider::{
    source_epoch_mismatch_error, source_epoch_mismatch_for, DataError, DataProvider,
};
use crate::types::{
    BatchDeleteRequest, BatchUpdateRequest, GetListParams, GetListResult, RecordId,
};
use async_trait::async_trait;
use serde_json::Value;
use std::fmt;
use std::sync::Arc;

type BeforeCreateHook = Arc<dyn Fn(&str, Value) -> Result<Value, DataError> + Send + Sync>;
type AfterReadHook = Arc<dyn Fn(&str, Value) -> Result<Value, DataError> + Send + Sync>;
type BeforeUpdateHook =
    Arc<dyn Fn(&str, &RecordId, Value) -> Result<Value, DataError> + Send + Sync>;
type BeforeDeleteHook = Arc<dyn Fn(&str, &RecordId) -> Result<(), DataError> + Send + Sync>;

/// Middleware wrapper executing lifecycle hooks around a [`DataProvider`].
///
/// Construct with [`LifecycleDataProvider::new`] and chain
/// [`before_create`](Self::before_create), [`after_read`](Self::after_read),
/// [`before_update`](Self::before_update), and
/// [`before_delete`](Self::before_delete).
#[derive(Clone)]
pub struct LifecycleDataProvider<P> {
    inner: P,
    before_create: Vec<BeforeCreateHook>,
    after_read: Vec<AfterReadHook>,
    before_update: Vec<BeforeUpdateHook>,
    before_delete: Vec<BeforeDeleteHook>,
}

impl<P: fmt::Debug> fmt::Debug for LifecycleDataProvider<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LifecycleDataProvider")
            .field("inner", &self.inner)
            .field("before_create_hooks", &self.before_create.len())
            .field("after_read_hooks", &self.after_read.len())
            .field("before_update_hooks", &self.before_update.len())
            .field("before_delete_hooks", &self.before_delete.len())
            .finish()
    }
}

impl<P> LifecycleDataProvider<P> {
    /// Wraps `inner` with no hooks registered.
    pub fn new(inner: P) -> Self {
        Self {
            inner,
            before_create: Vec::new(),
            after_read: Vec::new(),
            before_update: Vec::new(),
            before_delete: Vec::new(),
        }
    }

    /// Borrows the wrapped provider.
    pub fn inner(&self) -> &P {
        &self.inner
    }

    /// Consumes the wrapper and returns the wrapped provider.
    pub fn into_inner(self) -> P {
        self.inner
    }

    /// Appends a hook executed in registration order before `create_raw`.
    /// Returning `Err` aborts subsequent hooks and skips the underlying call.
    pub fn before_create<F>(mut self, hook: F) -> Self
    where
        F: Fn(&str, Value) -> Result<Value, DataError> + Send + Sync + 'static,
    {
        self.before_create.push(Arc::new(hook));
        self
    }

    /// Appends a hook executed in registration order once per record returned
    /// by `get_one_raw`, `get_list_raw`, `get_many_raw`, and
    /// `get_many_reference_raw`. Not invoked for `create_raw` or `update_raw`
    /// responses.
    pub fn after_read<F>(mut self, hook: F) -> Self
    where
        F: Fn(&str, Value) -> Result<Value, DataError> + Send + Sync + 'static,
    {
        self.after_read.push(Arc::new(hook));
        self
    }

    /// Appends a hook executed in registration order before `update_raw`.
    /// Returning `Err` aborts subsequent hooks and skips the underlying call.
    ///
    /// Does not run for `update_many`, whose [`BatchUpdateRequest`] carries a
    /// single `(field, value)` string patch rather than per-record JSON
    /// payloads.
    pub fn before_update<F>(mut self, hook: F) -> Self
    where
        F: Fn(&str, &RecordId, Value) -> Result<Value, DataError> + Send + Sync + 'static,
    {
        self.before_update.push(Arc::new(hook));
        self
    }

    /// Appends a hook executed in registration order before `delete`,
    /// `delete_in_epoch`, `delete_many`, `delete_many_in_epoch`, `purge`,
    /// `purge_in_epoch`, `purge_many`, and `purge_many_in_epoch`.
    ///
    /// For bulk operations, every ID is validated before invoking the
    /// underlying batch call so a failing hook prevents partial deletions. For
    /// `*_in_epoch`, `source_epoch()` is checked before hooks run.
    pub fn before_delete<F>(mut self, hook: F) -> Self
    where
        F: Fn(&str, &RecordId) -> Result<(), DataError> + Send + Sync + 'static,
    {
        self.before_delete.push(Arc::new(hook));
        self
    }

    fn apply_after_read(&self, resource: &str, mut record: Value) -> Result<Value, DataError> {
        for hook in &self.after_read {
            record = hook(resource, record)?;
        }
        Ok(record)
    }

    fn apply_after_read_many(
        &self,
        resource: &str,
        mut rows: Vec<Value>,
    ) -> Result<Vec<Value>, DataError> {
        if self.after_read.is_empty() {
            return Ok(rows);
        }
        for row in &mut rows {
            let current = std::mem::take(row);
            *row = self.apply_after_read(resource, current)?;
        }
        Ok(rows)
    }

    fn run_before_delete(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        for hook in &self.before_delete {
            hook(resource, id)?;
        }
        Ok(())
    }

    fn run_before_delete_many(&self, resource: &str, ids: &[RecordId]) -> Result<(), DataError> {
        if self.before_delete.is_empty() {
            return Ok(());
        }
        for id in ids {
            self.run_before_delete(resource, id)?;
        }
        Ok(())
    }
}

#[async_trait(?Send)]
impl<P: DataProvider> DataProvider for LifecycleDataProvider<P> {
    async fn get_list_raw(
        &self,
        resource: &str,
        params: GetListParams,
    ) -> Result<GetListResult<Value>, DataError> {
        let mut page = self.inner.get_list_raw(resource, params).await?;
        page.data = self.apply_after_read_many(resource, page.data)?;
        Ok(page)
    }

    async fn get_one_raw(&self, resource: &str, id: &RecordId) -> Result<Value, DataError> {
        let record = self.inner.get_one_raw(resource, id).await?;
        self.apply_after_read(resource, record)
    }

    async fn create_raw(&self, resource: &str, mut payload: Value) -> Result<Value, DataError> {
        for hook in &self.before_create {
            payload = hook(resource, payload)?;
        }
        self.inner.create_raw(resource, payload).await
    }

    async fn update_raw(
        &self,
        resource: &str,
        id: &RecordId,
        mut payload: Value,
    ) -> Result<Value, DataError> {
        for hook in &self.before_update {
            payload = hook(resource, id, payload)?;
        }
        self.inner.update_raw(resource, id, payload).await
    }

    async fn delete(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        self.run_before_delete(resource, id)?;
        self.inner.delete(resource, id).await
    }

    async fn get_many_raw(
        &self,
        resource: &str,
        ids: &[RecordId],
    ) -> Result<Vec<Value>, DataError> {
        // Delegate directly to `inner.get_many_raw` so batch overrides are
        // preserved and `after_read` runs once per row even when `inner` falls
        // back to `inner.get_one_raw`.
        let rows = self.inner.get_many_raw(resource, ids).await?;
        self.apply_after_read_many(resource, rows)
    }

    async fn get_many_reference_raw(
        &self,
        resource: &str,
        target_field: &str,
        target_id: &RecordId,
        params: GetListParams,
    ) -> Result<GetListResult<Value>, DataError> {
        // Delegate directly to `inner.get_many_reference_raw` so `after_read`
        // runs once per row even when `inner` falls back to `get_list_raw`.
        let mut page = self
            .inner
            .get_many_reference_raw(resource, target_field, target_id, params)
            .await?;
        page.data = self.apply_after_read_many(resource, page.data)?;
        Ok(page)
    }

    fn source_epoch(&self) -> u64 {
        self.inner.source_epoch()
    }

    async fn delete_many(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
    ) -> Result<usize, DataError> {
        self.run_before_delete_many(resource, &req.ids)?;
        self.inner.delete_many(resource, req).await
    }

    async fn delete_many_in_epoch(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        if self.inner.source_epoch() != expected_epoch {
            return Err(source_epoch_mismatch_error());
        }
        self.run_before_delete_many(resource, &req.ids)?;
        self.inner
            .delete_many_in_epoch(resource, req, expected_epoch)
            .await
    }

    async fn delete_in_epoch(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<(), DataError> {
        if self.inner.source_epoch() != expected_epoch {
            return Err(source_epoch_mismatch_for("delete"));
        }
        self.run_before_delete(resource, id)?;
        self.inner
            .delete_in_epoch(resource, id, expected_epoch)
            .await
    }

    async fn restore_raw(&self, resource: &str, id: &RecordId) -> Result<Value, DataError> {
        self.inner.restore_raw(resource, id).await
    }

    async fn restore_in_epoch_raw(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<Value, DataError> {
        if self.inner.source_epoch() != expected_epoch {
            return Err(source_epoch_mismatch_for("restore"));
        }
        self.inner
            .restore_in_epoch_raw(resource, id, expected_epoch)
            .await
    }

    async fn restore_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        self.inner.restore_many(resource, ids).await
    }

    async fn restore_many_in_epoch(
        &self,
        resource: &str,
        ids: &[RecordId],
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        if self.inner.source_epoch() != expected_epoch {
            return Err(source_epoch_mismatch_for("restore"));
        }
        self.inner
            .restore_many_in_epoch(resource, ids, expected_epoch)
            .await
    }

    async fn purge(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        self.run_before_delete(resource, id)?;
        self.inner.purge(resource, id).await
    }

    async fn purge_in_epoch(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<(), DataError> {
        if self.inner.source_epoch() != expected_epoch {
            return Err(source_epoch_mismatch_for("purge"));
        }
        self.run_before_delete(resource, id)?;
        self.inner
            .purge_in_epoch(resource, id, expected_epoch)
            .await
    }

    async fn purge_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        self.run_before_delete_many(resource, ids)?;
        self.inner.purge_many(resource, ids).await
    }

    async fn purge_many_in_epoch(
        &self,
        resource: &str,
        ids: &[RecordId],
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        if self.inner.source_epoch() != expected_epoch {
            return Err(source_epoch_mismatch_for("purge"));
        }
        self.run_before_delete_many(resource, ids)?;
        self.inner
            .purge_many_in_epoch(resource, ids, expected_epoch)
            .await
    }

    async fn update_many(
        &self,
        resource: &str,
        req: &BatchUpdateRequest,
    ) -> Result<usize, DataError> {
        self.inner.update_many(resource, req).await
    }

    async fn invoke_rpc_raw(&self, action: &str, payload: Value) -> Result<Value, DataError> {
        self.inner.invoke_rpc_raw(action, payload).await
    }

    async fn invoke_rpc_as(
        &self,
        action: &str,
        payload: Value,
        caller: crate::data_provider::RpcCaller,
    ) -> Result<Value, DataError> {
        // Forward the identity-aware entry point directly: routing through
        // `invoke_rpc_raw` here would skip an inner override of this method.
        self.inner.invoke_rpc_as(action, payload, caller).await
    }

    async fn aggregate(
        &self,
        resource: &str,
        query: crate::aggregation::AggregateQuery,
    ) -> Result<crate::aggregation::AggregateResult, DataError> {
        self.inner.aggregate(resource, query).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_provider::{DataProviderExt, SharedProvider};
    use serde_json::json;
    use std::future::Future;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;
    use std::task::{Context, Poll, Waker};

    fn block_on_ready<F: Future>(future: F) -> F::Output {
        let mut future = Box::pin(future);
        match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("test future must be immediately ready"),
        }
    }

    #[derive(Debug, Default)]
    struct StubProvider {
        events: Arc<Mutex<Vec<String>>>,
        rows: Vec<Value>,
        epoch: AtomicU64,
        fail_reads: bool,
    }

    impl StubProvider {
        fn with_events(events: Arc<Mutex<Vec<String>>>, rows: Vec<Value>) -> Self {
            Self {
                events,
                rows,
                epoch: AtomicU64::new(0),
                fail_reads: false,
            }
        }
    }

    #[async_trait(?Send)]
    impl DataProvider for StubProvider {
        async fn get_list_raw(
            &self,
            resource: &str,
            _params: GetListParams,
        ) -> Result<GetListResult<Value>, DataError> {
            self.events
                .lock()
                .unwrap()
                .push(format!("inner:list:{resource}"));
            if self.fail_reads {
                return Err(DataError::Network("offline".into()));
            }
            Ok(GetListResult::new(
                self.rows.clone(),
                self.rows.len() as u64,
            ))
        }

        async fn get_one_raw(&self, resource: &str, id: &RecordId) -> Result<Value, DataError> {
            self.events
                .lock()
                .unwrap()
                .push(format!("inner:one:{resource}:{id}"));
            if self.fail_reads {
                return Err(DataError::NotFound(id.to_string()));
            }
            Ok(json!({ "id": id, "name": "raw" }))
        }

        async fn create_raw(&self, resource: &str, payload: Value) -> Result<Value, DataError> {
            self.events
                .lock()
                .unwrap()
                .push(format!("inner:create:{resource}:{payload}"));
            Ok(payload)
        }

        async fn update_raw(
            &self,
            resource: &str,
            id: &RecordId,
            payload: Value,
        ) -> Result<Value, DataError> {
            self.events
                .lock()
                .unwrap()
                .push(format!("inner:update:{resource}:{id}:{payload}"));
            Ok(payload)
        }

        async fn delete(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
            self.events
                .lock()
                .unwrap()
                .push(format!("inner:delete:{resource}:{id}"));
            Ok(())
        }

        async fn delete_many(
            &self,
            resource: &str,
            req: &BatchDeleteRequest,
        ) -> Result<usize, DataError> {
            self.events
                .lock()
                .unwrap()
                .push(format!("inner:delete_many:{resource}:{}", req.ids.len()));
            Ok(req.ids.len())
        }

        async fn delete_many_in_epoch(
            &self,
            resource: &str,
            req: &BatchDeleteRequest,
            expected_epoch: u64,
        ) -> Result<usize, DataError> {
            self.events.lock().unwrap().push(format!(
                "inner:delete_many_in_epoch:{resource}:{}:{expected_epoch}",
                req.ids.len()
            ));
            Ok(req.ids.len())
        }

        async fn update_many(
            &self,
            resource: &str,
            req: &BatchUpdateRequest,
        ) -> Result<usize, DataError> {
            self.events
                .lock()
                .unwrap()
                .push(format!("inner:update_many:{resource}:{}", req.field));
            Ok(req.ids.len())
        }

        fn source_epoch(&self) -> u64 {
            self.epoch.load(Ordering::SeqCst)
        }

        async fn invoke_rpc_raw(&self, action: &str, payload: Value) -> Result<Value, DataError> {
            self.events
                .lock()
                .unwrap()
                .push(format!("inner:rpc:{action}:{payload}"));
            Ok(json!({ "ok": true, "echo": payload }))
        }

        async fn invoke_rpc_as(
            &self,
            action: &str,
            _payload: Value,
            caller: crate::data_provider::RpcCaller,
        ) -> Result<Value, DataError> {
            self.events.lock().unwrap().push(format!(
                "inner:rpc_as:{action}:{}:{}",
                caller.role.as_str(),
                caller.subject.as_deref().unwrap_or("-")
            ));
            Ok(json!({ "ok": true }))
        }
    }

    #[test]
    fn invoke_rpc_as_forwards_the_verified_caller_to_an_inner_override() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let wrapped = LifecycleDataProvider::new(StubProvider::with_events(events.clone(), vec![]));
        let caller = crate::data_provider::RpcCaller {
            role: crate::auth::Role::Admin,
            subject: Some("user-7".into()),
        };

        let reply =
            block_on_ready(wrapped.invoke_rpc_as("orders.refund", json!({ "id": 1 }), caller))
                .expect("rpc_as succeeds");

        assert_eq!(reply, json!({ "ok": true }));
        // The identity-aware entry point must reach an inner override of
        // `invoke_rpc_as` itself, not slip through `invoke_rpc_raw`.
        assert_eq!(
            *events.lock().unwrap(),
            vec!["inner:rpc_as:orders.refund:Admin:user-7"]
        );
    }

    #[test]
    fn coerces_to_shared_provider_and_exposes_inner() {
        let wrapped = LifecycleDataProvider::new(StubProvider::default());
        assert!(format!("{wrapped:?}").contains("LifecycleDataProvider"));
        assert_eq!(wrapped.inner().source_epoch(), 0);

        wrapped.inner().epoch.store(9, Ordering::SeqCst);
        let shared: SharedProvider = Arc::new(wrapped);
        assert_eq!(shared.source_epoch(), 9);

        let reply: Value = block_on_ready(shared.invoke_rpc("ping", &json!({"n": 1}))).unwrap();
        assert_eq!(reply, json!({ "ok": true, "echo": { "n": 1 } }));

        let unwrapped = LifecycleDataProvider::new(StubProvider::default()).into_inner();
        assert!(unwrapped.rows.is_empty());

        let cloned = LifecycleDataProvider::new(shared.clone()).clone();
        assert_eq!(cloned.source_epoch(), 9);
    }

    #[test]
    fn before_create_and_before_update_chain_in_order_and_short_circuit() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let e1 = events.clone();
        let e2 = events.clone();
        let e3 = events.clone();
        let e4 = events.clone();

        let provider =
            LifecycleDataProvider::new(StubProvider::with_events(events.clone(), vec![]))
                .before_create(move |resource, mut payload| {
                    e1.lock().unwrap().push(format!("c1:{resource}"));
                    if payload["title"] == "reject" {
                        return Err(DataError::Unauthorized("blocked".into()));
                    }
                    payload["step"] = json!(1);
                    Ok(payload)
                })
                .before_create(move |resource, mut payload| {
                    e2.lock().unwrap().push(format!("c2:{resource}"));
                    payload["step"] = json!(payload["step"].as_u64().unwrap() + 1);
                    Ok(payload)
                })
                .before_update(move |resource, id, mut payload| {
                    e3.lock().unwrap().push(format!("u1:{resource}:{id}"));
                    if *id == RecordId::Number(99) {
                        return Err(DataError::Custom("locked".into()));
                    }
                    payload["v"] = json!("a");
                    Ok(payload)
                })
                .before_update(move |resource, id, mut payload| {
                    e4.lock().unwrap().push(format!("u2:{resource}:{id}"));
                    payload["v"] = json!(format!("{}-b", payload["v"].as_str().unwrap()));
                    Ok(payload)
                });

        let created = block_on_ready(provider.create_raw("orders", json!({ "title": "ok" })))
            .expect("create succeeds");
        assert_eq!(created, json!({ "title": "ok", "step": 2 }));

        let err = block_on_ready(provider.create_raw("orders", json!({ "title": "reject" })))
            .expect_err("create blocked");
        assert_eq!(err, DataError::Unauthorized("blocked".into()));

        let updated = block_on_ready(provider.update_raw(
            "orders",
            &RecordId::Number(7),
            json!({ "title": "edit" }),
        ))
        .expect("update succeeds");
        assert_eq!(updated, json!({ "title": "edit", "v": "a-b" }));

        let err = block_on_ready(provider.update_raw(
            "orders",
            &RecordId::Number(99),
            json!({ "title": "nope" }),
        ))
        .expect_err("update blocked");
        assert_eq!(err, DataError::Custom("locked".into()));

        // `update_many` passes through without invoking `before_update`.
        let count = block_on_ready(provider.update_many(
            "orders",
            &BatchUpdateRequest::new(vec![RecordId::Number(99)], "status", "Closed"),
        ))
        .expect("update_many passes through");
        assert_eq!(count, 1);

        assert_eq!(
            *events.lock().unwrap(),
            vec![
                "c1:orders",
                "c2:orders",
                r#"inner:create:orders:{"step":2,"title":"ok"}"#,
                "c1:orders",
                "u1:orders:7",
                "u2:orders:7",
                r#"inner:update:orders:7:{"title":"edit","v":"a-b"}"#,
                "u1:orders:99",
                "inner:update_many:orders:status",
            ]
        );
    }

    #[test]
    fn after_read_runs_once_per_row_on_all_read_verbs_and_skips_writes() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let e1 = events.clone();
        let e2 = events.clone();

        let rows = vec![json!({ "id": 1 }), json!({ "id": 2 })];
        let provider = LifecycleDataProvider::new(StubProvider::with_events(events.clone(), rows))
            .after_read(move |resource, mut row| {
                let id = row["id"].clone();
                e1.lock().unwrap().push(format!("r1:{resource}:{id}"));
                let hits = row["hits"].as_u64().unwrap_or(0);
                row["hits"] = json!(hits + 1);
                Ok(row)
            })
            .after_read(move |resource, mut row| {
                let id = row["id"].clone();
                e2.lock().unwrap().push(format!("r2:{resource}:{id}"));
                row["tag"] = json!("seen");
                Ok(row)
            });

        let one = block_on_ready(provider.get_one_raw("orders", &RecordId::Number(1))).unwrap();
        assert_eq!(one["hits"], 1);
        assert_eq!(one["tag"], "seen");

        let list =
            block_on_ready(provider.get_list_raw("orders", GetListParams::default())).unwrap();
        assert!(list.data.iter().all(|row| row["hits"] == 1));
        assert_eq!(list.total, 2);
        assert_eq!(
            *events.lock().unwrap(),
            vec![
                "inner:one:orders:1",
                "r1:orders:1",
                "r2:orders:1",
                "inner:list:orders",
                "r1:orders:1",
                "r2:orders:1",
                "r1:orders:2",
                "r2:orders:2",
            ]
        );

        // `StubProvider` inherits default `get_many_raw` and
        // `get_many_reference_raw`; hooks must still run once per record.
        let many = block_on_ready(
            provider.get_many_raw("orders", &[RecordId::Number(3), RecordId::Number(4)]),
        )
        .unwrap();
        assert!(many.iter().all(|row| row["hits"] == 1));

        let refs = block_on_ready(provider.get_many_reference_raw(
            "orders",
            "customer_id",
            &RecordId::Number(5),
            GetListParams::default(),
        ))
        .unwrap();
        assert!(refs.data.iter().all(|row| row["hits"] == 1));

        // Writes do not run `after_read`.
        let created = block_on_ready(provider.create_raw("orders", json!({ "id": 10 }))).unwrap();
        assert!(created.get("hits").is_none());
        let updated = block_on_ready(provider.update_raw(
            "orders",
            &RecordId::Number(10),
            json!({ "id": 10 }),
        ))
        .unwrap();
        assert!(updated.get("hits").is_none());
    }

    #[test]
    fn after_read_short_circuits_on_error_and_does_not_run_on_inner_failure() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let e1 = events.clone();
        let failing = LifecycleDataProvider::new(StubProvider {
            events: events.clone(),
            rows: vec![],
            epoch: AtomicU64::new(0),
            fail_reads: true,
        })
        .after_read(move |_, row| {
            e1.lock().unwrap().push("r1".into());
            Ok(row)
        });
        assert!(block_on_ready(failing.get_one_raw("orders", &RecordId::Number(1))).is_err());
        assert!(block_on_ready(failing.get_list_raw("orders", GetListParams::default())).is_err());
        assert_eq!(
            *events.lock().unwrap(),
            vec!["inner:one:orders:1", "inner:list:orders"]
        );

        events.lock().unwrap().clear();
        let e2 = events.clone();
        let rows = vec![json!({ "id": 1 }), json!({ "id": 2 }), json!({ "id": 3 })];
        let provider = LifecycleDataProvider::new(StubProvider::with_events(events.clone(), rows))
            .after_read(move |_, row| {
                let id = row["id"].as_u64().unwrap();
                e2.lock().unwrap().push(format!("r:{id}"));
                if id == 2 {
                    return Err(DataError::Custom("bad row".into()));
                }
                Ok(row)
            });
        let err =
            block_on_ready(provider.get_list_raw("orders", GetListParams::default())).unwrap_err();
        assert_eq!(err, DataError::Custom("bad row".into()));
        assert_eq!(
            *events.lock().unwrap(),
            vec!["inner:list:orders", "r:1", "r:2"]
        );
    }

    #[test]
    fn before_delete_guards_single_bulk_and_epoch_deletes() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let e1 = events.clone();
        let e2 = events.clone();
        let stub = StubProvider::with_events(events.clone(), vec![]);
        stub.epoch.store(3, Ordering::SeqCst);

        let provider = LifecycleDataProvider::new(stub)
            .before_delete(move |resource, id| {
                e1.lock().unwrap().push(format!("d1:{resource}:{id}"));
                if *id == RecordId::Number(2) {
                    return Err(DataError::Unauthorized("protected".into()));
                }
                Ok(())
            })
            .before_delete(move |resource, id| {
                e2.lock().unwrap().push(format!("d2:{resource}:{id}"));
                Ok(())
            });

        block_on_ready(provider.delete("orders", &RecordId::Number(1))).unwrap();
        assert_eq!(
            block_on_ready(provider.delete("orders", &RecordId::Number(2))),
            Err(DataError::Unauthorized("protected".into()))
        );

        // Bulk delete rejects the entire batch when any ID fails.
        let bad_batch = BatchDeleteRequest::new(vec![
            RecordId::Number(1),
            RecordId::Number(2),
            RecordId::Number(3),
        ]);
        assert_eq!(
            block_on_ready(provider.delete_many("orders", &bad_batch)),
            Err(DataError::Unauthorized("protected".into()))
        );

        // Valid bulk delete runs hooks for each ID then delegates once.
        let ok_batch = BatchDeleteRequest::new(vec![RecordId::Number(4), RecordId::Number(5)]);
        assert_eq!(
            block_on_ready(provider.delete_many("orders", &ok_batch)),
            Ok(2)
        );

        // Stale epoch rejects before running any hook.
        assert!(block_on_ready(provider.delete_many_in_epoch("orders", &ok_batch, 2)).is_err());

        // Matching epoch runs hooks then delegates.
        assert_eq!(
            block_on_ready(provider.delete_many_in_epoch("orders", &ok_batch, 3)),
            Ok(2)
        );

        assert_eq!(
            *events.lock().unwrap(),
            vec![
                "d1:orders:1",
                "d2:orders:1",
                "inner:delete:orders:1",
                "d1:orders:2",
                "d1:orders:1",
                "d2:orders:1",
                "d1:orders:2",
                "d1:orders:4",
                "d2:orders:4",
                "d1:orders:5",
                "d2:orders:5",
                "inner:delete_many:orders:2",
                "d1:orders:4",
                "d2:orders:4",
                "d1:orders:5",
                "d2:orders:5",
                "inner:delete_many_in_epoch:orders:2:3",
            ]
        );
    }

    #[test]
    fn lifecycle_runs_before_delete_for_purge_and_delete_in_epoch() {
        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        let stub = StubProvider::with_events(events.clone(), Vec::new());
        stub.epoch.store(5, Ordering::SeqCst);
        let events_hook = events.clone();
        let provider = LifecycleDataProvider::new(stub).before_delete(move |resource, id| {
            events_hook
                .lock()
                .unwrap()
                .push(format!("hook:{resource}:{id}"));
            if *id == RecordId::Number(9) {
                Err(DataError::Custom("blocked".into()))
            } else {
                Ok(())
            }
        });

        // Wrong epoch skips before_delete hooks entirely.
        assert!(
            block_on_ready(provider.delete_in_epoch("items", &RecordId::Number(1), 4)).is_err()
        );
        assert!(block_on_ready(provider.purge_in_epoch("items", &RecordId::Number(1), 4)).is_err());
        assert!(
            block_on_ready(provider.purge_many_in_epoch("items", &[RecordId::Number(1)], 4))
                .is_err()
        );
        assert!(events.lock().unwrap().is_empty());

        // Matching epoch executes hooks.
        block_on_ready(provider.delete_in_epoch("items", &RecordId::Number(1), 5)).unwrap();
        // Blocked id aborts purge and purge_many before calling inner.
        assert!(block_on_ready(provider.purge("items", &RecordId::Number(9))).is_err());
        assert!(block_on_ready(
            provider.purge_many("items", &[RecordId::Number(2), RecordId::Number(9)])
        )
        .is_err());
        // Allowed purge hits inner (default unsupported error).
        assert!(block_on_ready(provider.purge("items", &RecordId::Number(3))).is_err());
        // Restore skips before_delete.
        let _ = block_on_ready(provider.restore_raw("items", &RecordId::Number(3)));

        let log = events.lock().unwrap().clone();
        assert!(log.contains(&"hook:items:1".to_string()));
        assert!(log.contains(&"hook:items:2".to_string()));
        assert!(log.contains(&"hook:items:9".to_string()));
        assert!(log.contains(&"hook:items:3".to_string()));
        assert_eq!(
            log.iter()
                .filter(|entry| entry.as_str() == "hook:items:3")
                .count(),
            1
        );
    }
}
