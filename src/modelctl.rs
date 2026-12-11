//! Model selection and reasoning-effort control: the Runtime Control Plane.
//!
//! Choosing a model is not something the agent does with a tool; it is what the
//! operator does *to* the agent, from the CLI, from a terminal chat or from
//! WeChat. So this module owns no model registry of its own: provider catalogs
//! discovered in [`crate::models`] remain the only source of truth, and a
//! selection is just `(provider, model, effort)` written atomically into
//! `config.toml`.
//!
//! Four things are kept apart:
//!
//! * the **role** a selection applies to (Awake, Dreaming, Compaction), each with
//!   its own configuration keys and its own inheritance rule,
//! * the **configured** effort (what the operator wrote, `auto` by default),
//! * what the provider **advertises** for that model, and
//! * the value actually put **on the wire**, which is decided at request time by
//!   [`crate::effort`] and never by this module.
//!
//! Runtime commands (`/model`, `/effort`) are parsed here, without a model call
//! and without touching a session document: a reply is produced directly from
//! configuration and the local catalog cache, so it still works when the model
//! is unavailable, out of quota or failing.

use crate::{
    agent::{Mode, ModelChoice, Settings},
    config::Config,
    configure,
    context::ModelCapabilities,
    effort::{self, EffortResolution, EffortStatus, EffortSupport},
    i18n::{Lang, t, t_in, tr, tr_in},
    models::{self, CatalogModelEntry, ModelAvailability},
    prompt::{Choice, Terminal},
    runtime::now_ms,
    ux::Ui,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Mutex};

/// A place a model can be configured for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Awake,
    Dreaming,
    Compaction,
}

/// The three configuration keys that define one role's model selection.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RoleKeys {
    pub provider: &'static str,
    pub model: &'static str,
    pub effort: &'static str,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Awake, Role::Dreaming, Role::Compaction];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Awake => "awake",
            Self::Dreaming => "dreaming",
            Self::Compaction => "compaction",
        }
    }

    /// Accepts the short and long spellings an operator might type.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "awake" | "main" | "chat" => Some(Self::Awake),
            "dream" | "dreaming" => Some(Self::Dreaming),
            "compaction" | "compact" => Some(Self::Compaction),
            _ => None,
        }
    }

    pub fn label(self) -> String {
        self.label_in(crate::i18n::current())
    }

    pub fn label_in(self, lang: Lang) -> String {
        match self {
            Self::Awake => t_in(lang, "model.role.awake"),
            Self::Dreaming => t_in(lang, "model.role.dreaming"),
            Self::Compaction => t_in(lang, "model.role.compaction"),
        }
    }

    pub(crate) fn keys(self) -> RoleKeys {
        match self {
            Self::Awake => RoleKeys {
                provider: "provider",
                model: "model",
                effort: "reasoning_effort",
            },
            Self::Dreaming => RoleKeys {
                provider: "dream.provider",
                model: "dream.model",
                effort: "dream.reasoning_effort",
            },
            Self::Compaction => RoleKeys {
                provider: "context.compaction.provider",
                model: "context.compaction.model",
                effort: "context.compaction.reasoning_effort",
            },
        }
    }

    /// Environment variables that override this role's file configuration.
    fn env_names(self) -> [&'static str; 3] {
        match self {
            Self::Awake => ["NICO_PROVIDER", "NICO_MODEL", "NICO_REASONING_EFFORT"],
            Self::Dreaming => [
                "NICO_DREAM_PROVIDER",
                "NICO_DREAM_MODEL",
                "NICO_DREAM_REASONING_EFFORT",
            ],
            Self::Compaction => [
                "NICO_CONTEXT_COMPACTION_PROVIDER",
                "NICO_CONTEXT_COMPACTION_MODEL",
                "NICO_CONTEXT_COMPACTION_REASONING_EFFORT",
            ],
        }
    }
}

/// The model a role resolves to, including its inheritance bookkeeping.
pub fn choice_for(settings: &Settings, role: Role) -> ModelChoice {
    match role {
        Role::Awake => settings.awake_model(),
        Role::Dreaming => settings.dream_model(),
        Role::Compaction => settings.compaction_model(Mode::Awake),
    }
}

/// Everything an operator needs to know about one role's selection, offline.
#[derive(Clone, Debug)]
pub struct RoleState {
    pub role: Role,
    pub provider: String,
    pub model: String,
    /// The model was inherited from Awake rather than configured for this role.
    pub model_inherited: bool,
    /// The effort was inherited from Awake rather than configured for this role.
    pub effort_inherited: bool,
    pub resolution: EffortResolution,
    /// Levels an operator may choose for this model (provider order, plus DeepSeek's
    /// thinking-off toggle when the model has adjustable thinking).
    pub levels: Vec<String>,
    pub caps: ModelCapabilities,
    /// Environment variables that currently override this role's file configuration.
    pub env_provider: Option<&'static str>,
    pub env_model: Option<&'static str>,
    pub env_effort: Option<&'static str>,
}

impl RoleState {
    pub fn model_text(&self) -> String {
        format!("{}/{}", self.provider, self.model)
    }

    /// Human-readable effort: configured value first, then what the model will use.
    pub fn effort_text(&self) -> String {
        effort_text(&self.resolution, self.effort_inherited)
    }
}

/// Renders a resolved effort for humans: configured value, then the effective one.
pub fn effort_text(resolution: &EffortResolution, inherited: bool) -> String {
    effort_text_in(crate::i18n::current(), resolution, inherited)
}

fn effort_text_in(lang: Lang, resolution: &EffortResolution, inherited: bool) -> String {
    let level = &resolution.configured;
    match resolution.status {
        EffortStatus::Auto => match resolution.effective() {
            effort::Effective::ModelDefault(default) => {
                tr_in(lang, "model.effort.auto_model", &[("level", &default)])
            }
            _ => t_in(lang, "model.effort.auto_provider"),
        },
        EffortStatus::Supported if inherited => {
            tr_in(lang, "model.effort.inherited", &[("level", &level)])
        }
        EffortStatus::Supported => level.clone(),
        EffortStatus::Unverified => tr_in(lang, "model.effort.unverified", &[("level", &level)]),
        EffortStatus::Unsupported => tr_in(lang, "model.effort.not_sent", &[("level", &level)]),
        EffortStatus::NotAdjustable => tr_in(lang, "model.effort.fixed", &[("level", &level)]),
        EffortStatus::InheritedDropped => {
            tr_in(lang, "model.effort.inherited_dropped", &[("level", &level)])
        }
    }
}

