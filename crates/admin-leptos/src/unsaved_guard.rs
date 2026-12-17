//! Token-scoped registry and confirmation dialog for unsaved-changes guards.
//!
//! Forms register themselves with [`UnsavedChangesGuard::track`] (which cleans
//! up automatically on owner disposal) or with explicit
//! [`register`](UnsavedChangesGuard::register) /
//! [`set_dirty`](UnsavedChangesGuard::set_dirty) /
//! [`unregister`](UnsavedChangesGuard::unregister) calls. Navigation handlers
//! wrap transitions in [`UnsavedChangesGuard::confirm_or_run`], and app roots
//! can attach [`install_beforeunload_guard`] and mount
//! [`UnsavedChangesDialog`].

use admin_ui::ConfirmDialog;
use leptos::prelude::*;
use std::collections::HashMap;

/// Opaque identifier issued for a registered dirty-state source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DirtySourceToken(u64);

#[derive(Clone, Copy)]
enum DirtySource {
    Manual,
    Reactive(Signal<bool>),
}

/// Outcome of calling [`UnsavedChangesGuard::confirm_or_run`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardOutcome {
    /// No dirty sources were registered; `on_confirm` ran immediately.
    Proceeded,
    /// At least one source was dirty; the confirmation dialog is now open.
    Prompted,
    /// A confirmation prompt was already open; `on_cancel` (if supplied) ran
    /// immediately and the existing prompt was preserved.
    Rejected,
}

#[derive(Clone, Copy)]
struct PendingAction {
    on_confirm: Callback<()>,
    on_cancel: Option<Callback<()>>,
}

/// Shared, `Copy` controller tracking active dirty forms and pending guarded
/// transitions (route changes, `popstate`, logout, etc.).
#[derive(Clone, Copy)]
pub struct UnsavedChangesGuard {
    next_token: StoredValue<u64>,
    sources: StoredValue<HashMap<DirtySourceToken, DirtySource>>,
    revision: RwSignal<u64>,
    prompt_open: RwSignal<bool>,
    pending: StoredValue<Option<PendingAction>>,
}

impl Default for UnsavedChangesGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl UnsavedChangesGuard {
    pub fn new() -> Self {
        Self {
            next_token: StoredValue::new(1),
            sources: StoredValue::new(HashMap::new()),
            revision: RwSignal::new(0),
            prompt_open: RwSignal::new(false),
            pending: StoredValue::new(None),
        }
    }

    fn bump_revision(&self) {
        let _ = self.revision.try_update(|rev| *rev = rev.wrapping_add(1));
    }

    /// Allocates a unique token for a dirty-state source. Call
    /// [`unregister`](Self::unregister) when the source unmounts, or prefer
    /// [`track`](Self::track) to tie cleanup to the current Leptos `Owner`.
    pub fn register(&self) -> DirtySourceToken {
        let id = self
            .next_token
            .try_update_value(|next| {
                let current = *next;
                *next = current.wrapping_add(1).max(1);
                current
            })
            .unwrap_or(0);
        DirtySourceToken(id)
    }

    /// Updates whether `token` currently holds unsaved changes. Clean manual
    /// tokens are removed so inactive forms do not accumulate in the map. Safe
    /// to call after the guard's owning scope is disposed.
    pub fn set_dirty(&self, token: DirtySourceToken, dirty: bool) {
        if token.0 == 0 {
            return;
        }
        let changed = self.sources.try_update_value(|sources| {
            if dirty {
                !matches!(
                    sources.insert(token, DirtySource::Manual),
                    Some(DirtySource::Manual)
                )
            } else {
                sources.remove(&token).is_some()
            }
        });
        if changed == Some(true) {
            self.bump_revision();
        }
    }

    /// Removes `token` from the registry. Safe to call inside `on_cleanup`
    /// even when the guard's owning scope is already tearing down.
    pub fn unregister(&self, token: DirtySourceToken) {
        if token.0 == 0 {
            return;
        }
        if self
            .sources
            .try_update_value(|sources| sources.remove(&token).is_some())
            == Some(true)
        {
            self.bump_revision();
        }
    }

