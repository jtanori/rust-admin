//! Markdown and JSON editors for controlled forms.
//!
//! Inline Markdown rendering is intentionally simple and fast: it walks the
//! input once, emitting HTML for recognized inline constructs and escaping
//! everything else. When a `\[` is found without a matching `](`, we emit the
//! `[` as escaped text and continue scanning from the next character, avoiding
//! O(n^2) rescanning of unmatched brackets.

use crate::i18n::use_i18n;
use leptos::prelude::*;

/// Escape untrusted text before placing it in generated preview HTML.
pub fn escape_markdown_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Safe link check: only http://, https://, mailto:, or fragment links are allowed.
fn safe_link(url: &str) -> bool {
    let url = url.trim();
    url.starts_with("https://")
        || url.starts_with("http://")
        || url.starts_with("mailto:")
        || url.starts_with('#')
}

/// Inline Markdown renderer.
///
/// The parse is intentionally simple and fast: it walks the input once,
/// emitting HTML for recognized inline constructs and escaping everything
/// else. When a `\[` is found without a matching `](`, we emit the `[` as
/// escaped text and continue scanning from the next character, avoiding
/// O(n^2) rescanning of unmatched brackets.
pub fn inline_markdown(source: &str) -> String {
    let mut out = String::new();
    let mut rest = source;
    while !rest.is_empty() {
        if let Some(tail) = rest.strip_prefix('`') {
            if let Some(end) = tail.find('`') {
                out.push_str("<code>");
                out.push_str(&escape_markdown_html(&tail[..end]));
                out.push_str("</code>");
                rest = &tail[end + 1..];
                continue;
            }
        }
        if rest.starts_with('[') {
            if let Some(close) = rest.find("](") {
                if let Some(end) = rest[close + 2..].find(')') {
                    let label = &rest[1..close];
                    let url = &rest[close + 2..close + 2 + end];
                    if safe_link(url) {
                        out.push_str("<a rel=\"noopener noreferrer\" href=\"");
                        out.push_str(&escape_markdown_html(url));
                        out.push_str("\">");
                        out.push_str(&escape_markdown_html(label));
                        out.push_str("</a>");
                    } else {
                        out.push_str(&escape_markdown_html(&rest[..close + 3 + end]));
                    }
                    rest = &rest[close + 3 + end..];
                    continue;
                }
            }
            // No `](` anywhere in the remaining text — output `[` as escaped
            // text and advance past it, avoiding repeated O(n) scans.
            out.push_str("&#91;");
            rest = &rest[1..];
            continue;
        }
        let marker = if rest.starts_with("**") {
            Some(("**", "<strong>", "</strong>"))
        } else if rest.starts_with("__") {
            Some(("__", "<strong>", "</strong>"))
        } else if rest.starts_with('*') {
            Some(("*", "<em>", "</em>"))
        } else if rest.starts_with('_') {
            Some(("_", "<em>", "</em>"))
        } else {
            None
        };
        if let Some((delimiter, open, close)) = marker {
            let after = &rest[delimiter.len()..];
            if let Some(end) = after.find(delimiter) {
                out.push_str(open);
                out.push_str(&escape_markdown_html(&after[..end]));
                out.push_str(close);
                rest = &after[end + delimiter.len()..];
                continue;
            }
        }
        let ch = rest.chars().next().expect("non-empty remainder");
        out.push_str(&escape_markdown_html(&ch.to_string()));
        rest = &rest[ch.len_utf8()..];
    }
    out
}