/// Collects one role's state from configuration and the local catalog cache.
///
/// Never touches the network: `nico status`, `nico config` and offline
/// `nico doctor` all call this and must stay usable without a connection.
pub fn state(settings: &Settings, role: Role) -> RoleState {
    let choice = choice_for(settings, role);
    let caps = caps_for(settings, role, &choice.provider, &choice.model);
    let resolution = choice.effort_resolution(&caps);
    let support = EffortSupport::of(&caps);
    let levels = effort::selectable_levels(&caps.provider, &support);
    let set = |name: &'static str| {
        std::env::var(name)
            .is_ok_and(|value| !value.trim().is_empty())
            .then_some(name)
    };
    let [provider_env, model_env, effort_env] = role.env_names();
    let model_inherited = match role {
        Role::Awake => false,
        Role::Dreaming => settings.dream.provider.is_none() && settings.dream.model.is_none(),
        Role::Compaction => {
            settings.context.compaction.provider.is_none()
                && settings.context.compaction.model.is_none()
        }
    };
    RoleState {
        role,
        provider: choice.provider,
        model: choice.model,
        model_inherited,
        effort_inherited: choice.inherited_from.is_some(),
        resolution,
        levels,
        caps,
        env_provider: set(provider_env),
        env_model: set(model_env),
        env_effort: set(effort_env),
    }
}

impl RoleState {
    /// Every environment variable overriding this role, in configuration order.
    pub fn env_overrides(&self) -> Vec<&'static str> {
        [self.env_provider, self.env_model, self.env_effort]
            .into_iter()
            .flatten()
            .collect()
    }
}

/// All three roles, in display order.
pub fn states(settings: &Settings) -> Vec<RoleState> {
    Role::ALL
        .into_iter()
        .map(|role| state(settings, role))
        .collect()
}

/// Capabilities for a model a role is about to point at.
pub fn caps_for(settings: &Settings, role: Role, provider: &str, model: &str) -> ModelCapabilities {
    let is_primary =
        role == Role::Awake || (provider == settings.provider && model == settings.model);
    models::resolve_capabilities_offline(settings, provider, model, is_primary, now_ms())
}

fn normalize_provider(raw: &str) -> Result<String> {
    let provider = raw.trim().to_ascii_lowercase();
    match provider.as_str() {
        "deepseek" | "openai" => Ok(provider),
        _ => anyhow::bail!(tr("model.err.provider", &[("provider", &raw)])),
    }
}

fn normalize_model(raw: &str) -> Result<String> {
    let model = raw.trim();
    if model.is_empty() {
        anyhow::bail!("{}", t("model.err.model"));
    }
    if model.len() > 128 || model.chars().any(char::is_whitespace) {
        anyhow::bail!(tr("model.err.model_invalid", &[("model", &model)]));
    }
    Ok(model.to_owned())
}

/// Splits `provider/model` (a bare model name keeps the given provider).
pub fn parse_target(raw: &str, default_provider: &str) -> Result<(String, String)> {
    let text = raw.trim();
    if text.is_empty() {
        anyhow::bail!("{}", t("model.err.target"));
    }
    match text.split_once('/') {
        Some((provider, model)) => Ok((normalize_provider(provider)?, normalize_model(model)?)),
        None => {
            if text.chars().all(|c| c.is_ascii_digit()) {
                anyhow::bail!(tr("model.err.target_number", &[("value", &text)]));
            }
            let provider = normalize_provider(default_provider)?;
            Ok((provider, normalize_model(text)?))
        }
    }
}

/// Rejects an explicit level the target model is known not to accept.
///
/// A level the provider lists is accepted verbatim (so a level released after
/// this binary keeps working), `auto` is always accepted, and a model whose
/// metadata is missing keeps manual configuration working.
pub fn check_level(
    provider: &str,
    model: &str,
    caps: &ModelCapabilities,
    level: &str,
) -> Result<()> {
    let level = effort::validate_syntax(level)?;
    if level == effort::AUTO {
        return Ok(());
    }
    let support = EffortSupport::of(caps);
    match &support {
        EffortSupport::Levels(_) => {
            let selectable = effort::selectable_levels(provider, &support);
            if selectable.iter().any(|l| l.eq_ignore_ascii_case(&level)) {
                Ok(())
            } else {
                anyhow::bail!(tr(
                    "model.err.effort_unsupported",
                    &[
                        ("level", &level),
                        ("provider", &provider),
                        ("model", &model),
                        ("levels", &selectable.join(", ")),
                    ]
                ))
            }
        }
        EffortSupport::NotAdjustable => anyhow::bail!(tr(
            "model.err.effort_fixed",
            &[
                ("level", &level),
                ("provider", &provider),
                ("model", &model)
            ]
        )),
        EffortSupport::Unknown => Ok(()),
    }
}

/// How a write should treat the effort.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EffortEdit {
    /// Leave the configured value alone.
    Keep,
    /// Write an explicit value (`auto` included).
    Set(String),
    /// Remove the override so the role inherits again (Awake falls back to `auto`).
    Inherit,
}

/// One complete selection, committed as a single configuration change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub role: Role,
    pub provider: String,
    pub model: String,
    pub effort: EffortEdit,
}

impl Selection {
    /// Changes the model and keeps the configured effort.
    pub fn model_only(role: Role, provider: &str, model: &str) -> Self {
        Self {
            role,
            provider: provider.to_owned(),
            model: model.to_owned(),
            effort: EffortEdit::Keep,
        }
    }
}

