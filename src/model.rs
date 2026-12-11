use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    io::{self, Write},
    time::Duration,
};

const MAX_TRANSIENT_RETRIES: u32 = 3;
const BASE_RETRY_DELAY_MS: u64 = 500;
const MAX_PARALLEL_CALLS_PER_RESPONSE: usize = 64;

#[derive(Default)]
struct Accumulator {
    text: String,
    reasoning: String,
    calls: BTreeMap<usize, (String, String, String)>,
    finish: Option<String>,
    usage: Option<crate::context::TokenUsage>,
    done: bool,
}
impl Accumulator {
    fn event(&mut self, payload: &str) -> Result<()> {
        if payload == "[DONE]" {
            self.done = true;
            return Ok(());
        }
        let v: Value = serde_json::from_str(payload).context("invalid SSE JSON")?;
        if let Some(err) = v.get("error") {
            let detail = crate::context::sanitize_provider_error(&v.to_string());
            if crate::context::looks_like_context_overflow(0, &detail)
                || crate::context::looks_like_context_overflow(0, &err.to_string())
            {
                return Err(crate::context::ContextOverflowError {
                    provider: "deepseek".to_owned(),
                    detail,
                }
                .into());
            }
            bail!("provider reported a stream error: {detail}");
        }
        if let Some(usage) = v
            .get("usage")
            .and_then(crate::context::TokenUsage::from_json)
        {
            self.usage = Some(usage);
        }
        let Some(choice) = v["choices"].as_array().and_then(|a| a.first()) else {
            return Ok(());
        };
        if let Some(reason) = choice["finish_reason"].as_str() {
            self.finish = Some(reason.into());
        }
        let delta = &choice["delta"];
        if let Some(t) = delta["content"].as_str() {
            self.text.push_str(t);
        }
        if let Some(t) = delta["reasoning_content"].as_str() {
            self.reasoning.push_str(t);
        }
        if let Some(calls) = delta["tool_calls"].as_array() {
            for call in calls {
                let index = call["index"].as_u64().context("tool call missing index")? as usize;
                if index >= MAX_PARALLEL_CALLS_PER_RESPONSE {
                    bail!("too many tool calls");
                }
                let c = self.calls.entry(index).or_default();
                if let Some(s) = call["id"].as_str() {
                    c.0.push_str(s);
                }
                if let Some(s) = call["function"]["name"].as_str() {
                    c.1.push_str(s);
                }
                if let Some(s) = call["function"]["arguments"].as_str() {
                    c.2.push_str(s);
                }
            }
        }
        Ok(())
    }
    fn finish(self) -> Result<Value> {
        if !self.done {
            bail!("stream interrupted before [DONE]");
        }
        let reason = self.finish.as_deref().context("missing finish reason")?;
        if !matches!(reason, "stop" | "tool_calls") {
            bail!("model did not complete: {reason}");
        }
        if (reason == "tool_calls") == self.calls.is_empty() {
            bail!("inconsistent tool calls and finish reason");
        }
        let mut msg = json!({"role":"assistant", "content": if self.text.is_empty() { Value::Null } else { json!(self.text) }});
        if !self.reasoning.is_empty() {
            msg["reasoning_content"] = json!(self.reasoning);
        }
        if !self.calls.is_empty() {
            let mut calls = Vec::new();
            for (_, (id, name, arguments)) in self.calls {
                if id.is_empty() || name.is_empty() {
                    bail!("incomplete tool call");
                }
                calls.push(json!({"id":id,"type":"function","function":{"name":name,"arguments":arguments}}));
            }
            msg["tool_calls"] = json!(calls);
        }
        if let Some(usage) = self.usage {
            msg["_usage"] = usage.to_json();
        }
        Ok(msg)
    }
}

