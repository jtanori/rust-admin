//! `/api/_admin/connections` — database connection control plane.
//!
//! Every "test" performs a real round trip and every "activate" genuinely swaps
//! the storage backend used by the CRUD handlers.

use crate::auth::AuthGuard;
use crate::switch::ErasedSwitch;
use admin_core::config::{ConnectionStatus, DatabaseConnectionProfile, DatabaseDriver};
use admin_core::Role;
use admin_db::ConnectionRegistry;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use std::sync::Arc;
use tokio::sync::{broadcast, Mutex, RwLock};

#[derive(Clone)]
pub struct ConnectionsState {
    pub auth: AuthGuard,
    pub registry: ConnectionRegistry,
    pub switches: Arc<Vec<Arc<dyn ErasedSwitch>>>,
    /// Serializes backend activation against setup seeding.
    pub switch_lock: Arc<Mutex<()>>,
    /// Router-wide committed profile revision shared with every resource's
    /// `ResourceState` and emitted as `x-admin-profile-generation`.
    pub profile_revision: Arc<RwLock<String>>,
    /// Router-scoped invalidation channel observed only by this router's SSE
    /// endpoint (never cross-delivered to other routers in the same process).
    pub router_events: broadcast::Sender<crate::RouterEvent>,
}

fn require_admin(
    state: &ConnectionsState,
    headers: &HeaderMap,
) -> Result<(), (StatusCode, String)> {
    if !state.auth.is_session_mode() {
        return Ok(());
    }
    match state.auth.role(headers) {
        Some(Role::Admin) => Ok(()),
        Some(_) => Err((
            StatusCode::FORBIDDEN,
            "only administrators can manage database connections".to_string(),
        )),
        None => Err((
            StatusCode::UNAUTHORIZED,
            "sign in as an administrator first".to_string(),
        )),
    }
}

pub fn connections_router(state: ConnectionsState) -> Router {
    Router::new()
        .route(
            "/api/_admin/connections",
            get(list_connections).post(add_connection),
        )
        .route("/api/_admin/connections/:id/test", post(test_connection))
        .route(
            "/api/_admin/connections/:id/activate",
            post(activate_connection),
        )
        .with_state(state)
}

async fn list_connections(
    State(state): State<ConnectionsState>,
    headers: HeaderMap,
) -> Result<Json<Vec<DatabaseConnectionProfile>>, (StatusCode, String)> {
    require_admin(&state, &headers)?;
    Ok(Json(state.registry.list_redacted().await))
}

#[derive(Debug, Deserialize)]
pub struct AddConnectionBody {
    pub name: String,
    /// Driver key: memory | postgres | sqlite | mongodb | firestore | supabase
    pub driver: String,
    pub connection_uri: String,
    #[serde(default)]
    pub database_name: String,
    #[serde(default)]
    pub max_pool_size: Option<u32>,
    #[serde(default)]
    pub auth_token: Option<String>,
}

async fn add_connection(
    State(state): State<ConnectionsState>,
    headers: HeaderMap,
    Json(body): Json<AddConnectionBody>,
) -> Result<(StatusCode, Json<DatabaseConnectionProfile>), (StatusCode, String)> {
    require_admin(&state, &headers)?;
    let Some(driver) = DatabaseDriver::from_key(&body.driver) else {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("unknown database driver '{}'", body.driver),
        ));
    };

    let profile = DatabaseConnectionProfile::new(
        String::new(), // let the registry allocate an id
        body.name,
        driver,
        body.connection_uri,
    )
    .with_database(body.database_name)
    .with_pool_size(body.max_pool_size.unwrap_or(16))
    .with_token(body.auth_token.filter(|token| !token.trim().is_empty()));

    let saved = state
        .registry
        .add(profile)
        .await
        .map_err(|error| (StatusCode::BAD_REQUEST, error))?;

    Ok((StatusCode::CREATED, Json(saved.redacted())))
}