/// Writes a selection in one validated atomic update.
///
/// `provider`, `model` and `effort` are validated before anything is written and
/// the whole file is parsed as the runtime would parse it, so a reader never sees
/// a new model with the previous provider or a half-removed inheritance.
pub fn apply(selection: &Selection) -> Result<PathBuf> {
    let provider = normalize_provider(&selection.provider)?;
    let model = normalize_model(&selection.model)?;
    let keys = selection.role.keys();
    let mut edits: Vec<(&'static str, Option<String>)> =
        vec![(keys.provider, Some(provider)), (keys.model, Some(model))];
    match &selection.effort {
        EffortEdit::Keep => {}
        EffortEdit::Set(value) => {
            let level = effort::validate_syntax(value)?;
            edits.push((keys.effort, Some(level)));
        }
        EffortEdit::Inherit => {
            if selection.role == Role::Awake {
                // Awake has no model to inherit from; `auto` is its explicit default.
                edits.push((keys.effort, Some(effort::AUTO.to_owned())));
            } else {
                edits.push((keys.effort, None));
            }
        }
    }
    configure::apply_edits(&edits)
}

/// Writes only the effort for one role, leaving the model untouched.
pub fn apply_effort(role: Role, value: &str) -> Result<PathBuf> {
    let level = effort::validate_syntax(value)?;
    let keys = role.keys();
    configure::apply_edits(&[(keys.effort, Some(level))])
}

/// Removes a secondary role's overrides so it follows Awake again.
pub fn inherit(role: Role) -> Result<PathBuf> {
    if role == Role::Awake {
        anyhow::bail!("{}", t("model.err.inherit_awake"));
    }
    let keys = role.keys();
    configure::apply_edits(&[
        (keys.provider, None),
        (keys.model, None),
        (keys.effort, None),
    ])
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// One operator-facing note about a selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnosis {
    pub message: String,
    pub fix: Option<String>,
    /// `false` for information that needs no action (an unverified level is sent as-is).
    pub warning: bool,
}

/// Explains why a configured effort will not reach the model, with a repair command.
pub fn diagnose(state: &RoleState) -> Option<Diagnosis> {
    diagnose_in(crate::i18n::current(), state)
}

pub fn diagnose_in(lang: Lang, state: &RoleState) -> Option<Diagnosis> {
    let role = state.role.as_str();
    let fix = |key: &'static str| tr_in(lang, crate::i18n::key(key), &[("role", &role)]);
    let role_label = state.role.label_in(lang);
    match state.resolution.status {
        EffortStatus::Auto | EffortStatus::Supported => None,
        EffortStatus::Unverified => Some(Diagnosis {
            message: tr_in(
                lang,
                "model.diag.unverified",
                &[
                    ("role", &role_label),
                    ("provider", &state.provider),
                    ("model", &state.model),
                    ("level", &state.resolution.configured),
                ],
            ),
            fix: None,
            warning: false,
        }),
        EffortStatus::Unsupported => Some(Diagnosis {
            message: tr_in(
                lang,
                "model.diag.unsupported",
                &[
                    ("role", &role_label),
                    ("provider", &state.provider),
                    ("model", &state.model),
                    ("level", &state.resolution.configured),
                    ("levels", &state.levels.join(", ")),
                ],
            ),
            fix: Some(fix(crate::i18n::key("model.fix.unsupported"))),
            warning: true,
        }),
        EffortStatus::NotAdjustable => Some(Diagnosis {
            message: tr_in(
                lang,
                "model.diag.fixed",
                &[
                    ("role", &role_label),
                    ("provider", &state.provider),
                    ("model", &state.model),
                    ("level", &state.resolution.configured),
                ],
            ),
            fix: Some(fix(crate::i18n::key("model.fix.fixed"))),
            warning: true,
        }),
        EffortStatus::InheritedDropped => Some(Diagnosis {
            message: tr_in(
                lang,
                "model.diag.inherited_dropped",
                &[
                    ("role", &role_label),
                    ("provider", &state.provider),
                    ("model", &state.model),
                    ("level", &state.resolution.configured),
                ],
            ),
            fix: Some(fix(crate::i18n::key("model.fix.inherited_dropped"))),
            warning: false,
        }),
    }
}

/// Every environment variable that currently overrides a role's selection.
pub fn environment_overrides() -> Vec<String> {
    Role::ALL
        .into_iter()
        .flat_map(Role::env_names)
        .filter(|name| std::env::var(name).is_ok_and(|value| !value.trim().is_empty()))
        .map(str::to_owned)
        .collect()
}

/// The environment override note, if any.
fn env_note(state: &RoleState) -> Option<String> {
    let vars = state.env_overrides();
    if vars.is_empty() {
        return None;
    }
    Some(tr(
        "model.note.env",
        &[
            ("role", &state.role.label()),
            ("vars", &vars.join(", ")),
            ("provider", &state.provider),
            ("model", &state.model),
        ],
    ))
}

// ---------------------------------------------------------------------------
// Shared model picker (setup wizard, `nico model`, runtime `/model`)
// ---------------------------------------------------------------------------

/// Selectable `(model id, capability hint)` pairs from a discovered catalog.
///
/// Available and unknown-availability models are offered; a hidden model stays
/// visible only while it is the one already selected, so a working configuration
/// is never embarrassed by its own choice.
pub fn picker_candidates(
    catalog: &[CatalogModelEntry],
    current_model: &str,
) -> Vec<(String, String)> {
    let current = current_model.trim();
    catalog
        .iter()
        .filter(|entry| {
            entry.availability == ModelAvailability::Available
                || entry.availability == ModelAvailability::Unknown
                || (entry.availability == ModelAvailability::Hidden
                    && !current.is_empty()
                    && entry.id.eq_ignore_ascii_case(current))
        })
        .map(|entry| (entry.id.clone(), candidate_hint(entry)))
        .collect()
}

/// One-line capability summary shown next to a model ID.
fn candidate_hint(entry: &CatalogModelEntry) -> String {
    let mut parts = Vec::new();
    if let Some(name) = &entry.display_name
        && !name.eq_ignore_ascii_case(&entry.id)
    {
        parts.push(name.clone());
    }
    if let Some(cw) = entry.context_window_tokens {
        parts.push(tr(
            "model.hint.context",
            &[("window", &models::format_tokens_compact(cw))],
        ));
    }
    if entry.image_support() == crate::model::ImageSupport::Supported {
        parts.push(t("model.hint.image"));
    }
    match &entry.reasoning_efforts {
        Some(levels) if !levels.is_empty() => {
            parts.push(tr("model.hint.effort", &[("levels", &levels.join("/"))]));
        }
        Some(_) => parts.push(t("model.hint.effort_fixed")),
        None => {}
    }
    if entry.availability == ModelAvailability::Hidden {
        parts.push(t("model.hint.hidden"));
    } else if entry.availability == ModelAvailability::Unavailable {
        parts.push(t("model.hint.unavailable"));
    }
    parts.join(" · ")
}

/// What the interactive picker already knows when it starts.
pub struct PickerRequest<'a> {
    pub role: Role,
    /// `Some` when the provider was chosen elsewhere (the setup wizard).
    pub provider: Option<&'a str>,
    /// The model currently selected for this role (`""` when none).
    pub model: &'a str,
    /// The configured effort (`auto` when unset or inherited).
    pub effort: &'a str,
    pub effort_inherited: bool,
    /// Offer "inherit the Awake model" (Dreaming and Compaction only).
    pub inherit_allowed: bool,
    /// Keep the current model without asking (`setup --model`).
    pub model_fixed: bool,
}