/// Vision capability classification for a provider/model pair.
///
/// Rather than relying purely on brittle model-name heuristics:
/// - `Supported`: known vision-capable models on protocols that carry images.
/// - `Unsupported`: known text-only models (fail fast locally in `read` without
///   wasting an API round-trip).
/// - `Unknown`: unrecognized or future models. Nico attaches images on the
///   first request and automatically falls back to text-only degradation if the
///   provider rejects the multimodal payload (HTTP 400/422).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageSupport {
    Supported,
    Unsupported,
    Unknown,
}

pub fn image_support(provider: &str, model: &str) -> ImageSupport {
    let lower = model.trim().to_ascii_lowercase();
    match provider {
        "openai" => {
            if lower.starts_with("gpt-3.5")
                || lower.starts_with("text-")
                || lower == "o1-mini"
                || lower == "o3-mini"
                || lower.starts_with("o1-mini-")
                || lower.starts_with("o3-mini-")
            {
                ImageSupport::Unsupported
            } else if lower.starts_with("gpt-4o")
                || lower.starts_with("gpt-4.1")
                || lower.starts_with("gpt-5")
                || lower == "o3"
                || lower.starts_with("o3-pro")
                || lower.starts_with("o4-mini")
                || lower.starts_with("codex-")
            {
                ImageSupport::Supported
            } else {
                ImageSupport::Unknown
            }
        }
        "deepseek" => {
            if lower == "deepseek-flash" {
                ImageSupport::Supported
            } else if lower == "deepseek-chat"
                || lower == "deepseek-reasoner"
                || lower == "deepseek-v4-pro"
                || lower.starts_with("deepseek-v3")
                || lower.starts_with("deepseek-r1")
            {
                ImageSupport::Unsupported
            } else {
                ImageSupport::Unknown
            }
        }
        _ => ImageSupport::Unsupported,
    }
}

/// Whether `read` may attach inline images for `provider`/`model`.
///
/// Returns `false` only for known text-only models; unknown/future models are
/// attempted with automatic runtime fallback if the provider rejects images.
pub fn supports_image_input(provider: &str, model: &str) -> bool {
    image_support(provider, model) != ImageSupport::Unsupported
}

/// Extracts live image attachments (`mime_type` + non-empty `data`) from a
/// tool message's `_images` field. Persisted history strips `data`, so only
/// active-turn images are returned.
pub(crate) fn live_images(message: &Value) -> Vec<(&str, &str)> {
    message
        .get("_images")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let mime = item["mime_type"].as_str()?;
                    let data = item["data"].as_str().filter(|s| !s.is_empty())?;
                    Some((mime, data))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// True when a persisted historical tool message had its base64 images stripped.
pub(crate) fn has_omitted_history_images(message: &Value) -> bool {
    message
        .get("_images")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            !items.is_empty()
                && items
                    .iter()
                    .any(|item| item["omitted_from_history"].as_bool() == Some(true))
        })
}

pub(crate) fn has_any_live_images(messages: &[Value]) -> bool {
    messages.iter().any(|m| !live_images(m).is_empty())
}

pub(crate) fn looks_like_image_rejection(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("image")
        || lower.contains("vision")
        || lower.contains("multimodal")
        || lower.contains("input_image")
        || lower.contains("image_url")
        || lower.contains("unknown variant")
        || lower.contains("invalid_type")
        || lower.contains("expected a string")
}

fn append_note(base: &str, note: &str) -> String {
    if base.is_empty() {
        note.to_owned()
    } else {
        format!("{base}\n{note}")
    }
}

/// Placeholder result for a tool call whose outcome was never recorded.
const INTERRUPTED_TOOL_RESULT: &str = "[Tool result unavailable: the task was interrupted before this call finished, so it was not recorded.]";

