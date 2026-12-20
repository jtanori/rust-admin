//! Predictive text input component consuming `AiProvider`.
//!
//! Provides inline text completion and improvement with debounce,
//! stale-response protection, and clear loading/error states.

use admin_core::{
    AiCompletionParams, AiCompletionResult, AiError, AiImproveParams, AiImproveResult,
    SharedAiProvider,
};
use leptos::prelude::*;

/// Context for providing an AI provider to nested components.
#[derive(Clone)]
pub struct AiProviderContext {
    provider: SharedAiProvider,
}

impl AiProviderContext {
    /// Creates a new provider context.
    pub fn new(provider: SharedAiProvider) -> Self {
        Self { provider }
    }

    /// Returns the contained provider.
    pub fn provider(&self) -> SharedAiProvider {
        self.provider.clone()
    }
}

/// Provides an AI provider to child components via Leptos context.
///
/// ```rust
/// use admin_ui::{provide_ai_provider, PredictiveTextInput};
/// use admin_core::LocalDeterministicProvider;
/// use std::sync::Arc;
///
/// let provider = Arc::new(LocalDeterministicProvider::new());
/// provide_ai_provider(provider);
/// ```
pub fn provide_ai_provider(provider: SharedAiProvider) {
    provide_context(AiProviderContext::new(provider));
}

/// Tries to use an AI provider from context.
///
/// Returns `None` if no provider was provided.
pub fn try_use_ai_provider() -> Option<SharedAiProvider> {
    use_context::<AiProviderContext>().map(|ctx| ctx.provider())
}

/// Props for [`PredictiveTextInput`].
#[derive(Clone)]
pub struct PredictiveTextInputPropsInternal {
    /// Current input value (controlled).
    pub value: RwSignal<String>,
    /// Callback fired when the input value changes.
    pub on_input: Callback<String>,
    /// Optional callback fired when the input loses focus.
    pub on_blur: Option<Callback<()>>,
    /// Placeholder text.
    pub placeholder: Option<String>,
    /// Whether to use a textarea (multiline) instead of a single-line input.
    pub multiline: bool,
    /// Input type (e.g. "text", "email", "url").
    pub input_type: String,
    /// Number of rows for textarea.
    pub rows: u32,
    /// Debounce delay in milliseconds before sending completion requests.
    pub debounce_ms: u32,
    /// Maximum completion size in tokens.
    pub max_size: Option<u32>,
    /// Optional context signal (e.g. current form snapshot) passed to the provider.
    pub context: Option<RwSignal<serde_json::Value>>,
    /// Optional record/field identity (e.g. `"customers:42:bio"`). Changing it
    /// cancels pending suggestions, discards in-flight improvements, and
    /// clears any restorable improve draft. Callers that omit this should
    /// remount the component when switching records.
    pub identity: Option<Signal<String>>,
    /// Optional custom prompt generator.
    pub prompt_generator: Option<Callback<String, String>>,
    /// Whether the input is disabled.
    pub disabled: bool,
    /// Whether the input is readonly.
    pub readonly: bool,
    /// Whether the input has an error (for styling).
    pub has_error: Option<RwSignal<bool>>,
    /// Label text (for accessibility).
    pub label: Option<String>,
    /// Element ID.
    pub id: Option<String>,
    /// ARIA describedby ID (for error messages).
    pub described_by: Option<String>,
    /// CSS class.
    pub class: String,
    /// Optional explicit provider (overrides context).
    pub provider: Option<SharedAiProvider>,
}

impl PredictiveTextInputPropsInternal {
    /// Creates a new props builder with required fields.
    pub fn new(value: RwSignal<String>, on_input: Callback<String>) -> Self {
        Self {
            value,
            on_input,
            on_blur: None,
            placeholder: None,
            multiline: false,
            input_type: "text".to_string(),
            rows: 4,
            debounce_ms: 1000,
            max_size: None,
            context: None,
            identity: None,
            prompt_generator: None,
            disabled: false,
            readonly: false,
            has_error: None,
            label: None,
            id: None,
            described_by: None,
            class: String::new(),
            provider: None,
        }
    }