/// Asks for a complete selection and resolves it against the live catalog.
///
/// Returns `None` when the operator chooses to inherit the Awake model for a
/// secondary role. Nothing is written here; the caller owns the atomic commit.
pub async fn choose(
    terminal: &Terminal,
    settings: &Settings,
    request: PickerRequest<'_>,
) -> Result<Option<Selection>> {
    let ui = terminal.ui();
    if request.inherit_allowed && !request.model_fixed {
        let inherit_label = tr("model.inherit_choice", &[("role", &Role::Awake.label())]);
        let explicit_label = t("model.explicit_choice");
        let default = usize::from(!request.effort_inherited && !request.model.is_empty());
        let index = terminal.select(
            &t("model.inherit_question"),
            &[Choice::new(&inherit_label), Choice::new(&explicit_label)],
            default,
        )?;
        if index == 0 {
            return Ok(None);
        }
    }

    let current_provider = choice_for(settings, request.role).provider;
    let provider = match request.provider {
        Some(provider) => provider.to_owned(),
        None => {
            let ds_label = t("setup.provider.deepseek");
            let ds_hint = provider_hint(settings, "deepseek");
            let oa_label = t("setup.provider.openai");
            let oa_hint = provider_hint(settings, "openai");
            let default = usize::from(current_provider == "openai");
            let index = terminal.select(
                &t("setup.model.provider_question"),
                &[
                    Choice::new(&ds_label).hint(&ds_hint),
                    Choice::new(&oa_label).hint(&oa_hint),
                ],
                default,
            )?;
            if index == 0 {
                "deepseek".to_owned()
            } else {
                "openai".to_owned()
            }
        }
    };

    // A model ID belongs to its provider; switching provider starts from a clean
    // manual entry instead of suggesting the previous provider's model.
    let mut request = request;
    let current_model = if provider == current_provider {
        request.model
    } else {
        ""
    };
    request.model = current_model;
    let (model, effort) =
        pick_model_and_effort(terminal, ui, settings, &provider, &request).await?;
    Ok(Some(Selection {
        role: request.role,
        provider,
        model,
        effort,
    }))
}

fn provider_hint(settings: &Settings, provider: &str) -> String {
    if models::provider_has_credentials(settings, provider) {
        t("model.provider.credentials")
    } else {
        tr("model.provider.no_credentials", &[("provider", &provider)])
    }
}

/// The model + effort half of the picker, shared by setup and `nico model`.
async fn pick_model_and_effort(
    terminal: &Terminal,
    ui: &Ui,
    settings: &Settings,
    provider: &str,
    request: &PickerRequest<'_>,
) -> Result<(String, EffortEdit)> {
    let current_model = request.model;
    let current_effort = request.effort;
    let model_fixed = request.model_fixed;
    let spinner = crate::ux::Spinner::start(ui, &t("setup.model.fetching_catalog"));
    let catalog = models::discover_for_picker(settings, provider).await;
    spinner.stop();
    if let Some(err) = &catalog.refresh_error {
        let key = if catalog.models.is_empty() {
            crate::i18n::key("setup.model.catalog_manual_fallback")
        } else {
            crate::i18n::key("setup.model.catalog_cached_fallback")
        };
        terminal.say(format!(
            "  {}",
            ui.warn(&tr(key, &[("error", &one_line_text(err))]))
        ));
    }

    let selected_model = if model_fixed && !current_model.trim().is_empty() {
        current_model.to_owned()
    } else {
        let candidates = picker_candidates(&catalog.models, current_model);
        if candidates.is_empty() {
            let default = if current_model.trim().is_empty() {
                let fallback = models::default_model(provider);
                (!fallback.is_empty()).then_some(fallback)
            } else {
                Some(current_model.to_owned())
            };
            let prompt = if provider == "openai" {
                t("setup.model.name_openai")
            } else {
                t("setup.model.name_default")
            };
            terminal.text(&prompt, default.as_deref())?
        } else {
            let manual_label = t("setup.model.manual_choice");
            let mut labels: Vec<Choice<'_>> = candidates
                .iter()
                .map(|(id, hint)| {
                    if hint.is_empty() {
                        Choice::new(id.as_str())
                    } else {
                        Choice::new(id.as_str()).hint(hint.as_str())
                    }
                })
                .collect();
            labels.push(Choice::new(&manual_label));
            let default_idx = candidates
                .iter()
                .position(|(id, _)| id.eq_ignore_ascii_case(current_model.trim()))
                .unwrap_or(0);
            let picked_idx =
                terminal.select(&t("setup.model.select_question"), &labels, default_idx)?;
            if picked_idx == candidates.len() {
                let default = (!current_model.trim().is_empty()).then_some(current_model);
                let prompt = if provider == "openai" {
                    t("setup.model.name_openai")
                } else {
                    t("setup.model.name_default")
                };
                terminal.text(&prompt, default)?
            } else {
                candidates[picked_idx].0.clone()
            }
        }
    };
    let selected_model = normalize_model(&selected_model)?;

    let caps = caps_for(settings, request.role, provider, &selected_model);
    let effort = ask_effort(
        terminal,
        ui,
        provider,
        &selected_model,
        &caps,
        current_effort,
    )?;
    Ok((selected_model, effort))
}

/// Asks for one effort level for an already-chosen model.
///
/// `auto` always comes first; the provider's own list follows in its order; a
/// manual entry keeps a level the catalog does not list reachable (a provider
/// may add one at any time), still checked against what is known.
pub fn ask_effort(
    terminal: &Terminal,
    ui: &Ui,
    provider: &str,
    model: &str,
    caps: &ModelCapabilities,
    current_effort: &str,
) -> Result<EffortEdit> {
    let support = EffortSupport::of(caps);
    let levels = effort::selectable_levels(provider, &support);
    let default_level = caps.default_reasoning_effort.clone();
    let auto_label = match &default_level {
        Some(level) => tr("model.effort.choice_auto_default", &[("level", level)]),
        None => t("model.effort.choice_auto"),
    };
    let level_labels: Vec<String> = levels
        .iter()
        .map(|level| {
            if default_level
                .as_deref()
                .is_some_and(|d| d.eq_ignore_ascii_case(level))
            {
                tr("model.effort.choice_default", &[("level", level)])
            } else {
                level.clone()
            }
        })
        .collect();
    let manual_label = t("model.effort.choice_manual");
    let mut labels = vec![auto_label];
    labels.extend(level_labels);
    labels.push(manual_label);
    let choices: Vec<Choice<'_>> = labels
        .iter()
        .map(|label| Choice::new(label.as_str()))
        .collect();
    let default_idx = levels
        .iter()
        .position(|level| level.eq_ignore_ascii_case(current_effort))
        .map(|index| index + 1)
        .unwrap_or(0);
    let question = tr("setup.model.effort_question", &[("model", &model)]);
    loop {
        let index = terminal.select(&question, &choices, default_idx)?;
        if index == 0 {
            return Ok(EffortEdit::Set(effort::AUTO.to_owned()));
        }
        if index == choices.len() - 1 {
            let manual_default = (!current_effort.trim().is_empty()).then_some(current_effort);
            let value = terminal.text(&t("model.effort.prompt"), manual_default)?;
            match check_level(provider, model, caps, &value) {
                Ok(()) => return Ok(EffortEdit::Set(effort::validate_syntax(&value)?)),
                Err(error) => {
                    terminal.say(format!("  {}", ui.fail(&one_line(&error))));
                    continue;
                }
            }
        }
        return Ok(EffortEdit::Set(levels[index - 1].clone()));
    }
}

