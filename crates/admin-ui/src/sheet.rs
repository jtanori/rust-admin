use leptos::prelude::*;
#[cfg(target_arch = "wasm32")]
use std::cell::RefCell;
#[cfg(target_arch = "wasm32")]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(target_arch = "wasm32")]
use crate::utils::WindowKeyListener;

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default)]
struct OpenSheetStack {
    ids: Vec<u64>,
}

#[cfg(any(target_arch = "wasm32", test))]
impl OpenSheetStack {
    fn push(&mut self, id: u64) {
        self.ids.retain(|entry| *entry != id);
        self.ids.push(id);
    }

    fn remove(&mut self, id: u64) {
        self.ids.retain(|entry| *entry != id);
    }

    fn is_topmost(&self, id: u64) -> bool {
        self.ids.last() == Some(&id)
    }
}

#[cfg(any(target_arch = "wasm32", test))]
const fn should_handle_sheet_escape(
    is_escape: bool,
    default_prevented: bool,
    is_composing: bool,
    is_open: bool,
    is_topmost: bool,
    has_higher_overlay: bool,
) -> bool {
    is_escape && !default_prevented && !is_composing && is_open && is_topmost && !has_higher_overlay
}

#[cfg(target_arch = "wasm32")]
static SHEET_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(target_arch = "wasm32")]
thread_local! {
    static OPEN_SHEETS: RefCell<OpenSheetStack> = RefCell::new(OpenSheetStack::default());
}

#[cfg(target_arch = "wasm32")]
struct SheetStackGuard(u64);

