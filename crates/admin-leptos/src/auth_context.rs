//! Authentication + audit state controllers.

use admin_core::{AuditEvent, AuditStatus, Role, UserIdentity};
use leptos::prelude::*;

#[derive(Clone, Copy)]
pub struct AuthController {
    pub user: ReadSignal<Option<UserIdentity>>,
    set_user: WriteSignal<Option<UserIdentity>>,
    pub role: ReadSignal<Role>,
    set_role: WriteSignal<Role>,
}

impl AuthController {
    pub fn new(initial: Option<UserIdentity>) -> Self {
        let initial_role = initial
            .as_ref()
            .map(|user| user.role)
            .unwrap_or(Role::Viewer);
        let (user, set_user) = signal(initial);
        let (role, set_role) = signal(initial_role);

        Self {
            user,
            set_user,
            role,
            set_role,
        }
    }

    pub fn login(&self, identity: UserIdentity) {
        self.set_role.set(identity.role);
        self.set_user.set(Some(identity));
    }

    pub fn logout(&self) {
        self.set_user.set(None);
    }

    pub fn switch_role(&self, new_role: Role) {
        self.set_role.set(new_role);
        self.set_user.update(|current| {
            if let Some(user) = current {
                user.role = new_role;
            }
        });
    }

    pub fn current(&self) -> Option<UserIdentity> {
        self.user.get_untracked()
    }

    pub fn current_or_viewer(&self) -> UserIdentity {
        self.current().unwrap_or_else(UserIdentity::demo_viewer)
    }

    pub fn can_edit(&self) -> bool {
        self.role.get().can_edit()
    }

    pub fn can_delete(&self) -> bool {
        self.role.get().can_delete()
    }
}

#[derive(Clone, Copy)]
pub struct AuditController {
    pub events: ReadSignal<Vec<AuditEvent>>,
    set_events: WriteSignal<Vec<AuditEvent>>,
    next_id: ReadSignal<u64>,
    set_next_id: WriteSignal<u64>,
}

impl Default for AuditController {
    fn default() -> Self {
        Self::new()
    }
}

impl AuditController {
    pub fn new() -> Self {
        let (events, set_events) = signal(Vec::<AuditEvent>::new());
        let (next_id, set_next_id) = signal(1u64);
        Self {
            events,
            set_events,
            next_id,
            set_next_id,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn log(
        &self,
        actor: &UserIdentity,
        action: impl Into<String>,
        resource: impl Into<String>,
        target_id: impl Into<String>,
        details: impl Into<String>,
        status: AuditStatus,
    ) {
        let id = self.next_id.get_untracked();
        self.set_next_id.set(id + 1);

        let entry = AuditEvent::new(id, actor, action, resource, target_id, details, status);

        self.set_events.update(|list| {
            list.insert(0, entry);
            if list.len() > 500 {
                list.truncate(500);
            }
        });
    }

    pub fn clear(&self) {
        self.set_events.update(Vec::clear);
    }

    pub fn count(&self) -> usize {
        self.events.with(Vec::len)
    }
}