// ---------------------------------------------------------------------------
// Runtime slash commands
// ---------------------------------------------------------------------------

/// A model visible in the last numbered list sent to the operator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SnapshotEntry {
    pub provider: String,
    pub model: String,
    pub display_name: Option<String>,
    pub context_window: Option<usize>,
    pub levels: Vec<String>,
    pub default_level: Option<String>,
    pub availability: ModelAvailability,
}

impl SnapshotEntry {
    pub fn target(&self) -> String {
        format!("{}/{}", self.provider, self.model)
    }

    fn details(&self) -> String {
        let mut parts = Vec::new();
        if let Some(name) = &self.display_name
            && !name.eq_ignore_ascii_case(&self.model)
        {
            parts.push(name.clone());
        }
        if let Some(window) = self.context_window {
            parts.push(tr(
                "model.hint.context",
                &[("window", &models::format_tokens_compact(window))],
            ));
        }
        if self.levels.is_empty() {
            if self.default_level.is_some() {
                parts.push(t("model.hint.effort_fixed"));
            }
        } else {
            parts.push(tr(
                "model.hint.effort",
                &[("levels", &self.levels.join("/"))],
            ));
        }
        parts.join(" · ")
    }
}

/// The numbered list `/model` last offered.
#[derive(Clone, Debug)]
pub(crate) struct Snapshot {
    pub entries: Vec<SnapshotEntry>,
}

/// Providers worth listing for a selector, most relevant first.
fn picker_providers(settings: &Settings) -> Vec<String> {
    let mut providers = vec![settings.provider.clone()];
    for candidate in ["deepseek", "openai"] {
        if providers.iter().any(|p| p == candidate) {
            continue;
        }
        if models::provider_has_credentials(settings, candidate)
            || models::cache_path(&settings.home, candidate).is_file()
        {
            providers.push(candidate.to_owned());
        }
    }
    providers
}

/// Builds the numbered model list from catalog views.
fn snapshot_from(
    views: &[(String, Vec<CatalogModelEntry>)],
    current: &[(String, String)],
) -> Snapshot {
    let mut entries = Vec::new();
    for (provider, catalog) in views {
        let current_model = current
            .iter()
            .find(|(p, _)| p == provider)
            .map(|(_, m)| m.as_str())
            .unwrap_or("");
        for (model, _) in picker_candidates(catalog, current_model) {
            let Some(entry) = catalog.iter().find(|e| e.id == model) else {
                continue;
            };
            let support = match &entry.reasoning_efforts {
                Some(levels) if !levels.is_empty() => EffortSupport::Levels(levels.clone()),
                Some(_) => EffortSupport::NotAdjustable,
                None => EffortSupport::Unknown,
            };
            entries.push(SnapshotEntry {
                provider: provider.clone(),
                model,
                display_name: entry.display_name.clone(),
                context_window: entry.context_window_tokens,
                levels: effort::selectable_levels(provider, &support),
                default_level: entry.default_reasoning_effort.clone(),
                availability: entry.availability,
            });
        }
    }
    Snapshot { entries }
}

/// Reads the catalogs needed for a numbered list.
async fn collect_snapshot(settings: &Settings, force: bool) -> Snapshot {
    let mut views = Vec::new();
    let current: Vec<(String, String)> = Role::ALL
        .into_iter()
        .map(|role| {
            let choice = choice_for(settings, role);
            (choice.provider, choice.model)
        })
        .collect();
    for provider in picker_providers(settings) {
        let view = models::picker_view(settings, &provider, force).await;
        views.push((provider, view.models));
    }
    snapshot_from(&views, &current)
}

/// A runtime command understood without a model call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slash {
    Model(Option<String>),
    Effort(Option<String>),
}

/// Parses `/model` and `/effort`; anything else belongs to the agent.
fn parse_slash(text: &str) -> Option<Slash> {
    let line = text.trim();
    let mut parts = line.splitn(2, char::is_whitespace);
    let head = parts.next()?.to_ascii_lowercase();
    let arg = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    match head.as_str() {
        "/model" => Some(Slash::Model(arg)),
        "/effort" => Some(Slash::Effort(arg)),
        _ => None,
    }
}

/// Runtime command handling with the last numbered list attached.
#[derive(Default)]
pub struct Runtime {
    snapshot: Mutex<Option<Snapshot>>,
}

impl Runtime {
    pub fn new() -> Self {
        Self::default()
    }

    /// Picks up a configuration edited by the CLI (or an earlier command).
    ///
    /// Only the selection fields are overlaid; paths, endpoints and credentials
    /// are startup properties and never change underneath a live process.
    pub fn reload(&self, settings: &mut Settings) -> Result<()> {
        let config = Config::load()?;
        settings.refresh_model_selection(&config);
        Ok(())
    }

    /// Handles a runtime command. `None` means "not a runtime command".
    ///
    /// The reply is returned as text for the channel to deliver; nothing is
    /// written to a session document, so a command never becomes conversation
    /// history, never reaches Dreaming and never costs a model call.
    pub async fn handle(&self, settings: &mut Settings, text: &str) -> Option<String> {
        let command = parse_slash(text)?;
        if let Err(error) = self.reload(settings) {
            return Some(tr(
                "model.runtime.config_unreadable",
                &[("error", &one_line(&error))],
            ));
        }
        Some(match command {
            Slash::Model(None) => self.list(settings).await,
            Slash::Model(Some(target)) => self.select(settings, &target).await,
            Slash::Effort(None) => self.show_effort(settings),
            Slash::Effort(Some(level)) => self.set_effort(settings, &level),
        })
    }

    fn store(&self, snapshot: Snapshot) {
        if let Ok(mut slot) = self.snapshot.lock() {
            *slot = Some(snapshot);
        }
    }

    fn lookup(&self, index: usize) -> Option<SnapshotEntry> {
        let slot = self.snapshot.lock().ok()?;
        let snapshot = slot.as_ref()?;
        snapshot.entries.get(index.checked_sub(1)?).cloned()
    }

    async fn list(&self, settings: &Settings) -> String {
        let snapshot = collect_snapshot(settings, false).await;
        let awake = state(settings, Role::Awake);
        let mut lines = vec![
            t("model.runtime.list_title"),
            String::new(),
            tr(
                "model.runtime.current",
                &[
                    ("provider", &awake.provider),
                    ("model", &awake.model),
                    ("effort", &awake.effort_text()),
                ],
            ),
            String::new(),
        ];
        if snapshot.entries.is_empty() {
            lines.push(t("model.runtime.no_models"));
        } else {
            let width = snapshot
                .entries
                .iter()
                .map(|entry| crate::ux::display_width(&entry.target()))
                .max()
                .unwrap_or(16);
            for (index, entry) in snapshot.entries.iter().enumerate() {
                let marker = if entry.provider == awake.provider
                    && entry.model.eq_ignore_ascii_case(&awake.model)
                {
                    t("model.runtime.current_marker")
                } else {
                    String::new()
                };
                lines.push(format!(
                    "  {}. {}  {}{marker}",
                    index + 1,
                    crate::ux::pad_right(&entry.target(), width),
                    entry.details()
                ));
            }
        }
        lines.push(String::new());
        lines.push(t("model.runtime.model_usage"));
        self.store(snapshot);
        lines.join("\n")
    }

