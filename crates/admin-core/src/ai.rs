//! AI provider contract for field completion and text improvement.
//!
//! This module defines the [`AiProvider`] trait and its core request/response/error
//! types. Implementations may wrap real LLM APIs or provide deterministic
//! offline behavior for development and tests.
//!
//! **Important:** The [`LocalDeterministicProvider`] is **not** a language model.
//! It performs safe, explicit text normalization (trimming, capitalization fixes)
//! and never generates claims or fabricates information. Its `is_llm` metadata
//! is `false`. Do not present it as AI/ML inference.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt::Display;
use std::sync::Arc;

/// Stable provider identity and capability metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiProviderInfo {
    /// Unique identifier (e.g. `"local-deterministic"`, `"openai-gpt-4"`).
    pub id: String,
    /// Human-readable display name.
    pub display_name: String,
    /// `true` when the provider performs actual LLM inference. **Must be `false`**
    /// for deterministic/offline providers so callers can label results honestly.
    pub is_llm: bool,
}

/// Input parameters for a completion request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiCompletionParams {
    /// Current input value the user is typing.
    pub value: String,
    /// Optional prompt/context (e.g. current form snapshot, user instruction).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    /// Maximum tokens in the completion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_size: Option<u32>,
    /// Sampling temperature (provider-specific range).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// Stop sequences.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop: Vec<String>,
    /// Locale for the completion (e.g. `"en-US"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Extra metadata passed through to the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

/// Result of a completion request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiCompletionResult {
    /// Suggested completion text.
    pub text: String,
    /// Provider metadata (model, tokens, etc.). Never contains secrets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

/// Input parameters for a text improvement request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiImproveParams {
    /// Text to improve.
    pub text: String,
    /// Optional improvement instruction (e.g. "make more formal", "fix grammar").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction: Option<String>,
    /// Locale for the improvement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Maximum tokens in the improved text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_size: Option<u32>,
    /// Extra metadata passed through to the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

/// Result of an improvement request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiImproveResult {
    /// Improved text.
    pub text: String,
    /// Provider metadata (model, tokens, etc.). Never contains secrets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

/// Error categories for AI provider operations.
///
/// Error messages are sanitized for client consumption: they **never** contain
/// API keys, prompts, user text, or internal stack traces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiError {
    /// Provider not configured (no API key, endpoint, etc.).
    NotConfigured,
    /// Invalid request parameters.
    InvalidRequest(String),
    /// Authentication failed (server-side key invalid/expired).
    Unauthorized,
    /// Request timed out.
    Timeout,
    /// Rate limited by the upstream provider.
    RateLimited,
    /// Upstream provider error (e.g. model overloaded).
    Upstream(String),
    /// Provider-specific error (mapped from vendor SDK).
    Provider(String),
}

impl Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AiError::NotConfigured => write!(f, "AI provider not configured"),
            AiError::InvalidRequest(msg) => write!(f, "Invalid AI request: {msg}"),
            AiError::Unauthorized => write!(f, "AI provider unauthorized"),
            AiError::Timeout => write!(f, "AI provider timeout"),
            AiError::RateLimited => write!(f, "AI provider rate limited"),
            AiError::Upstream(msg) => write!(f, "AI upstream error: {msg}"),
            AiError::Provider(msg) => write!(f, "AI provider error: {msg}"),
        }
    }
}

impl std::error::Error for AiError {}

/// Trait for AI-powered text completion and improvement.
///
/// Implementations must be object-safe (`dyn AiProvider + Send + Sync`).
/// The async trait requires `Send` futures for compatibility with axum handlers.
/// WASM implementations (e.g. `RestAiProvider`) are `Send` in single-threaded WASM.
#[async_trait::async_trait]
pub trait AiProvider: Send + Sync {
    /// Provider identity and capability metadata.
    fn info(&self) -> AiProviderInfo;

    /// Requests a text completion for the current input.
    async fn complete(&self, params: AiCompletionParams) -> Result<AiCompletionResult, AiError>;

    /// Requests an improved version of the given text.
    async fn improve(&self, params: AiImproveParams) -> Result<AiImproveResult, AiError>;
}

