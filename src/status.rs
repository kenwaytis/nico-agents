//! `nico status`: what Nico is doing right now, from real sources only.
//!
//! Every line has a defined source, and the wording keeps four different things
//! apart: a value that is **configured**, a credential that is
//! **authenticated**, a channel that is **connected**, and a process that is
//! **running**. Nothing here infers `Connected` from a credential file on disk
//! or `Running` from a configuration value.
//!
//! Sources: systemd for the service, the runtime status document for the
//! receive loop, the credential store for authentication, the Dreaming
//! checkpoint and run lock for Dreaming.

use crate::{
    auth::{self, ModelCredential},
    config::Config,
    context::ContextWindowSource,
    dream,
    i18n::{Lang, t, tr},
    lifecycle,
    service::{self, Availability},
    session,
    state::{self, RuntimeState},
    task,
    ux::{Accent, Ui},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceView {
    Running,
    Foreground,
    Stopped,
    Failed,
    NotInstalled,
    Unsupported,
}

impl ServiceView {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Foreground => "Running (foreground)",
            Self::Stopped => "Stopped",
            Self::Failed => "Failed",
            Self::NotInstalled => "Not installed",
            Self::Unsupported => "Not available",
        }
    }

    pub fn localized(self) -> String {
        self.localized_in(crate::i18n::current())
    }

    pub fn localized_in(self, lang: Lang) -> String {
        match self {
            Self::Running => crate::i18n::t_in(lang, "status.service.running"),
            Self::Foreground => crate::i18n::t_in(lang, "status.service.foreground"),
            Self::Stopped => crate::i18n::t_in(lang, "status.service.stopped"),
            Self::Failed => crate::i18n::t_in(lang, "status.service.failed"),
            Self::NotInstalled => crate::i18n::t_in(lang, "status.service.not_installed"),
            Self::Unsupported => crate::i18n::t_in(lang, "status.service.unsupported"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelView {
    NotConfigured,
    Configured,
    Connected,
    LastKnown,
    Expired,
}

impl ChannelView {
    pub fn label(self) -> &'static str {
        match self {
            Self::NotConfigured => "Not configured",
            Self::Configured => "Configured",
            Self::Connected => "Connected",
            Self::LastKnown => "Last known",
            Self::Expired => "Authorization expired",
        }
    }

    pub fn localized(self) -> String {
        match self {
            Self::NotConfigured => t("status.channel.not_configured"),
            Self::Configured => t("status.channel.configured"),
            Self::Connected => t("status.channel.connected"),
            Self::LastKnown => t("status.channel.last_known"),
            Self::Expired => t("status.channel.expired"),
        }
    }
}

/// The state of the WeChat owner binding as far as it can be known without a
/// network request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerView {
    NotBound,
    Authorized,
    /// A receiver recorded an authorization failure: the binding exists on disk
    /// but WeChat refuses it until `nico auth ilink` runs again.
    Expired,
    /// Credentials exist, the receiver is running, and no failure has been seen.
    Unknown,
}

impl OwnerView {
    pub fn label(self) -> &'static str {
        match self {
            Self::NotBound => "Not bound",
            Self::Authorized => "Authorized",
            Self::Expired => "Authorization expired",
            Self::Unknown => "Bound · unverified",
        }
    }

    pub fn localized(self) -> String {
        match self {
            Self::NotBound => t("status.owner.not_bound"),
            Self::Authorized => t("status.owner.authorized"),
            Self::Expired => t("status.owner.expired"),
            Self::Unknown => t("status.owner.unknown"),
        }
    }
}

/// Local availability, not a claim that DeepSeek accepted the credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebView {
    Disabled,
    MissingCredential,
    Configured,
}

impl WebView {
    pub(crate) fn detect(enabled: bool) -> Self {
        if !enabled {
            Self::Disabled
        } else if auth::deepseek_present() {
            Self::Configured
        } else {
            Self::MissingCredential
        }
    }