    async fn select(&self, settings: &mut Settings, raw: &str) -> String {
        let target = raw.trim();
        if target.is_empty() {
            return t("model.runtime.model_usage");
        }
        let (provider, model) = if target.chars().all(|c| c.is_ascii_digit()) {
            let Ok(index) = target.parse::<usize>() else {
                return tr("model.runtime.bad_number", &[("value", &target)]);
            };
            match self.lookup(index) {
                Some(entry) => (entry.provider, entry.model),
                None => {
                    let snapshot = collect_snapshot(settings, false).await;
                    let count = snapshot.entries.len();
                    self.store(snapshot);
                    return tr(
                        "model.runtime.out_of_range",
                        &[("value", &target), ("count", &count)],
                    );
                }
            }
        } else {
            match parse_target(target, &settings.provider) {
                Ok(target) => target,
                Err(error) => {
                    return tr("model.runtime.failed", &[("error", &one_line(&error))]);
                }
            }
        };
        if !models::provider_has_credentials(settings, &provider) {
            return tr("model.runtime.no_credentials", &[("provider", &provider)]);
        }
        let selection = Selection::model_only(Role::Awake, &provider, &model);
        if let Err(error) = apply(&selection) {
            return tr("model.runtime.failed", &[("error", &one_line(&error))]);
        }
        if let Err(error) = self.reload(settings) {
            return tr(
                "model.runtime.config_unreadable",
                &[("error", &one_line(&error))],
            );
        }
        let awake = state(settings, Role::Awake);
        let mut lines = vec![tr(
            "model.runtime.model_applied",
            &[
                ("provider", &awake.provider),
                ("model", &awake.model),
                ("effort", &awake.effort_text()),
            ],
        )];
        if let Some(diagnosis) = diagnose(&awake) {
            lines.push(diagnosis.message);
            if let Some(fix) = diagnosis.fix {
                lines.push(fix);
            }
        }
        lines.push(t("model.runtime.applies_next"));
        lines.join("\n")
    }

    fn show_effort(&self, settings: &Settings) -> String {
        let awake = state(settings, Role::Awake);
        let mut lines = vec![tr(
            "model.runtime.effort_current",
            &[
                ("provider", &awake.provider),
                ("model", &awake.model),
                ("effort", &awake.effort_text()),
            ],
        )];
        match EffortSupport::of(&awake.caps) {
            EffortSupport::Levels(_) => lines.push(tr(
                "model.runtime.effort_levels",
                &[("levels", &awake.levels.join(", "))],
            )),
            EffortSupport::NotAdjustable => lines.push(t("model.runtime.effort_fixed")),
            EffortSupport::Unknown => lines.push(t("model.runtime.effort_unknown")),
        }
        lines.push(t("model.runtime.effort_usage"));
        lines.join("\n")
    }

    fn set_effort(&self, settings: &mut Settings, raw: &str) -> String {
        let value = raw.trim();
        if value.is_empty() {
            return t("model.runtime.effort_usage");
        }
        let awake = state(settings, Role::Awake);
        let level = match effort::validate_syntax(value) {
            Ok(level) => level,
            Err(error) => {
                return tr("model.runtime.failed", &[("error", &one_line(&error))]);
            }
        };
        if let Err(error) = check_level(&awake.provider, &awake.model, &awake.caps, &level) {
            return tr("model.runtime.failed", &[("error", &one_line(&error))]);
        }
        if let Err(error) = apply_effort(Role::Awake, &level) {
            return tr("model.runtime.failed", &[("error", &one_line(&error))]);
        }
        if let Err(error) = self.reload(settings) {
            return tr(
                "model.runtime.config_unreadable",
                &[("error", &one_line(&error))],
            );
        }
        let awake = state(settings, Role::Awake);
        [
            tr(
                "model.runtime.effort_applied",
                &[
                    ("provider", &awake.provider),
                    ("model", &awake.model),
                    ("effort", &awake.effort_text()),
                ],
            ),
            t("model.runtime.applies_next"),
        ]
        .join("\n")
    }
}

/// First line of an error, for a one-line channel reply.
fn one_line(error: &anyhow::Error) -> String {
    one_line_text(&format!("{error:#}"))
}

fn one_line_text(text: &str) -> String {
    text.lines().next().unwrap_or("error").trim().to_owned()
}

/// JSON view of one role's selection (for `--json` surfaces).
pub fn state_json(state: &RoleState) -> Value {
    let (effective, effective_source) = match state.resolution.effective() {
        effort::Effective::Explicit(level) => (json!(level), "configured"),
        effort::Effective::ModelDefault(level) => (json!(level), "model-default"),
        effort::Effective::ProviderDefault => (Value::Null, "provider-default"),
    };
    json!({
        "role": state.role.as_str(),
        "provider": state.provider,
        "model": state.model,
        "model_inherited": state.model_inherited,
        "effort": {
            "configured": state.resolution.configured,
            "effective": effective,
            "effective_source": effective_source,
            "wire": state.resolution.wire,
            "status": state.resolution.status.as_str(),
            "inherited": state.effort_inherited,
            "supported": state.levels,
            "default": state.resolution.default_level,
        },
        "context_window_tokens": state.caps.context_window_tokens,
        "context_source": state.caps.window_source.as_str(),
        "metadata_source": state.caps.metadata_source.as_str(),
        "availability": state.caps.availability.as_str(),
        "env_override": state.env_overrides(),
    })
}

