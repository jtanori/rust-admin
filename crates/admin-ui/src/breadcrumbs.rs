//! `<Breadcrumbs>` renders the trail resolved by
//! [`crate::navigation::breadcrumbs`].
//!
//! Ancestors are links: an anchor when the host can produce an `href` (real
//! path-based routing, so middle-click and copy-link work), otherwise a button
//! that reuses the shell's navigation callback. The current crumb is text with
//! `aria-current="page"`. Which of those applies is decided by the pure
//! [`crumb_render`] function, so the accessibility contract is unit-tested even
//! though `admin-ui` has no wasm component harness yet (#110).

use leptos::prelude::*;

use crate::navigation::Crumb;

/// How an ancestor crumb navigates.
#[derive(Debug, Clone, Copy)]
pub enum BreadcrumbLink {
    /// Real `href`, so middle-click and copy-link keep working.
    Href(Callback<String, String>),
    /// In-app navigation callback.
    Navigate(Callback<String>),
}

/// The navigation mode available to a crumb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkMode {
    Href,
    Navigate,
}

/// How one crumb renders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrumbRender<'a> {
    /// The current page: text carrying `aria-current="page"`, never a link.
    Current { label: &'a str },
    /// A navigation target rendered as a link in the given mode.
    Link {
        label: &'a str,
        target: &'a str,
        mode: LinkMode,
    },
    /// Plain text: no target, or no navigation callback was supplied.
    Text { label: &'a str },
}

/// Decides the rendering of one crumb.
pub fn crumb_render<'a>(crumb: &'a Crumb, mode: Option<LinkMode>) -> CrumbRender<'a> {
    if crumb.current {
        return CrumbRender::Current {
            label: &crumb.label,
        };
    }
    match (crumb.target.as_deref(), mode) {
        (Some(target), Some(mode)) => CrumbRender::Link {
            label: &crumb.label,
            target,
            mode,
        },
        _ => CrumbRender::Text {
            label: &crumb.label,
        },
    }
}

/// Breadcrumb trail.
///
/// ```ignore
/// <Breadcrumbs
///     crumbs=Signal::derive(move || resolve(&route.get()))
///     link=BreadcrumbLink::Href(Callback::new(|resource| format!("/{resource}")))
/// />
/// ```
#[component]
pub fn Breadcrumbs(
    /// Resolved crumbs, last one current.
    #[prop(into)]
    crumbs: Signal<Vec<Crumb>>,
    /// How ancestors navigate. Without it they render as plain text.
    #[prop(into, optional)]
    link: Option<BreadcrumbLink>,
    /// Accessible name for the `<nav>` landmark. Defaults to the active
    /// locale's `nav.breadcrumb` key, then to `"Breadcrumb"`.
    #[prop(into, optional)]
    label: Option<String>,
) -> impl IntoView {
    let i18n = crate::i18n::try_use_i18n();
    let nav_label = move || match (&label, i18n) {
        (Some(label), _) => label.clone(),
        (None, Some(i18n)) => i18n.t("nav.breadcrumb"),
        (None, None) => "Breadcrumb".to_string(),
    };
    let mode = link.map(|link| match link {
        BreadcrumbLink::Href(_) => LinkMode::Href,
        BreadcrumbLink::Navigate(_) => LinkMode::Navigate,
    });
    let href_callback = match link {
        Some(BreadcrumbLink::Href(callback)) => Some(callback),
        _ => None,
    };
    let navigate_callback = match link {
        Some(BreadcrumbLink::Navigate(callback)) => Some(callback),
        _ => None,
    };

    view! {
        <nav aria-label=nav_label class="min-w-0">
            <ol class="flex flex-wrap items-center gap-1.5 text-sm">
                {move || {
                    let items = crumbs.get();
                    let total = items.len();
                    items
                        .into_iter()
                        .enumerate()
                        .map(|(index, crumb)| {
                            let is_last = index + 1 == total;
                            let separator = (index > 0)
                                .then(|| {
                                    view! {
                                        <span aria-hidden="true" class="text-subtle/60">
                                            "/"
                                        </span>
                                    }
                                });
                            let content = match crumb_render(&crumb, mode) {
                                CrumbRender::Current { label } => {
                                    view! {
                                        <span
                                            aria-current="page"
                                            class="truncate font-semibold capitalize text-ink"
                                        >
                                            {label.to_string()}
                                        </span>
                                    }
                                        .into_any()
                                }
                                CrumbRender::Link { label, target, mode: LinkMode::Href } => {
                                    let href = href_callback
                                        .map(|callback| callback.run(target.to_string()))
                                        .unwrap_or_else(|| target.to_string());
                                    view! {
                                        <a
                                            href=href
                                            class="truncate text-subtle transition-colors hover:text-ink hover:underline focus-visible:rounded focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                                        >
                                            {label.to_string()}
                                        </a>
                                    }
                                        .into_any()
                                }
                                CrumbRender::Link { label, target, .. } => {
                                    let target = target.to_string();
                                    let label = label.to_string();
                                    view! {
                                        <button
                                            type="button"
                                            class="cursor-pointer truncate text-subtle transition-colors hover:text-ink hover:underline focus-visible:rounded focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                                            on:click=move |_| {
                                                if let Some(callback) = navigate_callback {
                                                    callback.run(target.clone());
                                                }
                                            }
                                        >
                                            {label}
                                        </button>
                                    }
                                        .into_any()
                                }
                                CrumbRender::Text { label } => {
                                    view! { <span class="truncate text-subtle">{label.to_string()}</span> }
                                        .into_any()
                                }
                            };

                            view! {
                                <li
                                    class="flex min-w-0 items-center gap-1.5"
                                    data-current=is_last.to_string()
                                >
                                    {separator}
                                    {content}
                                </li>
                            }
                        })
                        .collect_view()
                }}
            </ol>
        </nav>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crumb(label: &str, target: Option<&str>, current: bool) -> Crumb {
        Crumb {
            label: label.to_string(),
            target: target.map(str::to_string),
            current,
        }
    }

    #[test]
    fn the_current_page_is_never_a_link() {
        let current = crumb("Ada", None, true);
        assert_eq!(
            crumb_render(&current, Some(LinkMode::Href)),
            CrumbRender::Current { label: "Ada" }
        );
        // Even if a target leaked in, `current` wins.
        let leaky = crumb("Ada", Some("customers"), true);
        assert!(matches!(
            crumb_render(&leaky, Some(LinkMode::Navigate)),
            CrumbRender::Current { .. }
        ));
    }

    #[test]
    fn ancestors_link_when_the_host_can_navigate() {
        let resource = crumb("Customers", Some("customers"), false);
        assert_eq!(
            crumb_render(&resource, Some(LinkMode::Href)),
            CrumbRender::Link {
                label: "Customers",
                target: "customers",
                mode: LinkMode::Href
            }
        );
        assert_eq!(
            crumb_render(&resource, Some(LinkMode::Navigate)),
            CrumbRender::Link {
                label: "Customers",
                target: "customers",
                mode: LinkMode::Navigate
            }
        );
    }

    #[test]
    fn crumbs_without_a_target_or_a_mode_stay_text() {
        assert_eq!(
            crumb_render(&crumb("Workspace", None, false), Some(LinkMode::Href)),
            CrumbRender::Text { label: "Workspace" }
        );
        assert_eq!(
            crumb_render(&crumb("Customers", Some("customers"), false), None),
            CrumbRender::Text { label: "Customers" }
        );
    }
}
