//! Markdown and JSON editors for controlled forms.
//!
//! Inline Markdown rendering is intentionally simple and fast: it walks the
//! input once, emitting HTML for recognized inline constructs and escaping
//! everything else. When a `\[` is found without a matching `](`, we emit the
//! `[` as escaped text and continue scanning from the next character, avoiding
//! O(n^2) rescanning of unmatched brackets.

use crate::i18n::use_i18n;
use admin_forms::FormContext;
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

/// A simple Markdown text input with typed buttons for common Markdown syntax.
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
    let append = move |syntax: &'static str| {
        let current = text.get();
        cb.run(format!("{current}{syntax}"));
    };
    view! {
        <div class=format!("overflow-hidden rounded-md border border-line bg-panel {class}")>
            <div class="flex flex-wrap items-center gap-2 border-b border-line px-3 py-2">
                <span class="mr-auto text-xs font-medium text-subtle">{i18n.t("editor.markdown")}</span>
                <button type="button" aria-label={i18n.t("editor.bold")} class="text-xs font-bold" on:click=move |_| append("**bold text**")>"B"</button>
                <button type="button" aria-label="Insert italic Markdown" class="text-xs italic" on:click=move |_| append("_italic text_")>"I"</button>
                <button type="button" aria-label="Insert link Markdown" class="text-xs underline" on:click=move |_| append("[link text](https://example.com)")>"Link"</button>
                <button type="button" aria-label="Insert heading Markdown" class="text-xs font-semibold" on:click=move |_| append("\\n## Heading\\n")>"H2"</button>
                <button type="button" aria-label="Insert list item Markdown" class="text-xs" on:click=move |_| append("\\n- List item\\n")>"List"</button>
                <button type="button" aria-label="Insert inline code Markdown" class="text-xs font-mono" on:click=move |_| append("`code`")>"Code"</button>
            </div>
            <textarea
                id=id
                autofocus=true
                class="min-h-40 w-full resize-y bg-transparent p-3 font-mono text-sm text-ink outline-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-0"
                prop:value=move || value.get()
                on:input=move |ev| cb.run(event_target_value(&ev))
                placeholder=placeholder.unwrap_or_else(|| i18n.t("editor.markdown_placeholder").into())
            ></textarea>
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

/// A form-integrated Markdown editor with validation and error display.
#[component]
pub fn MarkdownField(
    #[prop(into)] form: FormContext<String>,
    #[prop(into)] key: String,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let i18n = use_i18n();
    let value = form.values;
    let set_values = form.set_values;
    let form_for_edit = form.clone();
    let form_for_error = form.clone();
    let key_for_error = key.clone();
    let key_for_input = key.clone();
    let error = move || form_for_error.get_field_error(&key_for_error);
    view! {
        <div class=format!("space-y-1 {class}")>
            <label class="block text-xs font-semibold text-zinc-700 dark:text-zinc-300">
                {i18n.t("editor.markdown")}
            </label>
            <div class="overflow-hidden rounded-md border border-line bg-panel">
                <textarea
                    id={format!("{}-input", key.clone())}
                    autofocus=true
                    class="min-h-40 w-full resize-y bg-transparent p-3 font-mono text-sm text-ink outline-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-0"
                    prop:value=move || value.get()
                    on:input=move |ev| {
                        let ev_val = event_target_value(&ev);
                        set_values.set(ev_val);
                        form_for_edit.set_field_touched(&key_for_input);
                        form_for_edit.validate_field(&key_for_input);
                    }
                    placeholder=placeholder.unwrap_or_else(|| i18n.t("editor.markdown_placeholder").into())
                ></textarea>
                {move || error().map(|err| view! { <p class="text-xs text-danger-text" role="alert">{err}</p> })}
            </div>
        </div>
    }
}

/// A form-integrated JSON editor with validation and error display.
#[component]
pub fn JsonField(
    #[prop(into)] form: FormContext<String>,
    #[prop(into)] key: String,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] class: String,
    #[prop(into, optional)] empty_input: bool,
) -> impl IntoView {
    let i18n = use_i18n();
    let value = form.values;
    let set_values = form.set_values;
    let form_for_edit = form.clone();
    let key_for_input = key.clone();
    view! {
        <div class=format!("space-y-1 {class}")>
            <label class="block text-xs font-semibold text-zinc-700 dark:text-zinc-300">
                {i18n.t("editor.json")}
            </label>
            <div class="overflow-hidden rounded-md border border-line bg-panel">
                <textarea
                    id={format!("{}-input", key.clone())}
                    autofocus=true
                    class="min-h-32 w-full rounded-md border border-line bg-panel p-3 font-mono text-sm text-ink outline-none focus-visible:ring-2 focus-visible:ring-focus"
                    aria-label="JSON editor"
                    spellcheck="false"
                    aria-invalid=move || {
                        let t = value.get();
                        (t.trim().is_empty() && empty_input)
                            || serde_json::from_str::<serde_json::Value>(&t).is_err()
                    }.then_some("true")
                    placeholder=placeholder.unwrap_or_else(|| i18n.t("editor.json_placeholder").into())
                    prop:value=move || value.get()
                    on:input=move |ev| {
                        let ev_val = event_target_value(&ev);
                        set_values.set(ev_val);
                        form_for_edit.set_field_touched(&key_for_input);
                        form_for_edit.validate_field(&key_for_input);
                    }
                ></textarea>
                {move || {
                    let current = value.get();
                    match serde_json::from_str::<serde_json::Value>(&current) {
                        Ok(_) => view! { <p class="text-xs text-success-text" role="status">"Valid JSON"</p> }.into_any(),
                        Err(_) if current.trim().is_empty() && empty_input => view! { <p class="text-xs text-subtle" role="status">"JSON is required"</p> }.into_any(),
                        Err(_) if current.trim().is_empty() => view! { <p class="text-xs text-subtle" role="status"></p> }.into_any(),
                        Err(error) => view! { <p class="text-xs text-danger-text" role="alert">{format!("Invalid JSON: {error}")}</p> }.into_any(),
                    }
                }}
            </div>
        </div>
    }
}

/// A JSON editor with live parse feedback; the controlled value remains the raw
/// text so users can correct incomplete JSON without losing their edits.
///
/// When `empty_input` is `true` (the default), an empty string is treated as
/// invalid and `aria-invalid` is set. Set `empty_input = false` to allow empty
/// values without an error state (useful for optional fields).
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
                aria-label="JSON editor"
                spellcheck="false"
                aria-invalid=move || {
                    let t = text.get();
                    (t.trim().is_empty() && empty_input)
                        || serde_json::from_str::<serde_json::Value>(&t).is_err()
                }.then_some("true")
                placeholder=placeholder.unwrap_or_else(|| i18n.t("editor.json_placeholder").into())
                prop:value=move || text.get()
                on:input=move |ev| cb.run(event_target_value(&ev))
            ></textarea>
            {move || {
                let current = text.get();
                match serde_json::from_str::<serde_json::Value>(&current) {
                    Ok(_) => view! { <p class="text-xs text-success-text" role="status">"Valid JSON"</p> }.into_any(),
                    Err(_) if current.trim().is_empty() && empty_input => view! { <p class="text-xs text-subtle" role="status">"JSON is required"</p> }.into_any(),
                    Err(_) if current.trim().is_empty() => view! { <p class="text-xs text-subtle" role="status"></p> }.into_any(),
                    Err(error) => view! { <p class="text-xs text-danger-text" role="alert">{format!("Invalid JSON: {error}")}</p> }.into_any(),
                }
            }}
        </div>
    }
}

/// A descriptive alias for forms that prefer the input naming convention.
#[component]
pub fn CodeJsonInput(
    value: Signal<String>,
    on_input: Callback<String>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] class: String,
    #[prop(into, optional)] empty_input: bool,
) -> impl IntoView {
    view! { <JsonEditor value=value on_input=on_input id=id.unwrap_or_default() placeholder=placeholder.unwrap_or_default() class=class empty_input=empty_input/> }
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