/// Renders the `nico model` / `nico model --role` summary.
pub fn render_summary(ui: &Ui, settings: &Settings, role: Option<Role>) -> Vec<String> {
    let selected: Vec<RoleState> = match role {
        Some(role) => vec![state(settings, role)],
        None => states(settings),
    };
    let column = selected
        .iter()
        .map(|s| crate::ux::display_width(&s.role.label()))
        .max()
        .unwrap_or(8)
        .max(8);
    let mut lines = vec![
        String::new(),
        format!("  {}", ui.title(&t("model.title"))),
        String::new(),
    ];
    for state in &selected {
        let model = if state.model_inherited {
            tr(
                "model.inherits_awake",
                &[("provider", &state.provider), ("model", &state.model)],
            )
        } else {
            state.model_text()
        };
        lines.push(ui.row(&state.role.label(), &model, column));
        lines.push(format!(
            "{}  {}",
            " ".repeat(column + 2),
            ui.dim(&format!(
                "{} · {}",
                state.effort_text(),
                tr(
                    "model.window",
                    &[
                        ("window", &state.caps.context_window_tokens.to_string()),
                        ("source", &state.caps.window_source.as_str()),
                    ]
                )
            ))
        ));
        if let Some(note) = env_note(state) {
            lines.push(format!("{}  {}", " ".repeat(column + 2), ui.warn(&note)));
        }
        if let Some(diagnosis) = diagnose(state) {
            let text = match &diagnosis.fix {
                Some(fix) => format!("{} {}", diagnosis.message, fix),
                None => diagnosis.message.clone(),
            };
            let text = if diagnosis.warning {
                ui.warn(&text)
            } else {
                ui.dim(&text)
            };
            lines.push(format!("{}  {text}", " ".repeat(column + 2)));
        }
    }
    lines.push(String::new());
    lines.push(format!("  {}", ui.dim(&t("model.usage_hint"))));
    lines
}

