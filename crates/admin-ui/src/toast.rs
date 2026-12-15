//! Sonner-style toast stack with auto-dismiss timers.

use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToastVariant {
    Success,
    Error,
    Info,
    Warning,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ToastMessage {
    pub id: u64,
    pub title: String,
    pub description: Option<String>,
    pub variant: ToastVariant,
}

#[derive(Clone, Copy)]
pub struct ToastController {
    pub toasts: ReadSignal<Vec<ToastMessage>>,
    set_toasts: WriteSignal<Vec<ToastMessage>>,
    next_id: ReadSignal<u64>,
    set_next_id: WriteSignal<u64>,
}

impl Default for ToastController {
    fn default() -> Self {
        Self::new()
    }
}

impl ToastController {
    pub fn new() -> Self {
        let (toasts, set_toasts) = signal(Vec::<ToastMessage>::new());
        let (next_id, set_next_id) = signal(1u64);
        Self {
            toasts,
            set_toasts,
            next_id,
            set_next_id,
        }
    }

    /// Pushes a toast and schedules its removal after `ttl_ms`.
    pub fn push(
        &self,
        title: impl Into<String>,
        description: Option<String>,
        variant: ToastVariant,
    ) {
        let id = self.next_id.get_untracked();
        self.set_next_id.set(id + 1);

        self.set_toasts.update(|list| {
            list.push(ToastMessage {
                id,
                title: title.into(),
                description,
                variant,
            });
            if list.len() > 4 {
                list.remove(0);
            }
        });

        let set_toasts = self.set_toasts;
        leptos::task::spawn_local(async move {
            TimeoutFuture::new(3_800).await;
            set_toasts.update(|list| list.retain(|toast| toast.id != id));
        });
    }

    pub fn success(&self, title: impl Into<String>, description: impl Into<String>) {
        self.push(title, Some(description.into()), ToastVariant::Success);
    }

    pub fn error(&self, title: impl Into<String>, description: impl Into<String>) {
        self.push(title, Some(description.into()), ToastVariant::Error);
    }

    pub fn info(&self, title: impl Into<String>, description: impl Into<String>) {
        self.push(title, Some(description.into()), ToastVariant::Info);
    }

    pub fn warning(&self, title: impl Into<String>, description: impl Into<String>) {
        self.push(title, Some(description.into()), ToastVariant::Warning);
    }

    pub fn dismiss(&self, id: u64) {
        self.set_toasts
            .update(|list| list.retain(|toast| toast.id != id));
    }

    pub fn count(&self) -> usize {
        self.toasts.with(Vec::len)
    }
}

#[component]
pub fn Toaster() -> impl IntoView {
    let controller = expect_context::<ToastController>();

    view! {
        <div class="pointer-events-none fixed bottom-4 right-4 z-[60] flex w-80 flex-col gap-2">
            <For
                each=move || controller.toasts.get()
                key=|toast| toast.id
                children=move |toast| {
                    let id = toast.id;
                    let (accent, icon, surface) = match toast.variant {
                        ToastVariant::Success => (
                            "border-l-emerald-500",
                            "✓",
                            "text-emerald-600 dark:text-emerald-400",
                        ),
                        ToastVariant::Error => (
                            "border-l-rose-500",
                            "✕",
                            "text-rose-600 dark:text-rose-400",
                        ),
                        ToastVariant::Warning => (
                            "border-l-amber-500",
                            "!",
                            "text-amber-600 dark:text-amber-400",
                        ),
                        ToastVariant::Info => (
                            "border-l-sky-500",
                            "◈",
                            "text-sky-600 dark:text-sky-400",
                        ),
                    };

                    view! {
                        <div class=format!(
                            "animate-in slide-in-from-bottom-4 pointer-events-auto flex items-start justify-between gap-3 rounded-lg border border-zinc-200 border-l-4 bg-white p-3.5 shadow-lg dark:border-zinc-800 dark:bg-zinc-900 {accent}"
                        )>
                            <div class="flex items-start gap-2.5">
                                <span class=format!("mt-0.5 text-sm font-bold {surface}")>{icon}</span>
                                <div class="min-w-0">
                                    <div class="text-xs font-semibold text-zinc-900 dark:text-zinc-50">
                                        {toast.title}
                                    </div>
                                    {toast.description.map(|description| view! {
                                        <div class="mt-0.5 text-[11px] text-zinc-500 dark:text-zinc-400">
                                            {description}
                                        </div>
                                    })}
                                </div>
                            </div>
                            <button
                                type="button"
                                class="cursor-pointer text-xs text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
                                on:click=move |_| controller.dismiss(id)
                            >
                                "✕"
                            </button>
                        </div>
                    }
                }
            />
        </div>
    }
}