/// Shared, type-erased AI provider for use in Leptos context and generated code.
pub type SharedAiProvider = Arc<dyn AiProvider + Send + Sync>;

/// Deterministic, offline AI provider for development and tests.
///
/// This is **not a language model**. It performs explicit, safe text
/// normalization:
/// - `improve`: trims whitespace, collapses internal runs, fixes basic
///   capitalization (first letter after sentence end), ensures terminal
///   punctuation.
/// - `complete`: returns a deterministic suggestion only when the caller
///   explicitly supplies context containing a `suggestion` field; otherwise
///   returns an empty completion.
///
/// The provider's `info().is_llm` is `false`. Always label its output as
/// "deterministic helper" or "local formatter" in UIs.
#[derive(Debug, Clone, Default)]
pub struct LocalDeterministicProvider;

impl LocalDeterministicProvider {
    /// Creates a new deterministic provider.
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl AiProvider for LocalDeterministicProvider {
    fn info(&self) -> AiProviderInfo {
        AiProviderInfo {
            id: "local-deterministic".to_string(),
            display_name: "Local Deterministic Helper".to_string(),
            is_llm: false,
        }
    }

    async fn complete(&self, params: AiCompletionParams) -> Result<AiCompletionResult, AiError> {
        // Only return a suggestion when explicitly provided in context.
        let suggestion = params
            .context
            .as_ref()
            .and_then(|ctx| ctx.get("suggestion"))
            .and_then(|v| v.as_str())
            .map(str::to_owned)
            .unwrap_or_default();

        Ok(AiCompletionResult {
            text: suggestion,
            metadata: Some(serde_json::json!({
                "provider": self.info().id,
                "deterministic": true,
            })),
        })
    }

    async fn improve(&self, params: AiImproveParams) -> Result<AiImproveResult, AiError> {
        let improved = normalize_text(&params.text);

        Ok(AiImproveResult {
            text: improved,
            metadata: Some(serde_json::json!({
                "provider": self.info().id,
                "deterministic": true,
                "operations": ["trim", "collapse_whitespace", "capitalize_sentences", "ensure_terminal_punctuation"],
            })),
        })
    }
}

/// Normalizes text deterministically: trim, collapse whitespace, capitalize
/// first letter of each sentence, ensure terminal punctuation.
fn normalize_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut after_sentence_end = true;
    let mut last_was_space = false;

    #[allow(clippy::while_let_on_iterator)]
    while let Some(ch) = chars.next() {
        if ch.is_whitespace() {
            if !last_was_space && !out.is_empty() {
                out.push(' ');
                last_was_space = true;
            }
            continue;
        }

        let ch = if after_sentence_end && ch.is_alphabetic() {
            // Use full uppercase mapping to preserve multi-char mappings (e.g., "ﬃ" -> "FFI")
            let upper: String = ch.to_uppercase().collect();
            if upper.len() > 1 {
                // Push all characters from the uppercase mapping
                for upper_ch in upper.chars() {
                    out.push(upper_ch);
                }
                last_was_space = false;
                // After pushing uppercase mapping, we're no longer at sentence start for subsequent chars
                after_sentence_end = false;
                continue;
            } else {
                upper.chars().next().unwrap_or(ch)
            }
        } else {
            ch
        };

        out.push(ch);
        last_was_space = false;

        // Detect sentence endings (., !, ?) followed by whitespace or end.
        if matches!(ch, '.' | '!' | '?') {
            after_sentence_end = true;
        } else if ch.is_alphabetic() {
            after_sentence_end = false;
        }
    }

    // Trim trailing space if any
    out = out.trim().to_string();

