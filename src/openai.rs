use crate::i18n::{t, tr};
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use fs2::FileExt;
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const EXPIRY_MARGIN_MS: u64 = 120_000;
const MAX_TRANSIENT_RETRIES: u32 = 3;
const BASE_RETRY_DELAY_MS: u64 = 500;
const MAX_PARALLEL_CALLS_PER_RESPONSE: usize = 64;
const MAX_MODELS_CATALOG_BYTES: usize = 2 * 1024 * 1024;
/// Client version sent to `GET /codex/models?client_version=...` so the backend
/// exposes current Codex subscription models without gating out new releases.
pub const CODEX_MODELS_CLIENT_VERSION: &str = "1.0.0";

/// Outcome of fetching the OpenAI ChatGPT / Codex model catalog.
#[derive(Debug)]
pub enum ModelsFetchResponse {
    NotModified,
    Ok { body: Vec<u8>, etag: Option<String> },
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn claims(token: &str) -> Result<Value> {
    let part = token.split('.').nth(1).context("invalid access token")?;
    Ok(serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(part)
            .context("invalid access token")?,
    )?)
}

fn account_of(token: &str) -> Result<String> {
    let payload = claims(token)?;
    payload["https://api.openai.com/auth"]["chatgpt_account_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .context("missing ChatGPT account id")
}

/// `exp` claim of an access token, in Unix milliseconds, when it can be read.
///
/// Public so `status` and `doctor` can report how long a stored token is good
/// for without attempting a request.
pub fn jwt_expiry_ms(token: &str) -> Option<u64> {
    claims(token)
        .ok()
        .and_then(|v| v["exp"].as_u64())
        .map(|s| s.saturating_mul(1000))
}

/// Reads the ChatGPT account identifier from `dir/openai.json` offline.
///
/// Used only to derive a one-way hashed scope fingerprint for model catalog
/// caching; callers must never persist or print the raw identifier.
pub fn account_id_from_dir(dir: &std::path::Path) -> Option<String> {
    let raw = std::fs::read(dir.join("openai.json")).ok()?;
    let value: Value = serde_json::from_slice(&raw).ok()?;
    value["access_token"]
        .as_str()
        .and_then(|t| account_of(t).ok())
        .or_else(|| {
            value["chatgpt_account_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
}

pub async fn login() -> Result<()> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()?;
    let r = client
        .post("https://auth.openai.com/api/accounts/deviceauth/usercode")
        .json(&json!({"client_id":CLIENT_ID}))
        .send()
        .await?;
    if !r.status().is_success() {
        bail!(
            "{}",
            tr("openai.err.device_auth", &[("status", &r.status())])
        );
    }
    let v: Value = r.json().await?;
    let id = v["device_auth_id"]
        .as_str()
        .context("invalid device response")?;
    let code = v["user_code"].as_str().context("invalid device response")?;
    let interval = v["interval"]
        .as_u64()
        .or_else(|| v["interval"].as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(5)
        .clamp(2, 30);
    eprintln!("{}", tr("openai.login.instructions", &[("code", &code)]));
    let deadline = Instant::now() + Duration::from_secs(900);
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_secs(interval)).await;
        let r = client
            .post("https://auth.openai.com/api/accounts/deviceauth/token")
            .json(&json!({"device_auth_id":id,"user_code":code}))
            .send()
            .await?;
        if matches!(r.status().as_u16(), 403 | 404) {
            continue;
        }
        if !r.status().is_success() {
            bail!(
                "{}",
                tr("openai.err.auth_failed", &[("status", &r.status())])
            );
        }
        let v: Value = r.json().await?;
        let auth_code = v["authorization_code"]
            .as_str()
            .context("missing authorization code")?;
        let verifier = v["code_verifier"].as_str().context("missing verifier")?;
        let r = client
            .post("https://auth.openai.com/oauth/token")
            .form(&[
                ("grant_type", "authorization_code"),
                ("client_id", CLIENT_ID),
                ("code", auth_code),
                ("code_verifier", verifier),
                (
                    "redirect_uri",
                    "https://auth.openai.com/deviceauth/callback",
                ),
            ])
            .send()
            .await?;
        if !r.status().is_success() {
            bail!(
                "{}",
                tr("openai.err.token_exchange", &[("status", &r.status())])
            );
        }
        let token: Value = r.json().await?;
        if token["access_token"].as_str().is_none() || token["refresh_token"].as_str().is_none() {
            bail!("{}", t("openai.err.token_fields"));
        }
        let mut token = token;
        token["expires_at"] = json!(now_ms() + token["expires_in"].as_u64().unwrap_or(3600) * 1000);
        crate::auth::save("openai.json", &serde_json::to_vec(&token)?)?;
        eprintln!("{}", t("openai.login.saved"));
        return Ok(());
    }
    bail!("{}", t("openai.err.timeout"))
}

#[derive(Clone)]
pub struct Access {
    pub token: String,
    pub account: String,
}

pub struct Client {
    http: reqwest::Client,
    pub base: String,
    pub auth_base: String,
    pub dir: PathBuf,
}

impl Client {
    pub fn new(base: &str, auth_base: &str, dir: PathBuf, timeout: u64) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(timeout))
                .build()?,
            base: base.trim_end_matches('/').to_owned(),
            auth_base: auth_base.trim_end_matches('/').to_owned(),
            dir,
        })
    }

    fn path(&self) -> PathBuf {
        self.dir.join("openai.json")
    }

    fn read(&self) -> Result<Value> {
        serde_json::from_slice(
            &std::fs::read(self.path()).with_context(|| t("openai.err.need_login"))?,
        )
        .with_context(|| t("openai.err.invalid_cred_file"))
    }

    fn write(&self, value: &Value) -> Result<()> {
        crate::auth::write_private(&self.dir, "openai.json", &serde_json::to_vec(value)?)
    }

    fn expiry(credentials: &Value) -> u64 {
        let token = credentials["access_token"].as_str().unwrap_or("");
        jwt_expiry_ms(token)
            .or_else(|| credentials["expires_at"].as_u64())
            .unwrap_or(0)
    }

    fn access(&self, credentials: &Value) -> Result<Access> {
        let token = credentials["access_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("missing access token; run nico-agents auth openai")?
            .to_owned();
        let account = account_of(&token).or_else(|_| {
            credentials["chatgpt_account_id"]
                .as_str()
                .map(str::to_owned)
                .context("missing ChatGPT account id; reauthenticate")
        })?;
        Ok(Access { token, account })
    }

    async fn lock(&self) -> Result<std::fs::File> {
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = std::fs::OpenOptions::new();
        options.create(true).truncate(false).write(true);
        #[cfg(unix)]
        options.mode(0o600);
        let file = options.open(self.dir.join("openai.lock"))?;
        for _ in 0..250 {
            if file.try_lock_exclusive().is_ok() {
                return Ok(file);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("OpenAI credential lock busy; another refresh is still running")
    }

    /// Returns a usable access token, refreshing at most once.
    ///
    /// `force_against` is the token that just received a 401. If another
    /// process already replaced it, that token is reused instead of refreshing.
    pub async fn ensure_access(&self, force_against: Option<&str>) -> Result<Access> {
        let _lock = self.lock().await?;
        let mut credentials = self.read()?;
        let current = credentials["access_token"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        if let Some(failed) = force_against
            && !current.is_empty()
            && current != failed
        {
            return self.access(&credentials);
        }
        let now = now_ms();
        let valid = Self::expiry(&credentials) > now + EXPIRY_MARGIN_MS;
        if valid && force_against.is_none() {
            return self.access(&credentials);
        }
        if credentials["reauth_required"].as_bool() == Some(true) {
            bail!("{}", t("openai.err.reauth_required"));
        }
        if credentials["refresh_in_flight"].as_bool() == Some(true) {
            bail!("{}", t("openai.err.refresh_in_flight"));
        }
        let refresh = credentials["refresh_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .with_context(|| t("openai.err.missing_refresh"))?
            .to_owned();
        credentials["refresh_in_flight"] = json!(true);
        self.write(&credentials)
            .context("cannot record refresh attempt; refusing to refresh")?;
        let response = self
            .http
            .post(format!("{}/oauth/token", self.auth_base))
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", &refresh),
                ("client_id", CLIENT_ID),
            ])
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(_) => bail!("{}", t("openai.err.refresh_network")),
        };
        if !response.status().is_success() {
            let status = response.status();
            credentials["reauth_required"] = json!(true);
            credentials["refresh_in_flight"] = json!(true);
            let _ = self.write(&credentials);
            bail!(
                "{}",
                tr("openai.err.refresh_rejected", &[("status", &status)])
            );
        }
        let token: Value = match response.json().await {
            Ok(token) => token,
            Err(_) => bail!("{}", t("openai.err.refresh_unreadable")),
        };
        if token["access_token"].as_str().is_none() || token["refresh_token"].as_str().is_none() {
            credentials["reauth_required"] = json!(true);
            let _ = self.write(&credentials);
            bail!("{}", t("openai.err.refresh_missing_tokens"));
        }
        let mut next = json!({
            "access_token": token["access_token"],
            "refresh_token": token["refresh_token"],
            "expires_at": now + token["expires_in"].as_u64().unwrap_or(3600) * 1000,
        });
        if let Some(id) = credentials["chatgpt_account_id"].as_str() {
            next["chatgpt_account_id"] = json!(id);
        }
        self.write(&next)
            .with_context(|| t("openai.err.persist_rotated"))?;
        eprintln!("{}", t("openai.refresh_ok"));
        self.access(&next)
    }

    async fn models_request(
        &self,
        access: &Access,
        etag: Option<&str>,
    ) -> Result<reqwest::Response> {
        let mut req = self
            .http
            .get(format!(
                "{}/codex/models?client_version={}",
                self.base, CODEX_MODELS_CLIENT_VERSION
            ))
            .bearer_auth(&access.token)
            .header("chatgpt-account-id", &access.account)
            .header("originator", "pi")
            .header("accept", "application/json");
        if let Some(etag) = etag.filter(|s| !s.is_empty()) {
            req = req.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        req.send().await.context("Codex models request failed")
    }

    /// Fetches the live model catalog from the ChatGPT / Codex subscription backend.
    ///
    /// Reuses OAuth access refresh (single 401 retry) and enforces a 2 MiB body cap.
    pub async fn fetch_models(&self, etag: Option<&str>) -> Result<ModelsFetchResponse> {
        let mut access = self.ensure_access(None).await?;
        let mut response = self.models_request(&access, etag).await?;
        if response.status().as_u16() == 401 {
            access = self.ensure_access(Some(&access.token)).await?;
            response = self.models_request(&access, etag).await?;
            if response.status().as_u16() == 401 {
                bail!("{}", t("openai.err.auth_after_refresh"));
            }
        }
        if response.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(ModelsFetchResponse::NotModified);
        }
        if !response.status().is_success() {
            let status = response.status();
            let raw_err = response.text().await.unwrap_or_default();
            let detail = crate::context::sanitize_provider_error(&raw_err);
            if detail.is_empty() {
                bail!("Codex models HTTP status {status}");
            }
            bail!("Codex models HTTP status {status}: {detail}");
        }
        let next_etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let mut stream = response.bytes_stream();
        let mut body = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.context("Codex models response stream interrupted")?;
            if body.len().saturating_add(chunk.len()) > MAX_MODELS_CATALOG_BYTES {
                bail!("Codex models response exceeded 2 MiB limit");
            }
            body.extend_from_slice(&chunk);
        }
        Ok(ModelsFetchResponse::Ok {
            body,
            etag: next_etag,
        })
    }

    async fn request(&self, access: &Access, body: &Value) -> Result<reqwest::Response> {
        self.http
            .post(format!("{}/codex/responses", self.base))
            .bearer_auth(&access.token)
            .header("chatgpt-account-id", &access.account)
            .header("originator", "pi")
            .header("OpenAI-Beta", "responses=experimental")
            .header("accept", "text/event-stream")
            .json(body)
            .send()
            .await
            .context("Codex request failed")
    }

    pub async fn complete(
        &self,
        model: &str,
        effort: &str,
        system: &str,
        messages: &[Value],
        show: bool,
    ) -> Result<Value> {
        self.complete_with_tools(
            model,
            effort,
            crate::model::Prompt {
                system,
                messages,
                tools: &crate::tools::definitions(),
            },
            show,
            None,
        )
        .await
    }

    pub(crate) async fn complete_with_tools(
        &self,
        model: &str,
        effort: &str,
        prompt: crate::model::Prompt<'_>,
        show: bool,
        resolved_image_support: Option<crate::model::ImageSupport>,
    ) -> Result<Value> {
        let tools: Vec<Value> = prompt.tools
            .as_array()
            .context("invalid tools")?
            .iter()
            .map(|v| json!({"type":"function", "name":v["function"]["name"], "description":v["function"]["description"], "parameters":v["function"]["parameters"], "strict":false}))
            .collect();
        let vision_support =
            resolved_image_support.unwrap_or_else(|| crate::model::image_support("openai", model));
        let sending_images = vision_support != crate::model::ImageSupport::Unsupported
            && crate::model::has_any_live_images(prompt.messages);
        let mut allow_images = true;
        let mut degraded_images = false;
        let mut transient_retries = 0u32;
        let mut access = self.ensure_access(None).await?;
        loop {
            let input = convert(prompt.messages, model, allow_images, vision_support)?;
            let mut reasoning = json!({"summary":"auto"});
            // `auto` (or empty) omits `reasoning.effort`: the model applies its own default.
            if let Some(level) = Some(effort.trim())
                .filter(|e| !e.is_empty() && !e.eq_ignore_ascii_case(crate::effort::AUTO))
            {
                reasoning["effort"] = json!(level);
            }
            let body = json!({"model":model,"instructions":prompt.system,"input":input,"tools":tools,"tool_choice":"auto","parallel_tool_calls":true,"stream":true,"store":false,"include":["reasoning.encrypted_content"],"reasoning":reasoning});
            let mut response = match self.request(&access, &body).await {
                Ok(r) => r,
                Err(error) => {
                    let is_timeout = error.chain().any(|c| {
                        c.downcast_ref::<reqwest::Error>()
                            .is_some_and(|e| e.is_timeout())
                    });
                    let max_retries = if is_timeout { 1 } else { MAX_TRANSIENT_RETRIES };
                    if transient_retries < max_retries {
                        let delay_ms = BASE_RETRY_DELAY_MS << transient_retries.min(4);
                        transient_retries += 1;
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                        continue;
                    }
                    return Err(error);
                }
            };
            if response.status().as_u16() == 401 {
                // Auth failure after the access token was issued: one refresh and one retry.
                access = self.ensure_access(Some(&access.token)).await?;
                response = self.request(&access, &body).await?;
                if response.status().as_u16() == 401 {
                    bail!("{}", t("openai.err.auth_after_refresh"));
                }
            }
            if !response.status().is_success() {
                let status = response.status();
                let retry_after_secs = response
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok());
                let raw_err = response.text().await.unwrap_or_default();
                if allow_images
                    && sending_images
                    && matches!(status.as_u16(), 400 | 422)
                    && (vision_support == crate::model::ImageSupport::Unknown
                        || crate::model::looks_like_image_rejection(&raw_err))
                {
                    eprintln!(
                        "Model `{model}` rejected image input (HTTP {status}); retrying with text-only fallback."
                    );
                    allow_images = false;
                    degraded_images = true;
                    continue;
                }
                if crate::context::looks_like_context_overflow(status.as_u16(), &raw_err) {
                    return Err(crate::context::ContextOverflowError {
                        provider: "openai".to_owned(),
                        detail: crate::context::sanitize_provider_error(&raw_err),
                    }
                    .into());
                }
                if transient_retries < MAX_TRANSIENT_RETRIES
                    && matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504)
                {
                    let delay_ms = retry_after_secs
                        .map(|s| s.min(10) * 1000)
                        .unwrap_or_else(|| BASE_RETRY_DELAY_MS << transient_retries.min(4));
                    transient_retries += 1;
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    continue;
                }
                let error: Value = serde_json::from_str(&raw_err).unwrap_or(Value::Null);
                // `code` is preferred; `type` carries the same kind of short enum for
                // errors such as `usage_limit_reached`, which lets an operator tell a
                // quota limit apart from a protocol failure without exposing the body.
                let code = provider_error_code(&error);
                bail!("Codex HTTP status {status}, code {code}");
            }
            let mut msg = read_stream(response, show, model).await?;
            if degraded_images {
                msg["_vision_rejected"] = json!(true);
            }
            return Ok(msg);
        }
    }
}