/// Render headings, paragraphs, lists, emphasis, code and safe links.
/// Raw HTML is escaped. Links with non-web schemes are rendered as plain text.
pub fn render_markdown_safe(source: &str) -> String {
    let mut out = String::new();
    let mut in_list = false;
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(text) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            if !in_list {
                out.push_str("<ul>");
                in_list = true;
            }
            out.push_str("<li>");
            out.push_str(&inline_markdown(text));
            out.push_str("</li>");
            continue;
        }
        if in_list {
            out.push_str("</ul>");
            in_list = false;
        }
        if trimmed.is_empty() {
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        let heading = (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ');
        if heading {
            out.push_str(&format!(
                "<h{hashes}>{}</h{hashes}>",
                inline_markdown(&trimmed[hashes + 1..])
            ));
        } else {
            out.push_str("<p>");
            out.push_str(&inline_markdown(trimmed));
            out.push_str("</p>");
        }
    }
    if in_list {
        out.push_str("</ul>");
    }
    out
}

/// The layout selected by the editor's mode tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarkdownMode {
    Write,
    Preview,
    Split,
}

/// A controlled Markdown editor with Write / Preview / Split modes, a syntax
/// toolbar, and a preview that escapes all raw HTML.
///
/// The mode tabs implement the ARIA tabs pattern (`role="tablist"`, roving
/// `tabindex`, arrow/Home/End keys); preview HTML is always generated by the
/// escaping renderer, never passed through from the source.
#[component]
pub fn MarkdownInput(
    #[prop(into)] value: Signal<String>,
    #[prop(into)] on_input: Callback<String>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let i18n = use_i18n();
    let text = value;
    let cb = on_input;
    let mode = RwSignal::new(MarkdownMode::Write);
    let write_tab = NodeRef::<leptos::html::Button>::new();
    let preview_tab = NodeRef::<leptos::html::Button>::new();
    let split_tab = NodeRef::<leptos::html::Button>::new();
    let select = move |next: MarkdownMode| {
        mode.set(next);
        let target = match next {
            MarkdownMode::Write => write_tab,
            MarkdownMode::Preview => preview_tab,
            MarkdownMode::Split => split_tab,
        };
        if let Some(tab) = target.get() {
            let _ = tab.focus();
        }
    };
    let on_tab_keydown = move |event: web_sys::KeyboardEvent| {
        let next = match event.key().as_str() {
            "ArrowRight" | "ArrowDown" => Some(match mode.get() {
                MarkdownMode::Write => MarkdownMode::Preview,
                MarkdownMode::Preview => MarkdownMode::Split,
                MarkdownMode::Split => MarkdownMode::Write,
            }),
            "ArrowLeft" | "ArrowUp" => Some(match mode.get() {
                MarkdownMode::Write => MarkdownMode::Split,
                MarkdownMode::Preview => MarkdownMode::Write,
                MarkdownMode::Split => MarkdownMode::Preview,
            }),
            "Home" => Some(MarkdownMode::Write),
            "End" => Some(MarkdownMode::Split),
            _ => None,
        };
        if let Some(next) = next {
            event.prevent_default();
            select(next);
        }
    };
    let append = move |syntax: &'static str| {
        let current = text.get();
        cb.run(format!("{current}{syntax}"));
    };
    let base_id = id.unwrap_or_default();
    let tab_class = "rounded px-2 py-1 text-xs font-medium text-subtle aria-selected:bg-accent-soft aria-selected:text-ink";
    view! {
        <div class=format!("overflow-hidden rounded-md border border-line bg-panel {class}")>
            <div role="tablist" aria-label={i18n.t("editor.mode")} class="flex items-center gap-1 border-b border-line px-2 py-1" on:keydown=on_tab_keydown>
                <span class="mr-auto px-1 text-xs font-medium text-subtle">{i18n.t("editor.markdown")}</span>
                <button
                    node_ref=write_tab
                    type="button"
                    role="tab"
                    id={format!("{base_id}-tab-write")}
                    aria-controls={format!("{base_id}-panel-write")}
                    aria-selected=move || (mode.get() == MarkdownMode::Write).to_string()
                    tabindex=move || if mode.get() == MarkdownMode::Write { "0" } else { "-1" }
                    class=tab_class
                    on:click=move |_| select(MarkdownMode::Write)
                >{i18n.t("editor.edit")}</button>
                <button
                    node_ref=preview_tab
                    type="button"
                    role="tab"
                    id={format!("{base_id}-tab-preview")}
                    aria-controls={format!("{base_id}-panel-preview")}
                    aria-selected=move || (mode.get() == MarkdownMode::Preview).to_string()
                    tabindex=move || if mode.get() == MarkdownMode::Preview { "0" } else { "-1" }
                    class=tab_class
                    on:click=move |_| select(MarkdownMode::Preview)
                >{i18n.t("editor.preview")}</button>
                <button
                    node_ref=split_tab
                    type="button"
                    role="tab"
                    id={format!("{base_id}-tab-split")}
                    aria-controls={format!("{base_id}-panel-write {base_id}-panel-preview")}
                    aria-selected=move || (mode.get() == MarkdownMode::Split).to_string()
                    tabindex=move || if mode.get() == MarkdownMode::Split { "0" } else { "-1" }
                    class=tab_class
                    on:click=move |_| select(MarkdownMode::Split)
                >{i18n.t("editor.split")}</button>
            </div>
            <div class="flex flex-wrap items-center gap-2 border-b border-line px-3 py-2" class:hidden=move || mode.get() == MarkdownMode::Preview>
                <button type="button" aria-label={i18n.t("editor.bold")} class="text-xs font-bold" on:click=move |_| append("**bold text**")>"B"</button>
                <button type="button" aria-label={i18n.t("editor.italic")} class="text-xs italic" on:click=move |_| append("_italic text_")>"I"</button>
                <button type="button" aria-label={i18n.t("editor.link")} class="text-xs underline" on:click=move |_| append("[link text](https://example.com)")>"Link"</button>
                <button type="button" aria-label={i18n.t("editor.heading")} class="text-xs font-semibold" on:click=move |_| append("\n## Heading\n")>"H2"</button>
                <button type="button" aria-label={i18n.t("editor.list")} class="text-xs" on:click=move |_| append("\n- List item\n")>"List"</button>
                <button type="button" aria-label={i18n.t("editor.code")} class="text-xs font-mono" on:click=move |_| append("`code`")>"Code"</button>
            </div>
            <div class=move || if mode.get() == MarkdownMode::Split { "grid md:grid-cols-2" } else { "grid" }>
                <div
                    id={format!("{base_id}-panel-write")}
                    role="tabpanel"
                    aria-labelledby={format!("{base_id}-tab-write")}
                    class:hidden=move || mode.get() == MarkdownMode::Preview
                >
                    <textarea
                        id=base_id.clone()
                        autofocus=true
                        aria-label={i18n.t("editor.markdown")}
                        class="min-h-40 w-full resize-y bg-transparent p-3 font-mono text-sm text-ink outline-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-0"
                        prop:value=move || text.get()
                        on:input=move |ev| cb.run(event_target_value(&ev))
                        placeholder=placeholder.unwrap_or_else(|| i18n.t("editor.markdown_placeholder"))
                    ></textarea>
                </div>
                <div
                    id={format!("{base_id}-panel-preview")}
                    role="tabpanel"
                    aria-labelledby={format!("{base_id}-tab-preview")}
                    class="prose min-h-40 w-full overflow-auto p-3 text-sm"
                    class:hidden=move || mode.get() == MarkdownMode::Write
                >
                    {move || {
                        let html = render_markdown_safe(&text.get());
                        view! { <div inner_html=html></div> }
                    }}
                </div>
            </div>
        </div>
    }
}