#[cfg(target_arch = "wasm32")]
impl SheetStackGuard {
    fn push(id: u64) -> Self {
        OPEN_SHEETS.with(|stack| stack.borrow_mut().push(id));
        Self(id)
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for SheetStackGuard {
    fn drop(&mut self) {
        let id = self.0;
        OPEN_SHEETS.with(|stack| stack.borrow_mut().remove(id));
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn has_higher_overlay() -> bool {
    web_sys::window()
        .and_then(|win| win.document())
        .and_then(|doc| {
            doc.query_selector(
                r#"[data-command-palette="open"], [role="alertdialog"][aria-modal="true"], [data-dialog-open="true"]"#,
            )
            .ok()
        })
        .flatten()
        .is_some()
}

/// A right-hand slide-over drawer (shadcn `Sheet`).
///
/// Pressing `Escape` invokes `on_close` when this sheet is the topmost open
/// sheet and no higher overlay (command palette, modal dialog, or
/// `alertdialog`) is open or has already prevented the event. Children are
/// `ChildrenFn` because the panel re-renders whenever `is_open` changes.
#[component]
pub fn Sheet(
    #[prop(into)] is_open: Signal<bool>,
    on_close: Callback<()>,
    #[prop(into)] title: TextProp,
    #[prop(into, optional)] description: Option<TextProp>,
    #[prop(into, optional)] width_class: Option<String>,
    children: ChildrenFn,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    let width = width_class.unwrap_or_else(|| "max-w-xl".to_string());
    let close_on_action = on_close;

    #[cfg(target_arch = "wasm32")]
    {
        let sheet_id = SHEET_SEQ.fetch_add(1, Ordering::Relaxed);
        let active_guards =
            StoredValue::new_local(Option::<(SheetStackGuard, Option<WindowKeyListener>)>::None);
        Effect::new(move |was_open: Option<bool>| {
            let was_open = was_open.unwrap_or(false);
            let open = is_open.get();
            if open && !was_open {
                let stack_guard = SheetStackGuard::push(sheet_id);
                let listener = WindowKeyListener::new(move |event: web_sys::KeyboardEvent| {
                    let topmost = OPEN_SHEETS.with(|stack| stack.borrow().is_topmost(sheet_id));
                    if !should_handle_sheet_escape(
                        event.key() == "Escape",
                        event.default_prevented(),
                        event.is_composing(),
                        is_open.try_get_untracked().unwrap_or(false),
                        topmost,
                        has_higher_overlay(),
                    ) {
                        return;
                    }
                    event.prevent_default();
                    let _ = close_on_action.try_run(());
                });
                if let Some(mut slot) = active_guards.try_write_value() {
                    *slot = Some((stack_guard, listener));
                }
            } else if !open && was_open {
                if let Some(mut slot) = active_guards.try_write_value() {
                    *slot = None;
                }
            }
            open
        });
    }

    view! {
        {move || {
            if !is_open.get() {
                return view! { <span class="hidden" /> }.into_any();
            }

            let body = children.clone();
            let title = title.clone();
            let description = description.clone();
            let width = width.clone();

            view! {
                <div class="fixed inset-0 z-50 flex justify-end">
                    <div
                        class="animate-in fade-in fixed inset-0 bg-black/40 backdrop-blur-[2px]"
                        on:click=move |_| close_on_action.run(())
                    ></div>

                    <div class=format!(
                        "animate-in slide-in-from-right relative z-50 flex h-full w-full {width} flex-col border-l border-zinc-200 bg-white shadow-2xl dark:border-zinc-800 dark:bg-zinc-950"
                    )>
                        <div class="flex items-start justify-between gap-4 border-b border-zinc-100 px-6 py-4 dark:border-zinc-900">
                            <div>
                                <h3 class="text-base font-bold tracking-tight text-zinc-900 dark:text-zinc-50">
                                    {move || title.get()}
                                </h3>
                                {description.map(|description| view! {
                                    <p class="mt-0.5 text-xs text-zinc-500">{move || description.get()}</p>
                                })}
                            </div>
                            <button
                                type="button"
                                class="cursor-pointer rounded-md p-1.5 text-zinc-400 transition-colors hover:bg-zinc-100 hover:text-zinc-700 dark:hover:bg-zinc-900 dark:hover:text-zinc-200"
                                title=move || i18n.t("action.close_esc")
                                aria-label=move || i18n.t("action.close")
                                on:click=move |_| close_on_action.run(())
                            >
                                "✕"
                            </button>
                        </div>

                        <div class="flex-1 overflow-y-auto px-6 py-4">
                            {body()}
                        </div>
                    </div>
                </div>
            }.into_any()
        }}
    }
}

/// A centered modal dialog.
#[component]
pub fn Dialog(
    #[prop(into)] is_open: Signal<bool>,
    on_close: Callback<()>,
    #[prop(into)] title: TextProp,
    #[prop(into, optional)] description: Option<TextProp>,
    children: ChildrenFn,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    view! {
        {move || {
            if !is_open.get() {
                return view! { <span class="hidden" /> }.into_any();
            }

            let body = children.clone();
            let title = title.clone();
            let description = description.clone();

            view! {
                <div
                    data-dialog-open="true"
                    class="fixed inset-0 z-50 flex items-center justify-center p-4"
                >
                    <div
                        class="animate-in fade-in fixed inset-0 bg-black/45 backdrop-blur-[2px]"
                        on:click=move |_| on_close.run(())
                    ></div>
                    <div class="animate-in zoom-in-95 relative z-50 w-full max-w-lg rounded-xl border border-zinc-200 bg-white p-6 shadow-2xl dark:border-zinc-800 dark:bg-zinc-950">
                        <div class="mb-4 flex items-start justify-between gap-4">
                            <div>
                                <h3 class="text-base font-bold tracking-tight">{move || title.get()}</h3>
                                {description.map(|description| view! {
                                    <p class="mt-0.5 text-xs text-zinc-500">{move || description.get()}</p>
                                })}
                            </div>
                            <button
                                type="button"
                                class="cursor-pointer rounded-md p-1 text-zinc-400 hover:bg-zinc-100 hover:text-zinc-700 dark:hover:bg-zinc-900"
                                title=move || i18n.t("action.close")
                                aria-label=move || i18n.t("action.close")
                                on:click=move |_| on_close.run(())
                            >
                                "✕"
                            </button>
                        </div>
                        {body()}
                    </div>
                </div>
            }.into_any()
        }}
    }
}

#[cfg(test)]
mod tests {
    use super::{should_handle_sheet_escape, OpenSheetStack};

    #[test]
    fn open_sheet_stack_tracks_topmost_and_out_of_order_removals() {
        let mut stack = OpenSheetStack::default();
        assert!(!stack.is_topmost(1));

        stack.push(1);
        stack.push(2);
        stack.push(3);
        assert!(stack.is_topmost(3));
        assert!(!stack.is_topmost(2));

        // Re-pushing moves an existing sheet to the top without duplicating it.
        stack.push(1);
        assert!(stack.is_topmost(1));
        assert_eq!(stack.ids, vec![2, 3, 1]);

        // Removing the middle sheet keeps the top intact.
        stack.remove(3);
        assert!(stack.is_topmost(1));

        stack.remove(1);
        assert!(stack.is_topmost(2));

        stack.remove(2);
        assert!(stack.ids.is_empty());
    }

    #[test]
    fn escape_handler_requires_topmost_open_sheet_without_higher_overlay() {
        assert!(should_handle_sheet_escape(
            true, false, false, true, true, false
        ));
        assert!(!should_handle_sheet_escape(
            false, false, false, true, true, false
        ));
        assert!(!should_handle_sheet_escape(
            true, true, false, true, true, false
        ));
        assert!(!should_handle_sheet_escape(
            true, false, true, true, true, false
        ));
        assert!(!should_handle_sheet_escape(
            true, false, false, false, true, false
        ));
        assert!(!should_handle_sheet_escape(
            true, false, false, true, false, false
        ));
        assert!(!should_handle_sheet_escape(
            true, false, false, true, true, true
        ));
    }
}
