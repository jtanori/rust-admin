//! Multi-step wizard and tabbed form layouts.

use leptos::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormStepMeta {
    pub title: &'static str,
    pub subtitle: &'static str,
}

impl FormStepMeta {
    pub const fn new(title: &'static str, subtitle: &'static str) -> Self {
        Self { title, subtitle }
    }
}

#[component]
pub fn WizardForm(
    #[prop(into)] steps: Vec<FormStepMeta>,
    #[prop(into)] active_step: RwSignal<usize>,
    #[prop(into)] can_advance: Signal<bool>,
    on_submit_final: Callback<()>,
    children: ChildrenFn,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    let total_steps = steps.len().max(1);

    view! {
        <div class="flex flex-col gap-6">
            <div class="grid grid-cols-3 gap-2 border-b border-zinc-200 pb-4 dark:border-zinc-800">
                {steps
                    .into_iter()
                    .enumerate()
                    .map(|(index, step)| {
                        view! {
                            <button
                                type="button"
                                class="group flex cursor-pointer flex-col gap-1 text-left"
                                on:click=move |_| {
                                    if index < active_step.get_untracked() || can_advance.get_untracked() {
                                        active_step.set(index);
                                    }
                                }
                            >
                                <div class="flex items-center gap-2">
                                    <span class=move || {
                                        let current = active_step.get();
                                        let base = "flex h-5 w-5 items-center justify-center rounded-full font-mono text-[11px] transition-colors";
                                        if index < current {
                                            format!("{base} border border-emerald-500/40 bg-emerald-500/20 text-emerald-600 dark:text-emerald-300")
                                        } else if index == current {
                                            format!("{base} bg-indigo-600 font-semibold text-white")
                                        } else {
                                            format!("{base} bg-zinc-200 text-zinc-500 dark:bg-zinc-800")
                                        }
                                    }>
                                        {move || if index < active_step.get() { "✓".to_string() } else { (index + 1).to_string() }}
                                    </span>
                                    <span class=move || {
                                        if index == active_step.get() {
                                            "text-xs font-semibold text-zinc-900 dark:text-zinc-100"
                                        } else {
                                            "text-xs font-medium text-zinc-500 dark:text-zinc-400"
                                        }
                                    }>
                                        {step.title}
                                    </span>
                                </div>
                                <span class="truncate pl-7 text-[11px] text-zinc-400">{step.subtitle}</span>
                            </button>
                        }
                    })
                    .collect_view()}
            </div>

            <div class="py-2">
                {{
                    let children = children.clone();
                    move || children()
                }}
            </div>

            <div class="flex items-center justify-between border-t border-zinc-200 pt-4 dark:border-zinc-800">
                <button
                    type="button"
                    disabled=move || active_step.get() == 0
                    class="cursor-pointer rounded-md bg-zinc-200 px-3 py-1.5 text-xs font-medium text-zinc-700 transition-colors hover:bg-zinc-300 disabled:opacity-30 dark:bg-zinc-800 dark:text-zinc-200 dark:hover:bg-zinc-700"
                    on:click=move |_| active_step.update(|step| *step = step.saturating_sub(1))
                >
                    {move || format!("← {}", i18n.t("action.previous_step"))}
                </button>

                {move || {
                    if active_step.get() + 1 < total_steps {
                        view! {
                            <button
                                type="button"
                                disabled=move || !can_advance.get()
                                class="cursor-pointer rounded-md bg-indigo-600 px-4 py-1.5 text-xs font-medium text-white transition-colors hover:bg-indigo-500 disabled:cursor-not-allowed disabled:opacity-40"
                                on:click=move |_| active_step.update(|step| *step = (*step + 1).min(total_steps - 1))
                            >
                                {move || format!("{} →", i18n.t("action.continue"))}
                            </button>
                        }.into_any()
                    } else {
                        view! {
                            <button
                                type="button"
                                disabled=move || !can_advance.get()
                                class="cursor-pointer rounded-md bg-emerald-600 px-4 py-1.5 text-xs font-semibold text-white transition-colors hover:bg-emerald-500 disabled:cursor-not-allowed disabled:opacity-40"
                                on:click=move |_| on_submit_final.run(())
                            >
                                {move || format!("✓ {}", i18n.t("action.complete_save"))}
                            </button>
                        }.into_any()
                    }
                }}
            </div>
        </div>
    }
}

#[component]
pub fn TabbedForm(
    #[prop(into)] tabs: Vec<&'static str>,
    #[prop(into)] active_tab: RwSignal<usize>,
    children: ChildrenFn,
) -> impl IntoView {
    view! {
        <div class="flex flex-col gap-4">
            <div class="flex items-center gap-1 border-b border-zinc-200 dark:border-zinc-800">
                {tabs
                    .into_iter()
                    .enumerate()
                    .map(|(index, label)| {
                        view! {
                            <button
                                type="button"
                                class=move || {
                                    let base = "cursor-pointer border-b-2 px-3 py-2 text-xs font-medium transition-colors";
                                    if active_tab.get() == index {
                                        format!("{base} border-zinc-900 text-zinc-900 dark:border-zinc-100 dark:text-zinc-100")
                                    } else {
                                        format!("{base} border-transparent text-zinc-500 hover:text-zinc-800 dark:hover:text-zinc-200")
                                    }
                                }
                                on:click=move |_| active_tab.set(index)
                            >
                                {label}
                            </button>
                        }
                    })
                    .collect_view()}
            </div>

            <div>
                {{
                    let children = children.clone();
                    move || children()
                }}
            </div>
        </div>
    }
}
