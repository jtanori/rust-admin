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
use tokio::sync::Mutex;

#[derive(Clone)]
pub struct ConnectionsState {
    pub auth: AuthGuard,
    pub registry: ConnectionRegistry,
    pub switches: Arc<Vec<Arc<dyn ErasedSwitch>>>,
    /// Serializes backend activation against setup seeding.
    pub switch_lock: Arc<Mutex<()>>,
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
    let _guard = state.switch_lock.lock().await;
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

    // Capture every resource's live backend before touching anything so a
    // failure part-way through the loop restores the exact prior backend
    // instance (same rows, same pool) instead of a fresh in-memory reset.
    let mut snapshots = Vec::with_capacity(state.switches.len());
    for switch in state.switches.iter() {
        snapshots.push(switch.snapshot().await);
    }
    let previous_active = state.registry.active().await.map(|profile| profile.id);

    let mut total_rows = 0u64;
    let mut max_latency = 0u64;
    let mut failure: Option<String> = None;

    for switch in state.switches.iter() {
        match switch
            .switch(
                profile.driver,
                &profile.connection_uri,
                profile.max_pool_size,
            )
            .await
        {
            Ok(ConnectionStatus::Connected {
                latency_ms,
                record_count,
            }) => {
                total_rows += record_count;
                max_latency = max_latency.max(latency_ms);
            }
            Ok(_) => {}
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }

    if let Some(error) = failure {
        // Put each resource's previous backend back, then re-align the
        // active-profile flag with whatever was active before this attempt.
        for (switch, snapshot) in state.switches.iter().zip(snapshots) {
            if let Err(restore_error) = switch.restore(snapshot).await {
                eprintln!("rollback: could not restore previous backend: {restore_error}");
            }
        }
        if let Some(previous) = previous_active {
            let _ = state.registry.set_active(&previous).await;
        }
        state
            .registry
            .set_status(&id, ConnectionStatus::Error(error.clone()))
            .await;
        return Err((StatusCode::BAD_REQUEST, error));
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

    Ok(Json(state.registry.list_redacted().await))
}