async fn test_connection(
    State(state): State<ConnectionsState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<DatabaseConnectionProfile>, (StatusCode, String)> {
    require_admin(&state, &headers)?;
    let profile = state.registry.get(&id).await.ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            format!("connection '{id}' not found"),
        )
    })?;

    if profile.driver == DatabaseDriver::InMemory {
        // The in-memory driver has no URI to dial: verify that every live
        // backend answers a health check and report the real row total.
        let mut record_count = 0u64;
        let mut latency_ms = 0u64;
        for switch in state.switches.iter() {
            match switch.health().await {
                ConnectionStatus::Connected {
                    latency_ms: latency,
                    record_count: rows,
                } => {
                    record_count += rows;
                    latency_ms = latency_ms.max(latency);
                }
                ConnectionStatus::Error(message) => {
                    state
                        .registry
                        .set_status(&id, ConnectionStatus::Error(message.clone()))
                        .await;
                    return Err((StatusCode::BAD_GATEWAY, message));
                }
                ConnectionStatus::Disconnected => {
                    let message = "in-memory backend is not responding".to_string();
                    state
                        .registry
                        .set_status(&id, ConnectionStatus::Error(message.clone()))
                        .await;
                    return Err((StatusCode::BAD_GATEWAY, message));
                }
            }
        }
        state
            .registry
            .set_status(
                &id,
                ConnectionStatus::Connected {
                    latency_ms,
                    record_count,
                },
            )
            .await;
    } else {
        state
            .registry
            .test_profile(&id)
            .await
            .map_err(|error| (StatusCode::BAD_GATEWAY, error))?;
    }

    Ok(Json(
        state
            .registry
            .get(&id)
            .await
            .map(|profile| profile.redacted())
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("connection '{id}' not found"),
                )
            })?,
    ))
}

async fn activate_connection(
    State(state): State<ConnectionsState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Vec<DatabaseConnectionProfile>>, (StatusCode, String)> {
    require_admin(&state, &headers)?;
    let switch_guard = state.switch_lock.clone().lock_owned().await;
    let profile = state.registry.get(&id).await.ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            format!("connection '{id}' not found"),
        )
    })?;

    if !profile.driver.has_storage_adapter() {
        let message = format!(
            "no storage adapter is implemented for {}",
            profile.driver.label()
        );
        state
            .registry
            .set_status(&id, ConnectionStatus::Error(message.clone()))
            .await;
        return Err((StatusCode::BAD_REQUEST, message));
    }

    // Prepare and health-check every resource's candidate backend before
    // taking the profile revision write lock. If any resource fails, all staged
    // backends are dropped without mutating a single live switch — concurrent
    // readers can never observe a partial or rolled-back activation.
    let mut prepared = Vec::with_capacity(state.switches.len());
    let mut total_rows = 0u64;
    let mut max_latency = 0u64;

    for switch in state.switches.iter() {
        match switch
            .prepare(
                profile.driver,
                &profile.connection_uri,
                profile.max_pool_size,
            )
            .await
        {
            Ok((staged, status)) => {
                if let ConnectionStatus::Connected {
                    latency_ms,
                    record_count,
                } = status
                {
                    total_rows += record_count;
                    max_latency = max_latency.max(latency_ms);
                }
                prepared.push(staged);
            }
            Err(error) => {
                state
                    .registry
                    .set_status(&id, ConnectionStatus::Error(error.clone()))
                    .await;
                return Err((StatusCode::BAD_REQUEST, error));
            }
        }
    }

    // Run the entire commit phase inside a detached-on-drop `tokio::spawn`
    // task while still holding `switch_guard` so an HTTP client disconnect
    // mid-swap cannot cancel the loop and leave resources split across two
    // profiles under the previous profile token.
    tokio::spawn(async move {
        let _switch_guard = switch_guard;
        {
            let mut profile_rev = state.profile_revision.write().await;
            let mut snapshots = Vec::with_capacity(state.switches.len());
            for switch in state.switches.iter() {
                snapshots.push(switch.snapshot().await);
            }

            let mut commit_failure: Option<String> = None;
            for (switch, staged) in state.switches.iter().zip(prepared) {
                if let Err(error) = switch.restore(staged).await {
                    commit_failure = Some(error);
                    break;
                }
            }

            if let Some(error) = commit_failure {
                for (switch, snapshot) in state.switches.iter().zip(snapshots) {
                    if let Err(restore_error) = switch.restore(snapshot).await {
                        eprintln!("rollback: could not restore previous backend: {restore_error}");
                    }
                }
                drop(profile_rev);
                state
                    .registry
                    .set_status(&id, ConnectionStatus::Error(error.clone()))
                    .await;
                return Err((StatusCode::BAD_REQUEST, error));
            }

            *profile_rev = crate::switch::next_generation_token();
        }

        state
            .registry
            .set_active(&id)
            .await
            .map_err(|error| (StatusCode::BAD_REQUEST, error))?;
        state
            .registry
            .set_status(
                &id,
                ConnectionStatus::Connected {
                    latency_ms: max_latency,
                    record_count: total_rows,
                },
            )
            .await;

        let _ = state
            .router_events
            .send(crate::RouterEvent::ProfileActivated);

        Ok(Json(state.registry.list_redacted().await))
    })
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("profile activation commit task failed: {error}"),
        )
    })?
}
