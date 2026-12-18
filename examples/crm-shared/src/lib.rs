//! # crm-shared
//!
//! Resource models and an in-memory `DataProvider` shared by the Axum backend
//! (`crm-server`) and the Leptos frontend (`crm-demo`).
//!
//! The definitions below are the *single* source of truth: the generated forms,
//! columns, validation rules and Kanban metadata all derive from these structs.

use admin_core::trash::{
    is_soft_deleted, iso_timestamp_now, restore_in_place, soft_delete_in_place,
};
use admin_core::{
    apply_list_query_refs, compute_aggregate, validate_aggregate_query, AdminResource,
    AggregateQuery, AggregateResult, BatchDeleteRequest, BatchUpdateRequest, DataError,
    DataProvider, GetListParams, GetListResult, RecordId, RestListQuery, SharedProvider,
};
use admin_leptos::AdminResource;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, RwLock};

// ---------------------------------------------------------------------------
// Resources
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, AdminResource)]
#[admin(
    resource = "customers",
    label = "Customers",
    icon = "♙",
    kanban = "status"
)]
pub struct Customer {
    #[admin(id, readonly, label = "ID", sortable)]
    pub id: u64,

    #[admin(label = "Full Name", required, min_length = 3, sortable, searchable)]
    pub name: String,

    #[admin(label = "Email", input = "email", required, searchable)]
    pub email: String,

    #[admin(label = "Organization", required, sortable, searchable)]
    pub company: String,

    #[admin(
        label = "Status",
        sortable,
        select = "Active:Active,Pending:Pending,Inactive:Inactive"
    )]
    pub status: String,

    #[admin(soft_delete)]
    #[serde(default)]
    pub deleted_at: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, AdminResource)]
#[admin(
    resource = "products",
    label = "Products",
    icon = "□",
    kanban = "status",
    sum = "price"
)]
pub struct Product {
    #[admin(id, readonly, label = "SKU", sortable)]
    pub id: u64,

    #[admin(label = "Product Name", required, min_length = 2, sortable, searchable)]
    pub title: String,

    #[admin(label = "Category", required, sortable, searchable)]
    pub category: String,

    #[admin(label = "Unit Price", required, sortable)]
    pub price: String,

    #[admin(
        label = "Stock Status",
        sortable,
        select = "Active:In Stock,Pending:Low Stock,Inactive:Out of Stock"
    )]
    pub status: String,

    #[admin(soft_delete)]
    #[serde(default)]
    pub deleted_at: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, AdminResource)]
#[admin(
    resource = "orders",
    label = "Orders",
    icon = "▤",
    kanban = "status",
    sum = "total_amount",
    calendar = "placed_on"
)]
pub struct Order {
    #[admin(id, readonly, label = "Order #", sortable)]
    pub id: u64,

    /// Denormalized display name, frozen at creation: `readonly` so an edit
    /// can never make it disagree with `customer_id` below.
    #[admin(label = "Customer", required, readonly, sortable, searchable)]
    pub customer_name: String,

    /// Stable foreign key to `Customer::id`. The reference sub-table links
    /// through this — `customer_name` is a denormalized display value that
    /// would go stale when a customer is renamed.
    #[admin(label = "Customer ID", readonly, sortable)]
    #[serde(default)]
    pub customer_id: u64,

    #[admin(label = "Total Amount", required, sortable)]
    pub total_amount: String,

    #[admin(
        label = "Fulfillment",
        sortable,
        select = "Active:Delivered,Pending:Processing,Inactive:Cancelled"
    )]
    pub status: String,

    #[admin(label = "Placed On", sortable)]
    pub placed_on: String,

    #[admin(soft_delete)]
    #[serde(default)]
    pub deleted_at: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, AdminResource)]
#[admin(resource = "categories", label = "Categories", icon = "⊟")]
pub struct Category {
    #[admin(id, readonly, label = "ID", sortable)]
    pub id: u64,

    #[admin(label = "Name", required, min_length = 2, sortable, searchable)]
    pub name: String,

    /// Self-referential parent pointer; renders as a virtualized tree.
    #[admin(parent, hidden)]
    pub parent_id: Option<u64>,

    #[admin(label = "Products", sortable)]
    pub product_count: u64,

    #[admin(label = "Status", sortable, select = "Active:Active,Archived:Archived")]
    pub status: String,