    /// Binds the input to a record/field identity so improvement recovery and
    /// in-flight results cannot leak across records.
    pub fn with_identity(mut self, identity: Signal<String>) -> Self {
        self.identity = Some(identity);
        self
    }
}

/// Text displaced by the last applied improvement, bound to the identity that
/// was current when the improvement was dispatched.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ImproveDraft {
    identity: Option<String>,
    text: String,
}

/// Internal state for the predictive text input.
#[derive(Clone)]
struct PredictiveTextInputState {
    suggestion: RwSignal<String>,
    suggestion_generation: RwSignal<u64>,
    is_completing: RwSignal<bool>,
    is_improving: RwSignal<bool>,
    /// Monotonic token identifying the latest Improve request, so stale
    /// requests cannot clear a newer request's busy state or apply results.
    improve_generation: RwSignal<u64>,
    completion_error: RwSignal<Option<String>>,
    /// Text displaced by the last applied improvement, for user recovery.
    improve_draft: RwSignal<Option<ImproveDraft>>,
}

/// Predictive text input with AI-powered completion and improvement.
///
/// Features:
/// - Debounced completion requests with stale-response protection
/// - Tab to accept suggestion, Escape to dismiss
/// - Explicit "Improve" action for text improvement
/// - Loading, error, and not-configured states
/// - Works with or without context provider (explicit `provider` prop)
/// - Optional `identity` prop binding suggestion/improve recovery to the
///   current record or field; when omitted, remount the component per record
///   (for example by keying it on the record id) instead of reusing one
///   mounted instance with a different record's value.
#[component]
pub fn PredictiveTextInput(props: PredictiveTextInputPropsInternal) -> impl IntoView {
    let PredictiveTextInputPropsInternal {
        value,
        on_input,
        on_blur,
        placeholder,
        multiline,
        input_type,
        rows,
        debounce_ms,
        max_size,
        context,
        identity,
        prompt_generator,
        disabled,
        readonly,
        has_error,
        label,
        id,
        described_by,
        class,
        provider,
    } = props;

    // Resolve provider: explicit prop > context > none
    let provider = provider.or_else(try_use_ai_provider);

    // Internal state
    let state = PredictiveTextInputState {
        suggestion: RwSignal::new(String::new()),
        suggestion_generation: RwSignal::new(0),
        is_completing: RwSignal::new(false),
        is_improving: RwSignal::new(false),
        improve_generation: RwSignal::new(0),
        completion_error: RwSignal::new(None),
        improve_draft: RwSignal::new(None),
    };

    // Track the last value we set ourselves to detect external changes
    let last_known_value = RwSignal::new(String::new());

    // Cancel any pending completion and clear derived completion state.
    let cancel_pending_completion = move || {
        state.suggestion_generation.update(|g| *g += 1);
        state.suggestion.set(String::new());
        state.completion_error.set(None);
        state.is_completing.set(false);
    };

    // Generate a unique ID for the input if not provided
    let input_id = id.unwrap_or_else(|| {
        use crate::input::next_control_id;
        next_control_id("ra-predictive-input")
    });

    // Error ID for ARIA
    let error_id = format!("{}-error", input_id);
    let error_id_for_aria = error_id.clone();

    // Effect: advance generation when value or identity changes externally
    // (parent updates), discarding pending completions and stale drafts.
    Effect::watch(
        move || (value.get(), identity.map(|signal| signal.get())),
        move |(new_value, new_identity), previous, _| {
            let identity_changed =
                previous.is_some_and(|(_, old_identity)| old_identity != new_identity);
            if identity_changed {
                // Record switch - invalidate any in-flight Improve request so
                // it cannot apply or keep the new record's controls blocked.
                state
                    .improve_generation
                    .update(|generation| *generation += 1);
                state.is_improving.set(false);
            }
            if identity_changed || new_value != &last_known_value.get_untracked() {
                // External change or record switch - cancel pending
                // completions/improvements and drop any saved improve draft.
                cancel_pending_completion();
                state.improve_draft.set(None);
            }
            last_known_value.set(new_value.clone());
        },
        true,
    );

    // Handle input changes
    let on_input_handler = {
        let state = state.clone();
        let provider = provider.clone();

        Callback::new(move |new_value: String| {
            // Update last_known_value BEFORE setting value to prevent effect from treating this as external
            last_known_value.set(new_value.clone());
            value.set(new_value.clone());
            on_input.run(new_value.clone());
            state.suggestion.set(String::new());
            state.completion_error.set(None);
            state.improve_draft.set(None);

            // Don't request completion if disabled, readonly, no provider, or
            // empty input, but still cancel any pending completion for the
            // previous value so it cannot land later.
            if disabled || readonly || provider.is_none() || new_value.trim().is_empty() {
                cancel_pending_completion();
                return;
            }

            let provider = provider.clone();
            let generation = state.suggestion_generation.get_untracked() + 1;
            state.suggestion_generation.set(generation);

            // Spawn debounced task
            leptos::task::spawn_local({
                let state = state.clone();
                let provider = provider;

                async move {
                    // Debounce
                    gloo_timers::future::TimeoutFuture::new(debounce_ms).await;

                    // Check if this is still the latest generation
                    if state.suggestion_generation.get_untracked() != generation {
                        return;
                    }

                    let current_value = value.get_untracked();
                    state.is_completing.set(true);
                    let result = request_completion(
                        provider,
                        current_value,
                        max_size,
                        context,
                        prompt_generator,
                    )
                    .await;

                    // Only apply if this is still the latest generation
                    if state.suggestion_generation.get_untracked() == generation {
                        match result {
                            Ok(completion) => {
                                if !completion.text.is_empty() {
                                    state.suggestion.set(completion.text);
                                }
                            }
                            Err(error) => {
                                state.completion_error.set(Some(error.to_string()));
                            }
                        }
                        state.is_completing.set(false);
                    }
                }
            });
        })
    };

    // Handle blur
    let on_blur_handler = move |_| {
        if let Some(cb) = &on_blur {
            cb.run(());
        }
    };

    // Handle keydown for Tab (accept suggestion) and Escape (dismiss)
    let on_keydown = {
        let suggestion = state.suggestion;
        move |ev: web_sys::KeyboardEvent| {
            if ev.key() == "Tab" && !ev.shift_key() && !suggestion.get_untracked().is_empty() {
                ev.prevent_default();
                let current = value.get_untracked();
                let sugg = suggestion.get_untracked();
                let new_value = format!("{}{}", current, sugg);
                // Update last_known_value BEFORE setting value to prevent effect from treating this as external
                last_known_value.set(new_value.clone());
                value.set(new_value.clone());
                on_input.run(new_value);
                suggestion.set(String::new());
                state.improve_draft.set(None);
            } else if ev.key() == "Escape" {
                // Dismiss the suggestion and cancel any pending completion request
                cancel_pending_completion();
            }
        }
    };

    // Handle explicit "Improve" action with generation tracking
    let provider_for_improve = provider.clone();
    let state_for_improve = state.clone();
    let last_known_value_for_improve = last_known_value;

    let improve_action = leptos::prelude::Action::new(move |_: &()| {
        let provider = provider_for_improve.clone();
        let state = state_for_improve.clone();
        let last_known_value = last_known_value_for_improve;
        // Cancel any pending completion and capture the new generation
        cancel_pending_completion();
        let generation = state.suggestion_generation.get_untracked();
        let improve_token = state.improve_generation.get_untracked() + 1;
        state.improve_generation.set(improve_token);
        // Capture the text, identity, and context together at dispatch time so
        // the request and result stay tied to this draft.
        let current_value = value.get_untracked();
        let dispatch_identity = current_identity(identity);
        let context_value = context.as_ref().map(|s| s.get_untracked());

        async move {
            state.is_improving.set(true);
            state.completion_error.set(None);
            let result = request_improvement(
                provider,
                current_value.clone(),
                max_size,
                context_value,
                prompt_generator,
            )
            .await;

            // Only apply if this is still the latest request/generation, the
            // caller-owned value matches the dispatched snapshot, and the
            // record/field identity has not changed since dispatch.
            let latest_request =
                is_latest_improve_request(state.improve_generation.get_untracked(), improve_token);
            let current_identity = current_identity(identity);
            if latest_request
                && should_apply_improve(
                    state.suggestion_generation.get_untracked(),
                    generation,
                    &value.get_untracked(),
                    &current_value,
                    current_identity.as_deref(),
                    dispatch_identity.as_deref(),
                )
            {
                match result {
                    Ok(improved) => {
                        // Update last_known_value BEFORE setting value to prevent effect from treating this as external
                        last_known_value.set(improved.text.clone());
                        value.set(improved.text.clone());
                        // Keep the displaced text so the user can restore it.
                        state.improve_draft.set(Some(ImproveDraft {
                            identity: dispatch_identity,
                            text: current_value,
                        }));
                        on_input.run(improved.text);
                    }
                    Err(error) => {
                        state.completion_error.set(Some(error.to_string()));
                    }
                }
            }
            if is_latest_improve_request(state.improve_generation.get_untracked(), improve_token) {
                state.is_improving.set(false);
            }
        }
    });

    let provider_for_button = provider.clone();
    let show_improve_button = move || provider_for_button.is_some() && !readonly && !disabled;

    // Build described_by for ARIA
    let aria_described_by = move || {
        let mut ids = Vec::new();
        if let Some(described_by) = &described_by {
            ids.push(described_by.clone());
        }
        if state.completion_error.get().is_some() {
            ids.push(error_id_for_aria.clone());
        }
        if ids.is_empty() {
            None
        } else {
            Some(ids.join(" "))
        }
    };

    view! {
        <div class=format!("relative {}", class)>
            {label.map(|label_text| view! {
                <label for=input_id.clone() class="block text-sm font-medium text-zinc-900 dark:text-zinc-50 mb-1">
                    {label_text}
                </label>
            })}

            {if multiline {
                view! {
                    <textarea
                        id=input_id.clone()
                        rows=rows
                        class=format!(
                            "w-full rounded-[var(--ra-radius)] border bg-panel px-3 py-2 text-sm shadow-xs placeholder:text-subtle {} {}",
                            if has_error.map(|s| s.get()).unwrap_or(false) {
                                "border-danger text-danger-text placeholder:text-danger/60 focus-visible:ring-danger"
                            } else {
                                "border-line text-ink"
                            },
                            crate::utils::FOCUS_RING
                        )
                        placeholder=placeholder.unwrap_or_default()
                        prop:value=move || value.get()
                        disabled=disabled || readonly
                        readonly=readonly
                        aria-invalid=move || has_error.map(|s| s.get()).unwrap_or(false).then_some("true")
                        aria-describedby=aria_described_by
                        on:input=move |ev| on_input_handler.run(event_target_value(&ev))
                        on:blur=on_blur_handler
                        on:keydown=on_keydown
                    ></textarea>
                }.into_any()
            } else {
                view! {
                    <input
                        id=input_id.clone()
                        type=input_type.clone()
                        class=format!(
                            "flex h-9 w-full rounded-[var(--ra-radius)] border bg-panel px-3 py-1 text-sm shadow-xs transition-colors {} {}",
                            if has_error.map(|s| s.get()).unwrap_or(false) {
                                "border-danger text-danger-text placeholder:text-danger/60 focus-visible:ring-danger"
                            } else {
                                "border-line text-ink"
                            },
                            crate::utils::FOCUS_RING
                        )
                        placeholder=placeholder.unwrap_or_default()
                        prop:value=move || value.get()
                        disabled=disabled || readonly
                        readonly=readonly
                        aria-invalid=move || has_error.map(|s| s.get()).unwrap_or(false).then_some("true")
                        aria-describedby=aria_described_by
                        on:input=move |ev| on_input_handler.run(event_target_value(&ev))
                        on:blur=on_blur_handler
                        on:keydown=on_keydown
                    />
                }.into_any()
            }}

            {move || {
                let sugg = state.suggestion.get();
                if !sugg.is_empty() {
                    Some(view! {
                        <div class="absolute bottom-full left-0 right-0 mb-1 px-3 py-1.5 text-xs bg-zinc-900 text-zinc-100 rounded-[var(--ra-radius)] shadow-lg dark:bg-zinc-800 dark:text-zinc-200 animate-in fade-in">
                            <span class="opacity-60">"→ "</span>
                            <span class="font-medium">{sugg}</span>
                            <span class="ml-2 opacity-50">"(Tab to accept, Esc to dismiss)"</span>
                        </div>
                    })
                } else {
                    None
                }
            }}

            {move || {
                state.completion_error.get().map(|err| view! {
                    <p id=error_id.clone() class="mt-1.5 text-[11px] font-medium text-rose-500 dark:text-rose-400 animate-in fade-in" role="alert">
                        {err}
                    </p>
                })
            }}

            <div class="mt-2 flex items-center gap-2">
                {move || {
                    state.is_completing.get().then(|| view! {
                        <span class="text-xs text-zinc-500 dark:text-zinc-400 flex items-center gap-1">
                            <span class="animate-spin">"⋯"</span>
                            "Completing…"
                        </span>
                    })
                }}

                {move || {
                    show_improve_button().then(|| view! {
                        <button
                            type="button"
                            class="text-xs px-2 py-1 rounded border border-line hover:bg-surface transition-colors disabled:opacity-50 disabled:cursor-not-allowed"
                            on:click=move |_| { improve_action.dispatch(()); }
                            disabled=move || state.is_improving.get()
                            aria-busy=move || state.is_improving.get().then_some("true")
                        >
                            {move || if state.is_improving.get() { "Improving…" } else { "Improve" }}
                        </button>
                    })
                }}

                {move || {
                    // Show recovery only when an applied improvement displaced
                    // text and no new improvement is in flight.
                    (!state.is_improving.get() && state.improve_draft.get().is_some()).then(|| view! {
                        <button
                            type="button"
                            class="text-xs px-2 py-1 rounded border border-line hover:bg-surface transition-colors"
                            on:click=move |_| {
                                let current = current_identity(identity);
                                if let Some(draft) = state.improve_draft.get_untracked() {
                                    if let Some(text) =
                                        restore_draft_text(&draft, current.as_deref())
                                    {
                                        last_known_value.set(text.clone());
                                        value.set(text.clone());
                                        on_input.run(text);
                                    }
                                    state.improve_draft.set(None);
                                }
                            }
                        >
                            "Restore draft"
                        </button>
                    })
                }}

                {move || {
                    (!provider.is_some() && !readonly && !disabled).then(|| view! {
                        <span class="text-xs text-zinc-400 dark:text-zinc-500">"No AI provider configured"</span>
                    })
                }}
            </div>
        </div>
    }
}

