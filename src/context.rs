//! Model context window awareness, token usage, estimation, and overflow detection.
//!
//! Nico never assumes all models share a single context window size. Known
//! provider models use documented metadata; unknown models fall back explicitly
//! to a conservative window with a clear diagnostic; and users may override
//! `context.window_tokens` explicitly in `config.toml`.

use crate::{config::ContextConfig, model::ImageSupport, workspace};
use serde_json::Value;

/// Conservative fallback context window when a model cannot be recognized and
/// the user did not configure `context.window_tokens`.
pub const CONSERVATIVE_FALLBACK_WINDOW: usize = 32_768;
/// Conservative fallback max output tokens for unrecognized models.
pub const CONSERVATIVE_FALLBACK_MAX_OUTPUT: usize = 4_096;
/// Fixed framing/protocol overhead reserved on every model request.
pub const PROTOCOL_OVERHEAD_TOKENS: usize = 256;
/// Estimated token cost per active inline image attachment.
pub const ESTIMATED_IMAGE_TOKENS: usize = 1_000;

/// How the active model's context window size was determined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextWindowSource {
    /// Explicitly set by the user (`context.window_tokens = <N>`).
    Configured,
    /// Recognized from documented provider/model metadata.
    ProviderMetadata,
    /// Model could not be reliably identified; using conservative fallback.
    FallbackConservative,
}

impl ContextWindowSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Configured => "configured",
            Self::ProviderMetadata => "metadata",
            Self::FallbackConservative => "fallback",
        }
    }
}

/// Capabilities of a concrete provider/model pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelCapabilities {
    pub provider: String,
    pub model: String,
    /// Total context window size (input + output), in tokens.
    pub context_window_tokens: usize,
    /// Documented maximum output tokens per completion.
    pub max_output_tokens: usize,
    /// Practical output token headroom reserved when computing compaction triggers.
    pub output_reserve_tokens: usize,
    pub window_source: ContextWindowSource,
    pub image_support: ImageSupport,
    /// Present when capacity fell back conservatively so CLI/doctor can surface it.
    pub diagnostic: Option<String>,
}

impl ModelCapabilities {
    /// Maximum input tokens that should be sent before risking provider overflow.
    pub fn usable_input_tokens(&self) -> usize {
        self.context_window_tokens
            .saturating_sub(self.output_reserve_tokens)
            .saturating_sub(PROTOCOL_OVERHEAD_TOKENS)
            .max(1_024)
    }
}

/// Token usage reported by a model provider on a single call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
}