    /// Registers a reactive `is_dirty` signal directly (no `Effect` lag) and
    /// unregisters it automatically when the current reactive `Owner` is
    /// disposed.
    pub fn track(&self, is_dirty: Signal<bool>) {
        let guard = *self;
        let token = guard.register();
        if token.0 == 0 {
            return;
        }
        if guard
            .sources
            .try_update_value(|sources| {
                sources.insert(token, DirtySource::Reactive(is_dirty));
            })
            .is_some()
        {
            guard.bump_revision();
            on_cleanup(move || {
                guard.unregister(token);
            });
        }
    }

    /// Reactively reports whether at least one registered source is dirty.
    /// Returns `false` if the guard's owning scope has been disposed.
    pub fn is_dirty(&self) -> bool {
        let _ = self.revision.try_get();
        self.sources
            .try_with_value(|sources| {
                sources.values().any(|source| match source {
                    DirtySource::Manual => true,
                    DirtySource::Reactive(signal) => signal.try_get().unwrap_or(false),
                })
            })
            .unwrap_or(false)
    }

    /// Non-reactively reports whether at least one registered source is dirty.
    /// Reads reactive signals directly with no effect-scheduling delay, and
    /// returns `false` if the guard's owning scope has been disposed.
    pub fn is_dirty_untracked(&self) -> bool {
        self.sources
            .try_with_value(|sources| {
                sources.values().any(|source| match source {
                    DirtySource::Manual => true,
                    DirtySource::Reactive(signal) => signal.try_get_untracked().unwrap_or(false),
                })
            })
            .unwrap_or(false)
    }

    /// Derived signal mirror of [`is_dirty`](Self::is_dirty).
    pub fn dirty_signal(&self) -> Signal<bool> {
        let guard = *self;
        Signal::derive(move || guard.is_dirty())
    }

    /// Derived signal indicating whether a confirmation prompt is open.
    pub fn prompt_open_signal(&self) -> Signal<bool> {
        let open = self.prompt_open;
        Signal::derive(move || open.get())
    }

    /// Runs `on_confirm` immediately when no source is dirty, opens the
    /// confirmation prompt when dirty, or rejects (invoking `on_cancel`) if a
    /// prompt is already open.
    ///
    /// Pass callbacks owned by the same or a longer-lived reactive `Owner` as
    /// this guard so they remain callable until the user responds.
    pub fn confirm_or_run(
        &self,
        on_confirm: Callback<()>,
        on_cancel: Option<Callback<()>>,
    ) -> GuardOutcome {
        if self.prompt_open.try_get_untracked().unwrap_or(false) {
            if let Some(cancel) = on_cancel {
                let _ = cancel.try_run(());
            }
            return GuardOutcome::Rejected;
        }
        if !self.is_dirty_untracked() {
            let _ = on_confirm.try_run(());
            return GuardOutcome::Proceeded;
        }
        let stored = self
            .pending
            .try_update_value(|slot| {
                *slot = Some(PendingAction {
                    on_confirm,
                    on_cancel,
                });
            })
            .is_some();
        if !stored {
            let _ = on_confirm.try_run(());
            return GuardOutcome::Proceeded;
        }
        let _ = self.prompt_open.try_set(true);
        GuardOutcome::Prompted
    }

    /// Confirms the pending action (if any) and closes the prompt.
    ///
    /// Does not clear registered dirty tokens itself; unmounting forms remove
    /// their own tokens on cleanup so surviving dirty forms remain guarded.
    pub fn confirm(&self) {
        let action = self.pending.try_update_value(Option::take).flatten();
        let _ = self.prompt_open.try_set(false);
        if let Some(action) = action {
            let _ = action.on_confirm.try_run(());
        }
    }

    /// Cancels the pending action (if any), closes the prompt, and invokes its
    /// `on_cancel` callback.
    pub fn cancel(&self) {
        let action = self.pending.try_update_value(Option::take).flatten();
        let _ = self.prompt_open.try_set(false);
        if let Some(action) = action {
            if let Some(cancel) = action.on_cancel {
                let _ = cancel.try_run(());
            }
        }
    }
}