fn current_identity(identity: Option<Signal<String>>) -> Option<String> {
    identity.map(|signal| signal.get_untracked())
}

/// Returns `true` when an improvement result still applies to the current
/// field state: no newer edit advanced the generation, the controlled value
/// still matches the snapshot captured at dispatch, and the record/field
/// identity is unchanged (including `None` matching only `None`).
fn should_apply_improve(
    current_generation: u64,
    expected_generation: u64,
    current_value: &str,
    dispatch_value: &str,
    current_identity: Option<&str>,
    dispatch_identity: Option<&str>,
) -> bool {
    current_generation == expected_generation
        && current_value == dispatch_value
        && current_identity == dispatch_identity
}

/// Returns `true` only for the latest Improve request token, so a stale
/// request cannot apply results or clear a newer request's busy state.
fn is_latest_improve_request(current_token: u64, request_token: u64) -> bool {
    current_token == request_token
}

/// Returns `true` when `draft` belongs to the current record/field identity.
fn draft_matches_identity(draft: &ImproveDraft, current_identity: Option<&str>) -> bool {
    draft.identity.as_deref() == current_identity
}

/// Returns the displaced draft text only when it belongs to the current
/// record/field identity.
fn restore_draft_text(draft: &ImproveDraft, current_identity: Option<&str>) -> Option<String> {
    draft_matches_identity(draft, current_identity).then(|| draft.text.clone())
}