    #[admin(soft_delete)]
    #[serde(default)]
    pub deleted_at: String,
}

// ---------------------------------------------------------------------------
// Seed data
// ---------------------------------------------------------------------------

const COMPANIES: [&str; 5] = [
    "Acme Corp",
    "Stark Industries",
    "Wayne Enterprises",
    "Cyberdyne",
    "Globex",
];
const STATUSES: [&str; 3] = ["Active", "Pending", "Inactive"];
const CATEGORIES: [&str; 5] = [
    "Hardware",
    "Cloud Services",
    "AI Compute",
    "Security",
    "Storage",
];

pub fn seed_customers(count: u64) -> Vec<Customer> {
    (1..=count)
        .map(|index| Customer {
            id: index,
            name: format!("Customer {index:06}"),
            email: format!("user{index:06}@enterprise.io"),
            company: COMPANIES[(index as usize) % COMPANIES.len()].to_string(),
            status: STATUSES[(index as usize) % STATUSES.len()].to_string(),
            deleted_at: String::new(),
        })
        .collect()
}

pub fn seed_products(count: u64) -> Vec<Product> {
    (1..=count)
        .map(|index| Product {
            id: 1_000 + index,
            title: format!("Enterprise Node X{index:04}"),
            category: CATEGORIES[(index as usize) % CATEGORIES.len()].to_string(),
            price: format!("${}.00", (index % 50 + 1) * 99),
            status: STATUSES[(index as usize) % STATUSES.len()].to_string(),
            deleted_at: String::new(),
        })
        .collect()
}

/// Deterministic-but-real placement dates: orders are spread over the last two
/// years, five days apart, so the calendar view has actual days to bucket on
/// instead of `id % 28`.
fn order_date(index: u64) -> String {
    use admin_core::calendar::CivilDate;
    let today = CivilDate::new(2026, 12, 14).expect("valid anchor date");
    let offset = -(((index as i64) * 5) % 730);
    today
        .add_days(offset)
        .map(|date| date.to_iso())
        .unwrap_or_else(|_| today.to_iso())
}

pub fn seed_orders(count: u64) -> Vec<Order> {
    (1..=count)
        .map(|index| Order {
            id: 500_000 + index,
            customer_name: format!("Customer {:06}", (index % 1_000) + 1),
            // Same cycle as `customer_name`: `Customer 00000N` has id N.
            customer_id: (index % 1_000) + 1,
            total_amount: format!("${}.00", (index % 20 + 1) * 250),
            status: STATUSES[(index as usize) % STATUSES.len()].to_string(),
            placed_on: order_date(index),
            deleted_at: String::new(),
        })
        .collect()
}

/// Builds a three-level category tree (6 roots × 4 children × 2 grandchildren).
pub fn seed_categories() -> Vec<Category> {
    let mut rows = Vec::new();
    let mut id = 1u64;

    for root in 0..6 {
        let root_id = id;
        rows.push(Category {
            id: root_id,
            name: format!("Division {}", (b'A' + root as u8) as char),
            parent_id: None,
            product_count: 0,
            status: "Active".into(),
            deleted_at: String::new(),
        });
        id += 1;

        for child in 0..4 {
            let child_id = id;
            rows.push(Category {
                id: child_id,
                name: format!("Family {}-{}", (b'A' + root as u8) as char, child + 1),
                parent_id: Some(root_id),
                product_count: 0,
                status: "Active".into(),
                deleted_at: String::new(),
            });
            id += 1;

            for leaf in 0..2 {
                rows.push(Category {
                    id,
                    name: format!(
                        "Leaf {}-{}-{}",
                        (b'A' + root as u8) as char,
                        child + 1,
                        leaf + 1
                    ),
                    parent_id: Some(child_id),
                    product_count: ((id * 7) % 120) + 1,
                    status: if id.is_multiple_of(5) {
                        "Archived"
                    } else {
                        "Active"
                    }
                    .into(),
                    deleted_at: String::new(),
                });
                id += 1;
            }
        }
    }

    rows
}

// ---------------------------------------------------------------------------
// In-memory provider
// ---------------------------------------------------------------------------