/// Closes tool calls that have no recorded result.
///
/// A crash, a cancelled task or a recovery that refused to re-run a side-effectful tool
/// leaves an assistant `tool_calls` turn without all of its tool results. Providers reject
/// such a history, which would otherwise make every later request fail — including the
/// first one after the operator switched model to get unstuck. The stored session is never
/// touched: a synthetic result is added to this one request only, attributed to the same
/// provider and model that issued the calls.
pub(crate) fn close_interrupted_tool_calls(messages: &[Value]) -> Cow<'_, [Value]> {
    if !has_interrupted_tool_calls(messages) {
        return Cow::Borrowed(messages);
    }
    let mut out = Vec::with_capacity(messages.len());
    let mut index = 0usize;
    while index < messages.len() {
        let message = &messages[index];
        out.push(message.clone());
        index += 1;
        let Some(calls) = message["tool_calls"].as_array().filter(|c| !c.is_empty()) else {
            continue;
        };
        if message["role"] != "assistant" {
            continue;
        }
        let mut answered: Vec<&str> = Vec::new();
        while index < messages.len() && messages[index]["role"] == "tool" {
            if let Some(id) = messages[index]["tool_call_id"].as_str() {
                answered.push(id);
            }
            out.push(messages[index].clone());
            index += 1;
        }
        for call in calls {
            let Some(id) = call["id"].as_str() else {
                continue;
            };
            if !answered.contains(&id) {
                out.push(json!({
                    "role": "tool",
                    "tool_call_id": id,
                    "content": INTERRUPTED_TOOL_RESULT,
                    "_provider": message["_provider"],
                    "_model": message["_model"],
                    "_synthetic": true,
                }));
            }
        }
    }
    Cow::Owned(out)
}

/// True when any assistant tool call is missing its recorded result.
fn has_interrupted_tool_calls(messages: &[Value]) -> bool {
    let mut index = 0usize;
    while index < messages.len() {
        let message = &messages[index];
        index += 1;
        if message["role"] != "assistant" {
            continue;
        }
        let Some(calls) = message["tool_calls"].as_array().filter(|c| !c.is_empty()) else {
            continue;
        };
        let start = index;
        while index < messages.len() && messages[index]["role"] == "tool" {
            index += 1;
        }
        let answered = &messages[start..index];
        if calls.iter().any(|call| {
            call["id"]
                .as_str()
                .is_some_and(|id| !answered.iter().any(|m| m["tool_call_id"] == id))
        }) {
            return true;
        }
    }
    false
}

/// How one DeepSeek request configures thinking mode (Chat Completions protocol).
///
/// `reasoning_effort` accepts `none`/`low`/`high`/`max`, and the `thinking`
/// object takes precedence when present. Nico sends the `thinking` toggle only
/// when an effort was explicitly requested, so `auto` (and legacy configs)
/// produce exactly the request v0.6.1 produced: the provider's own default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Thinking<'a> {
    /// No thinking fields: the model's default policy applies.
    Default,
    /// `thinking: {type: disabled}` (effort `none`).
    Disabled,
    /// `thinking: {type: enabled}` plus `reasoning_effort: <level>`.
    Enabled(&'a str),
}

impl<'a> Thinking<'a> {
    /// Maps a resolved wire effort (`None` = auto) onto the protocol fields.
    pub fn from_effort(effort: Option<&'a str>) -> Self {
        match effort.map(str::trim).filter(|e| !e.is_empty()) {
            None => Self::Default,
            Some(level) if level.eq_ignore_ascii_case("auto") => Self::Default,
            Some(level) if level.eq_ignore_ascii_case("none") => Self::Disabled,
            Some(level) => Self::Enabled(level),
        }
    }

    fn apply(self, body: &mut Value) {
        match self {
            Self::Default => {}
            Self::Disabled => body["thinking"] = json!({"type": "disabled"}),
            Self::Enabled(level) => {
                body["thinking"] = json!({"type": "enabled"});
                body["reasoning_effort"] = json!(level);
            }
        }
    }
}

