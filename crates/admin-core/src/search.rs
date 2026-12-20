//! Federated cross-resource search contracts.
//!
//! Search providers implement [`SearchProvider`] and return normalized
//! [`SearchResult`] rows. Authorization is enforced by the server endpoint
//! through [`SearchAccessPolicy`] before results reach the browser; the UI may
//! filter for display convenience but is never the security boundary.

use crate::{RecordId, Role};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Default maximum number of results returned by a federated search.
pub const DEFAULT_SEARCH_LIMIT: usize = 20;

/// Hard upper bound applied to every search request.
pub const MAX_SEARCH_LIMIT: usize = 100;

/// A single search result from any resource.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SearchResult {
    /// Unique identifier of the record.
    pub id: RecordId,
    /// Resource name (e.g. `"customers"`, `"orders"`).
    pub resource: String,
    /// Human-readable resource label (e.g. `"Customers"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_label: Option<String>,
    /// Title/primary display text for the result.
    pub title: String,
    /// Optional description/snippet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional URL/path to navigate to the record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Optional relevance score (higher = more relevant).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
}

/// Request parameters for federated search.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct SearchRequest {
    /// Search query string.
    #[serde(default)]
    pub query: String,
    /// Optional list of resources to search. If `None`, search all available
    /// resources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<Vec<String>>,
    /// Maximum number of results to return. Defaults to
    /// [`DEFAULT_SEARCH_LIMIT`] and is clamped to [`MAX_SEARCH_LIMIT`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl SearchRequest {
    /// Creates a request for `query` with default resources and limit.
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            resources: None,
            limit: None,
        }
    }

    /// Restricts the search to a list of resources.
    pub fn with_resources<I, S>(mut self, resources: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let resources: Vec<String> = resources
            .into_iter()
            .map(Into::into)
            .map(|resource| resource.trim().to_string())
            .filter(|resource| !resource.is_empty())
            .collect();
        self.resources = (!resources.is_empty()).then_some(resources);
        self
    }

    /// Sets the requested result limit (clamped when executed).
    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }

    /// The effective limit after defaulting and clamping to
    /// `1..=MAX_SEARCH_LIMIT`.
    pub fn effective_limit(&self) -> usize {
        self.limit
            .unwrap_or(DEFAULT_SEARCH_LIMIT)
            .clamp(1, MAX_SEARCH_LIMIT)
    }

    /// Deduplicated, trimmed resource filter. Empty filters become `None`.
    pub fn normalized_resources(&self) -> Option<Vec<String>> {
        let resources = self.resources.as_ref()?;
        let mut seen = HashSet::new();
        let normalized: Vec<String> = resources
            .iter()
            .map(|resource| resource.trim().to_string())
            .filter(|resource| !resource.is_empty() && seen.insert(resource.clone()))
            .collect();
        (!normalized.is_empty()).then_some(normalized)
    }

    /// Returns a copy with the limit clamped and resources normalized, ready
    /// to hand to a provider.
    pub fn normalized(mut self) -> Self {
        self.resources = self.normalized_resources();
        self.limit = Some(self.effective_limit());
        self
    }
}

/// Caller context for authorization.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchCaller {
    /// Role of the caller (from the verified session or trusted dev header).
    pub role: Role,
    /// Optional subject identifier (user ID, service name, etc.).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

/// Error categories for search operations.
///
/// Messages are sanitized for client consumption: they never contain API keys,
/// raw upstream payloads, or internal stack traces.
#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchError {
    /// No search provider is configured.
    #[error("search provider not configured")]
    NotConfigured,
    /// The caller is not authorized to run this search.
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    /// Invalid request parameters.
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    /// Search provider failed internally.
    #[error("search provider error: {0}")]
    Provider(String),
    /// The search timed out.
    #[error("timeout")]
    Timeout,
    /// The search was rate limited.
    #[error("rate limited")]
    RateLimited,
    /// An upstream search engine failed.
    #[error("upstream error: {0}")]
    Upstream(String),
}

/// Object-safe federated search provider contract.
///
/// On `wasm32` the future is `?Send` so browser adapters can await
/// `gloo-net` / `JsFuture` directly; native server providers must be
/// thread-safe (`Send + Sync`) and awaitable from Axum handlers.
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait SearchProvider: Send + Sync {
    /// Performs a federated search across configured resources.
    async fn search(
        &self,
        request: SearchRequest,
        caller: SearchCaller,
    ) -> Result<Vec<SearchResult>, SearchError>;
}

