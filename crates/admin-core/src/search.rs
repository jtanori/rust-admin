//! Federated search provider contract and types.
use crate::RecordId;
use crate::Role;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// A single search result from any resource.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SearchResult {
    /// Unique identifier of the record.
    pub id: RecordId,
    /// Resource name (e.g., "customers", "orders").
    pub resource: String,
    /// Human-readable resource label (e.g., "Customers", "Orders").
    pub resource_label: Option<String>,
    /// Title/primary display text for the result.
    pub title: String,
    /// Optional description/snippet.
    pub description: Option<String>,
    /// Optional URL to navigate to the record.
    pub url: Option<String>,
    /// Optional relevance score (higher = more relevant).
    pub score: Option<f64>,
}

/// Request parameters for federated search.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct SearchRequest {
    /// Search query string.
    pub query: String,
    /// Optional list of resources to search. If None, search all available resources.
    pub resources: Option<Vec<String>>,
    /// Maximum number of results to return. Defaults to 20.
    pub limit: Option<usize>,
}

/// Caller context for authorization.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchCaller {
    /// Role of the caller.
    pub role: Role,
    /// Optional subject identifier (user ID, service name, etc.).
    pub subject: Option<String>,
}

/// Error types for search operations.
#[derive(Clone, Debug, thiserror::Error, Serialize, Deserialize)]
pub enum SearchError {
    #[error("search provider not configured")]
    NotConfigured,
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("search provider error: {0}")]
    Provider(String),
    #[error("timeout")]
    Timeout,
    #[error("rate limited")]
    RateLimited,
    #[error("upstream error: {0}")]
    Upstream(String),
}

/// Object-safe search provider trait.
///
/// Implementations should be thread-safe and support concurrent searches.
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

/// Type-erased search provider for use in contexts.
pub type SharedSearchProvider = Arc<dyn SearchProvider + Send + Sync>;

/// Groups search results by resource for display.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchGroup {
    /// Resource name.
    pub resource: String,
    /// Human-readable resource label.
    pub resource_label: String,
    /// Results for this resource.
    pub results: Vec<SearchResult>,
}

/// Groups search results by resource.
pub fn group_search_results(
    results: Vec<SearchResult>,
    resource_labels: &std::collections::HashMap<String, String>,
) -> Vec<SearchGroup> {
    use std::collections::HashMap;

    let mut groups: HashMap<String, SearchGroup> = HashMap::new();

    for result in results {
        let label = resource_labels
            .get(&result.resource)
            .cloned()
            .unwrap_or_else(|| {
                result
                    .resource_label
                    .clone()
                    .unwrap_or_else(|| result.resource.clone())
            });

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

    // Sort groups by resource name for deterministic order
    let mut groups: Vec<SearchGroup> = groups.into_values().collect();
    groups.sort_by(|a, b| a.resource.cmp(&b.resource));

    groups
}

/// Filters search results by RBAC permissions.
pub fn filter_search_results(
    results: Vec<SearchResult>,
    caller: &SearchCaller,
) -> Vec<SearchResult> {
    results
        .into_iter()
        .filter(|_result| {
            // Check list permission on the resource (using can_read for list access)
            caller.role.can_read()
        })
        .collect()
}