/// Requests a completion from the AI provider.
async fn request_completion(
    provider: Option<SharedAiProvider>,
    value: String,
    max_size: Option<u32>,
    context: Option<RwSignal<serde_json::Value>>,
    prompt_generator: Option<Callback<String, String>>,
) -> Result<AiCompletionResult, AiError> {
    let Some(provider) = provider else {
        return Err(AiError::NotConfigured);
    };

    let context_value = context.as_ref().map(|s| s.get_untracked());

    let mut params = AiCompletionParams {
        value,
        context: context_value,
        max_size,
        temperature: None,
        stop: vec![],
        locale: None,
        metadata: None,
    };

    if let Some(generator) = &prompt_generator {
        let prompt_str = generator.run(params.value.clone());
        params.context = Some(serde_json::json!({ "prompt": prompt_str }));
    }

    provider.complete(params).await
}

/// Requests an improvement from the AI provider.
async fn request_improvement(
    provider: Option<SharedAiProvider>,
    value: String,
    max_size: Option<u32>,
    context_value: Option<serde_json::Value>,
    prompt_generator: Option<Callback<String, String>>,
) -> Result<AiImproveResult, AiError> {
    let Some(provider) = provider else {
        return Err(AiError::NotConfigured);
    };

    let mut params = AiImproveParams {
        text: value,
        instruction: None,
        locale: None,
        max_size,
        metadata: None,
    };

    if let Some(generator) = &prompt_generator {
        let instruction_str = generator.run(params.text.clone());
        params.instruction = Some(instruction_str);
    }

    if let Some(ctx) = context_value {
        params.metadata = Some(ctx);
    }

    provider.improve(params).await
}