/// Type-erased search provider for use in router state and Leptos context.
pub type SharedSearchProvider = Arc<dyn SearchProvider + Send + Sync>;

/// Per-resource/record authorization policy for search results.
///
/// Implement this on the server to restrict which resources and concrete
/// record IDs a caller may see. The endpoint applies it to every provider
/// result before serializing the response.
pub trait SearchAccessPolicy: Send + Sync + 'static {
    /// May `caller` list (read) records of `resource`?
    fn can_list_resource(&self, caller: &SearchCaller, resource: &str) -> bool;

    /// May `caller` show the specific record? Defaults to the resource check.
    fn can_show_record(&self, caller: &SearchCaller, resource: &str, id: &RecordId) -> bool {
        let _ = id;
        self.can_list_resource(caller, resource)
    }
}

/// Default role-based search policy.
///
/// Mirrors the framework default that every role may read (`Role::can_read`),
/// while allowing hosts to deny specific resources or record IDs per role.
/// For attribute-based or dynamic rules implement [`SearchAccessPolicy`]
/// directly.
#[derive(Clone, Debug, Default)]
pub struct RoleSearchPolicy {
    denied_resources: HashMap<Role, HashSet<String>>,
    denied_records: HashMap<Role, HashSet<(String, RecordId)>>,
}

impl RoleSearchPolicy {
    /// Creates a policy that allows every role to read all resources.
    pub fn new() -> Self {
        Self::default()
    }

    /// Denies `resource` to `role` for search/list/show.
    pub fn deny_resource(mut self, role: Role, resource: impl Into<String>) -> Self {
        self.denied_resources
            .entry(role)
            .or_default()
            .insert(resource.into());
        self
    }

    /// Denies a single `(resource, id)` record to `role`.
    pub fn deny_record(mut self, role: Role, resource: impl Into<String>, id: RecordId) -> Self {
        let resource = resource.into();
        self.denied_records
            .entry(role)
            .or_default()
            .insert((resource, id));
        self
    }
}

impl SearchAccessPolicy for RoleSearchPolicy {
    fn can_list_resource(&self, caller: &SearchCaller, resource: &str) -> bool {
        if !caller.role.can_read() {
            return false;
        }
        !self
            .denied_resources
            .get(&caller.role)
            .is_some_and(|denied| denied.contains(resource))
    }

    fn can_show_record(&self, caller: &SearchCaller, resource: &str, id: &RecordId) -> bool {
        if !self.can_list_resource(caller, resource) {
            return false;
        }
        !self
            .denied_records
            .get(&caller.role)
            .is_some_and(|denied| denied.contains(&(resource.to_string(), id.clone())))
    }
}

/// Filters results through `policy` for both resource list access and
/// concrete record show access.
pub fn filter_search_results(
    results: Vec<SearchResult>,
    caller: &SearchCaller,
    policy: &dyn SearchAccessPolicy,
) -> Vec<SearchResult> {
    results
        .into_iter()
        .filter(|result| {
            policy.can_list_resource(caller, &result.resource)
                && policy.can_show_record(caller, &result.resource, &result.id)
        })
        .collect()
}

/// Groups results by resource for display.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SearchGroup {
    /// Resource name.
    pub resource: String,
    /// Human-readable resource label.
    pub resource_label: String,
    /// Results for this resource.
    pub results: Vec<SearchResult>,
}

/// Groups search results by resource in deterministic alphabetical resource
/// order, preserving the provider's ordering within each group.
///
/// Labels are taken from `resource_labels`, then the result's own
/// `resource_label`, then the resource name.
pub fn group_search_results(
    results: Vec<SearchResult>,
    resource_labels: &HashMap<String, String>,
) -> Vec<SearchGroup> {
    let mut groups: std::collections::BTreeMap<String, SearchGroup> =
        std::collections::BTreeMap::new();

    for result in results {
        let label = resource_labels
            .get(&result.resource)
            .cloned()
            .or_else(|| result.resource_label.clone())
            .unwrap_or_else(|| result.resource.clone());

        groups
            .entry(result.resource.clone())
            .or_insert_with(|| SearchGroup {
                resource: result.resource.clone(),
                resource_label: label,
                results: Vec::new(),
            })
            .results
            .push(result);
    }

    groups.into_values().collect()
}