/// Short, safe identifier for a provider error: `code`, else `type`.
///
/// The raw body is never surfaced (it may echo request content); only a short
/// alphanumeric enum is kept so an operator can tell a quota limit
/// (`usage_limit_reached`) from an authentication or protocol failure.
fn provider_error_code(error: &Value) -> &str {
    error["error"]["code"]
        .as_str()
        .or_else(|| error["error"]["type"].as_str())
        .filter(|s| s.len() < 80 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .unwrap_or("unknown")
}

fn convert(
    messages: &[Value],
    model: &str,
    allow_images: bool,
    vision_support: crate::model::ImageSupport,
) -> Result<Vec<Value>> {
    let mut input = Vec::new();
    let closed = crate::model::close_interrupted_tool_calls(messages);
    for msg in closed.iter() {
        match msg["role"].as_str().unwrap_or("") {
            "user" => input.push(json!({"role":"user", "content":msg["content"]})),
            "assistant" => {
                if msg["_provider"] == "openai"
                    && msg["_model"] == model
                    && let Some(items) = msg["_openai_items"].as_array()
                {
                    input.extend(items.iter().cloned());
                    continue;
                }
                if let Some(text) = msg["content"].as_str().filter(|s| !s.is_empty()) {
                    input.push(json!({"role":"assistant", "content":text}));
                }
            }
            "tool" if msg["_provider"] == "openai" && msg["_model"] == model => {
                let images = crate::model::live_images(msg);
                let text = msg["content"].as_str().unwrap_or("");
                let output = if !images.is_empty()
                    && allow_images
                    && vision_support != crate::model::ImageSupport::Unsupported
                {
                    let mut parts = Vec::with_capacity(images.len() + 1);
                    if !text.trim().is_empty() {
                        parts.push(json!({"type": "input_text", "text": text}));
                    }
                    for (mime, data) in images {
                        parts.push(json!({
                            "type": "input_image",
                            "detail": "auto",
                            "image_url": format!("data:{mime};base64,{data}")
                        }));
                    }
                    Value::Array(parts)
                } else if !images.is_empty() {
                    let note = if !allow_images {
                        format!(
                            "[Image omitted: provider/model `{model}` rejected image input; use `bash` CLI tools to inspect metadata/text instead.]"
                        )
                    } else {
                        format!("[Image omitted: model `{model}` does not support image inputs.]")
                    };
                    json!(if text.is_empty() {
                        note
                    } else {
                        format!("{text}\n{note}")
                    })
                } else if crate::model::has_omitted_history_images(msg) {
                    let note = "[Image attachment omitted from earlier turn history; call `read` again if needed.]";
                    json!(if text.is_empty() {
                        note.to_owned()
                    } else {
                        format!("{text}\n{note}")
                    })
                } else {
                    msg["content"].clone()
                };
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": msg["tool_call_id"],
                    "output": output
                }));
            }
            "tool" => {}
            _ => bail!("unknown session message"),
        }
    }
    Ok(input)
}