/// Renders the `nico effort` summary.
pub fn render_effort(ui: &Ui, settings: &Settings, role: Option<Role>) -> Vec<String> {
    let selected: Vec<RoleState> = match role {
        Some(role) => vec![state(settings, role)],
        None => states(settings),
    };
    let column = selected
        .iter()
        .map(|s| crate::ux::display_width(&s.role.label()))
        .max()
        .unwrap_or(8)
        .max(8);
    let mut lines = vec![
        String::new(),
        format!("  {}", ui.title(&t("effort.title"))),
        String::new(),
    ];
    for state in &selected {
        lines.push(ui.row(&state.role.label(), &state.effort_text(), column));
        if state.levels.is_empty() {
            match EffortSupport::of(&state.caps) {
                EffortSupport::Levels(_) => {}
                EffortSupport::NotAdjustable => lines.push(format!(
                    "{}  {}",
                    " ".repeat(column + 2),
                    ui.dim(&t("effort.fixed"))
                )),
                EffortSupport::Unknown => lines.push(format!(
                    "{}  {}",
                    " ".repeat(column + 2),
                    ui.dim(&t("effort.unknown"))
                )),
            }
        } else {
            lines.push(format!(
                "  {}  {}",
                " ".repeat(column + 2),
                ui.dim(&tr(
                    "effort.levels",
                    &[("levels", &state.levels.join(", "))]
                ))
            ));
        }
        if let Some(note) = env_note(state) {
            lines.push(format!("{}  {}", " ".repeat(column + 2), ui.warn(&note)));
        }
        if let Some(diagnosis) = diagnose(state) {
            let text = match &diagnosis.fix {
                Some(fix) => format!("{} {}", diagnosis.message, fix),
                None => diagnosis.message.clone(),
            };
            let text = if diagnosis.warning {
                ui.warn(&text)
            } else {
                ui.dim(&text)
            };
            lines.push(format!("{}  {text}", " ".repeat(column + 2)));
        }
    }
    lines.push(String::new());
    lines.push(format!("  {}", ui.dim(&t("effort.usage_hint"))));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{ContextConfig, DreamConfig, ModelsConfig, SkillsConfig},
        models::{ProviderCatalogCache, parse_deepseek_catalog, save_cache},
    };

    fn settings(dir: &std::path::Path) -> Settings {
        Settings {
            provider: "deepseek".to_owned(),
            model: "deepseek-flash".to_owned(),
            effort: "auto".to_owned(),
            timeout: 5,
            home: dir.join("state"),
            workspace: dir.join("ws"),
            sessions: dir.join("state/sessions"),
            deepseek_base: "http://localhost".to_owned(),
            openai_base: "http://localhost".to_owned(),
            openai_auth_base: "http://localhost".to_owned(),
            allow_write: true,
            context: ContextConfig::default(),
            models: ModelsConfig::default(),
            dream: DreamConfig::default(),
            skills: SkillsConfig::default(),
            web_enabled: false,
            #[cfg(test)]
            web_test_base: None,
            credentials_dir: Some(dir.join("creds")),
            deepseek_key: Some("test-key".to_owned()),
        }
    }

    fn catalog(entries: &[(&str, &[&str], &str)]) -> Vec<CatalogModelEntry> {
        let models: Vec<Value> = entries
            .iter()
            .map(|(id, levels, default)| {
                json!({
                    "id": id,
                    "name": format!("Display {id}"),
                    "context_window": 1_048_576,
                    "input_modalities": ["text"],
                    "effort": {"supported_levels": levels, "default_level": default}
                })
            })
            .collect();
        parse_deepseek_catalog(&serde_json::to_vec(&json!({"data": models})).unwrap()).unwrap()
    }

    fn write_catalog(settings: &Settings, entries: Vec<CatalogModelEntry>) {
        let scope = models::auth_scope_fingerprint(settings, "deepseek");
        let endpoint = models::catalog_endpoint(settings, "deepseek");
        save_cache(
            &settings.home,
            &ProviderCatalogCache {
                version: models::CACHE_FORMAT_VERSION,
                provider: "deepseek".to_owned(),
                endpoint,
                auth_scope: scope,
                source: "provider_api".to_owned(),
                fetched_at_ms: now_ms(),
                etag: None,
                last_refresh_attempt_ms: now_ms(),
                consecutive_failures: 0,
                last_refresh_error: None,
                models: entries,
            },
        )
        .unwrap();
    }

    #[test]
    fn roles_have_distinct_keys_and_forgiving_names() {
        assert_eq!(Role::parse("Awake"), Some(Role::Awake));
        assert_eq!(Role::parse(" dream "), Some(Role::Dreaming));
        assert_eq!(Role::parse("compaction"), Some(Role::Compaction));
        assert_eq!(Role::parse("nightly"), None);
        for role in Role::ALL {
            let keys = role.keys();
            assert!(!keys.provider.is_empty() && !keys.model.is_empty());
            if role != Role::Awake {
                assert_ne!(keys.effort, Role::Awake.keys().effort);
            }
        }
        assert_eq!(Role::Dreaming.keys().effort, "dream.reasoning_effort");
    }

    #[test]
    fn targets_default_the_provider_and_reject_junk() {
        assert_eq!(
            parse_target("openai/gpt-6.2-sol", "deepseek").unwrap(),
            ("openai".to_owned(), "gpt-6.2-sol".to_owned())
        );
        assert_eq!(
            parse_target("deepseek-v4-pro", "deepseek").unwrap(),
            ("deepseek".to_owned(), "deepseek-v4-pro".to_owned())
        );
        assert!(parse_target("12", "deepseek").is_err());
        assert!(parse_target("anthropic/claude", "deepseek").is_err());
        assert!(parse_target("deepseek/", "deepseek").is_err());
        assert!(parse_target("a/b c", "deepseek").is_err());
    }

    #[test]
    fn levels_are_checked_against_the_models_own_catalog() {
        let mut caps = models::resolve_capabilities_offline(
            &settings(std::path::Path::new("/nonexistent")),
            "deepseek",
            "unknown-model",
            false,
            now_ms(),
        );
        caps.reasoning_efforts = Some(vec!["low".to_owned(), "high".to_owned()]);
        caps.default_reasoning_effort = Some("high".to_owned());
        assert!(check_level("deepseek", "m", &caps, "high").is_ok());
        assert!(check_level("deepseek", "m", &caps, "auto").is_ok());
        // DeepSeek documents `none` as the thinking-off toggle.
        assert!(check_level("deepseek", "m", &caps, "none").is_ok());
        assert!(check_level("deepseek", "m", &caps, "max").is_err());
        // A level released after this binary is accepted because the catalog lists it.
        caps.reasoning_efforts = Some(vec!["low".to_owned(), "ultra-2".to_owned()]);
        assert!(check_level("deepseek", "m", &caps, "ULTRA-2").is_ok());
        // No adjustable effort: only auto is accepted.
        caps.reasoning_efforts = Some(vec![]);
        assert!(check_level("deepseek", "m", &caps, "high").is_err());
        // Unknown metadata keeps manual configuration possible.
        caps.reasoning_efforts = None;
        assert!(check_level("deepseek", "m", &caps, "high").is_ok());
    }

    #[test]
    fn state_separates_configured_from_effective() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = settings(dir.path());
        write_catalog(
            &settings,
            catalog(&[("deepseek-flash", &["low", "high", "max"], "high")]),
        );
        let awake = state(&settings, Role::Awake);
        assert_eq!(awake.resolution.status, EffortStatus::Auto);
        assert_eq!(
            awake.resolution.effective(),
            effort::Effective::ModelDefault("high")
        );
        assert_eq!(awake.caps.default_reasoning_effort.as_deref(), Some("high"));
        assert_eq!(awake.levels, vec!["low", "high", "max", "none"]);

        settings.effort = "MAX".to_owned();
        let explicit = state(&settings, Role::Awake);
        assert_eq!(explicit.resolution.status, EffortStatus::Supported);
        assert_eq!(explicit.resolution.wire.as_deref(), Some("max"));

        let dream = state(&settings, Role::Dreaming);
        assert!(dream.model_inherited && dream.effort_inherited);
        assert_eq!(dream.resolution.status, EffortStatus::Supported);
        assert_eq!(dream.effort_text(), "max (inherited from Awake)");
    }

    #[test]
    fn inherited_effort_is_dropped_when_the_model_does_not_support_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = settings(dir.path());
        write_catalog(
            &settings,
            catalog(&[
                ("deepseek-flash", &["low", "high", "max"], "high"),
                ("deepseek-narrow", &["low", "high"], "low"),
            ]),
        );
        settings.effort = "max".to_owned();
        settings.dream.model = Some("deepseek-narrow".to_owned());
        let dream = state(&settings, Role::Dreaming);
        assert_eq!(dream.resolution.status, EffortStatus::InheritedDropped);
        assert_eq!(dream.resolution.wire, None);
        assert!(dream.effort_inherited);
        let diagnosis = diagnose(&dream).unwrap();
        assert!(!diagnosis.warning);
        assert!(diagnosis.fix.unwrap().contains("--role dreaming"));

        // An explicit level for the narrow model is honoured.
        settings.dream.effort = Some("high".to_owned());
        let explicit = state(&settings, Role::Dreaming);
        assert_eq!(explicit.resolution.status, EffortStatus::Supported);
        assert_eq!(explicit.resolution.wire.as_deref(), Some("high"));
        // A level that model does not offer is reported and not sent.
        settings.dream.effort = Some("max".to_owned());
        let unsupported = state(&settings, Role::Dreaming);
        assert_eq!(unsupported.resolution.status, EffortStatus::Unsupported);
        assert!(diagnose(&unsupported).unwrap().warning);
    }

    #[test]
    fn numbered_selection_stays_bound_to_the_list_the_operator_saw() {
        let first = catalog(&[
            ("alpha", &["low", "high"], "high"),
            ("beta", &["low"], "low"),
        ]);
        let second = catalog(&[
            ("beta", &["low"], "low"),
            ("alpha", &["low", "high"], "high"),
        ]);
        let runtime = Runtime::new();
        let snapshot = snapshot_from(&[("deepseek".to_owned(), first)], &[]);
        assert_eq!(snapshot.entries[0].model, "alpha");
        runtime.store(snapshot);
        // A provider refresh reorders the list, but `1` keeps meaning the model the
        // operator saw in the numbered reply.
        assert_eq!(runtime.lookup(1).unwrap().model, "alpha");
        assert_eq!(runtime.lookup(2).unwrap().model, "beta");
        assert!(runtime.lookup(0).is_none());
        assert!(runtime.lookup(3).is_none());
        // A new `/model` replaces the snapshot; numbers then follow the new list.
        runtime.store(snapshot_from(&[("deepseek".to_owned(), second)], &[]));
        assert_eq!(runtime.lookup(1).unwrap().model, "beta");
        assert_eq!(runtime.lookup(2).unwrap().model, "alpha");
    }

    #[test]
    fn slash_commands_are_recognized_without_matching_other_commands() {
        assert_eq!(parse_slash("/model"), Some(Slash::Model(None)));
        assert_eq!(
            parse_slash("  /model  3  "),
            Some(Slash::Model(Some("3".to_owned())))
        );
        assert_eq!(
            parse_slash("/model openai/gpt-6.2-sol"),
            Some(Slash::Model(Some("openai/gpt-6.2-sol".to_owned())))
        );
        assert_eq!(parse_slash("/effort"), Some(Slash::Effort(None)));
        assert_eq!(
            parse_slash("/effort max"),
            Some(Slash::Effort(Some("max".to_owned())))
        );
        assert_eq!(parse_slash("/skill foo"), None);
        assert_eq!(parse_slash("/modelx 1"), None);
        assert_eq!(parse_slash("hello /model"), None);
        assert_eq!(parse_slash("exit"), None);
    }

    #[test]
    fn state_json_reports_the_wire_and_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = settings(dir.path());
        write_catalog(
            &settings,
            catalog(&[("deepseek-flash", &["low", "high"], "low")]),
        );
        settings.effort = "auto".to_owned();
        let value = state_json(&state(&settings, Role::Awake));
        assert_eq!(value["effort"]["configured"], "auto");
        assert_eq!(value["effort"]["effective"], "low");
        assert_eq!(value["effort"]["effective_source"], "model-default");
        assert_eq!(value["effort"]["wire"], Value::Null);
        assert_eq!(value["effort"]["status"], "auto");
    }
}