/// Groups at most `limit` results (in provider order) by resource.
pub fn group_search_results_limited(
    results: Vec<SearchResult>,
    resource_labels: &HashMap<String, String>,
    limit: usize,
) -> Vec<SearchGroup> {
    group_search_results(results.into_iter().take(limit).collect(), resource_labels)
}

/// Flattens groups back into a single result list in display order.
pub fn flatten_search_groups(groups: &[SearchGroup]) -> Vec<SearchResult> {
    groups
        .iter()
        .flat_map(|group| group.results.iter().cloned())
        .collect()
}

#[derive(Clone, Debug)]
struct IndexedEntry {
    result: SearchResult,
    haystack: String,
}

/// Simple in-memory search provider over pre-indexed results.
///
/// Useful for tests, examples, and small datasets. Matching is a
/// case-insensitive substring search over title, description, resource, ID,
/// and resource label. Results are returned in insertion order.
#[derive(Clone, Debug, Default)]
pub struct InMemorySearchProvider {
    entries: Vec<IndexedEntry>,
    labels: HashMap<String, String>,
}

impl InMemorySearchProvider {
    /// Creates an empty in-memory provider.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a display label for a resource.
    pub fn with_resource_label(
        mut self,
        resource: impl Into<String>,
        label: impl Into<String>,
    ) -> Self {
        self.labels.insert(resource.into(), label.into());
        self
    }