fn paginate<T>(rows: &[T], params: &GetListParams) -> GetListResult<serde_json::Value>
where
    T: AdminResource + Serialize,
{
    // One list semantics for every backend: delegating to
    // `admin_core::querying::apply_list_query_refs` gives the in-memory store
    // the same trash view, free-text search, structured `QueryFilter.fields`
    // predicates and sort as the Axum/SQLx routers — with the predicates
    // applied **before** pagination, which is what makes
    // `get_many_reference` report a true total instead of post-filtering one
    // page on the client. The borrowed variant matters here: requests carry
    // up to 100k rows, and serializing the page directly avoids cloning every
    // selected record first.
    let query = RestListQuery::from(params);
    let page = apply_list_query_refs(rows, &query);
    GetListResult {
        data: page
            .data
            .iter()
            .filter_map(|row| serde_json::to_value(*row).ok())
            .collect(),
        total: page.total,
    }
}

trait ResourceStore: Send + Sync {
    fn name(&self) -> &'static str;
    fn list(&self, params: &GetListParams) -> GetListResult<serde_json::Value>;
    fn aggregate(&self, query: &AggregateQuery) -> Result<AggregateResult, DataError>;
    fn get_many(&self, ids: &[RecordId]) -> Vec<serde_json::Value>;
    fn update(
        &self,
        id: &RecordId,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError>;
    fn delete(&self, id: &RecordId) -> Result<(), DataError>;
    fn batch_update(&self, request: &BatchUpdateRequest) -> usize;
    fn batch_delete(&self, request: &BatchDeleteRequest) -> Result<usize, DataError>;
    fn restore(&self, id: &RecordId) -> Result<serde_json::Value, DataError>;
    fn restore_many(&self, ids: &[RecordId]) -> Result<usize, DataError>;
    fn purge(&self, id: &RecordId) -> Result<(), DataError>;
    fn purge_many(&self, ids: &[RecordId]) -> Result<usize, DataError>;
}

struct TypedStore<T> {
    rows: RwLock<Vec<T>>,
}

impl<T> TypedStore<T>
where
    T: AdminResource + Serialize + serde::de::DeserializeOwned,
{
    fn new(rows: Vec<T>) -> Self {
        Self {
            rows: RwLock::new(rows),
        }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Vec<T>> {
        self.rows
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Vec<T>> {
        self.rows
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl<T> ResourceStore for TypedStore<T>
where
    T: AdminResource + Serialize + serde::de::DeserializeOwned,
{
    fn name(&self) -> &'static str {
        T::RESOURCE_NAME
    }

    fn list(&self, params: &GetListParams) -> GetListResult<serde_json::Value> {
        let rows = self.read();
        paginate(&rows, params)
    }

    fn aggregate(&self, query: &AggregateQuery) -> Result<AggregateResult, DataError> {
        validate_aggregate_query::<T>(query).map_err(DataError::Serialization)?;
        let rows = self.read();
        Ok(compute_aggregate(&rows, query))
    }

    fn get_many(&self, ids: &[RecordId]) -> Vec<serde_json::Value> {
        let rows = self.read();
        ids.iter()
            .filter_map(|id| {
                rows.iter()
                    .find(|row| row.record_id() == *id)
                    .and_then(|row| serde_json::to_value(row).ok())
            })
            .collect()
    }

    fn update(
        &self,
        id: &RecordId,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        let updated: T = serde_json::from_value(payload)
            .map_err(|error| DataError::Serialization(error.to_string()))?;

        let mut rows = self.write();
        let Some(position) = rows.iter().position(|row| row.record_id() == *id) else {
            return Err(DataError::NotFound(id.to_string()));
        };
        rows[position] = updated.clone();

        serde_json::to_value(&updated).map_err(|error| DataError::Serialization(error.to_string()))
    }

    fn delete(&self, id: &RecordId) -> Result<(), DataError> {
        let mut rows = self.write();
        if T::supports_soft_delete() {
            let Some(slot) = rows.iter_mut().find(|row| row.record_id() == *id) else {
                return Err(DataError::NotFound(id.to_string()));
            };
            if is_soft_deleted(slot) {
                return Err(DataError::NotFound(id.to_string()));
            }
            let timestamp = iso_timestamp_now();
            if !soft_delete_in_place(slot, &timestamp) {
                return Err(DataError::Custom(format!(
                    "resource '{}' declares soft delete without a writable `deleted_at` field",
                    T::RESOURCE_NAME
                )));
            }
            return Ok(());
        }
        let before = rows.len();
        rows.retain(|row| row.record_id() != *id);
        if rows.len() == before {
            Err(DataError::NotFound(id.to_string()))
        } else {
            Ok(())
        }
    }

    fn batch_update(&self, request: &BatchUpdateRequest) -> usize {
        let mut rows = self.write();
        let mut updated = 0;
        for row in rows.iter_mut() {
            if request.ids.contains(&row.record_id())
                && row.set_field_value(&request.field, &request.value)
            {
                updated += 1;
            }
        }
        updated
    }

    fn batch_delete(&self, request: &BatchDeleteRequest) -> Result<usize, DataError> {
        let wanted: HashSet<&RecordId> = request.ids.iter().collect();
        if wanted.is_empty() {
            return Ok(0);
        }
        let mut rows = self.write();
        if T::supports_soft_delete() {
            let timestamp = iso_timestamp_now();
            let mut moved = 0usize;
            for row in rows.iter_mut() {
                if wanted.contains(&row.record_id()) && !is_soft_deleted(row) {
                    if !soft_delete_in_place(row, &timestamp) {
                        return Err(DataError::Custom(format!(
                            "resource '{}' declares soft delete without a writable `deleted_at` field",
                            T::RESOURCE_NAME
                        )));
                    }
                    moved += 1;
                }
            }
            return Ok(moved);
        }
        let before = rows.len();
        rows.retain(|row| !wanted.contains(&row.record_id()));
        Ok(before - rows.len())
    }

    fn restore(&self, id: &RecordId) -> Result<serde_json::Value, DataError> {
        if !T::supports_soft_delete() {
            return Err(DataError::Custom(format!(
                "restore is not supported for '{}'",
                T::RESOURCE_NAME
            )));
        }
        let mut rows = self.write();
        let Some(slot) = rows.iter_mut().find(|row| row.record_id() == *id) else {
            return Err(DataError::NotFound(id.to_string()));
        };
        if !is_soft_deleted(slot) {
            return Err(DataError::Conflict(format!(
                "record #{id} in {} is not in the recycle bin",
                T::RESOURCE_NAME
            )));
        }
        if !restore_in_place(slot) {
            return Err(DataError::Custom(format!(
                "resource '{}' declares soft delete without a writable `deleted_at` field",
                T::RESOURCE_NAME
            )));
        }
        serde_json::to_value(&*slot).map_err(|error| DataError::Serialization(error.to_string()))
    }

    fn restore_many(&self, ids: &[RecordId]) -> Result<usize, DataError> {
        if !T::supports_soft_delete() {
            return Err(DataError::Custom(format!(
                "restore is not supported for '{}'",
                T::RESOURCE_NAME
            )));
        }
        let wanted: HashSet<&RecordId> = ids.iter().collect();
        if wanted.is_empty() {
            return Ok(0);
        }
        let mut rows = self.write();
        let mut restored = 0usize;
        for row in rows.iter_mut() {
            if wanted.contains(&row.record_id()) && is_soft_deleted(row) {
                if !restore_in_place(row) {
                    return Err(DataError::Custom(format!(
                        "resource '{}' declares soft delete without a writable `deleted_at` field",
                        T::RESOURCE_NAME
                    )));
                }
                restored += 1;
            }
        }
        Ok(restored)
    }

    fn purge(&self, id: &RecordId) -> Result<(), DataError> {
        if !T::supports_soft_delete() {
            return Err(DataError::Custom(format!(
                "purge is not supported for '{}'",
                T::RESOURCE_NAME
            )));
        }
        let mut rows = self.write();
        let Some(position) = rows.iter().position(|row| row.record_id() == *id) else {
            return Err(DataError::NotFound(id.to_string()));
        };
        if !is_soft_deleted(&rows[position]) {
            return Err(DataError::Conflict(format!(
                "record #{id} in {} is active and cannot be purged; soft-delete it first",
                T::RESOURCE_NAME
            )));
        }
        rows.remove(position);
        Ok(())
    }

    fn purge_many(&self, ids: &[RecordId]) -> Result<usize, DataError> {
        if !T::supports_soft_delete() {
            return Err(DataError::Custom(format!(
                "purge is not supported for '{}'",
                T::RESOURCE_NAME
            )));
        }
        let wanted: HashSet<&RecordId> = ids.iter().collect();
        if wanted.is_empty() {
            return Ok(0);
        }
        let mut rows = self.write();
        let before = rows.len();
        rows.retain(|row| !(wanted.contains(&row.record_id()) && is_soft_deleted(row)));
        Ok(before - rows.len())
    }
}

/// Multi-resource, thread-safe, in-memory `DataProvider`.
pub struct MemoryDataProvider {
    stores: Vec<Arc<dyn ResourceStore>>,
    simulate_error: Arc<AtomicBool>,
}

impl Default for MemoryDataProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryDataProvider {
    /// Full 160k-record demo dataset.
    pub fn new() -> Self {
        Self {
            stores: vec![
                Arc::new(TypedStore::new(seed_customers(100_000))),
                Arc::new(TypedStore::new(seed_products(10_000))),
                Arc::new(TypedStore::new(seed_orders(50_000))),
                Arc::new(TypedStore::new(seed_categories())),
            ],
            simulate_error: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Lighter dataset used as the offline fallback in the browser demo.
    pub fn demo_light() -> Self {
        Self {
            stores: vec![
                Arc::new(TypedStore::new(seed_customers(20_000))),
                Arc::new(TypedStore::new(seed_products(2_000))),
                Arc::new(TypedStore::new(seed_orders(5_000))),
                Arc::new(TypedStore::new(seed_categories())),
            ],
            simulate_error: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Registers (or replaces) a resource collection.
    pub fn register<T>(&mut self, rows: Vec<T>)
    where
        T: AdminResource + Serialize + serde::de::DeserializeOwned,
    {
        let name = T::RESOURCE_NAME;
        self.stores.retain(|store| store.name() != name);
        self.stores.push(Arc::new(TypedStore::new(rows)));
    }

    pub fn set_simulate_error(&self, enabled: bool) {
        self.simulate_error.store(enabled, AtomicOrdering::SeqCst);
    }

    pub fn error_flag(&self) -> Arc<AtomicBool> {
        self.simulate_error.clone()
    }

    fn store(&self, resource: &str) -> Result<&Arc<dyn ResourceStore>, DataError> {
        self.stores
            .iter()
            .find(|store| store.name() == resource)
            .ok_or_else(|| DataError::NotFound(resource.to_string()))
    }

    fn check_chaos(&self) -> Result<(), DataError> {
        if self.simulate_error.load(AtomicOrdering::SeqCst) {
            Err(DataError::Custom(
                "Simulated HTTP 500: database transaction conflict".to_string(),
            ))
        } else {
            Ok(())
        }
    }
}

#[async_trait(?Send)]
impl DataProvider for MemoryDataProvider {
    async fn get_list_raw(
        &self,
        resource: &str,
        params: GetListParams,
    ) -> Result<GetListResult<serde_json::Value>, DataError> {
        Ok(self.store(resource)?.list(&params))
    }

    async fn get_one_raw(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<serde_json::Value, DataError> {
        self.store(resource)?
            .get_many(std::slice::from_ref(id))
            .into_iter()
            .next()
            .ok_or_else(|| DataError::NotFound(id.to_string()))
    }

    async fn create_raw(
        &self,
        resource: &str,
        _payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        Err(DataError::Custom(format!(
            "create is not supported by the in-memory provider ({resource})"
        )))
    }

    async fn update_raw(
        &self,
        resource: &str,
        id: &RecordId,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        self.check_chaos()?;
        self.store(resource)?.update(id, payload)
    }

    async fn delete(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        self.check_chaos()?;
        self.store(resource)?.delete(id)
    }

    async fn get_many_raw(
        &self,
        resource: &str,
        ids: &[RecordId],
    ) -> Result<Vec<serde_json::Value>, DataError> {
        Ok(self.store(resource)?.get_many(ids))
    }

    async fn delete_many(
        &self,
        resource: &str,
        request: &BatchDeleteRequest,
    ) -> Result<usize, DataError> {
        self.check_chaos()?;
        self.store(resource)?.batch_delete(request)
    }

    async fn restore_raw(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<serde_json::Value, DataError> {
        self.check_chaos()?;
        self.store(resource)?.restore(id)
    }

    async fn restore_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        self.check_chaos()?;
        self.store(resource)?.restore_many(ids)
    }

    async fn purge(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        self.check_chaos()?;
        self.store(resource)?.purge(id)
    }

    async fn purge_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        self.check_chaos()?;
        self.store(resource)?.purge_many(ids)
    }

    async fn update_many(
        &self,
        resource: &str,
        request: &BatchUpdateRequest,
    ) -> Result<usize, DataError> {
        self.check_chaos()?;
        Ok(self.store(resource)?.batch_update(request))
    }

    async fn aggregate(
        &self,
        resource: &str,
        query: AggregateQuery,
    ) -> Result<AggregateResult, DataError> {
        self.store(resource)?.aggregate(&query)
    }
}

/// Convenience alias used by both binaries.
pub fn shared_provider() -> SharedProvider {
    Arc::new(MemoryDataProvider::new())
}

// <admin:models>

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_expected_volumes() {
        assert_eq!(seed_customers(100).len(), 100);
        assert_eq!(seed_products(10).len(), 10);
        assert_eq!(seed_orders(50).len(), 50);
        assert_eq!(seed_categories().len(), 6 + 24 + 48);
    }

    #[test]
    fn category_tree_is_well_formed() {
        let rows = seed_categories();
        let roots: Vec<_> = rows.iter().filter(|row| row.parent_id.is_none()).collect();
        assert_eq!(roots.len(), 6);

        // Every parent id resolves to a real node.
        for row in &rows {
            if let Some(parent) = row.parent_id {
                assert!(rows.iter().any(|candidate| candidate.id == parent));
            }
        }
    }

    #[test]
    fn columns_are_derived_from_annotations() {
        let columns = Customer::columns();
        assert!(columns
            .iter()
            .any(|column| column.key == "name" && column.searchable));
        assert!(columns
            .iter()
            .any(|column| column.key == "status" && column.is_badge));
        assert_eq!(Customer::RESOURCE_NAME, "customers");
        assert_eq!(Customer::kanban_group_field(), Some("status"));
    }

    #[test]
    fn validation_rules_are_generated() {
        let invalid = Customer {
            id: 1,
            name: "ab".into(),
            email: "not-an-email".into(),
            company: String::new(),
            status: "Active".into(),
            deleted_at: String::new(),
        };
        let errors = Customer::validate_resource(&invalid).unwrap_err();
        assert!(errors.contains_key("name"));
        assert!(errors.contains_key("email"));
        assert!(errors.contains_key("company"));

        let valid = Customer {
            id: 1,
            name: "Ada Lovelace".into(),
            email: "ada@acme.io".into(),
            company: "Acme".into(),
            status: "Active".into(),
            deleted_at: String::new(),
        };
        assert!(Customer::validate_resource(&valid).is_ok());
    }

    #[test]
    fn field_reflection_and_mutation_round_trip() {
        let mut customer = Customer::default();
        assert!(customer.set_field_value("name", "Grace Hopper"));
        assert_eq!(customer.field_value("name"), "Grace Hopper");
        assert!(!customer.set_field_value("does_not_exist", "x"));
        assert!(customer.set_field_value("name", "still fine"));
    }

    #[test]
    fn kanban_metadata_is_available() {
        let fields = Customer::editable_select_fields();
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].key, "status");
        assert_eq!(fields[0].options.len(), 3);
        assert_eq!(Order::kanban_sum_field(), Some("total_amount"));
    }

    #[test]
    fn order_calendar_field_is_editable() {
        assert_eq!(Order::calendar_field(), Some("placed_on"));
        assert_eq!(Customer::calendar_field(), None);
        let column = Order::columns()
            .into_iter()
            .find(|col| col.key == "placed_on")
            .expect("orders exposes placed_on column");
        assert!(!column.readonly);

        let mut order = Order::default();
        assert!(order.set_field_value("placed_on", "2026-12-20"));
        assert_eq!(order.field_value("placed_on"), "2026-12-20");
    }

    #[test]
    fn provider_lists_searches_and_sorts() {
        use admin_core::{DataProviderExt, GetListParams, Sort};

        let provider = MemoryDataProvider::demo_light();

        let page = futures::executor::block_on(
            provider.get_list::<Customer>(
                "customers",
                GetListParams::new(1, 5)
                    .with_search("Wayne")
                    .with_sort(Some(Sort::desc("id"))),
            ),
        )
        .unwrap();

        assert!(!page.data.is_empty());
        assert!(page.total > 0);
        assert!(page.data.iter().all(|row| row.company.contains("Wayne")));
        assert!(page.data.windows(2).all(|pair| pair[0].id >= pair[1].id));
    }

    #[test]
    fn provider_updates_and_batches() {
        use admin_core::{BatchUpdateRequest, DataProviderExt};

        let provider = MemoryDataProvider::demo_light();

        let mut customer = futures::executor::block_on(
            provider.get_one::<Customer>("customers", &RecordId::Number(1)),
        )
        .unwrap();
        customer.name = "Renamed".into();

        let updated = futures::executor::block_on(provider.update::<Customer>(
            "customers",
            &RecordId::Number(1),
            &customer,
        ))
        .unwrap();
        assert_eq!(updated.name, "Renamed");

        let request = BatchUpdateRequest::new(
            vec![RecordId::Number(2), RecordId::Number(3)],
            "status",
            "Archived",
        );
        let changed =
            futures::executor::block_on(provider.update_many("customers", &request)).unwrap();
        assert_eq!(changed, 2);
    }

    #[test]
    fn chaos_flag_rolls_back_writes() {
        use admin_core::{DataProviderExt, Sort};

        let provider = MemoryDataProvider::demo_light();
        provider.set_simulate_error(true);

        let update = futures::executor::block_on(provider.update::<Customer>(
            "customers",
            &RecordId::Number(1),
            &Customer {
                id: 1,
                name: "Chaos".into(),
                email: "chaos@acme.io".into(),
                company: "Acme Corp".into(),
                status: "Active".into(),
                deleted_at: String::new(),
            },
        ));
        assert!(update.is_err());

        // Reads still work while writes fail.
        let page = futures::executor::block_on(provider.get_list::<Customer>(
            "customers",
            admin_core::GetListParams::default().with_sort(Some(Sort::asc("id"))),
        ));
        assert!(page.is_ok());
    }

    #[test]
    fn provider_rejects_unknown_resources() {
        use admin_core::DataProviderExt;

        let provider = MemoryDataProvider::demo_light();
        let result = futures::executor::block_on(
            provider.get_list::<Customer>("unknown", admin_core::GetListParams::default()),
        );
        assert!(result.is_err());
    }

    #[test]
    fn get_many_reference_filters_before_pagination() {
        use admin_core::{DataProviderExt, GetListParams, RecordId};

        // demo_light seeds 5_000 orders whose customer cycles through
        // `Customer 000001..001000`, so customer 000001 owns exactly five
        // (order indices 1000, 2000, 3000, 4000 and 5000).
        let provider = MemoryDataProvider::demo_light();

        let page = futures::executor::block_on(provider.get_many_reference::<Order>(
            "orders",
            "customer_name",
            &RecordId::String("Customer 000001".into()),
            GetListParams::new(1, 2),
        ))
        .expect("reference page");

        // The filter ran before pagination: the total counts every matching
        // child (5), while only the requested page size comes back (2).
        assert_eq!(
            page.total, 5,
            "total must be the pre-pagination match count"
        );
        assert_eq!(page.data.len(), 2);
        assert!(page
            .data
            .iter()
            .all(|order| order.customer_name == "Customer 000001"));

        // Page 2 still belongs to the same parent — no post-filtered leftovers.
        let second = futures::executor::block_on(provider.get_many_reference::<Order>(
            "orders",
            "customer_name",
            &RecordId::String("Customer 000001".into()),
            GetListParams::new(2, 2),
        ))
        .expect("second reference page");
        assert_eq!(second.total, 5);
        assert_eq!(second.data.len(), 2);
        assert!(second
            .data
            .iter()
            .all(|order| order.customer_name == "Customer 000001"));

        // A parent with no children reports an honest empty total.
        let none = futures::executor::block_on(provider.get_many_reference::<Order>(
            "orders",
            "customer_name",
            &RecordId::String("Nobody".into()),
            GetListParams::new(1, 10),
        ))
        .expect("empty reference page");
        assert_eq!(none.total, 0);
        assert!(none.data.is_empty());
    }

    #[test]
    fn get_many_reference_links_by_stable_customer_id() {
        use admin_core::{DataProviderExt, GetListParams, RecordId};

        let provider = MemoryDataProvider::demo_light();
        // `customer_id` is the stable FK the demo's reference field uses;
        // customer 1 owns the same five orders as `Customer 000001`.
        let page = futures::executor::block_on(provider.get_many_reference::<Order>(
            "orders",
            "customer_id",
            &RecordId::String("1".into()),
            GetListParams::new(1, 10),
        ))
        .expect("reference page");

        assert_eq!(page.total, 5);
        assert!(page.data.iter().all(|order| order.customer_id == 1));
    }

    #[test]
    fn crm_resources_enable_soft_delete_and_hide_deleted_at_column() {
        use admin_core::trash::TrashFilter;
        use admin_core::DataProviderExt;

        assert!(Customer::supports_soft_delete());
        assert!(Product::supports_soft_delete());
        assert!(Order::supports_soft_delete());
        assert!(Category::supports_soft_delete());
        assert!(!Customer::columns().iter().any(|c| c.key == "deleted_at"));

        let mut provider = MemoryDataProvider::default();
        provider.register(seed_customers(3));

        let serialized = serde_json::to_value(&seed_customers(1)[0]).unwrap();
        assert!(
            serialized.get("deleted_at").is_some(),
            "deleted_at must be serialized even when empty so PUT merges can clear it"
        );

        futures::executor::block_on(async {
            provider
                .delete("customers", &RecordId::Number(1))
                .await
                .unwrap();
            let active = provider
                .get_list::<Customer>("customers", GetListParams::new(1, 10))
                .await
                .unwrap();
            assert_eq!(active.total, 2);

            let trashed = provider
                .get_list::<Customer>(
                    "customers",
                    GetListParams::new(1, 10).with_trash(TrashFilter::DeletedOnly),
                )
                .await
                .unwrap();
            assert_eq!(trashed.total, 1);
            assert_eq!(trashed.data[0].id, 1);

            let restored = provider
                .restore::<Customer>("customers", &RecordId::Number(1))
                .await
                .unwrap();
            assert!(restored.deleted_at.is_empty());

            assert!(matches!(
                provider.purge("customers", &RecordId::Number(1)).await,
                Err(DataError::Conflict(_))
            ));

            assert_eq!(
                provider
                    .delete_many(
                        "customers",
                        &BatchDeleteRequest::new(vec![RecordId::Number(2), RecordId::Number(3)]),
                    )
                    .await
                    .unwrap(),
                2
            );
            assert_eq!(
                provider
                    .purge_many(
                        "customers",
                        &[
                            RecordId::Number(2),
                            RecordId::Number(2),
                            RecordId::Number(1)
                        ],
                    )
                    .await
                    .unwrap(),
                1
            );
            provider
                .purge("customers", &RecordId::Number(3))
                .await
                .unwrap();
            assert_eq!(
                provider
                    .get_list::<Customer>(
                        "customers",
                        GetListParams::new(1, 10).with_trash(TrashFilter::All),
                    )
                    .await
                    .unwrap()
                    .total,
                1
            );
        });
    }

    #[test]
    fn memory_provider_aggregates_active_rows_and_respects_soft_delete() {
        use admin_core::TimeBucket;

        let provider = MemoryDataProvider::demo_light();
        futures::executor::block_on(async {
            let orders = provider
                .aggregate(
                    "orders",
                    AggregateQuery::default()
                        .with_group_by("status")
                        .with_time_series("placed_on", TimeBucket::Month)
                        .with_sum_field("total_amount")
                        .with_limit(12),
                )
                .await
                .unwrap();
            assert_eq!(orders.total, 5_000);
            assert_eq!(orders.sum_count, 5_000);
            assert!(orders.sum.unwrap() > 0.0);
            assert_eq!(orders.series.len(), 12);
            let grouped_sum: u64 = orders.groups.iter().map(|g| g.count).sum();
            assert_eq!(grouped_sum, 5_000);

            provider
                .delete("orders", &RecordId::Number(500_001))
                .await
                .unwrap();
            let after = provider
                .aggregate("orders", AggregateQuery::default())
                .await
                .unwrap();
            assert_eq!(after.total, 4_999);
        });
    }
}
