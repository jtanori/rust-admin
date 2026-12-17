//! `/api/_admin/setup` — first-run discovery and data seeding.
//!
//! The wizard is only a client; these endpoints own the state it reads and the
//! actions it takes. Seeding is real: `POST /api/_admin/setup/seed` rebuilds the
//! in-memory store with the first `keep` rows of the registered seed (or zero
//! rows for a zero-state workspace).

use crate::auth::AuthGuard;
use crate::switch::ErasedSwitch;
use admin_auth::AuthService;
use admin_core::config::{DatabaseConnectionProfile, DatabaseDriver};
use admin_core::Role;
use admin_db::ConnectionRegistry;
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::{broadcast, Mutex, RwLock};

#[derive(Clone)]
pub struct SetupState {
    pub auth: AuthGuard,
    /// Present only in session mode, where the user count is meaningful.
    pub service: Option<AuthService>,
    pub registry: ConnectionRegistry,
    pub switches: Arc<Vec<Arc<dyn ErasedSwitch>>>,
    /// Serializes setup seeding against backend activation.
    pub switch_lock: Arc<Mutex<()>>,
    /// Router-wide committed profile revision bumped only on full workspace
    /// reseeds (partial reseeds leave untouched resources' epochs intact).
    pub profile_revision: Arc<RwLock<String>>,
    /// Router-scoped invalidation channel observed only by this router's SSE
    /// endpoint.
    pub router_events: broadcast::Sender<crate::RouterEvent>,
}

#[derive(Debug, Serialize)]
pub struct ResourceSeed {
    pub name: String,
    pub rows: u64,
    pub seed_capacity: u64,
}

#[derive(Debug, Serialize)]
pub struct SetupStatus {
    /// `"development-header"` or `"session"`, so the wizard can explain which
    /// identity model it is talking to instead of guessing.
    pub mode: String,
    /// True while there is no administrator account.
    pub setup_required: bool,
    pub authenticated: bool,
    /// Role of the signed-in session user, if any (`None` in dev mode).
    pub role: Option<Role>,
    pub database_connections: Vec<DatabaseConnectionProfile>,
    pub resources: Vec<ResourceSeed>,
    /// `None` in development-header mode (there are no server-side users).
    pub users: Option<usize>,
}

pub fn setup_router(state: SetupState) -> Router {
    Router::new()
        .route("/api/_admin/setup", get(status))
        .route("/api/_admin/setup/seed", post(seed))
        .with_state(state)
}

fn require_admin(state: &SetupState, headers: &HeaderMap) -> Result<(), (StatusCode, String)> {
    if !state.auth.is_session_mode() {
        return Ok(());
    }
    match state.auth.role(headers) {
        Some(Role::Admin) => Ok(()),
        Some(role) => Err((
            StatusCode::FORBIDDEN,
            format!("role '{role}' cannot change workspace data"),
        )),
        None => Err((
            StatusCode::UNAUTHORIZED,
            "authentication required: sign in first".to_string(),
        )),
    }
}

/// Readable before login: the wizard needs to know whether it must run.
async fn status(State(state): State<SetupState>, headers: HeaderMap) -> Json<SetupStatus> {
    let mut resources = Vec::new();
    for switch in state.switches.iter() {
        let stats = switch.stats().await;
        resources.push(ResourceSeed {
            name: stats.name,
            rows: stats.rows,
            seed_capacity: stats.seed_capacity,
        });
    }

    let user = state.auth.user(&headers);

    Json(SetupStatus {
        mode: if state.auth.is_session_mode() {
            "session".to_string()
        } else {
            "development-header".to_string()
        },
        setup_required: state
            .service
            .as_ref()
            .map(AuthService::setup_required)
            .unwrap_or(false),
        authenticated: user.is_some(),
        role: user.map(|user| user.role),
        database_connections: state.registry.list_redacted().await,
        resources,
        users: state
            .service
            .as_ref()
            .map(|service| service.store().count()),
    })
}

