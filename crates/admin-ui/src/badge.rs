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
            "border-line bg-panel text-ink/70"
        }
        BadgeVariant::Success => {
            "border-emerald-200 bg-emerald-50 text-emerald-700 dark:border-emerald-900 dark:bg-emerald-950/50 dark:text-emerald-400"
        }
        BadgeVariant::Warning => {
            "border-amber-200 bg-amber-50 text-amber-700 dark:border-amber-900 dark:bg-amber-950/50 dark:text-amber-400"
        }
        BadgeVariant::Error => {
            "border-danger/30 bg-danger/10 text-danger-text"
        }
        BadgeVariant::Info => {
            "border-sky-200 bg-sky-50 text-sky-700 dark:border-sky-900 dark:bg-sky-950/50 dark:text-sky-400"
        }
        BadgeVariant::Outline => "border-line bg-transparent text-ink/70",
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