/// Attaches a browser `beforeunload` listener that prompts before tab close or
/// reload whenever `guard` has at least one dirty source.
///
/// The listener is detached via `on_cleanup` (calling
/// `WindowListenerHandle::remove`) when the current Leptos `Owner` is
/// disposed. No-op outside `wasm32` (or when `window` is unavailable).
pub fn install_beforeunload_guard(guard: UnsavedChangesGuard) {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;

        if web_sys::window().is_none() {
            return;
        }
        let handle = window_event_listener_untyped("beforeunload", move |event: web_sys::Event| {
            if !guard.is_dirty_untracked() {
                return;
            }
            event.prevent_default();
            if let Ok(before_unload) = event.dyn_into::<web_sys::BeforeUnloadEvent>() {
                before_unload.set_return_value("");
            }
        });
        on_cleanup(move || handle.remove());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = guard;
    }
}

/// Confirmation modal wired to an [`UnsavedChangesGuard`], reusing
/// [`admin_ui::ConfirmDialog`].
#[component]
pub fn UnsavedChangesDialog(
    guard: UnsavedChangesGuard,
    #[prop(into, optional)] title: Option<TextProp>,
    #[prop(into, optional)] description: Option<TextProp>,
    #[prop(into, optional)] confirm_label: Option<TextProp>,
    #[prop(into, optional)] cancel_label: Option<TextProp>,
) -> impl IntoView {
    let i18n = admin_ui::use_i18n();
    let title = StoredValue::new(title);
    let description = StoredValue::new(description);
    let confirm_label = StoredValue::new(confirm_label);
    let cancel_label = StoredValue::new(cancel_label);

    view! {
        <ConfirmDialog
            is_open=guard.prompt_open_signal()
            title=move || {
                title.with_value(|t| {
                    t.as_ref()
                        .map(|prop| prop.get().to_string())
                        .unwrap_or_else(|| i18n.t("resource.unsaved_title"))
                })
            }
            description=Signal::derive(move || {
                description.with_value(|d| {
                    d.as_ref().map(|prop| prop.get().to_string()).unwrap_or_else(|| {
                        "You have unsaved edits that have not been saved yet. Leave without saving?"
                            .to_string()
                    })
                })
            })
            confirm_label=move || {
                confirm_label.with_value(|c| {
                    c.as_ref()
                        .map(|prop| prop.get().to_string())
                        .unwrap_or_else(|| i18n.t("action.discard_and_leave"))
                })
            }
            cancel_label=move || {
                cancel_label.with_value(|c| {
                    c.as_ref()
                        .map(|prop| prop.get().to_string())
                        .unwrap_or_else(|| i18n.t("action.stay"))
                })
            }
            destructive=true
            on_cancel=Callback::new(move |_| guard.cancel())
            on_confirm=Callback::new(move |_| guard.confirm())
        />
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn clean_guard_proceeds_immediately_and_ignores_cancel() {
        let owner = Owner::new();
        owner.set();

        let guard = UnsavedChangesGuard::new();
        let confirmed = Arc::new(AtomicUsize::new(0));
        let cancelled = Arc::new(AtomicUsize::new(0));

        let c = confirmed.clone();
        let x = cancelled.clone();
        let outcome = guard.confirm_or_run(
            Callback::new(move |_| {
                c.fetch_add(1, Ordering::SeqCst);
            }),
            Some(Callback::new(move |_| {
                x.fetch_add(1, Ordering::SeqCst);
            })),
        );

        assert_eq!(outcome, GuardOutcome::Proceeded);
        assert_eq!(confirmed.load(Ordering::SeqCst), 1);
        assert_eq!(cancelled.load(Ordering::SeqCst), 0);
        assert!(!guard.prompt_open_signal().get_untracked());
    }

    #[test]
    fn dirty_guard_prompts_rejects_overlap_and_runs_selected_branch_once() {
        let owner = Owner::new();
        owner.set();

        let guard = UnsavedChangesGuard::new();
        let t1 = guard.register();
        let t2 = guard.register();
        assert_ne!(t1, t2);

        guard.set_dirty(t1, true);
        guard.set_dirty(t1, true); // idempotent
        guard.set_dirty(t2, true);
        assert!(guard.is_dirty_untracked());

        // Clearing one token leaves the guard dirty while the other remains.
        guard.unregister(t1);
        assert!(guard.is_dirty_untracked());

        let confirmed = Arc::new(AtomicUsize::new(0));
        let cancelled = Arc::new(AtomicUsize::new(0));
        let rejected = Arc::new(AtomicUsize::new(0));

        let c = confirmed.clone();
        let x = cancelled.clone();
        assert_eq!(
            guard.confirm_or_run(
                Callback::new(move |_| {
                    c.fetch_add(1, Ordering::SeqCst);
                }),
                Some(Callback::new(move |_| {
                    x.fetch_add(1, Ordering::SeqCst);
                })),
            ),
            GuardOutcome::Prompted
        );
        assert!(guard.prompt_open_signal().get_untracked());

        // Overlapping request is rejected and invokes its own `on_cancel`.
        let r = rejected.clone();
        assert_eq!(
            guard.confirm_or_run(
                Callback::new(|_| panic!("overlapping action must not confirm")),
                Some(Callback::new(move |_| {
                    r.fetch_add(1, Ordering::SeqCst);
                })),
            ),
            GuardOutcome::Rejected
        );
        assert_eq!(rejected.load(Ordering::SeqCst), 1);

        // Cancel fires once; double cancel is a no-op.
        guard.cancel();
        guard.cancel();
        assert_eq!(cancelled.load(Ordering::SeqCst), 1);
        assert_eq!(confirmed.load(Ordering::SeqCst), 0);
        assert!(!guard.prompt_open_signal().get_untracked());

        // Confirm fires once and preserves still-mounted dirty tokens.
        let c = confirmed.clone();
        assert_eq!(
            guard.confirm_or_run(
                Callback::new(move |_| {
                    c.fetch_add(1, Ordering::SeqCst);
                }),
                None,
            ),
            GuardOutcome::Prompted
        );
        guard.confirm();
        guard.confirm();
        assert_eq!(confirmed.load(Ordering::SeqCst), 1);
        assert!(guard.is_dirty_untracked());

        guard.unregister(t2);
        assert!(!guard.is_dirty_untracked());
    }

    #[test]
    fn track_unregisters_when_child_owner_disposes_and_handles_parent_disposal() {
        let parent = Owner::new();
        let guard = parent.with(UnsavedChangesGuard::new);

        let child = parent.child();
        let dirty = child.with(|| {
            let signal = RwSignal::new(false);
            guard.track(signal.into());
            signal
        });
        let reactive_flag = parent.with(|| guard.dirty_signal());
        assert!(!guard.is_dirty_untracked());
        assert!(!reactive_flag.get_untracked());

        dirty.set(true);
        assert!(guard.is_dirty_untracked());
        assert!(reactive_flag.get_untracked());

        // Second child ensures one clean/unmounted child does not clear another.
        let child_b = parent.child();
        let dirty_b = child_b.with(|| {
            let signal = RwSignal::new(true);
            guard.track(signal.into());
            signal
        });
        dirty.set(false);
        assert!(guard.is_dirty_untracked());

        dirty.set(true);
        child.cleanup();
        assert!(guard.is_dirty_untracked());

        dirty_b.set(false);
        assert!(!guard.is_dirty_untracked());
        dirty_b.set(true);
        child_b.cleanup();
        assert!(!guard.is_dirty_untracked());

        // `beforeunload` installer and disposal cleanup are safe off-WASM.
        parent.with(|| install_beforeunload_guard(guard));
        let token = guard.register();
        guard.set_dirty(token, true);
        parent.cleanup();
        guard.unregister(token);
        assert!(!guard.is_dirty_untracked());
    }
}