#[derive(Debug, Deserialize)]
pub struct SeedRequest {
    /// How many seed rows to keep per resource. `0` produces a zero-state app.
    pub keep: usize,
    /// Restrict seeding to these resource names (default: all).
    #[serde(default)]
    pub resources: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
pub struct SeedResult {
    pub seeded: Vec<ResourceSeed>,
}

async fn seed(
    State(state): State<SetupState>,
    headers: HeaderMap,
    Json(body): Json<SeedRequest>,
) -> Result<Json<SeedResult>, (StatusCode, String)> {
    require_admin(&state, &headers)?;
    let switch_guard = state.switch_lock.clone().lock_owned().await;

    if let Some(active) = state.registry.active().await {
        if active.driver != DatabaseDriver::InMemory {
            return Err((
                StatusCode::CONFLICT,
                format!(
                    "cannot seed while '{}' ({}) is active; activate the in-memory backend first",
                    active.name,
                    active.driver.label()
                ),
            ));
        }
    }

    for switch in state.switches.iter() {
        let driver = switch.driver();
        if driver != DatabaseDriver::InMemory {
            let stats = switch.stats().await;
            return Err((
                StatusCode::CONFLICT,
                format!(
                    "cannot seed while '{}' uses {}; activate the in-memory backend first",
                    stats.name,
                    driver.label()
                ),
            ));
        }
    }

    let only = body.resources.map(|names| {
        names
            .into_iter()
            .map(|name| name.to_ascii_lowercase())
            .collect::<Vec<_>>()
    });

    let mut targets = Vec::new();
    for switch in state.switches.iter() {
        let stats = switch.stats().await;
        if let Some(only) = only.as_ref() {
            if !only.iter().any(|name| name == &stats.name) {
                continue;
            }
        }
        let keep = body.keep.min(stats.seed_capacity as usize);
        targets.push((switch.clone(), stats, keep));
    }

    if targets.is_empty() {
        return Ok(Json(SeedResult { seeded: Vec::new() }));
    }

    let full_reseed = targets.len() == state.switches.len();
    // Run the swap loop in a `tokio::spawn` task holding `switch_guard` so an
    // HTTP disconnect mid-reseed cannot leave a partial/uncommitted swap.
    let seeded = tokio::spawn(async move {
        let _switch_guard = switch_guard;
        let mut seeded = Vec::with_capacity(targets.len());
        if full_reseed {
            let mut profile_rev = state.profile_revision.write().await;
            let mut snapshots = Vec::with_capacity(targets.len());
            for (switch, _, _) in &targets {
                snapshots.push(switch.snapshot().await);
            }
            let mut failure: Option<String> = None;
            for (switch, stats, keep) in &targets {
                match switch.seed_limit(*keep).await {
                    Ok(rows) => seeded.push(ResourceSeed {
                        name: stats.name.clone(),
                        rows,
                        seed_capacity: stats.seed_capacity,
                    }),
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
            if let Some(error) = failure {
                for ((switch, _, _), snapshot) in targets.iter().zip(snapshots) {
                    if let Err(restore_error) = switch.restore(snapshot).await {
                        eprintln!("rollback: could not restore prior backend after seed failure: {restore_error}");
                    }
                }
                return Err((StatusCode::INTERNAL_SERVER_ERROR, error));
            }
            *profile_rev = crate::switch::next_generation_token();
            drop(profile_rev);

            let _ = state
                .router_events
                .send(crate::RouterEvent::ProfileActivated);
        } else {
            // Partial reseed: leave untouched resources' backend generations,
            // shared profile revision, and undo history intact, and notify
            // only this router's SSE subscribers for each reseeded resource.
            for (switch, stats, keep) in targets {
                let rows = switch
                    .seed_limit(keep)
                    .await
                    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
                let name = stats.name;
                let _ = state
                    .router_events
                    .send(crate::RouterEvent::ResourceReset(name.clone()));
                seeded.push(ResourceSeed {
                    name,
                    rows,
                    seed_capacity: stats.seed_capacity,
                });
            }
        }
        Ok(seeded)
    })
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("seed commit task failed: {error}"),
        )
    })??;

    Ok(Json(SeedResult { seeded }))
}