    // Ensure terminal punctuation
    if !out.is_empty() && !matches!(out.chars().last(), Some('.' | '!' | '?')) {
        out.push('.');
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn local_provider_is_not_llm() {
        let provider = LocalDeterministicProvider::new();
        assert!(!provider.info().is_llm);
        assert_eq!(provider.info().id, "local-deterministic");
    }

    #[test]
    fn local_complete_returns_empty_without_context() {
        let provider = LocalDeterministicProvider::new();
        let params = AiCompletionParams {
            value: "hello".to_string(),
            context: None,
            max_size: None,
            temperature: None,
            stop: vec![],
            locale: None,
            metadata: None,
        };
        let result = poll_ready(provider.complete(params));
        assert!(result.is_ok());
        assert_eq!(result.unwrap().text, "");
    }

    #[test]
    fn local_complete_returns_context_suggestion() {
        let provider = LocalDeterministicProvider::new();
        let params = AiCompletionParams {
            value: "hello".to_string(),
            context: Some(json!({ "suggestion": " world" })),
            max_size: None,
            temperature: None,
            stop: vec![],
            locale: None,
            metadata: None,
        };
        let result = poll_ready(provider.complete(params));
        assert!(result.is_ok());
        assert_eq!(result.unwrap().text, " world");
    }

    #[test]
    fn local_improve_normalizes_text() {
        let provider = LocalDeterministicProvider::new();
        let params = AiImproveParams {
            text: "  hello   world  this is a test  ".to_string(),
            instruction: None,
            locale: None,
            max_size: None,
            metadata: None,
        };
        let result = poll_ready(provider.improve(params));
        assert!(result.is_ok());
        assert_eq!(result.unwrap().text, "Hello world this is a test.");
    }

    #[test]
    fn local_improve_fixes_capitalization_and_punctuation() {
        let provider = LocalDeterministicProvider::new();
        let params = AiImproveParams {
            text: "this is sentence one. this is sentence two".to_string(),
            instruction: None,
            locale: None,
            max_size: None,
            metadata: None,
        };
        let result = poll_ready(provider.improve(params));
        assert!(result.is_ok());
        assert_eq!(
            result.unwrap().text,
            "This is sentence one. This is sentence two."
        );
    }

    #[test]
    fn local_improve_handles_empty_and_whitespace() {
        let provider = LocalDeterministicProvider::new();
        let params = AiImproveParams {
            text: "   ".to_string(),
            instruction: None,
            locale: None,
            max_size: None,
            metadata: None,
        };
        let result = poll_ready(provider.improve(params));
        assert!(result.is_ok());
        assert_eq!(result.unwrap().text, "");
    }

    #[test]
    fn ai_error_display_is_sanitized() {
        assert_eq!(
            AiError::NotConfigured.to_string(),
            "AI provider not configured"
        );
        assert_eq!(
            AiError::InvalidRequest("bad param".into()).to_string(),
            "Invalid AI request: bad param"
        );
        assert_eq!(
            AiError::Unauthorized.to_string(),
            "AI provider unauthorized"
        );
        assert_eq!(AiError::Timeout.to_string(), "AI provider timeout");
        assert_eq!(AiError::RateLimited.to_string(), "AI provider rate limited");
        assert_eq!(
            AiError::Upstream("overloaded".into()).to_string(),
            "AI upstream error: overloaded"
        );
        assert_eq!(
            AiError::Provider("model missing".into()).to_string(),
            "AI provider error: model missing"
        );
    }

    #[test]
    fn serde_round_trip_preserves_error_types() {
        let errors = vec![
            AiError::NotConfigured,
            AiError::InvalidRequest("x".into()),
            AiError::Unauthorized,
            AiError::Timeout,
            AiError::RateLimited,
            AiError::Upstream("y".into()),
            AiError::Provider("z".into()),
        ];
        for error in errors {
            let json = serde_json::to_value(&error).unwrap();
            let back: AiError = serde_json::from_value(json).unwrap();
            assert_eq!(error, back);
        }
    }

    // Simple future poller for sync tests
    fn poll_ready<F: std::future::Future>(future: F) -> F::Output {
        use std::pin::pin;
        use std::task::{Context, Poll, Waker};
        let mut future = pin!(future);
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        loop {
            match future.as_mut().poll(&mut cx) {
                Poll::Ready(output) => return output,
                Poll::Pending => std::thread::sleep(std::time::Duration::from_millis(1)),
            }
        }
    }
}