    pub(crate) fn detail_key(self) -> &'static str {
        match self {
            Self::Disabled => crate::i18n::key("web.disabled"),
            Self::MissingCredential => crate::i18n::key("web.missing"),
            Self::Configured => crate::i18n::key("web.configured"),
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::MissingCredential => "missing-credential",
            Self::Configured => "configured",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub config_path: PathBuf,
    pub config_exists: bool,
    pub workspace: PathBuf,
    pub workspace_ready: bool,
    pub provider: String,
    pub model: String,
    pub credentials: ModelCredential,
    pub web: WebView,
    pub service: ServiceView,
    pub service_reason: Option<String>,
    pub uptime_secs: Option<u64>,
    pub pid: u32,
    pub rss_bytes: Option<u64>,
    pub cgroup_bytes: Option<u64>,
    pub runtime: Option<RuntimeState>,
    pub channel: ChannelView,
    pub owner: OwnerView,
    pub dreaming_enabled: bool,
    pub dreaming_running: bool,
    pub last_dream_ms: u64,
    pub last_dream_status: String,
    /// When the last Dreaming attempt started; 0 means no run was ever recorded.
    pub dream_attempted: bool,
    pub dream_schedule: String,
    pub dream_timezone: String,
    pub next_rotation_ms: u64,
    pub next_rotation_display: String,
    pub rotation_pending: bool,
    pub rotation_pending_day: Option<String>,
    pub rotation_phase: String,
    /// Awake, Dreaming and Compaction selections, resolved offline.
    pub model_states: Vec<crate::modelctl::RoleState>,
    pub context_window_tokens: usize,
    pub effective_context_window_tokens: Option<usize>,
    pub max_output_tokens: Option<usize>,
    pub context_window_source: ContextWindowSource,
    pub metadata_source: ContextWindowSource,
    pub metadata_fetched_at_ms: Option<u64>,
    pub image_support: crate::model::ImageSupport,
    pub compaction_enabled: bool,
    pub compaction_threshold: f64,
    pub compaction_target_ratio: f64,
    pub compaction_model: Option<String>,
    pub active_session: Option<String>,
    pub active_context_tokens: usize,
    pub compaction_count: u64,
    pub current_task: Option<task::TaskRecord>,
}

/// The credential state the runtime would use for this provider.
fn provider_credentials(config: &Config) -> ModelCredential {
    auth::model_credential(&config.provider)
}

/// Who is allowed to talk to Nico, and whether that permission is still good.
///
/// A stored owner id is *not* the same as a working authorization: WeChat can
/// invalidate the bot token (`ret -14`), which the receiver records in the
/// runtime document. Both facts are combined here.
fn owner_view(bound: bool, channel: ChannelView, runtime: Option<&RuntimeState>) -> OwnerView {
    if !bound {
        return OwnerView::NotBound;
    }
    if channel == ChannelView::Expired
        || runtime.is_some_and(|state| {
            state.phase == "stopped" && state.detail.to_lowercase().contains("authoriz")
        })
    {
        return OwnerView::Expired;
    }
    if channel == ChannelView::Connected {
        return OwnerView::Authorized;
    }
    OwnerView::Unknown
}

fn channel_view(has_credentials: bool, runtime: Option<&RuntimeState>) -> ChannelView {
    let now = crate::runtime::now_ms();
    match runtime {
        Some(state) if state.phase == "receiving" && state.is_live(now) => ChannelView::Connected,
        Some(state) if state.phase == "stopped" && state.detail.contains("authorization") => {
            ChannelView::Expired
        }
        Some(state) if state.last_poll_ms > 0 => ChannelView::LastKnown,
        _ if has_credentials => ChannelView::Configured,
        _ => ChannelView::NotConfigured,
    }
}

/// Collects everything `status` shows. Never fails because of one missing piece.
pub fn collect() -> Result<Snapshot> {
    let config = Config::load()?;
    let config_exists = config.path.exists();
    let workspace_ready = config.workspace.join("AGENTS.md").is_file();
    let runtime = state::load(&config.home).unwrap_or(None);
    let now = crate::runtime::now_ms();
    // Liveness means: same boot, same process, fresh heartbeat. A PID alone is
    // not evidence - it is reused after a reboot or an unrelated crash.
    let live = runtime.as_ref().is_some_and(|state| state.is_live(now));
    let pid = runtime.as_ref().map_or(0, |state| state.pid);

    let availability = service::availability();
    let service_status = match availability {
        Availability::Systemd => service::status().unwrap_or(None),
        Availability::Unsupported(_) => None,
    };
    let service = match (&availability, &service_status) {
        (Availability::Unsupported(_), _) => ServiceView::Unsupported,
        (_, None) => {
            if live {
                ServiceView::Foreground
            } else {
                ServiceView::NotInstalled
            }
        }
        (_, Some(status)) if status.is_active() => ServiceView::Running,
        (_, Some(status)) if status.is_failed() => ServiceView::Failed,
        (_, Some(_)) => {
            if live {
                ServiceView::Foreground
            } else {
                ServiceView::Stopped
            }
        }
    };
    let (uptime_secs, cgroup_bytes) = match (&service, &service_status) {
        (ServiceView::Running, Some(status)) => {
            let uptime = status.uptime_secs(service::system_uptime_us().unwrap_or(0));
            (uptime, status.memory_current)
        }
        _ => {
            let uptime = runtime.as_ref().and_then(|state| {
                (live && state.started_ms > 0).then(|| now.saturating_sub(state.started_ms) / 1000)
            });
            (uptime, None)
        }
    };
    let rss_pid = match &service {
        ServiceView::Running => service_status.as_ref().map_or(pid, |s| s.main_pid),
        _ if live => pid,
        _ => 0,
    };

    let checkpoint = dream::load(&config.home).unwrap_or_default();
    let dreaming_running = dream::running(&config.home).unwrap_or(false);
    let daily = lifecycle::load(&config.home).unwrap_or_default();
    let next_rotation_ms = lifecycle::next_rotation_ms(&config.dream, &daily, now).unwrap_or(now);
    let next_rotation_display = config
        .dream
        .resolved_timezone()
        .map(|tz| tz.format_local_short(next_rotation_ms))
        .unwrap_or_else(|_| crate::runtime::format_utc(next_rotation_ms));

    let settings = crate::agent::Settings::from_config(&config);
    let caps = crate::models::resolve_capabilities_offline(
        &settings,
        &config.provider,
        &config.model,
        true,
        now,
    );
    let active_session = daily
        .primary_active_session()
        .map(str::to_owned)
        .or_else(|| {
            session::list(&config.sessions).ok().and_then(|mut list| {
                list.sort_by_key(|a| std::cmp::Reverse(a.modified_ms));
                list.first()
                    .and_then(|e| e.name.strip_suffix(".jsonl").map(str::to_owned))
            })
        });
    let session_index = active_session
        .as_deref()
        .and_then(|sid| session::read_index_readonly(&config.sessions, sid));
    let active_context_tokens = session_index
        .as_ref()
        .map(|idx| {
            if idx.last_input_tokens > 0 {
                idx.last_input_tokens as usize
            } else {
                idx.active_tokens_est
            }
        })
        .unwrap_or(0);
    let compaction_count = session_index.as_ref().map_or(0, |idx| idx.compaction_count);
    let compaction_model = if config.context.compaction.provider.is_some()
        || config.context.compaction.model.is_some()
    {
        Some(format!(
            "{}/{}",
            config
                .context
                .compaction
                .provider
                .as_deref()
                .unwrap_or(&config.provider),
            config
                .context
                .compaction
                .model
                .as_deref()
                .unwrap_or(&config.model)
        ))
    } else {
        None
    };
    let current_task = task::list_all(&config.home).ok().and_then(|tasks| {
        tasks
            .iter()
            .find(|t| t.phase.is_active())
            .cloned()
            .or_else(|| tasks.into_iter().next())
    });

    let bound = auth::ilink_present();
    let channel = channel_view(bound, runtime.as_ref());
    let owner = owner_view(bound, channel, runtime.as_ref());

    Ok(Snapshot {
        config_path: config.path.clone(),
        config_exists,
        workspace: config.workspace.clone(),
        workspace_ready,
        provider: provider_name(&config.provider).to_owned(),
        model: if config.model.is_empty() {
            "(unset)".to_owned()
        } else {
            config.model.clone()
        },
        credentials: provider_credentials(&config),
        web: WebView::detect(config.web_enabled),
        service,
        service_reason: availability.reason().map(str::to_owned),
        uptime_secs,
        pid: rss_pid,
        rss_bytes: service::process_rss(rss_pid),
        cgroup_bytes,
        runtime,
        channel,
        owner,
        dreaming_enabled: config.dream.enabled,
        dreaming_running,
        last_dream_ms: checkpoint.last_success_ms,
        last_dream_status: checkpoint.last_status,
        dream_attempted: checkpoint.last_attempt_ms > 0,
        dream_schedule: config.dream.schedule,
        dream_timezone: config.dream.timezone,
        next_rotation_ms,
        next_rotation_display,
        rotation_pending: daily.is_rotation_pending(),
        rotation_pending_day: daily.pending_day,
        rotation_phase: daily.rotation_phase.as_str().to_owned(),
        model_states: crate::modelctl::states(&settings),
        context_window_tokens: caps.context_window_tokens,
        effective_context_window_tokens: caps.effective_context_window_tokens,
        max_output_tokens: caps.max_output_tokens,
        context_window_source: caps.window_source,
        metadata_source: caps.metadata_source,
        metadata_fetched_at_ms: caps.fetched_at_ms,
        image_support: caps.image_support,
        compaction_enabled: config.context.compaction.enabled,
        compaction_threshold: config.context.compaction.threshold,
        compaction_target_ratio: config.context.compaction.target_ratio,
        compaction_model,
        active_session,
        active_context_tokens,
        compaction_count,
        current_task,
    })
}

pub fn provider_name(provider: &str) -> &str {
    match provider {
        "openai" => "OpenAI Subscription",
        "deepseek" => "DeepSeek API",
        other => other,
    }
}

pub fn provider_name_localized(provider: &str) -> String {
    match provider {
        "openai" | "OpenAI Subscription" => t("status.provider.openai"),
        "deepseek" | "DeepSeek API" => t("status.provider.deepseek"),
        other => other.to_owned(),
    }
}

fn role_state(
    snapshot: &Snapshot,
    role: crate::modelctl::Role,
) -> Option<&crate::modelctl::RoleState> {
    snapshot
        .model_states
        .iter()
        .find(|state| state.role == role)
}

/// `auto → high (model default)` plus the environment override that wins over the file.
fn role_effort_line(state: &crate::modelctl::RoleState) -> String {
    let mut text = state.effort_text();
    if let Some(var) = state.env_effort {
        text.push_str(&format!(
            " · {}",
            tr("status.env_override", &[("vars", &var)])
        ));
    }
    text
}

/// Human-readable duration: `2d 14h 36m`, `14m 8s`, `42s`.
pub fn duration(seconds: u64) -> String {
    if seconds >= 86_400 {
        format!(
            "{}d {}h {}m",
            seconds / 86_400,
            (seconds % 86_400) / 3600,
            (seconds % 3600) / 60
        )
    } else if seconds >= 3600 {
        format!("{}h {}m", seconds / 3600, (seconds % 3600) / 60)
    } else if seconds >= 60 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format!("{seconds}s")
    }
}

