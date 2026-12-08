use crate::{auth, model, openai, session, tools};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Clone)]
pub struct Settings {
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub timeout: u64,
    pub home: PathBuf,
    pub docs: PathBuf,
    pub deepseek_base: String,
    pub openai_base: String,
    pub openai_auth_base: String,
    pub allow_write: bool,
    /// Test/override credentials directory; production uses the XDG store.
    pub credentials_dir: Option<PathBuf>,
    /// Supplied by tests; production resolves the key from the private store.
    pub deepseek_key: Option<String>,
}

impl Settings {
    pub fn from_config(config: &crate::config::Config) -> Self {
        Self {
            provider: config.provider.clone(),
            model: config.model.clone(),
            effort: config.effort.clone(),
            timeout: config.timeout,
            home: config.home.clone(),
            docs: config.docs.clone(),
            deepseek_base: config.deepseek_base.clone(),
            openai_base: config.openai_base.clone(),
            openai_auth_base: config.openai_auth_base.clone(),
            allow_write: std::env::var("NICO_ALLOW_WRITE").as_deref() == Ok("1"),
            credentials_dir: None,
            deepseek_key: None,
        }
    }
}

pub async fn run_turn(
    settings: &Settings,
    id: &str,
    message: &str,
    stream: bool,
) -> Result<String> {
    if message.trim().is_empty() || message.len() > 32768 {
        bail!("invalid message");
    }
    let key = if settings.provider == "deepseek" {
        match &settings.deepseek_key {
            Some(key) => Some(key.clone()),
            None => Some(auth::deepseek()?),
        }
    } else {
        None
    };
    std::fs::create_dir_all(&settings.docs)?;
    std::fs::create_dir_all(&settings.home)?;
    auth::ensure_separate(&settings.docs)?;
    if settings
        .home
        .canonicalize()?
        .starts_with(settings.docs.canonicalize()?)
        || settings
            .docs
            .canonicalize()?
            .starts_with(settings.home.canonicalize()?)
    {
        bail!("data directory and document directory must not overlap");
    }
    let store = session::Session::open(&settings.home, id)?;
    let doc = tools::Docs::open(&settings.docs, settings.allow_write)?;
    let mut messages = store.load()?;
    messages.push(json!({"role":"user", "content": message}));
    let start = messages.len() - 1;
    for _ in 0..8 {
        let mut response = if let Some(key) = &key {
            model::complete(
                &settings.deepseek_base,
                key,
                &messages,
                stream,
                &settings.model,
                settings.timeout,
            )
            .await?
        } else {
            let dir = match &settings.credentials_dir {
                Some(dir) => dir.clone(),
                None => crate::auth::prepare()?,
            };
            openai::Client::new(
                &settings.openai_base,
                &settings.openai_auth_base,
                dir,
                settings.timeout,
            )?
            .complete(&settings.model, &settings.effort, &messages, stream)
            .await?
        };
        if settings.provider == "deepseek" {
            response["_provider"] = json!("deepseek");
            response["_model"] = json!(settings.model);
        }
        let calls = response
            .get("tool_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        messages.push(response.clone());
        if calls.is_empty() {
            let text = response["content"].as_str().unwrap_or("");
            if text.is_empty() {
                bail!("model returned an empty final response");
            }
            store.append(&messages[start..])?;
            return Ok(text.to_owned());
        }
        if calls.len() > 8 {
            bail!("too many tool calls");
        }
        for call in calls {
            let id = call["id"].as_str().context("missing tool call id")?;
            let name = call["function"]["name"]
                .as_str()
                .context("missing tool name")?;
            let args = call["function"]["arguments"]
                .as_str()
                .context("missing tool arguments")?;
            store.tool_event(&json!({"state":"started", "call_id":id, "name":name, "arguments":serde_json::from_str::<Value>(args).unwrap_or(Value::Null)}))?;
            let result = doc
                .execute(name, args)
                .unwrap_or_else(|e| format!("Tool error: {e}"));
            store.tool_event(
                &json!({"state":"finished", "call_id":id, "name":name, "result":result}),
            )?;
            messages.push(json!({"role":"tool", "tool_call_id":id, "content":result, "_provider":settings.provider, "_model":settings.model}));
        }
    }
    bail!("tool loop exceeded 8 rounds; incomplete turn not saved")
}