async fn read_stream(response: reqwest::Response, show: bool, model: &str) -> Result<Value> {
    let mut stream = response.bytes_stream();
    let mut buffer = Vec::new();
    let mut items = std::collections::BTreeMap::<u64, Value>::new();
    let mut completed = false;
    let mut streamed = String::new();
    let mut usage: Option<crate::context::TokenUsage> = None;
    while let Some(chunk) = stream.next().await {
        buffer.extend_from_slice(&chunk.context("Codex stream interrupted")?);
        if buffer.len() > 1024 * 1024 {
            bail!("Codex SSE event too large");
        }
        while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buffer.drain(..=pos).collect();
            let line = std::str::from_utf8(&line)?.trim_end_matches(['\r', '\n']);
            if let Some(data) = line.strip_prefix("data:") {
                let data = data.trim_start();
                if data == "[DONE]" {
                    continue;
                }
                let event: Value = serde_json::from_str(data).context("invalid Codex event")?;
                match event["type"].as_str().unwrap_or("") {
                    "response.output_text.delta" | "response.refusal.delta" => {
                        if let Some(s) = event["delta"].as_str() {
                            streamed.push_str(s);
                            if show {
                                print!("{s}");
                                io::stdout().flush()?;
                            }
                        }
                    }
                    "response.output_item.done" => {
                        let index = event["output_index"]
                            .as_u64()
                            .context("missing output index")?;
                        items.insert(index, event["item"].clone());
                    }
                    "response.completed" => {
                        if event["response"]["status"] != "completed" {
                            bail!("Codex response not completed");
                        }
                        completed = true;
                        if let Some(u) = event["response"]
                            .get("usage")
                            .and_then(crate::context::TokenUsage::from_json)
                        {
                            usage = Some(u);
                        }
                        if let Some(output) = event["response"]["output"].as_array() {
                            for (index, item) in output.iter().enumerate() {
                                items.insert(index as u64, item.clone());
                            }
                        }
                    }
                    "response.failed" | "response.incomplete" | "error" => {
                        let detail = crate::context::sanitize_provider_error(&event.to_string());
                        if crate::context::looks_like_context_overflow(0, &detail)
                            || crate::context::looks_like_context_overflow(0, &event.to_string())
                        {
                            return Err(crate::context::ContextOverflowError {
                                provider: "openai".to_owned(),
                                detail,
                            }
                            .into());
                        }
                        bail!("Codex response failed or incomplete: {detail}")
                    }
                    _ => {}
                }
                if streamed.len() + items.values().map(|v| v.to_string().len()).sum::<usize>()
                    > 512 * 1024
                {
                    bail!("Codex output too large");
                }
            }
        }
    }
    if !completed {
        bail!("Codex stream ended before response.completed");
    }
    let items: Vec<Value> = items.into_values().collect();
    let calls: Vec<Value> = items
        .iter()
        .filter(|i| i["type"] == "function_call")
        .map(|i| json!({"id":i["call_id"],"type":"function","function":{"name":i["name"],"arguments":i["arguments"]}}))
        .collect();
    if calls.len() > MAX_PARALLEL_CALLS_PER_RESPONSE
        || calls.iter().any(|c| {
            c["id"].as_str().is_none()
                || c["function"]["name"].as_str().is_none()
                || c["function"]["arguments"].as_str().is_none()
        })
    {
        bail!("invalid Codex tool calls");
    }
    let mut msg = json!({"role":"assistant", "content": if streamed.is_empty() {Value::Null} else {json!(streamed)}, "tool_calls":calls, "_provider":"openai", "_model":model, "_openai_items":items});
    if let Some(u) = usage {
        msg["_usage"] = u.to_json();
    }
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_error_code_prefers_code_then_type() {
        assert_eq!(
            provider_error_code(
                &json!({"error": {"code": "context_length_exceeded", "type": "invalid_request_error"}})
            ),
            "context_length_exceeded"
        );
        assert_eq!(
            provider_error_code(
                &json!({"error": {"type": "usage_limit_reached", "message": "The usage limit has been reached"}})
            ),
            "usage_limit_reached"
        );
        assert_eq!(
            provider_error_code(&json!({"error": {"code": "not safe!"}})),
            "unknown"
        );
        assert_eq!(provider_error_code(&json!({})), "unknown");
    }

    #[test]
    fn provider_state_does_not_cross_models() {
        let history = vec![
            json!({"role":"assistant","content":"hello","_provider":"openai","_model":"one","_openai_items":[{"type":"reasoning","encrypted_content":"secret"}]}),
            json!({"role":"tool","content":"result","tool_call_id":"c","_provider":"openai","_model":"one"}),
        ];
        let same = convert(&history, "one", true, crate::model::ImageSupport::Unknown).unwrap();
        assert_eq!(same[0]["type"], "reasoning");
        assert_eq!(same[1]["type"], "function_call_output");
        let different =
            convert(&history, "two", true, crate::model::ImageSupport::Unknown).unwrap();
        assert_eq!(different.len(), 1);
        assert_eq!(different[0]["content"], "hello");
    }
    #[test]
    fn malformed_claims_are_rejected() {
        assert!(claims("invalid").is_err());
    }
    #[test]
    fn multimodal_tool_output_uses_input_image_or_degrades() {
        let history = vec![json!({
            "role": "tool",
            "tool_call_id": "c1",
            "content": "Read image file [image/png]",
            "_provider": "openai",
            "_model": "gpt-5",
            "_images": [{"mime_type": "image/png", "data": "AAAA"}]
        })];
        let vision = convert(
            &history,
            "gpt-5",
            true,
            crate::model::image_support("openai", "gpt-5"),
        )
        .unwrap();
        let parts = vision[0]["output"].as_array().unwrap();
        assert_eq!(parts[0]["type"], "input_text");
        assert_eq!(parts[1]["type"], "input_image");
        assert_eq!(parts[1]["image_url"], "data:image/png;base64,AAAA");

        let history_text_only = vec![json!({
            "role": "tool",
            "tool_call_id": "c1",
            "content": "Read image file [image/png]",
            "_provider": "openai",
            "_model": "o3-mini",
            "_images": [{"mime_type": "image/png", "data": "AAAA"}]
        })];
        let degraded = convert(
            &history_text_only,
            "o3-mini",
            true,
            crate::model::image_support("openai", "o3-mini"),
        )
        .unwrap();
        assert!(degraded[0]["output"].as_str().unwrap().contains("omitted"));

        let rejected = convert(
            &history,
            "gpt-5",
            false,
            crate::model::image_support("openai", "gpt-5"),
        )
        .unwrap();
        assert!(
            rejected[0]["output"]
                .as_str()
                .unwrap()
                .contains("rejected image input")
        );
    }
}