    /// Adds a result to the index.
    pub fn with_result(mut self, mut result: SearchResult) -> Self {
        if result.resource_label.is_none() {
            result.resource_label = self.labels.get(&result.resource).cloned();
        }
        let mut haystack = format!(
            "{} {} {} {}",
            result.title,
            result.resource,
            result.id,
            result.description.as_deref().unwrap_or_default()
        );
        if let Some(label) = &result.resource_label {
            haystack.push(' ');
            haystack.push_str(label);
        }
        self.entries.push(IndexedEntry {
            result,
            haystack: haystack.to_lowercase(),
        });
        self
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl SearchProvider for InMemorySearchProvider {
    async fn search(
        &self,
        request: SearchRequest,
        _caller: SearchCaller,
    ) -> Result<Vec<SearchResult>, SearchError> {
        let needle = request.query.trim().to_lowercase();
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let resources = request.normalized_resources();
        let limit = request.effective_limit();
        let mut results = Vec::new();
        for entry in &self.entries {
            if let Some(resources) = &resources {
                if !resources
                    .iter()
                    .any(|resource| resource == &entry.result.resource)
                {
                    continue;
                }
            }
            if entry.haystack.contains(&needle) {
                results.push(entry.result.clone());
                if results.len() >= limit {
                    break;
                }
            }
        }
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(resource: &str, id: u64, title: &str) -> SearchResult {
        SearchResult {
            id: RecordId::Number(id),
            resource: resource.to_string(),
            resource_label: None,
            title: title.to_string(),
            description: None,
            url: None,
            score: None,
        }
    }

    fn caller(role: Role) -> SearchCaller {
        SearchCaller {
            role,
            subject: Some("user-1".to_string()),
        }
    }

    #[test]
    fn request_defaults_and_clamping() {
        let mut request = SearchRequest::default();
        assert_eq!(request.effective_limit(), DEFAULT_SEARCH_LIMIT);
        assert_eq!(request.normalized_resources(), None);

        request.limit = Some(0);
        assert_eq!(request.effective_limit(), 1);
        request.limit = Some(10_000);
        assert_eq!(request.effective_limit(), MAX_SEARCH_LIMIT);

        let normalized = SearchRequest {
            query: "acme".into(),
            resources: Some(vec![
                " customers ".into(),
                "orders".into(),
                "customers".into(),
                "".into(),
            ]),
            limit: Some(500),
        }
        .normalized();
        assert_eq!(
            normalized.resources,
            Some(vec!["customers".to_string(), "orders".to_string()])
        );
        assert_eq!(normalized.limit, Some(MAX_SEARCH_LIMIT));
    }

    #[test]
    fn serde_shape_for_results_and_requests() {
        let value = serde_json::to_value(SearchResult {
            id: RecordId::Number(42),
            resource: "customers".into(),
            resource_label: Some("Customers".into()),
            title: "Acme".into(),
            description: None,
            url: Some("/customers/42".into()),
            score: Some(0.9),
        })
        .unwrap();
        assert_eq!(value["id"], 42);
        assert_eq!(value["resource"], "customers");
        assert_eq!(value["title"], "Acme");
        assert_eq!(value["url"], "/customers/42");
        assert!(value.get("description").is_none());

        let request: SearchRequest = serde_json::from_str(r#"{"query":"acme"}"#).unwrap();
        assert_eq!(request.query, "acme");
        assert_eq!(request.resources, None);
        assert_eq!(request.limit, None);
    }

    #[test]
    fn grouping_is_deterministic_and_preserves_order() {
        let mut labels = HashMap::new();
        labels.insert("orders".to_string(), "Orders".to_string());
        let results = vec![
            result("orders", 2, "Order 2"),
            result("customers", 1, "Customer 1"),
            result("orders", 1, "Order 1"),
            result("customers", 3, "Customer 3"),
        ];

        let groups = group_search_results(results.clone(), &labels);
        assert_eq!(
            groups
                .iter()
                .map(|group| (group.resource.as_str(), group.resource_label.as_str()))
                .collect::<Vec<_>>(),
            vec![("customers", "customers"), ("orders", "Orders")]
        );
        assert_eq!(
            groups[0]
                .results
                .iter()
                .map(|r| r.id.clone())
                .collect::<Vec<_>>(),
            vec![RecordId::Number(1), RecordId::Number(3)]
        );
        assert_eq!(
            groups[1]
                .results
                .iter()
                .map(|r| r.title.as_str())
                .collect::<Vec<_>>(),
            vec!["Order 2", "Order 1"]
        );

        let limited = group_search_results_limited(results.clone(), &labels, 2);
        assert_eq!(
            flatten_search_groups(&limited)
                .iter()
                .map(|r| r.id.clone())
                .collect::<Vec<_>>(),
            vec![RecordId::Number(1), RecordId::Number(2)]
        );
        assert!(group_search_results(Vec::new(), &labels).is_empty());
        assert!(group_search_results_limited(results, &labels, 0).is_empty());
    }

    #[test]
    fn permission_filter_checks_resource_and_record_per_role() {
        let policy = RoleSearchPolicy::new()
            .deny_resource(Role::Viewer, "orders")
            .deny_record(Role::Editor, "customers", RecordId::Number(2));
        let results = vec![
            result("customers", 1, "Customer 1"),
            result("customers", 2, "Customer 2"),
            result("orders", 10, "Order 10"),
        ];

        let admin: Vec<_> = filter_search_results(results.clone(), &caller(Role::Admin), &policy)
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(admin.len(), 3);

        let editor: Vec<_> = filter_search_results(results.clone(), &caller(Role::Editor), &policy)
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(editor, vec![RecordId::Number(1), RecordId::Number(10)]);

        let viewer: Vec<_> = filter_search_results(results, &caller(Role::Viewer), &policy)
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(viewer, vec![RecordId::Number(1), RecordId::Number(2)]);
    }

    #[test]
    fn in_memory_provider_matches_query_resources_and_limit() {
        use std::future::Future;
        use std::task::{Context, Poll, Waker};

        let provider = InMemorySearchProvider::new()
            .with_resource_label("customers", "Customers")
            .with_result(result("customers", 1, "Acme Corporation"))
            .with_result(result("orders", 2, "Acme Order"))
            .with_result(result("customers", 3, "Globex"));

        let block_on = |future: std::pin::Pin<Box<dyn Future<Output = _> + '_>>| {
            let mut future = future;
            let mut cx = Context::from_waker(Waker::noop());
            match future.as_mut().poll(&mut cx) {
                Poll::Ready(value) => value,
                Poll::Pending => panic!("in-memory search should resolve immediately"),
            }
        };

        let all = block_on(Box::pin(
            provider.search(SearchRequest::new("ACME"), caller(Role::Viewer)),
        ))
        .unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].resource_label.as_deref(), Some("Customers"));

        let limited = block_on(Box::pin(
            provider.search(
                SearchRequest::new("acme")
                    .with_resources(["orders"])
                    .with_limit(1),
                caller(Role::Viewer),
            ),
        ))
        .unwrap();
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].id, RecordId::Number(2));

        let empty = block_on(Box::pin(
            provider.search(SearchRequest::new("   "), caller(Role::Viewer)),
        ))
        .unwrap();
        assert!(empty.is_empty());
    }
}