pub fn duration_localized(seconds: u64) -> String {
    if seconds >= 86_400 {
        tr(
            "status.duration.days",
            &[
                ("d", &(seconds / 86_400)),
                ("h", &((seconds % 86_400) / 3600)),
                ("m", &((seconds % 3600) / 60)),
            ],
        )
    } else if seconds >= 3600 {
        tr(
            "status.duration.hours",
            &[("h", &(seconds / 3600)), ("m", &((seconds % 3600) / 60))],
        )
    } else if seconds >= 60 {
        tr(
            "status.duration.minutes",
            &[("m", &(seconds / 60)), ("s", &(seconds % 60))],
        )
    } else {
        tr("status.duration.seconds", &[("s", &seconds)])
    }
}

pub fn bytes(value: u64) -> String {
    const KIB: f64 = 1024.0;
    let value = value as f64;
    if value >= KIB * KIB {
        format!("{:.1} MiB", value / (KIB * KIB))
    } else if value >= KIB {
        format!("{:.1} KiB", value / KIB)
    } else {
        format!("{} B", value as u64)
    }
}

/// Renders the status board.
pub fn render(ui: &Ui, snapshot: &Snapshot) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(String::new());
    // The character appears only when the output is decorated: status is also
    // read by scripts and in logs, where art would be noise.
    let mood = if snapshot.dreaming_running {
        crate::art::Mood::Dreaming
    } else {
        crate::art::Mood::Awake
    };
    if ui.color()
        && ui.width >= 30
        && let Some(art) = crate::art::render(ui, mood, false)
    {
        lines.extend(art.iter().cloned());
        lines.push(String::new());
    }
    lines.push(format!("  {}", ui.title(&t("status.title"))));
    lines.push(String::new());
    let column = [
        t("status.row.service"),
        t("status.row.uptime"),
        t("status.row.pid"),
        t("status.row.rss"),
        t("status.row.cgroup"),
        t("status.row.provider"),
        t("status.row.model"),
        t("status.row.effort"),
        t("status.row.dream_model"),
        t("status.row.compaction_model"),
        t("status.row.context"),
        t("status.row.compaction"),
        t("status.row.session"),
        t("status.row.task"),
        t("status.row.credentials"),
        t("web.label"),
        t("status.row.wechat"),
        t("status.row.owner"),
        t("status.row.dreaming"),
        t("status.row.last_dream"),
        t("status.row.next_rotation"),
        t("status.row.rotation"),
        t("status.row.workspace"),
        t("status.row.config"),
    ]
    .iter()
    .map(|text| crate::ux::display_width(text))
    .max()
    .unwrap_or(14)
    .max(14);
    let label = |ui: &Ui, name: &str, value: String, accent: Accent| {
        ui.row(name, &ui.accent(accent, &value), column)
    };
    let service_accent = match snapshot.service {
        ServiceView::Running | ServiceView::Foreground => Accent::Green,
        ServiceView::Failed => Accent::Red,
        ServiceView::Stopped => Accent::Yellow,
        _ => Accent::Dim,
    };
    lines.push(label(
        ui,
        &t("status.row.service"),
        snapshot.service.localized(),
        service_accent,
    ));
    if let Some(uptime) = snapshot.uptime_secs {
        lines.push(label(
            ui,
            &t("status.row.uptime"),
            duration_localized(uptime),
            Accent::Bold,
        ));
    }
    if snapshot.pid > 0 {
        lines.push(label(
            ui,
            &t("status.row.pid"),
            snapshot.pid.to_string(),
            Accent::Bold,
        ));
    }
    if let Some(rss) = snapshot.rss_bytes {
        lines.push(label(ui, &t("status.row.rss"), bytes(rss), Accent::Bold));
    }
    if let Some(cgroup) = snapshot.cgroup_bytes {
        lines.push(label(
            ui,
            &t("status.row.cgroup"),
            bytes(cgroup),
            Accent::Bold,
        ));
    }
    lines.push(String::new());
    lines.push(label(
        ui,
        &t("status.row.provider"),
        provider_name_localized(&snapshot.provider),
        Accent::Bold,
    ));
    let mut model_text = if snapshot.model == "(unset)" {
        t("common.unset")
    } else {
        snapshot.model.clone()
    };
    let awake_state = role_state(snapshot, crate::modelctl::Role::Awake);
    if let Some(awake) = awake_state {
        // The file value is not what runs when the environment wins; say which one.
        let vars: Vec<&str> = [awake.env_provider, awake.env_model]
            .into_iter()
            .flatten()
            .collect();
        if !vars.is_empty() {
            model_text = format!(
                "{model_text} · {}",
                tr("status.env_override", &[("vars", &vars.join(", "))])
            );
        }
    }
    lines.push(label(ui, &t("status.row.model"), model_text, Accent::Bold));
    if let Some(awake) = awake_state {
        lines.push(label(
            ui,
            &t("status.row.effort"),
            role_effort_line(awake),
            Accent::Dim,
        ));
        for (role, key) in [
            (
                crate::modelctl::Role::Dreaming,
                crate::i18n::key("status.row.dream_model"),
            ),
            (
                crate::modelctl::Role::Compaction,
                crate::i18n::key("status.row.compaction_model"),
            ),
        ] {
            let Some(state) = role_state(snapshot, role) else {
                continue;
            };
            let same = state.provider == awake.provider
                && state.model == awake.model
                && state.resolution.configured == awake.resolution.configured;
            if same {
                continue;
            }
            lines.push(label(
                ui,
                &t(key),
                format!("{} · {}", state.model_text(), role_effort_line(state)),
                Accent::Dim,
            ));
        }
    }
    let ctx_window = snapshot
        .effective_context_window_tokens
        .unwrap_or(snapshot.context_window_tokens);
    let ctx_pct = format_context_pct(snapshot.active_context_tokens, ctx_window);
    lines.push(label(
        ui,
        &t("status.row.context"),
        tr(
            "status.context.value",
            &[
                ("used", &snapshot.active_context_tokens),
                ("window", &ctx_window),
                ("pct", &ctx_pct),
                ("source", &snapshot.context_window_source.as_str()),
            ],
        ),
        match snapshot.context_window_source {
            ContextWindowSource::FallbackConservative => Accent::Yellow,
            _ => Accent::Dim,
        },
    ));
    let comp_state = if snapshot.compaction_enabled {
        t("common.enabled")
    } else {
        t("common.disabled")
    };
    let thr_pct = (snapshot.compaction_threshold * 100.0).round() as u32;
    let tgt_pct = (snapshot.compaction_target_ratio * 100.0).round() as u32;
    lines.push(label(
        ui,
        &t("status.row.compaction"),
        tr(
            "status.compaction.value",
            &[
                ("state", &comp_state),
                ("threshold", &thr_pct),
                ("target", &tgt_pct),
                ("count", &snapshot.compaction_count),
            ],
        ),
        Accent::Dim,
    ));
    if let Some(sid) = &snapshot.active_session {
        lines.push(label(
            ui,
            &t("status.row.session"),
            sid.clone(),
            Accent::Dim,
        ));
    }
    if let Some(task) = &snapshot.current_task {
        let task_accent = match task.phase {
            task::TaskPhase::Blocked => Accent::Red,
            task::TaskPhase::Completed => Accent::Green,
            task::TaskPhase::Cancelled => Accent::Yellow,
            _ => Accent::Purple,
        };
        let detail = tr(
            "status.task.value",
            &[
                ("phase", &task.phase.as_str()),
                ("model_calls", &task.model_calls),
                ("tool_calls", &task.tool_calls),
                ("compactions", &task.compactions),
            ],
        );
        lines.push(label(ui, &t("status.row.task"), detail, task_accent));
    }
    // A stored key is not an authenticated one: only an unexpired access token is
    // evidence by itself, and even that is labelled as what it is.
    let credential_accent = match snapshot.credentials {
        ModelCredential::Missing | ModelCredential::Reauthorize => Accent::Red,
        ModelCredential::Stored | ModelCredential::RefreshOnUse => Accent::Yellow,
        ModelCredential::AccessToken { .. } => Accent::Green,
    };
    lines.push(label(
        ui,
        &t("status.row.credentials"),
        snapshot.credentials.describe(),
        credential_accent,
    ));
    lines.push(label(
        ui,
        &t("web.label"),
        t(snapshot.web.detail_key()),
        if snapshot.web == WebView::Configured {
            Accent::Yellow
        } else {
            Accent::Dim
        },
    ));
    let channel_accent = match snapshot.channel {
        ChannelView::Connected => Accent::Green,
        ChannelView::Configured | ChannelView::LastKnown => Accent::Yellow,
        ChannelView::Expired => Accent::Red,
        ChannelView::NotConfigured => Accent::Dim,
    };
    lines.push(label(
        ui,
        &t("status.row.wechat"),
        snapshot.channel.localized(),
        channel_accent,
    ));
    let owner_accent = match snapshot.owner {
        OwnerView::Authorized => Accent::Green,
        OwnerView::NotBound => Accent::Dim,
        OwnerView::Expired => Accent::Red,
        OwnerView::Unknown => Accent::Yellow,
    };
    lines.push(label(
        ui,
        &t("status.row.owner"),
        snapshot.owner.localized(),
        owner_accent,
    ));
    let dreaming = if !snapshot.dreaming_enabled {
        t("status.dream.disabled")
    } else if snapshot.dreaming_running {
        t("status.dream.running")
    } else {
        t("status.dream.idle")
    };
    lines.push(label(
        ui,
        &t("status.row.dreaming"),
        dreaming,
        if snapshot.dreaming_running {
            Accent::Purple
        } else {
            Accent::Bold
        },
    ));
    lines.push(label(
        ui,
        &t("status.row.last_dream"),
        if snapshot.last_dream_ms == 0 {
            if snapshot.last_dream_status.is_empty() {
                t("common.never")
            } else {
                format!("{} ({})", t("common.never"), snapshot.last_dream_status)
            }
        } else if snapshot.last_dream_status.is_empty() {
            crate::runtime::format_utc(snapshot.last_dream_ms)
        } else {
            format!(
                "{} ({})",
                crate::runtime::format_utc(snapshot.last_dream_ms),
                snapshot.last_dream_status
            )
        },
        Accent::Dim,
    ));
    lines.push(label(
        ui,
        &t("status.row.next_rotation"),
        if snapshot.dreaming_running {
            t("status.dream.after_run")
        } else {
            snapshot.next_rotation_display.clone()
        },
        Accent::Dim,
    ));
    if snapshot.rotation_pending {
        let day = snapshot.rotation_pending_day.as_deref().unwrap_or("today");
        lines.push(label(
            ui,
            &t("status.row.rotation"),
            tr(
                "status.rotation.pending",
                &[("phase", &snapshot.rotation_phase), ("day", &day)],
            ),
            Accent::Yellow,
        ));
    }
    lines.push(String::new());
    lines.push(label(
        ui,
        &t("status.row.workspace"),
        if snapshot.workspace_ready {
            t("status.workspace.ready")
        } else {
            t("status.workspace.uninitialized")
        },
        if snapshot.workspace_ready {
            Accent::Green
        } else {
            Accent::Yellow
        },
    ));
    lines.push(label(
        ui,
        &t("status.row.config"),
        snapshot.config_path.display().to_string(),
        Accent::Dim,
    ));
    lines.push(String::new());
    // Setup comes first: on a fresh host, the missing pieces matter more than
    // the service manager, which is only worth mentioning once Nico is running
    // somewhere.
    let (verdict_text, verdict_accent) =
        if !snapshot.workspace_ready || snapshot.credentials.needs_login() {
            (t("status.verdict.needs_setup"), Accent::Yellow)
        } else {
            match snapshot.service {
                ServiceView::Running | ServiceView::Foreground => {
                    (t("status.verdict.purring"), Accent::Green)
                }
                ServiceView::Failed => (t("status.verdict.failed"), Accent::Red),
                ServiceView::Unsupported => (t("status.verdict.unsupported"), Accent::Yellow),
                ServiceView::NotInstalled => (t("status.verdict.not_installed"), Accent::Yellow),
                ServiceView::Stopped => (t("status.verdict.stopped"), Accent::Yellow),
            }
        };
    lines.push(format!("  {}", ui.accent(verdict_accent, &verdict_text)));
    lines.push(String::new());
    lines
}