fn input(
    system: &str,
    messages: &[Value],
    model: &str,
    allow_images: bool,
    vision_support: ImageSupport,
    thinking: Thinking<'_>,
    has_tools: bool,
) -> Vec<Value> {
    let vision = allow_images && vision_support != ImageSupport::Unsupported;
    let closed = close_interrupted_tool_calls(messages);
    let messages: &[Value] = closed.as_ref();
    let mut out = vec![json!({"role":"system","content":system})];
    let mut index = 0usize;
    while index < messages.len() {
        let message = &messages[index];
        let role = message["role"].as_str().unwrap_or("");
        if role == "tool" {
            let mut image_blocks: Vec<Value> = Vec::new();
            while index < messages.len() && messages[index]["role"] == "tool" {
                let tool_msg = &messages[index];
                index += 1;
                if tool_msg["_provider"] == "openai" {
                    continue;
                }
                let images = live_images(tool_msg);
                let mut item = tool_msg.clone();
                if !images.is_empty() {
                    if vision {
                        for (mime, data) in &images {
                            image_blocks.push(json!({
                                "type": "image_url",
                                "image_url": { "url": format!("data:{mime};base64,{data}") }
                            }));
                        }
                    } else {
                        let base = item["content"].as_str().unwrap_or("");
                        let note = if !allow_images {
                            format!(
                                "[Image omitted: provider/model `{model}` rejected image input; use `bash` CLI tools to inspect metadata/text instead.]"
                            )
                        } else {
                            format!(
                                "[Image omitted: model `{model}` does not support image inputs.]"
                            )
                        };
                        item["content"] = json!(append_note(base, &note));
                    }
                } else if has_omitted_history_images(tool_msg) {
                    let base = item["content"].as_str().unwrap_or("");
                    item["content"] = json!(append_note(
                        base,
                        "[Image attachment omitted from earlier turn history; call `read` again if needed.]"
                    ));
                }
                if let Some(map) = item.as_object_mut() {
                    map.retain(|k, _| !k.starts_with('_'));
                }
                out.push(item);
            }
            if !image_blocks.is_empty() {
                let mut content = vec![json!({
                    "type": "text",
                    "text": "Attached image(s) from tool result:"
                })];
                content.extend(image_blocks);
                out.push(json!({"role": "user", "content": content}));
            }
            continue;
        }

        index += 1;
        let mut item = message.clone();
        if role == "assistant" && message["_provider"] == "openai" {
            if item["content"].as_str().is_none_or(|v| v.is_empty()) {
                continue;
            }
            if let Some(map) = item.as_object_mut() {
                map.remove("tool_calls");
            }
        }
        if role == "assistant"
            && let Some(map) = item.as_object_mut()
        {
            match thinking {
                // Reasoning produced under another mode is not replayed into a
                // non-thinking request.
                Thinking::Disabled => {
                    map.remove("reasoning_content");
                }
                // Thinking was switched on explicitly and tools are present: the
                // API wants `reasoning_content` on every historical assistant turn.
                // Turns produced without thinking (or by another provider) have
                // none to give, so they carry an empty one rather than being rewritten.
                Thinking::Enabled(_)
                    if has_tools
                        && map
                            .get("reasoning_content")
                            .and_then(Value::as_str)
                            .is_none() =>
                {
                    map.insert("reasoning_content".to_owned(), json!(""));
                }
                _ => {}
            }
        }
        if let Some(map) = item.as_object_mut() {
            map.retain(|k, _| !k.starts_with('_'));
        }
        out.push(item);
    }
    out
}

fn transient(status: u16) -> bool {
    matches!(status, 429 | 500 | 502 | 503 | 504)
}

/// Calls DeepSeek's OpenAI-compatible streaming endpoint.
///
/// A request is retried once, with a short delay, when it fails before the
/// response body starts (connection failure or a transient HTTP status). A
/// truncated stream is never retried: emitting a partial answer twice is worse
/// than reporting the failure, and the caller persists nothing for the turn.
pub async fn complete(
    base: &str,
    key: &str,
    system: &str,
    messages: &[Value],
    show_stream: bool,
    model: &str,
    timeout: u64,
) -> Result<Value> {
    complete_with_tools(
        base,
        key,
        Prompt {
            system,
            messages,
            tools: &crate::tools::definitions(),
        },
        show_stream,
        model,
        timeout,
        None,
        None,
    )
    .await
}

