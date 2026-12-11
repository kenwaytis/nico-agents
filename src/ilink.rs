use crate::{
    agent,
    i18n::{t, tr},
    runtime::Activity,
};
use anyhow::{Context, Result, bail};
use fs2::FileExt;
use qrcode::{QrCode, render::unicode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::sync::watch;

const BASE: &str = "https://ilinkai.weixin.qq.com";
const CHANNEL_VERSION: &str = "3.0.1/nico-0.2";
const APP_CLIENT_VERSION: &str = "196609";
const SEEN_LIMIT: usize = 1000;

pub async fn login() -> Result<()> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(40))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let qr: Value = client
        .post(format!("{BASE}/ilink/bot/get_bot_qrcode?bot_type=3"))
        .header("AuthorizationType", "ilink_bot_token")
        .header("iLink-App-Id", "bot")
        .header("iLink-App-ClientVersion", APP_CLIENT_VERSION)
        .json(&json!({"local_token_list":[]}))
        .send()
        .await
        .context("QR request failed")?
        .error_for_status()?
        .json()
        .await?;
    let token = qr["qrcode"]
        .as_str()
        .context("QR response missing qrcode")?;
    let content = qr["qrcode_img_content"]
        .as_str()
        .context("QR response missing content")?;
    let code =
        QrCode::new(content.as_bytes()).map_err(|_| anyhow::anyhow!("cannot render QR code"))?;
    println!(
        "{}",
        code.render::<unicode::Dense1x2>().quiet_zone(true).build()
    );
    eprintln!("{}", t("ilink.login.scan_prompt"));
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut host = BASE.to_owned();
    let mut pin = String::new();
    while Instant::now() < deadline {
        let mut request = client
            .get(format!("{host}/ilink/bot/get_qrcode_status"))
            .header("iLink-App-Id", "bot")
            .header("iLink-App-ClientVersion", APP_CLIENT_VERSION)
            .query(&[("qrcode", token)]);
        if !pin.is_empty() {
            request = request.query(&[("verify_code", pin.as_str())]);
        }
        let response = match request.send().await {
            Ok(r) => r,
            Err(_) => {
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };
        if !response.status().is_success() {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }
        let value: Value = response.json().await.context("invalid QR status")?;
        let status = value["status"].as_str().unwrap_or("");
        if status.contains("need_verifycode") {
            pin = rpassword::prompt_password(t("ilink.login.verify_code"))?;
            continue;
        }
        match status {
            "confirmed" => {
                let bot_token = value["bot_token"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .context("missing bot token")?;
                let owner_id = value["ilink_user_id"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .context("missing owner id in WeChat login response")?;
                let baseurl = value["baseurl"].as_str().unwrap_or(BASE);
                let url = reqwest::Url::parse(baseurl)?;
                if url.scheme() != "https"
                    || url.host_str().is_none()
                    || !url.username().is_empty()
                    || url.password().is_some()
                {
                    bail!("invalid iLink base URL");
                }
                let stored = json!({"bot_token": bot_token, "baseurl": baseurl, "ilink_bot_id":value["ilink_bot_id"], "ilink_user_id": owner_id});
                crate::auth::save("ilink.json", &serde_json::to_vec(&stored)?)?;
                eprintln!("{}", t("ilink.login.saved"));
                return Ok(());
            }
            "scaned" => {
                pin.clear();
                eprintln!("{}", t("ilink.login.scanned"));
            }
            "scaned_but_redirect" => {
                let h = value["redirect_host"]
                    .as_str()
                    .context("missing redirect host")?;
                let u = reqwest::Url::parse(&format!("https://{h}"))?;
                if u.host_str() != Some(h) || u.port().is_some() {
                    bail!("invalid redirect host");
                }
                host = format!("https://{h}");
            }
            "expired" | "verify_code_blocked" | "binded_redirect" => {
                bail!("{}", tr("ilink.login.stopped", &[("status", &status)]))
            }
            _ => {}
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    bail!("{}", t("ilink.login.timeout"))
}

#[derive(Debug)]
pub enum PollError {
    Auth(String),
    Transient(String),
    Fatal(String),
}

impl std::fmt::Display for PollError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auth(m) | Self::Transient(m) | Self::Fatal(m) => f.write_str(m),
        }
    }
}
impl std::error::Error for PollError {}

#[derive(Debug, PartialEq, Eq)]
pub enum SendOutcome {
    Delivered,
    Rejected(String),
    Unknown(String),
}

pub struct Endpoint {
    pub client: reqwest::Client,
    pub base: String,
    pub token: String,
    pub owner: String,
    pub secret: PathBuf,
}

impl Endpoint {
    pub fn new(base: &str, token: &str, owner: &str, secret: PathBuf) -> Result<Self> {
        if token.trim().is_empty() {
            bail!("missing iLink token; reauthenticate");
        }
        if owner.trim().is_empty() {
            bail!("missing owner id; reauthenticate");
        }
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(40))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            base: base.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            owner: owner.to_owned(),
            secret,
        })
    }

    /// Builds the receiver from private credentials, acquiring the single-instance lock.
    ///
    /// A second receiver is an error here; `nico serve` uses
    /// [`Self::from_private_store_with`] so it can report the conflict with its
    /// own exit code instead of a generic failure.
    pub fn from_private_store() -> Result<(Self, std::fs::File)> {
        let secret = crate::auth::prepare()?;
        let lock = acquire_receiver_lock(&secret)?;
        let endpoint = Self::from_private_store_with(secret, &lock)?;
        Ok((endpoint, lock))
    }

    /// Builds the receiver while the caller keeps holding the lock.
    pub fn from_private_store_with(secret: PathBuf, _lock: &std::fs::File) -> Result<Self> {
        let credential: Value = serde_json::from_slice(
            &std::fs::read(secret.join("ilink.json")).with_context(|| t("ilink.err.need_login"))?,
        )?;
        Self::new(
            credential["baseurl"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .context("invalid iLink base URL")?,
            credential["bot_token"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .context("invalid iLink token")?,
            credential["ilink_user_id"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .context("missing owner id; reauthenticate")?,
            secret,
        )
    }

    fn post(&self, url: String) -> reqwest::RequestBuilder {
        self.client
            .post(url)
            .bearer_auth(&self.token)
            .header("AuthorizationType", "ilink_bot_token")
            .header("iLink-App-Id", "bot")
            .header("iLink-App-ClientVersion", APP_CLIENT_VERSION)
    }

    pub async fn poll(&self, cursor: &str) -> Result<Value, PollError> {
        let response = self
            .post(format!("{}/ilink/bot/getupdates", self.base))
            .json(&json!({"get_updates_buf":cursor,"base_info":{"channel_version":CHANNEL_VERSION,"bot_agent":"Nico/0.2"}}))
            .send()
            .await
            .map_err(|e| PollError::Transient(format!("network: {}", e.without_url())))?;
        let status = response.status();
        if matches!(status.as_u16(), 401 | 403) {
            return Err(PollError::Auth("WeChat authorization expired".to_owned()));
        }
        if !status.is_success() {
            if status.is_server_error() || status.as_u16() == 429 {
                return Err(PollError::Transient(format!("HTTP {status}")));
            }
            return Err(PollError::Fatal(format!("WeChat polling HTTP {status}")));
        }
        let data: Value = response
            .json()
            .await
            .map_err(|_| PollError::Fatal("invalid WeChat response".to_owned()))?;
        let ret = data["ret"].as_i64().unwrap_or(0);
        let errcode = data["errcode"].as_i64().unwrap_or(0);
        if ret == -14 || errcode == -14 {
            return Err(PollError::Auth(
                "WeChat session paused (ret -14); reauthenticate".to_owned(),
            ));
        }
        if ret != 0 || errcode != 0 {
            return Err(PollError::Fatal(
                "WeChat polling returned an application error".to_owned(),
            ));
        }
        Ok(data)
    }

    pub async fn send(&self, pending: &Value) -> SendOutcome {
        let id = pending["id"].as_str().unwrap_or("");
        let payload = json!({"msg":{"from_user_id":"","to_user_id":pending["user"],"client_id":format!("nico-{id}"),"message_type":2,"message_state":2,"context_token":pending["context"],"item_list":[{"type":1,"text_item":{"text":pending["reply"]}}]},"base_info":{"channel_version":CHANNEL_VERSION,"bot_agent":"Nico/0.2"}});
        let response = self
            .post(format!("{}/ilink/bot/sendmessage", self.base))
            .json(&payload)
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(_) => return SendOutcome::Unknown("network".to_owned()),
        };
        let status = response.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return SendOutcome::Rejected("authorization".to_owned());
        }
        if !status.is_success() {
            return if status.is_server_error() || status.as_u16() == 429 {
                SendOutcome::Unknown(format!("HTTP {status}"))
            } else {
                SendOutcome::Rejected(format!("HTTP {status}"))
            };
        }
        let Ok(value) = response.json::<Value>().await else {
            return SendOutcome::Unknown("unreadable response".to_owned());
        };
        match value["ret"].as_i64() {
            Some(0) => SendOutcome::Delivered,
            Some(ret) => SendOutcome::Rejected(format!("ret {ret}")),
            None => SendOutcome::Delivered,
        }
    }
}