impl TokenUsage {
    pub fn is_empty(self) -> bool {
        self.input_tokens == 0 && self.output_tokens == 0 && self.total_tokens == 0
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let obj = value.as_object()?;
        let input = obj
            .get("input_tokens")
            .or_else(|| obj.get("prompt_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let output = obj
            .get("output_tokens")
            .or_else(|| obj.get("completion_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let total = obj
            .get("total_tokens")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| input.saturating_add(output));
        let usage = Self {
            input_tokens: input,
            output_tokens: output,
            total_tokens: total,
        };
        (!usage.is_empty()).then_some(usage)
    }

    pub fn to_json(self) -> Value {
        serde_json::json!({
            "input_tokens": self.input_tokens,
            "output_tokens": self.output_tokens,
            "total_tokens": self.total_tokens,
        })
    }
}

/// Resolves model capabilities from explicit configuration, provider metadata,
/// or a clearly diagnosed conservative fallback.
pub fn resolve_capabilities(
    provider: &str,
    model: &str,
    configured_window: Option<usize>,
) -> ModelCapabilities {
    let image_support = crate::model::image_support(provider, model);
    let known = known_provider_metadata(provider, model);

    let (context_window_tokens, max_output_tokens, window_source, diagnostic) = match (
        configured_window,
        known,
    ) {
        (Some(explicit), Some((_, max_out))) => (
            explicit,
            max_out.min(explicit / 2).max(1_024),
            ContextWindowSource::Configured,
            None,
        ),
        (Some(explicit), None) => (
            explicit,
            (explicit / 4).clamp(1_024, 16_384),
            ContextWindowSource::Configured,
            None,
        ),
        (None, Some((window, max_out))) => {
            (window, max_out, ContextWindowSource::ProviderMetadata, None)
        }
        (None, None) => (
            CONSERVATIVE_FALLBACK_WINDOW,
            CONSERVATIVE_FALLBACK_MAX_OUTPUT,
            ContextWindowSource::FallbackConservative,
            Some(format!(
                "Unrecognized model `{provider}/{model}`; using conservative {CONSERVATIVE_FALLBACK_WINDOW}-token fallback context window. Set `context.window_tokens` explicitly if this model supports a larger window."
            )),
        ),
    };

    // Reserve practical output headroom without starving small configured windows.
    let output_reserve_tokens = max_output_tokens
        .min(context_window_tokens / 4)
        .clamp(512, 16_384);

    ModelCapabilities {
        provider: provider.to_owned(),
        model: model.to_owned(),
        context_window_tokens,
        max_output_tokens,
        output_reserve_tokens,
        window_source,
        image_support,
        diagnostic,
    }
}

/// Documented `(context_window_tokens, max_output_tokens)` for supported providers.
fn known_provider_metadata(provider: &str, model: &str) -> Option<(usize, usize)> {
    let lower = model.trim().to_ascii_lowercase();
    match provider {
        "deepseek" => {
            if lower == "deepseek-reasoner" || lower.starts_with("deepseek-r1") {
                Some((128_000, 64_000))
            } else if lower == "deepseek-chat"
                || lower.starts_with("deepseek-v3")
                || lower.starts_with("deepseek-coder")
            {
                Some((128_000, 8_192))
            } else {
                None
            }
        }
        "openai" => {
            if lower.starts_with("gpt-5") || lower.starts_with("codex-") {
                // ChatGPT Codex subscription models (GPT-5 family & Codex variants).
                Some((272_000, 128_000))
            } else if lower.starts_with("gpt-4.1") {
                Some((1_047_576, 32_768))
            } else if lower.starts_with("gpt-4o") {
                Some((128_000, 16_384))
            } else if lower == "o3"
                || lower.starts_with("o3-")
                || lower.starts_with("o4-")
                || lower == "o1"
                || lower.starts_with("o1-")
            {
                Some((200_000, 100_000))
            } else if lower.starts_with("gpt-3.5") {
                Some((16_385, 4_096))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Computed compaction thresholds for one model + context configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompactionThresholds {
    pub window_tokens: usize,
    pub output_reserve_tokens: usize,
    pub usable_input_tokens: usize,
    /// Actual input token count at which automatic compaction triggers.
    pub trigger_tokens: usize,
    /// Desired post-compaction total input tokens (system + tools + summary + kept tail).
    pub target_tokens: usize,
}

pub fn compute_thresholds(
    capabilities: &ModelCapabilities,
    config: &ContextConfig,
) -> CompactionThresholds {
    let window = capabilities.context_window_tokens;
    let reserve = capabilities.output_reserve_tokens;
    let usable = capabilities.usable_input_tokens();

    let raw_trigger = ((window as f64) * config.compaction.threshold).round() as usize;
    // Always respect output headroom so compaction runs BEFORE provider overflow.
    let trigger = raw_trigger.min(usable).max(512);

    let raw_target = ((window as f64) * config.compaction.target_ratio).round() as usize;
    let target = raw_target.min(trigger.saturating_mul(4) / 5).max(256);

    CompactionThresholds {
        window_tokens: window,
        output_reserve_tokens: reserve,
        usable_input_tokens: usable,
        trigger_tokens: trigger,
        target_tokens: target,
    }
}

/// Estimates token cost of one conversation message (text, reasoning, tool calls,
/// live inline images, and JSON role framing).
pub fn estimate_message_tokens(message: &Value) -> usize {
    let mut tokens = 6usize; // role + framing overhead
    if let Some(content) = message.get("content") {
        match content {
            Value::String(s) => tokens += workspace::estimate_tokens(s),
            Value::Array(parts) => {
                for part in parts {
                    if let Some(t) = part["text"].as_str() {
                        tokens += workspace::estimate_tokens(t);
                    } else if part["type"] == "image_url" || part["type"] == "input_image" {
                        tokens += ESTIMATED_IMAGE_TOKENS;
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(reasoning) = message["reasoning_content"].as_str() {
        tokens += workspace::estimate_tokens(reasoning);
    }
    if let Some(calls) = message["tool_calls"].as_array() {
        for call in calls {
            tokens += 8;
            if let Some(id) = call["id"].as_str() {
                tokens += workspace::estimate_tokens(id);
            }
            if let Some(name) = call["function"]["name"].as_str() {
                tokens += workspace::estimate_tokens(name);
            }
            if let Some(arguments) = call["function"]["arguments"].as_str() {
                tokens += workspace::estimate_tokens(arguments);
            }
        }
    }
    if let Some(id) = message["tool_call_id"].as_str() {
        tokens += workspace::estimate_tokens(id);
    }
    if let Some(images) = message.get("_images").and_then(Value::as_array) {
        let live_count = images
            .iter()
            .filter(|img| img["data"].as_str().is_some_and(|d| !d.is_empty()))
            .count();
        tokens += live_count * ESTIMATED_IMAGE_TOKENS;
    }
    tokens
}

/// Estimates token cost of tool definitions serialized into a request.
pub fn estimate_tools_tokens(tools: &Value) -> usize {
    if tools.as_array().is_some_and(Vec::is_empty) || tools.is_null() {
        return 0;
    }
    workspace::estimate_tokens(&tools.to_string())
}

/// Estimates total request input tokens (system + core docs + tool definitions +
/// messages + protocol framing), optionally calibrated with provider usage from
/// an earlier prefix of `messages`.
#[derive(Clone, Copy, Debug, Default)]
pub struct UsageAnchor {
    /// Exact provider-reported input tokens at the last completed call.
    pub reported_input_tokens: usize,
    /// Number of messages in the active buffer when that call was sent.
    pub message_count: usize,
    /// Local estimate of that exact same request, used to compute a calibration ratio.
    pub local_estimate_at_call: usize,
}

pub fn estimate_request_tokens(
    system: &str,
    tools: &Value,
    messages: &[Value],
    anchor: Option<UsageAnchor>,
) -> usize {
    let fixed = workspace::estimate_tokens(system)
        + estimate_tools_tokens(tools)
        + PROTOCOL_OVERHEAD_TOKENS;
    let msg_sum: usize = messages.iter().map(estimate_message_tokens).sum();
    let raw_local = fixed.saturating_add(msg_sum);

    let Some(anchor) = anchor else {
        return raw_local;
    };
    if anchor.reported_input_tokens == 0 || anchor.message_count > messages.len() {
        return raw_local;
    }

    // If messages were appended since the anchor call, add locally estimated delta
    // scaled by the observed provider/local ratio (clamped to sane bounds).
    let ratio = if anchor.local_estimate_at_call > 0 {
        (anchor.reported_input_tokens as f64 / anchor.local_estimate_at_call as f64).clamp(0.5, 2.5)
    } else {
        1.0
    };
    let delta_raw: usize = messages[anchor.message_count..]
        .iter()
        .map(estimate_message_tokens)
        .sum();
    let delta_calibrated = ((delta_raw as f64) * ratio).ceil() as usize;
    anchor
        .reported_input_tokens
        .saturating_add(delta_calibrated)
        .max(raw_local / 2)
}

// ---------------------------------------------------------------------------
// Context overflow error classification
// ---------------------------------------------------------------------------

/// Typed error returned by model providers when a request exceeds the provider's
/// context window or maximum input token limit.
#[derive(Debug, Clone)]
pub struct ContextOverflowError {
    pub provider: String,
    pub detail: String,
}

impl std::fmt::Display for ContextOverflowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "context window overflow from {}: {}",
            self.provider, self.detail
        )
    }
}

impl std::error::Error for ContextOverflowError {}

pub fn is_context_overflow(error: &anyhow::Error) -> bool {
    error.downcast_ref::<ContextOverflowError>().is_some()
        || looks_like_context_overflow(0, &error.to_string())
}

/// Detects provider context-length / payload-too-large errors across DeepSeek
/// (OpenAI-compatible Chat Completions) and OpenAI Codex (Responses API).
pub fn looks_like_context_overflow(http_status: u16, body_or_message: &str) -> bool {
    if http_status == 413 {
        return true;
    }
    let lower = body_or_message.to_ascii_lowercase();
    const DIRECT_PATTERNS: &[&str] = &[
        "context_length_exceeded",
        "maximum context length",
        "max_context_length",
        "context window",
        "exceeds the context",
        "exceeds context",
        "prompt is too long",
        "input is too long",
        "request too large",
        "payload too large",
        "too many tokens",
        "token limit exceeded",
        "maximum prompt length",
        "max_tokens_exceeded",
        "context_window_exceeded",
        "input_too_long",
    ];
    if DIRECT_PATTERNS.iter().any(|p| lower.contains(p)) {
        return true;
    }
    // Some providers emit generic 400 with "tokens" + ("exceed" | "limit" | "maximum").
    (http_status == 400 || http_status == 422 || http_status == 0)
        && lower.contains("token")
        && (lower.contains("exceed") || lower.contains("maximum") || lower.contains("too long"))
}

/// Extracts a safe, concise diagnostic excerpt from a provider error response body
/// (never dumps large raw payloads).
pub fn sanitize_provider_error(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        let code = value["error"]["code"]
            .as_str()
            .or_else(|| value["code"].as_str())
            .unwrap_or("");
        let msg = value["error"]["message"]
            .as_str()
            .or_else(|| value["message"].as_str())
            .unwrap_or("");
        let combined = match (code.is_empty(), msg.is_empty()) {
            (false, false) => format!("{code}: {msg}"),
            (false, true) => code.to_owned(),
            (true, false) => msg.to_owned(),
            (true, true) => String::new(),
        };
        if !combined.is_empty() {
            return truncate_error_excerpt(&combined);
        }
    }
    truncate_error_excerpt(body)
}

fn truncate_error_excerpt(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= 240 {
        collapsed
    } else {
        let prefix: String = collapsed.chars().take(240).collect();
        format!("{prefix}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_known_override_and_conservative_fallback() {
        let ds = resolve_capabilities("deepseek", "deepseek-chat", None);
        assert_eq!(ds.context_window_tokens, 128_000);
        assert_eq!(ds.window_source, ContextWindowSource::ProviderMetadata);
        assert!(ds.diagnostic.is_none());

        let oa = resolve_capabilities("openai", "gpt-5-codex", None);
        assert_eq!(oa.context_window_tokens, 272_000);
        assert_eq!(oa.window_source, ContextWindowSource::ProviderMetadata);

        let unknown = resolve_capabilities("deepseek", "mystery-custom-v9", None);
        assert_eq!(unknown.context_window_tokens, CONSERVATIVE_FALLBACK_WINDOW);
        assert_eq!(
            unknown.window_source,
            ContextWindowSource::FallbackConservative
        );
        assert!(unknown.diagnostic.is_some());

        let configured = resolve_capabilities("deepseek", "mystery-custom-v9", Some(96_000));
        assert_eq!(configured.context_window_tokens, 96_000);
        assert_eq!(configured.window_source, ContextWindowSource::Configured);
        assert!(configured.diagnostic.is_none());
    }

    #[test]
    fn compaction_threshold_respects_output_reserve() {
        let caps = resolve_capabilities("deepseek", "deepseek-chat", Some(10_000));
        let mut cfg = ContextConfig::default();
        cfg.compaction.threshold = 0.90;
        cfg.compaction.target_ratio = 0.30;
        let t = compute_thresholds(&caps, &cfg);
        assert!(t.trigger_tokens <= t.usable_input_tokens);
        assert!(t.target_tokens < t.trigger_tokens);
    }

    #[test]
    fn overflow_detection_matches_deepseek_and_openai_errors() {
        assert!(looks_like_context_overflow(
            400,
            r#"{"error":{"message":"This model's maximum context length is 131072 tokens","code":"context_length_exceeded"}}"#
        ));
        assert!(looks_like_context_overflow(
            400,
            "Codex HTTP status 400, code context_length_exceeded"
        ));
        assert!(looks_like_context_overflow(413, "Payload Too Large"));
        assert!(!looks_like_context_overflow(
            400,
            r#"{"error":{"message":"invalid model name","code":"model_not_found"}}"#
        ));
    }

    #[test]
    fn calibrated_estimation_incorporates_provider_usage() {
        let msgs = vec![
            serde_json::json!({"role":"user","content":"hello world"}),
            serde_json::json!({"role":"assistant","content":"hi there"}),
            serde_json::json!({"role":"user","content":"follow up question"}),
        ];
        let base = estimate_request_tokens("sys", &serde_json::json!([]), &msgs[..2], None);
        let anchor = UsageAnchor {
            reported_input_tokens: base * 2,
            message_count: 2,
            local_estimate_at_call: base,
        };
        let next = estimate_request_tokens("sys", &serde_json::json!([]), &msgs, Some(anchor));
        assert!(next > anchor.reported_input_tokens);
    }
}
