use leptos::prelude::*;

#[derive(Default, Copy, Clone, PartialEq, Eq)]
pub enum BadgeVariant {
    #[default]
    Neutral,
    Success,
    Warning,
    Error,
    Info,
    Outline,
}

impl BadgeVariant {
    /// Maps a status string (`Active`, `Pending`, `Locked`, …) to a badge tone.
    pub fn for_status(status: &str) -> Self {
        match status.to_ascii_lowercase().as_str() {
            "active" | "delivered" | "paid" | "won" | "in stock" | "committed" | "approved" => {
                BadgeVariant::Success
            }
            "pending" | "processing" | "low stock" | "draft" | "warning" | "review" => {
                BadgeVariant::Warning
            }
            "inactive" | "cancelled" | "lost" | "out of stock" | "failed" | "denied" | "locked" => {
                BadgeVariant::Error
            }
            _ => BadgeVariant::Neutral,
        }
    }
}

#[component]
pub fn Badge(
    #[prop(optional, default = BadgeVariant::Neutral)] variant: BadgeVariant,
    #[prop(into, optional)] class: String,
    #[prop(into, optional)] dot: Option<Signal<bool>>,
    children: Children,
) -> impl IntoView {
    let base = "inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11px] font-semibold tracking-wide transition-colors";

    let variant_classes = match variant {
        BadgeVariant::Neutral => {
            "border-zinc-200 bg-zinc-50 text-zinc-700 dark:border-zinc-800 dark:bg-zinc-900 dark:text-zinc-300"
        }
        BadgeVariant::Success => {
            "border-emerald-200 bg-emerald-50 text-emerald-700 dark:border-emerald-900 dark:bg-emerald-950/50 dark:text-emerald-400"
        }
        BadgeVariant::Warning => {
            "border-amber-200 bg-amber-50 text-amber-700 dark:border-amber-900 dark:bg-amber-950/50 dark:text-amber-400"
        }
        BadgeVariant::Error => {
            "border-rose-200 bg-rose-50 text-rose-700 dark:border-rose-900 dark:bg-rose-950/50 dark:text-rose-400"
        }
        BadgeVariant::Info => {
            "border-sky-200 bg-sky-50 text-sky-700 dark:border-sky-900 dark:bg-sky-950/50 dark:text-sky-400"
        }
        BadgeVariant::Outline => "border-zinc-300 bg-transparent text-zinc-600 dark:border-zinc-700 dark:text-zinc-400",
    };

    view! {
        <span class=format!("{base} {variant_classes} {class}")>
            {move || {
                dot
                    .map(|signal| signal.get())
                    .unwrap_or(false)
                    .then(|| view! { <span class="h-1.5 w-1.5 rounded-full bg-current opacity-70"></span> })
            }}
            {children()}
        </span>
    }
}