pub(crate) struct Prompt<'a> {
    pub system: &'a str,
    pub messages: &'a [Value],
    pub tools: &'a Value,
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn complete_with_tools(
    base: &str,
    key: &str,
    prompt: Prompt<'_>,
    show_stream: bool,
    model: &str,
    timeout: u64,
    resolved_image_support: Option<ImageSupport>,
    effort: Option<&str>,
) -> Result<Value> {
    let thinking = Thinking::from_effort(effort);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout))
        .build()?;
    let vision_support = resolved_image_support.unwrap_or_else(|| image_support("deepseek", model));
    let sending_images =
        vision_support != ImageSupport::Unsupported && has_any_live_images(prompt.messages);
    let mut allow_images = true;
    let mut degraded_images = false;
    let mut transient_retries = 0u32;
    let has_tools = prompt.tools.as_array().is_some_and(|a| !a.is_empty());
    loop {
        let mut body = json!({
            "model": model,
            "messages": input(
                prompt.system,
                prompt.messages,
                model,
                allow_images,
                vision_support,
                thinking,
                has_tools,
            ),
            "stream": true
        });
        thinking.apply(&mut body);
        if has_tools {
            body["tools"] = prompt.tools.clone();
        }
        let response = client
            .post(format!("{base}/chat/completions"))
            .bearer_auth(key)
            .json(&body)
            .send()
            .await;
        let response = match response {
            Ok(response) if response.status().is_success() => response,
            Ok(response) => {
                let status = response.status();
                let retry_after_secs = response
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok());
                let err_body = response.text().await.unwrap_or_default();
                if allow_images
                    && sending_images
                    && matches!(status.as_u16(), 400 | 422)
                    && (vision_support == ImageSupport::Unknown
                        || looks_like_image_rejection(&err_body))
                {
                    eprintln!(
                        "Model `{model}` rejected image input (HTTP {status}); retrying with text-only fallback."
                    );
                    allow_images = false;
                    degraded_images = true;
                    continue;
                }
                if crate::context::looks_like_context_overflow(status.as_u16(), &err_body) {
                    return Err(crate::context::ContextOverflowError {
                        provider: "deepseek".to_owned(),
                        detail: crate::context::sanitize_provider_error(&err_body),
                    }
                    .into());
                }
                if transient_retries < MAX_TRANSIENT_RETRIES && transient(status.as_u16()) {
                    let delay_ms = retry_after_secs
                        .map(|s| s.min(10) * 1000)
                        .unwrap_or_else(|| BASE_RETRY_DELAY_MS << transient_retries.min(4));
                    transient_retries += 1;
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    continue;
                }
                let detail = crate::context::sanitize_provider_error(&err_body);
                if detail.is_empty() {
                    bail!("model HTTP status {status}");
                }
                bail!("model HTTP status {status}: {detail}");
            }
            Err(error) => {
                let max_retries = if error.is_timeout() {
                    1
                } else {
                    MAX_TRANSIENT_RETRIES
                };
                if transient_retries < max_retries {
                    let delay_ms = BASE_RETRY_DELAY_MS << transient_retries.min(4);
                    transient_retries += 1;
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    continue;
                }
                return Err(error).context("model request failed");
            }
        };
        let mut msg = read_stream(response, show_stream).await?;
        if degraded_images {
            msg["_vision_rejected"] = json!(true);
        }
        return Ok(msg);
    }
}