/// Machine-readable form for scripts.
pub fn render_json(snapshot: &Snapshot) -> Value {
    json!({
        "service": {
            "state": match snapshot.service {
                ServiceView::Running => "running",
                ServiceView::Foreground => "foreground",
                ServiceView::Stopped => "stopped",
                ServiceView::Failed => "failed",
                ServiceView::NotInstalled => "not-installed",
                ServiceView::Unsupported => "unsupported",
            },
            "reason": snapshot.service_reason,
            "pid": snapshot.pid,
            "uptime_secs": snapshot.uptime_secs,
            "rss_bytes": snapshot.rss_bytes,
            "cgroup_bytes": snapshot.cgroup_bytes,
        },
        "provider": snapshot.provider,
        "model": snapshot.model,
        "model_selection": snapshot
            .model_states
            .iter()
            .map(|state| (state.role.as_str().to_owned(), crate::modelctl::state_json(state)))
            .collect::<serde_json::Map<_, _>>(),
        "credentials": match snapshot.credentials {
            ModelCredential::Missing => "missing",
            ModelCredential::Stored => "stored",
            ModelCredential::AccessToken { .. } => "authenticated",
            ModelCredential::RefreshOnUse => "refresh-on-use",
            ModelCredential::Reauthorize => "reauthorize",
        },
        "web": {"provider": "deepseek", "state": snapshot.web.code()},
        "channel": match snapshot.channel {
            ChannelView::NotConfigured => "not-configured",
            ChannelView::Configured => "configured",
            ChannelView::Connected => "connected",
            ChannelView::LastKnown => "last-known",
            ChannelView::Expired => "expired",
        },
        "owner": match snapshot.owner {
            OwnerView::NotBound => "not-bound",
            OwnerView::Authorized => "authorized",
            OwnerView::Expired => "expired",
            OwnerView::Unknown => "unknown",
        },
        "context": {
            "window_tokens": snapshot.context_window_tokens,
            "effective_window_tokens": snapshot.effective_context_window_tokens,
            "max_output_tokens": snapshot.max_output_tokens,
            "window_source": snapshot.context_window_source.as_str(),
            "metadata_source": snapshot.metadata_source.as_str(),
            "metadata_fetched_at_ms": snapshot.metadata_fetched_at_ms,
            "image_support": match snapshot.image_support {
                crate::model::ImageSupport::Supported => "supported",
                crate::model::ImageSupport::Unsupported => "unsupported",
                crate::model::ImageSupport::Unknown => "unknown",
            },
            "active_tokens": snapshot.active_context_tokens,
            "compaction": {
                "enabled": snapshot.compaction_enabled,
                "threshold": snapshot.compaction_threshold,
                "target_ratio": snapshot.compaction_target_ratio,
                "model": snapshot.compaction_model,
                "count": snapshot.compaction_count,
            },
        },
        "session": {
            "active": snapshot.active_session,
        },
        "task": snapshot.current_task.as_ref().map(|t| t.to_json()),
        "dreaming": {
            "enabled": snapshot.dreaming_enabled,
            "running": snapshot.dreaming_running,
            "schedule": snapshot.dream_schedule,
            "timezone": snapshot.dream_timezone,
            "last_success_ms": snapshot.last_dream_ms,
            "last_status": snapshot.last_dream_status,
            "next_rotation_ms": snapshot.next_rotation_ms,
            "next_rotation": snapshot.next_rotation_display,
            "rotation_pending": snapshot.rotation_pending,
            "rotation_phase": snapshot.rotation_phase,
            "rotation_pending_day": snapshot.rotation_pending_day,
        },
        "workspace": snapshot.workspace,
        "workspace_ready": snapshot.workspace_ready,
        "config": snapshot.config_path,
    })
}