#[cfg(test)]
mod tests {
    use super::{
        draft_matches_identity, is_latest_improve_request, restore_draft_text,
        should_apply_improve, ImproveDraft,
    };

    #[test]
    fn applies_when_generation_value_and_identity_match() {
        assert!(should_apply_improve(3, 3, "hello", "hello", None, None));
        assert!(should_apply_improve(
            3,
            3,
            "hello",
            "hello",
            Some("customers:1:bio"),
            Some("customers:1:bio")
        ));
    }

    #[test]
    fn discards_when_parent_changed_value_in_dispatch_turn() {
        assert!(!should_apply_improve(
            3,
            3,
            "parent value",
            "hello",
            None,
            None
        ));
    }

    #[test]
    fn discards_when_generation_advanced() {
        assert!(!should_apply_improve(4, 3, "hello", "hello", None, None));
    }

    #[test]
    fn discards_when_identity_changed_or_mismatched() {
        assert!(!should_apply_improve(
            3,
            3,
            "hello",
            "hello",
            Some("customers:2:bio"),
            Some("customers:1:bio")
        ));
        assert!(!should_apply_improve(
            3,
            3,
            "hello",
            "hello",
            Some("customers:1:bio"),
            None
        ));
        assert!(!should_apply_improve(
            3,
            3,
            "hello",
            "hello",
            None,
            Some("customers:1:bio")
        ));
    }

    #[test]
    fn stale_improve_requests_cannot_settle_a_newer_request() {
        assert!(is_latest_improve_request(2, 2));
        assert!(!is_latest_improve_request(2, 1));
    }

    #[test]
    fn draft_recovery_requires_matching_identity() {
        let draft = ImproveDraft {
            identity: Some("customers:1:bio".into()),
            text: "original".into(),
        };
        assert!(draft_matches_identity(&draft, Some("customers:1:bio")));
        assert!(!draft_matches_identity(&draft, Some("customers:2:bio")));
        assert_eq!(
            restore_draft_text(&draft, Some("customers:1:bio")),
            Some("original".to_string())
        );
        assert_eq!(restore_draft_text(&draft, Some("customers:2:bio")), None);
        assert_eq!(restore_draft_text(&draft, None), None);

        let unbound = ImproveDraft {
            identity: None,
            text: "legacy".into(),
        };
        assert!(draft_matches_identity(&unbound, None));
        assert!(!draft_matches_identity(&unbound, Some("customers:1:bio")));
        assert_eq!(
            restore_draft_text(&unbound, None),
            Some("legacy".to_string())
        );
    }
}