async fn read_stream(response: reqwest::Response, show_stream: bool) -> Result<Value> {
    let mut stream = response.bytes_stream();
    let mut buffer = Vec::new();
    let mut acc = Accumulator::default();
    while let Some(chunk) = stream.next().await {
        buffer.extend_from_slice(&chunk.context("model stream failed")?);
        if buffer.len() > 1024 * 1024 {
            bail!("SSE event exceeds limit");
        }
        while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buffer.drain(..=pos).collect();
            let line = std::str::from_utf8(&line)?.trim_end_matches(['\r', '\n']);
            if let Some(data) = line.strip_prefix("data:") {
                let previous = acc.text.len();
                acc.event(data.trim_start())?;
                if show_stream && acc.text.len() > previous {
                    print!("{}", &acc.text[previous..]);
                    io::stdout().flush()?;
                }
            }
        }
        if acc.text.len()
            + acc.reasoning.len()
            + acc.calls.values().map(|c| c.2.len()).sum::<usize>()
            > 512 * 1024
        {
            bail!("model response exceeds limit");
        }
    }
    acc.finish()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn streaming_tool_reasoning() {
        let mut a = Accumulator::default();
        a.event(r#"{"choices":[{"delta":{"reasoning_content":"think","tool_calls":[{"index":0,"id":"id1","function":{"name":"read_doc","arguments":"{\"path\":"}}]}}]}"#).unwrap();
        a.event(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"x\"}"}}]},"finish_reason":"tool_calls"}]}"#).unwrap();
        a.event("[DONE]").unwrap();
        let m = a.finish().unwrap();
        assert_eq!(m["reasoning_content"], "think");
        assert_eq!(
            m["tool_calls"][0]["function"]["arguments"],
            r#"{"path":"x"}"#
        );
    }
    #[test]
    fn rejects_truncated() {
        let mut a = Accumulator::default();
        a.event(r#"{"choices":[{"delta":{"content":"x"},"finish_reason":"stop"}]}"#)
            .unwrap();
        assert!(a.finish().is_err());
    }
    #[test]
    fn thinking_mode_maps_onto_protocol_fields() {
        assert_eq!(Thinking::from_effort(None), Thinking::Default);
        assert_eq!(Thinking::from_effort(Some("")), Thinking::Default);
        assert_eq!(Thinking::from_effort(Some("AUTO")), Thinking::Default);
        assert_eq!(Thinking::from_effort(Some("none")), Thinking::Disabled);
        assert_eq!(
            Thinking::from_effort(Some("ultra-2")),
            Thinking::Enabled("ultra-2")
        );
        let mut body = json!({"model": "m"});
        Thinking::from_effort(Some("high")).apply(&mut body);
        assert_eq!(body["thinking"], json!({"type": "enabled"}));
        assert_eq!(body["reasoning_effort"], "high");
        let mut off = json!({});
        Thinking::from_effort(Some("none")).apply(&mut off);
        assert_eq!(off["thinking"], json!({"type": "disabled"}));
        assert!(off.get("reasoning_effort").is_none());
        let mut auto = json!({});
        Thinking::from_effort(None).apply(&mut auto);
        assert!(auto.as_object().unwrap().is_empty());
    }

    #[test]
    fn assistant_reasoning_history_follows_the_requested_mode() {
        let messages = vec![
            json!({"role": "assistant", "content": "a", "reasoning_content": "why"}),
            json!({"role": "assistant", "content": "b"}),
        ];
        // Thinking off: reasoning from a previous thinking turn is not replayed.
        let disabled = input(
            "sys",
            &messages,
            "m",
            true,
            ImageSupport::Unsupported,
            Thinking::Disabled,
            true,
        );
        assert!(disabled[1].get("reasoning_content").is_none());
        // Thinking on with tools: every assistant turn must carry the field, so a
        // turn produced without thinking gets an empty one instead of a 400.
        let enabled = input(
            "sys",
            &messages,
            "m",
            true,
            ImageSupport::Unsupported,
            Thinking::Enabled("high"),
            true,
        );
        assert_eq!(enabled[1]["reasoning_content"], "why");
        assert_eq!(enabled[2]["reasoning_content"], "");
        // Without tools the provider ignores reasoning content; nothing is invented.
        let no_tools = input(
            "sys",
            &messages,
            "m",
            true,
            ImageSupport::Unsupported,
            Thinking::Enabled("high"),
            false,
        );
        assert!(no_tools[2].get("reasoning_content").is_none());
    }

    #[test]
    fn interrupted_tool_calls_get_a_synthetic_result_only_for_that_request() {
        let messages = vec![
            json!({"role": "user", "content": "go"}),
            json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [
                    {"id": "call_1", "type": "function", "function": {"name": "bash", "arguments": "{}"}},
                    {"id": "call_2", "type": "function", "function": {"name": "read", "arguments": "{}"}},
                ],
                "_provider": "deepseek",
                "_model": "deepseek-flash",
            }),
            json!({"role": "tool", "tool_call_id": "call_1", "content": "ok"}),
        ];
        let closed = close_interrupted_tool_calls(&messages);
        assert_eq!(closed.len(), 4);
        assert_eq!(closed[3]["role"], "tool");
        assert_eq!(closed[3]["tool_call_id"], "call_2");
        assert_eq!(closed[3]["_provider"], "deepseek");
        assert_eq!(closed[3]["_synthetic"], true);
        assert!(
            closed[3]["content"]
                .as_str()
                .unwrap()
                .contains("unavailable")
        );
        // The stored history is untouched: only this request sees the placeholder.
        assert_eq!(messages.len(), 3);
    }

    #[test]
    fn vision_capability_and_multimodal_tool_degradation() {
        assert_eq!(
            image_support("deepseek", "deepseek-chat"),
            ImageSupport::Unsupported
        );
        assert_eq!(
            image_support("deepseek", "deepseek-reasoner"),
            ImageSupport::Unsupported
        );
        assert_eq!(
            image_support("deepseek", "deepseek-future-v5"),
            ImageSupport::Unknown
        );
        assert_eq!(image_support("openai", "gpt-5"), ImageSupport::Supported);
        assert_eq!(
            image_support("openai", "o3-mini"),
            ImageSupport::Unsupported
        );
        assert_eq!(
            image_support("openai", "future-codex-model"),
            ImageSupport::Unknown
        );
        assert!(!supports_image_input("deepseek", "deepseek-chat"));
        assert!(supports_image_input("deepseek", "deepseek-future-v5"));
        assert!(supports_image_input("openai", "gpt-5"));
        assert!(!supports_image_input("openai", "o3-mini"));

        let msgs = vec![json!({
            "role": "tool",
            "tool_call_id": "c1",
            "content": "Read image file [image/png]",
            "_provider": "deepseek",
            "_model": "deepseek-chat",
            "_images": [{"mime_type": "image/png", "data": "AAAA"}]
        })];
        // Text-only DeepSeek model degrades gracefully without image_url.
        let degraded = input(
            "sys",
            &msgs,
            "deepseek-chat",
            true,
            image_support("deepseek", "deepseek-chat"),
            Thinking::Default,
            true,
        );
        assert_eq!(degraded.len(), 2);
        assert!(degraded[1]["content"].as_str().unwrap().contains("omitted"));
        assert!(!degraded.iter().any(|m| m.to_string().contains("image_url")));

        // Unknown/future model attempts image_url, and degrades cleanly when allow_images=false.
        let vision = input(
            "sys",
            &msgs,
            "deepseek-future-v5",
            true,
            image_support("deepseek", "deepseek-future-v5"),
            Thinking::Default,
            true,
        );
        assert_eq!(vision.len(), 3);
        assert_eq!(vision[2]["role"], "user");
        assert!(vision[2]["content"][1]["image_url"]["url"] == "data:image/png;base64,AAAA");

        let fallback = input(
            "sys",
            &msgs,
            "deepseek-future-v5",
            false,
            image_support("deepseek", "deepseek-future-v5"),
            Thinking::Default,
            true,
        );
        assert_eq!(fallback.len(), 2);
        assert!(
            fallback[1]["content"]
                .as_str()
                .unwrap()
                .contains("rejected image input")
        );
    }
}