/// A read-only Markdown preview.
#[component]
pub fn MarkdownPreview(
    #[prop(into)] value: Signal<String>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let text = value;
    view! {
        <div class=format!("prose min-h-40 w-full p-3 text-sm {class}")>
            {move || {
                let html = render_markdown_safe(&text.get());
                view! { <div inner_html=html></div> }
            }}
        </div>
    }
}

/// A display wrapper that renders a Markdown value with `MarkdownPreview`.
#[component]
pub fn MarkdownField(
    #[prop(into)] value: Signal<String>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    view! {
        <div class=format!("rounded-md border border-line bg-panel {class}")>
            <MarkdownPreview value=value/>
        </div>
    }
}

/// A JSON editor with live parse feedback; the controlled value remains the raw
/// text so users can correct incomplete JSON without losing their edits.
///
/// When `empty_input` is `true`, an empty string is treated as invalid and
/// `aria-invalid` is set. The default is `false`, which allows empty values
/// without an error state (useful for optional fields; form-level required
/// validation stays in `FormContext`).
#[component]
pub fn JsonEditor(
    #[prop(into)] value: Signal<String>,
    #[prop(into)] on_input: Callback<String>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] class: String,
    #[prop(into, optional)] empty_input: bool,
) -> impl IntoView {
    let i18n = use_i18n();
    let text = value;
    let cb = on_input;
    view! {
        <div class=format!("space-y-1 {class}")>
            <textarea
                id=id
                autofocus=true
                class="min-h-32 w-full rounded-md border border-line bg-panel p-3 font-mono text-sm text-ink outline-none focus-visible:ring-2 focus-visible:ring-focus"
                aria-label={i18n.t("editor.json")}
                spellcheck="false"
                aria-invalid=move || {
                    let t = text.get();
                    (t.trim().is_empty() && empty_input)
                        || serde_json::from_str::<serde_json::Value>(&t).is_err()
                }.then_some("true")
                placeholder=placeholder.unwrap_or_else(|| i18n.t("editor.json_placeholder"))
                prop:value=move || text.get()
                on:input=move |ev| cb.run(event_target_value(&ev))
            ></textarea>
            {move || {
                let current = text.get();
                match serde_json::from_str::<serde_json::Value>(&current) {
                    Ok(_) => view! { <p class="text-xs text-success-text" role="status">{i18n.t("editor.json_valid")}</p> }.into_any(),
                    Err(_) if current.trim().is_empty() && empty_input => view! { <p class="text-xs text-subtle" role="status">{i18n.t("editor.json_required")}</p> }.into_any(),
                    Err(_) if current.trim().is_empty() => view! { <p class="text-xs text-subtle" role="status"></p> }.into_any(),
                    Err(error) => view! { <p class="text-xs text-danger-text" role="alert">{i18n.t("editor.json_invalid").replace("{error}", &error.to_string())}</p> }.into_any(),
                }
            }}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markdown_formats_inline_content_and_escapes_raw_html() {
        let html = render_markdown_safe("# Hello **world**\n*em* `code` [safe](https://example.test) [bad](javascript:alert(1))\n<script>alert(1)</script>");
        assert!(html.contains("<strong>world</strong>"));
        assert!(html.contains("<em>em</em>"));
        assert!(html.contains("<code>code</code>"));
        assert!(html.contains("rel=\"noopener noreferrer\""));
        assert!(!html.contains("href=\"javascript:"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("[bad](javascript:alert(1))"));
    }

    #[test]
    fn markdown_link_allowlist_and_attribute_escaping_prevent_injection() {
        let html = render_markdown_safe(
            r#"[safe](mailto:hello@example.test) [unsafe](data:text/html,x) [quote](https://example.test/\" onmouseover=\"alert(1))"#,
        );
        assert!(html.contains("href=\"mailto:hello@example.test\""));
        assert!(!html.contains("href=\"data:"));
        assert!(!html.contains("onmouseover=\"alert"));
    }

    #[test]
    fn json_validation_uses_serde_json_contract() {
        assert!(serde_json::from_str::<serde_json::Value>(r#"{"ok":true}"#).is_ok());
        assert!(serde_json::from_str::<serde_json::Value>("{broken").is_err());
    }
}