pub fn acquire_receiver_lock(secret: &Path) -> Result<std::fs::File> {
    try_acquire_receiver_lock(secret)?.with_context(|| t("ilink.err.already_running"))
}

/// Takes the single-instance lock, or reports that someone else holds it.
///
/// `None` means another receiver is running; an error means the lock file itself
/// could not be opened. The distinction matters because a duplicate start must
/// not look like a crash to systemd.
pub fn try_acquire_receiver_lock(secret: &Path) -> Result<Option<std::fs::File>> {
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    options.mode(0o600);
    let file = options.open(secret.join("ilink.lock"))?;
    Ok(file.try_lock_exclusive().ok().map(|()| file))
}

fn empty_state() -> Value {
    json!({"cursor":"", "seen":[], "pending":null})
}

pub fn load_state(secret: &Path) -> Result<Value> {
    match std::fs::read(secret.join("ilink-state.json")) {
        Ok(bytes) => {
            let mut value: Value = serde_json::from_slice(&bytes).context("invalid iLink state")?;
            if value.get("seen").is_none() {
                value["seen"] = json!([]);
            }
            if value.get("pending").is_none() {
                value["pending"] = Value::Null;
            }
            Ok(value)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(empty_state()),
        Err(e) => Err(e.into()),
    }
}

pub fn save_state(secret: &Path, state: &Value) -> Result<()> {
    crate::auth::write_private(secret, "ilink-state.json", &serde_json::to_vec(state)?)
}

#[derive(Debug, PartialEq, Eq)]
enum RecoveryAction {
    Process,
    Send,
    Done,
    Quarantine,
}

fn recovery_action(phase: &str) -> RecoveryAction {
    match phase {
        "received" => RecoveryAction::Process,
        "ready_to_send" => RecoveryAction::Send,
        "sent" => RecoveryAction::Done,
        _ => RecoveryAction::Quarantine,
    }
}

fn message_id(value: &Value) -> String {
    match &value["message_id"] {
        Value::String(s) => s.trim_matches('"').to_owned(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn text_of(value: &Value) -> String {
    value["item_list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["text_item"]["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn session_for(user: &str) -> String {
    let digest = Sha256::digest(user.as_bytes());
    format!("wechat-{:x}", digest)[..55].to_owned()
}

/// Processes the single persisted pending message, whatever its phase.
///
/// New messages and messages recovered after a restart use this same path, so a
/// given phase always produces the same outcome.
pub async fn process_pending<F, Fut>(ep: &Endpoint, state: &mut Value, turn: &F) -> Result<()>
where
    F: Fn(String, String) -> Fut,
    Fut: Future<Output = Result<String>>,
{
    match recovery_action(state["pending"]["phase"].as_str().unwrap_or("sent")) {
        RecoveryAction::Done => Ok(()),
        RecoveryAction::Quarantine => {
            quarantine_pending(ep, state)?;
            Ok(())
        }
        RecoveryAction::Process => {
            if state["pending"]["user"].as_str() != Some(ep.owner.as_str()) {
                eprintln!(
                    "Quarantining pending WeChat message whose sender does not match the currently bound owner."
                );
                quarantine_pending(ep, state)?;
                return Ok(());
            }
            let session = state["pending"]["session"]
                .as_str()
                .context("missing pending session")?
                .to_owned();
            let text = state["pending"]["text"]
                .as_str()
                .context("missing pending text")?
                .to_owned();
            mark_seen(state);
            state["pending"]["phase"] = json!("processing");
            save_state(&ep.secret, state)?;
            match turn(session, text).await {
                Ok(reply) => {
                    state["pending"]["reply"] = json!(reply);
                    state["pending"]["phase"] = json!("ready_to_send");
                    save_state(&ep.secret, state)?;
                }
                Err(_) => {
                    quarantine_pending(ep, state)?;
                    return Ok(());
                }
            }
            deliver(ep, state).await
        }
        RecoveryAction::Send => {
            if state["pending"]["user"].as_str() != Some(ep.owner.as_str()) {
                eprintln!(
                    "Quarantining unsent WeChat reply whose recipient does not match the currently bound owner."
                );
                quarantine_pending(ep, state)?;
                return Ok(());
            }
            deliver(ep, state).await
        }
    }
}

async fn deliver(ep: &Endpoint, state: &mut Value) -> Result<()> {
    // Persist the attempt before the request: a crash here must not look like success.
    state["pending"]["phase"] = json!("sending_unknown");
    save_state(&ep.secret, state)?;
    match ep.send(&state["pending"]).await {
        SendOutcome::Delivered => {
            state["pending"]["phase"] = json!("sent");
            save_state(&ep.secret, state)?;
        }
        SendOutcome::Rejected(reason) | SendOutcome::Unknown(reason) => {
            state["pending"]["send_outcome"] = json!(reason);
            quarantine_pending(ep, state)?;
        }
    }
    Ok(())
}

fn mark_seen(state: &mut Value) {
    let id = state["pending"]["id"].clone();
    let Some(seen) = state["seen"].as_array_mut() else {
        state["seen"] = json!([id]);
        return;
    };
    if !seen.contains(&id) {
        seen.push(id);
    }
    if seen.len() > SEEN_LIMIT {
        let excess = seen.len() - SEEN_LIMIT;
        seen.drain(..excess);
    }
}

fn quarantine_pending(ep: &Endpoint, state: &mut Value) -> Result<()> {
    let pending = state["pending"].clone();
    if pending.is_null() {
        return Ok(());
    }
    quarantine(&ep.secret, &pending)?;
    mark_seen(state);
    state["pending"] = Value::Null;
    save_state(&ep.secret, state)?;
    eprintln!("{}", t("ilink.quarantine.isolated"));
    Ok(())
}

/// Receives one long-poll batch, processes every message, then advances the cursor.
///
/// The cursor is saved only after the batch is handled. Already-processed
/// messages stay in the persisted seen list, so a crash before the cursor save
/// causes redelivery but not re-execution.
pub async fn poll_once<F, Fut>(ep: &Endpoint, state: &mut Value, turn: &F) -> Result<(), PollError>
where
    F: Fn(String, String) -> Fut,
    Fut: Future<Output = Result<String>>,
{
    let cursor = state["cursor"].as_str().unwrap_or("").to_owned();
    let data = ep.poll(&cursor).await?;
    if let Some(messages) = data["msgs"].as_array() {
        for message in messages {
            if message["message_type"].as_i64() != Some(1) {
                continue;
            }
            if message["from_user_id"].as_str() != Some(ep.owner.as_str()) {
                continue;
            }
            let id = message_id(message);
            if id.is_empty() {
                eprintln!("Ignored inbound message without an id.");
                continue;
            }
            let text = text_of(message);
            let Some(context) = message["context_token"].as_str().filter(|s| !s.is_empty()) else {
                eprintln!("Ignored inbound message without reply context.");
                continue;
            };
            if text.is_empty() {
                continue;
            }
            let seen = state["seen"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(id.as_str())));
            if seen {
                continue;
            }
            state["pending"] = json!({"id":id,"user":ep.owner,"context":context,"text":text,"session":session_for(&ep.owner),"phase":"received"});
            save_state(&ep.secret, state).map_err(|e| PollError::Fatal(e.to_string()))?;
            process_pending(ep, state, turn)
                .await
                .map_err(|e| PollError::Fatal(e.to_string()))?;
        }
    }
    if let Some(next) = data["get_updates_buf"].as_str().filter(|s| !s.is_empty()) {
        state["cursor"] = json!(next);
        save_state(&ep.secret, state).map_err(|e| PollError::Fatal(e.to_string()))?;
    }
    Ok(())
}

/// Something the receive loop reports about its own progress.
///
/// The receiver uses it to keep the runtime status document current; tests use
/// it to observe phases. `()` is the no-op implementation. The `Send` bound keeps
/// `run_loop` usable from a spawned task.
pub trait Observer: Send {
    fn phase(&mut self, _phase: &str, _detail: &str) {}
    fn polled(&mut self) {}
    fn message(&mut self) {}
}

impl Observer for () {}

/// Runs the receiver until `shutdown` completes.
pub async fn run_loop<F, Fut, S>(
    ep: &Endpoint,
    state: &mut Value,
    turn: &F,
    shutdown: S,
    backoff: Duration,
    observer: &mut dyn Observer,
) -> Result<()>
where
    F: Fn(String, String) -> Fut,
    Fut: Future<Output = Result<String>>,
    S: Future<Output = ()>,
{
    tokio::pin!(shutdown);
    tokio::select! {
        _ = &mut shutdown => return Ok(()),
        result = process_pending(ep, state, turn) => result?,
    }
    let mut failures = 0u32;
    loop {
        let seen_before = state["seen"].as_array().map_or(0, Vec::len);
        let result = tokio::select! {
            _ = &mut shutdown => return Ok(()),
            result = poll_once(ep, state, turn) => result,
        };
        match result {
            Ok(()) => {
                failures = 0;
                observer.phase("receiving", "long polling WeChat");
                observer.polled();
                if state["seen"].as_array().map_or(0, Vec::len) != seen_before {
                    observer.message();
                }
            }
            Err(PollError::Auth(message)) => {
                observer.phase("stopped", &message);
                bail!("{}", tr("ilink.err.poll_auth", &[("message", &message)]));
            }
            Err(PollError::Fatal(message)) => {
                observer.phase("stopped", &message);
                bail!("{message}");
            }
            Err(PollError::Transient(message)) => {
                failures = failures.saturating_add(1);
                eprintln!("{}", tr("ilink.poll.backoff", &[("message", &message)]));
                observer.phase("backoff", &message);
                let delay = backoff.saturating_mul(1u32 << failures.min(5));
                tokio::select! {
                    _ = &mut shutdown => return Ok(()),
                    _ = tokio::time::sleep(delay) => {}
                }
            }
        }
    }
}

#[cfg(unix)]
async fn shutdown_signal() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

/// Handles one authorized inbound message.
///
/// Runtime commands (`/model`, `/effort`) are answered here, before any model
/// call and without touching a session document, so they still work when the
/// model is unavailable or out of quota. Everything else becomes a normal turn.
/// Configuration edited from the CLI is re-read at this boundary: a turn that is
/// already running keeps the selection it started with.
pub async fn handle_message(
    settings: &agent::Settings,
    runtime: &crate::modelctl::Runtime,
    activity: &Activity,
    base_session: &str,
    text: &str,
) -> Result<String> {
    activity.poke();
    let _busy = activity.enter();
    let mut settings = settings.clone();
    if let Some(reply) = runtime.handle(&mut settings, text).await {
        return Ok(reply);
    }
    if let Err(error) = runtime.reload(&mut settings) {
        eprintln!(
            "{}",
            tr(
                "model.runtime.config_unreadable",
                &[("error", &crate::setup::one_line(&error))]
            )
        );
    }
    let active_session = crate::lifecycle::resolve_active_session(&settings, base_session)
        .unwrap_or_else(|_| base_session.to_owned());
    agent::run_channel_turn(&settings, &active_session, text).await
}

pub async fn serve(ep: Endpoint, settings: agent::Settings) -> Result<()> {
    let mut state = load_state(&ep.secret)?;
    let mut recorder = crate::state::Recorder::start(&settings.home, "bound")?;
    recorder.phase("starting", "connecting to WeChat");
    let activity = Activity::new();
    let (stop_tx, stop_rx) = watch::channel(false);
    let dreaming = tokio::spawn(crate::dream::scheduler(
        settings.clone(),
        activity.clone(),
        stop_rx,
    ));
    let model_refresh = tokio::spawn(crate::models::scheduler(
        settings.clone(),
        stop_tx.subscribe(),
    ));
    // Journald gets plain lines: no art, no ANSI, no interactive spinner.
    eprintln!("{}", t("ilink.serve.started"));
    // Any inbound message cancels a running Dreaming run and takes priority.
    // `/model` and `/effort` are answered by the runtime itself, before the agent
    // sees the text; the same path is exercised by the receiver tests.
    let runtime = std::sync::Arc::new(crate::modelctl::Runtime::new());
    let turn = |base_session: String, text: String| {
        let settings = settings.clone();
        let activity = activity.clone();
        let runtime = runtime.clone();
        async move { handle_message(&settings, &runtime, &activity, &base_session, &text).await }
    };
    let shutdown = async move {
        shutdown_signal().await;
        let _ = stop_tx.send(true);
    };
    let result = run_loop(
        &ep,
        &mut state,
        &turn,
        shutdown,
        Duration::from_secs(1),
        &mut recorder,
    )
    .await;
    dreaming.abort();
    model_refresh.abort();
    crate::tools::kill_all_children();
    crate::tools::cleanup_temp_files();
    recorder.finish();
    result
}

impl Observer for crate::state::Recorder {
    fn phase(&mut self, phase: &str, detail: &str) {
        crate::state::Recorder::phase(self, phase, detail);
        crate::state::Recorder::flush(self);
    }
    fn polled(&mut self) {
        crate::state::Recorder::polled(self);
    }
    fn message(&mut self) {
        crate::state::Recorder::message(self);
    }
}

fn quarantine_dir(secret: &Path) -> PathBuf {
    secret.join("quarantine")
}

fn validated_name(name: &str) -> Result<String> {
    let name = name.trim_end_matches(".json");
    if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("{}", t("quarantine.err.invalid_name"));
    }
    Ok(name.to_ascii_lowercase())
}

fn quarantine(secret: &Path, pending: &Value) -> Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    let dir = secret.join("quarantine");
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let id = pending["id"]
        .as_str()
        .context("pending message missing id")?;
    let name = format!("{:x}.json", Sha256::digest(id.as_bytes()));
    if dir.join(&name).exists() {
        return Ok(());
    }
    let record = json!({"received_at": crate::openai::now_ms(), "message": pending});
    crate::auth::write_private(&dir, &name, &serde_json::to_vec_pretty(&record)?)?;
    Ok(())
}

pub fn quarantine_list() -> Result<()> {
    quarantine_list_in(&crate::auth::prepare()?)
}

pub fn quarantine_list_in(secret: &Path) -> Result<()> {
    let dir = quarantine_dir(secret);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            println!("{}", t("quarantine.empty"));
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    let mut rows = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        rows.push(format!(
            "{}  phase={}  id={}  received_at={}",
            path.file_stem().unwrap_or_default().to_string_lossy(),
            value["message"]["phase"].as_str().unwrap_or("?"),
            value["message"]["id"].as_str().unwrap_or("?"),
            value["received_at"].as_u64().unwrap_or(0),
        ));
    }
    rows.sort();
    if rows.is_empty() {
        println!("{}", t("quarantine.empty"));
    } else {
        for row in rows {
            println!("{row}");
        }
    }
    Ok(())
}

fn read_quarantine(secret: &Path, name: &str) -> Result<(PathBuf, Value)> {
    let path = quarantine_dir(secret).join(format!("{name}.json"));
    let value =
        serde_json::from_slice(&std::fs::read(&path).with_context(|| t("quarantine.err.unknown"))?)
            .with_context(|| t("quarantine.err.invalid"))?;
    Ok((path, value))
}

pub fn quarantine_show(name: &str) -> Result<()> {
    quarantine_show_in(&crate::auth::prepare()?, name)
}

pub fn quarantine_show_in(secret: &Path, name: &str) -> Result<()> {
    let (_, value) = read_quarantine(secret, &validated_name(name)?)?;
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

pub fn quarantine_discard(name: &str) -> Result<()> {
    quarantine_discard_in(&crate::auth::prepare()?, name)
}

pub fn quarantine_discard_in(secret: &Path, name: &str) -> Result<()> {
    let (path, _) = read_quarantine(secret, &validated_name(name)?)?;
    std::fs::remove_file(path)?;
    println!("{}", t("quarantine.removed"));
    Ok(())
}

/// Puts a quarantined message back into the persisted pending slot.
///
/// Only phases with a known-safe action are accepted by default. Re-running a
/// message whose tools may already have executed requires `force`.
pub fn quarantine_retry(name: &str, force: bool) -> Result<()> {
    quarantine_retry_in(&crate::auth::prepare()?, name, force)
}

pub fn quarantine_retry_in(secret: &Path, name: &str, force: bool) -> Result<()> {
    let (path, record) = read_quarantine(secret, &validated_name(name)?)?;
    let message = record["message"].clone();
    let phase = message["phase"].as_str().unwrap_or("");
    let has_reply = message["reply"].as_str().is_some_and(|r| !r.is_empty());
    let next_phase = match phase {
        "received" => "received",
        "ready_to_send" | "send_failed" if has_reply => "ready_to_send",
        "processing" | "sending_unknown" => {
            if !force {
                bail!(
                    "{}",
                    tr("quarantine.err.force_needed", &[("phase", &phase)])
                );
            }
            if has_reply {
                "ready_to_send"
            } else {
                "received"
            }
        }
        _ => bail!("{}", tr("quarantine.err.unretryable", &[("phase", &phase)])),
    };
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    options.mode(0o600);
    let lock = options.open(secret.join("ilink.lock"))?;
    if lock.try_lock_exclusive().is_err() {
        bail!("{}", t("quarantine.err.receiver_running"));
    }
    let mut state = load_state(secret)?;
    if !state["pending"].is_null() && state["pending"]["phase"] != "sent" {
        bail!("{}", t("quarantine.err.pending_exists"));
    }
    let mut message = message;
    message["phase"] = json!(next_phase);
    message.as_object_mut().map(|m| m.remove("send_outcome"));
    state["pending"] = message;
    save_state(secret, &state)?;
    std::fs::remove_file(path)?;
    if next_phase == "received" {
        eprintln!("{}", t("quarantine.requeued_process"));
    } else {
        eprintln!("{}", t("quarantine.requeued_send"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_decisions_are_conservative() {
        assert_eq!(recovery_action("received"), RecoveryAction::Process);
        assert_eq!(recovery_action("ready_to_send"), RecoveryAction::Send);
        assert_eq!(recovery_action("sent"), RecoveryAction::Done);
        assert_eq!(recovery_action("processing"), RecoveryAction::Quarantine);
        assert_eq!(
            recovery_action("sending_unknown"),
            RecoveryAction::Quarantine
        );
        assert_eq!(recovery_action("send_failed"), RecoveryAction::Quarantine);
    }
    #[test]
    fn quarantine_keeps_uncertain_send_without_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let one = json!({"id":"12", "phase":"sending_unknown", "reply":"answer"});
        quarantine(dir.path(), &one).unwrap();
        quarantine(dir.path(), &json!({"id":"12", "phase":"sent"})).unwrap();
        let entries: Vec<_> = std::fs::read_dir(dir.path().join("quarantine"))
            .unwrap()
            .collect();
        assert_eq!(entries.len(), 1);
        let saved: Value =
            serde_json::from_slice(&std::fs::read(entries[0].as_ref().unwrap().path()).unwrap())
                .unwrap();
        assert_eq!(saved["message"]["phase"], "sending_unknown");
    }
    #[test]
    fn quarantine_names_are_validated() {
        assert!(validated_name("../state").is_err());
        assert!(validated_name(&"a".repeat(64)).is_ok());
    }
}