/// Exit code for `nico status`: 0 running, 1 attention needed, 2 not installed.
pub fn exit_code(snapshot: &Snapshot) -> i32 {
    match snapshot.service {
        ServiceView::Running | ServiceView::Foreground => 0,
        ServiceView::NotInstalled => 2,
        _ => 1,
    }
}

/// Formats context usage percentage cleanly: `0`, `3.3` (1 decimal when < 10%), or integer `>= 10`.
pub(crate) fn format_context_pct(used: usize, window: usize) -> String {
    if window == 0 || used == 0 {
        return "0".to_owned();
    }
    let pct = (used as f64 / window as f64) * 100.0;
    if pct < 10.0 {
        format!("{pct:.1}")
    } else {
        format!("{}", pct.round() as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_are_compact_and_exact() {
        assert_eq!(duration(42), "42s");
        assert_eq!(duration(68), "1m 8s");
        assert_eq!(duration(3900), "1h 5m");
        assert_eq!(duration(2 * 86_400 + 14 * 3600 + 36 * 60), "2d 14h 36m");
    }

    #[test]
    fn sizes_use_binary_units() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(1536), "1.5 KiB");
        assert_eq!(bytes(7_130_316), "6.8 MiB");
    }

    #[test]
    fn a_credential_alone_never_reads_as_connected() {
        assert_eq!(channel_view(false, None), ChannelView::NotConfigured);
        assert_eq!(channel_view(true, None), ChannelView::Configured);
        // A stopped record with an old poll is history, not a connection.
        let old = RuntimeState {
            pid: 1,
            started_ms: 1,
            updated_ms: 1,
            phase: "receiving".into(),
            detail: String::new(),
            last_poll_ms: 1,
            last_message_ms: 0,
            channel: "bound".into(),
            ..RuntimeState::default()
        };
        assert_eq!(channel_view(true, Some(&old)), ChannelView::LastKnown);
        let expired = RuntimeState {
            phase: "stopped".into(),
            detail: "WeChat authorization expired".into(),
            ..old.clone()
        };
        assert_eq!(channel_view(true, Some(&expired)), ChannelView::Expired);
        // A fresh heartbeat from this very process is the only "Connected" case.
        let fresh = RuntimeState {
            pid: std::process::id(),
            started_ms: crate::runtime::now_ms(),
            updated_ms: crate::runtime::now_ms(),
            phase: "receiving".into(),
            detail: String::new(),
            last_poll_ms: crate::runtime::now_ms(),
            last_message_ms: 0,
            channel: "bound".into(),
            boot_id: state::self_identity().0,
            proc_start: state::self_identity().1,
        };
        if fresh.owns_process() {
            assert_eq!(channel_view(true, Some(&fresh)), ChannelView::Connected);
        }
        // A fresh timestamp is not enough: the process has to be the one named.
        // Only a platform with /proc can prove that.
        let impostor = RuntimeState {
            boot_id: "00000000-0000-0000-0000-000000000000".into(),
            ..fresh.clone()
        };
        if !state::self_identity().0.is_empty() {
            assert_eq!(channel_view(true, Some(&impostor)), ChannelView::LastKnown);
        }
    }

    #[test]
    fn the_owner_is_not_authorized_merely_because_a_file_exists() {
        assert_eq!(
            owner_view(false, ChannelView::NotConfigured, None),
            OwnerView::NotBound
        );
        // Bound on disk but no live connection: honest "unverified", not "Authorized".
        assert_eq!(
            owner_view(true, ChannelView::Configured, None),
            OwnerView::Unknown
        );
        assert_eq!(
            owner_view(true, ChannelView::LastKnown, None),
            OwnerView::Unknown
        );
        assert_eq!(
            owner_view(true, ChannelView::Connected, None),
            OwnerView::Authorized
        );
        // A recorded authorization failure outranks the stored binding.
        let runtime = RuntimeState {
            phase: "stopped".into(),
            detail: "WeChat authorization expired".into(),
            ..RuntimeState::default()
        };
        assert_eq!(
            owner_view(true, ChannelView::Expired, Some(&runtime)),
            OwnerView::Expired
        );
    }

    #[test]
    fn credential_states_never_claim_more_than_the_files_show() {
        assert_eq!(ModelCredential::Missing.describe(), "Missing");
        assert!(ModelCredential::Missing.needs_login());
        assert_eq!(ModelCredential::Stored.describe(), "Stored · unverified");
        assert!(!ModelCredential::Stored.needs_login());
        assert!(ModelCredential::Reauthorize.needs_login());
        assert_eq!(
            ModelCredential::AccessToken {
                expires_in_secs: 3600
            }
            .describe(),
            "Authenticated · access valid 1h 0m"
        );
        assert_eq!(
            ModelCredential::RefreshOnUse.describe(),
            "Access token expired · refreshes on next use"
        );
    }

    #[test]
    fn provider_names_are_human_readable() {
        assert_eq!(provider_name("openai"), "OpenAI Subscription");
        assert_eq!(provider_name("deepseek"), "DeepSeek API");
        assert_eq!(provider_name("other"), "other");
    }
}
