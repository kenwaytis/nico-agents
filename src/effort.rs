//! Reasoning-effort resolution.
//!
//! Four things are kept apart on purpose:
//!
//! * the **configured** value (what the operator wrote, `auto` by default),
//! * what the provider **advertises** for one model (a list, "not adjustable",
//!   or nothing at all),
//! * the **status** that follows from comparing the two, and
//! * the **wire** value actually placed in a request (`None` = omit the field
//!   and let the provider apply its own default).
//!
//! Nico never hard-codes the set of valid levels: whatever a provider lists in
//! its model catalog is valid, including levels invented after this release.
//! Only syntax is validated locally.

use crate::context::ModelCapabilities;
use anyhow::{Result, bail};

/// The "use the model's own default policy" value.
pub const AUTO: &str = "auto";
/// Longest accepted level name; real levels are short words.
const MAX_LEVEL_LEN: usize = 32;

/// What the provider advertises about adjustable effort for one model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EffortSupport {
    /// The catalog lists these levels.
    Levels(Vec<String>),
    /// The catalog says the model has no adjustable effort.
    NotAdjustable,
    /// No metadata: neither the catalog nor the built-in table knows.
    Unknown,
}

impl EffortSupport {
    pub fn of(caps: &ModelCapabilities) -> Self {
        match &caps.reasoning_efforts {
            Some(levels) if !levels.is_empty() => Self::Levels(levels.clone()),
            Some(_) => Self::NotAdjustable,
            None => Self::Unknown,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Levels(_) => "known",
            Self::NotAdjustable => "not_adjustable",
            Self::Unknown => "unknown",
        }
    }
}

/// Outcome of comparing a configured value with a model's advertised levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffortStatus {
    /// `auto`: the field is omitted and the provider default applies.
    Auto,
    /// An explicit value the catalog lists.
    Supported,
    /// No metadata: the configured value is passed through unchecked.
    Unverified,
    /// The catalog lists levels but not this one; the value is not sent.
    Unsupported,
    /// The model has no adjustable effort; the value is not sent.
    NotAdjustable,
    /// Inherited from another role's model and not applicable here; not sent.
    InheritedDropped,
}

impl EffortStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Supported => "supported",
            Self::Unverified => "unverified",
            Self::Unsupported => "unsupported",
            Self::NotAdjustable => "not_adjustable",
            Self::InheritedDropped => "inherited_dropped",
        }
    }

    /// True when the configured value is known not to apply (needs operator attention).
    pub fn is_incompatible(self) -> bool {
        matches!(self, Self::Unsupported | Self::NotAdjustable)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffortResolution {
    /// Normalized configured/requested value (`auto` when unset).
    pub configured: String,
    pub status: EffortStatus,
    pub support: EffortSupport,
    /// Default level advertised by the provider, if any.
    pub default_level: Option<String>,
    /// The value placed on the wire; `None` omits the field.
    pub wire: Option<String>,
}

impl EffortResolution {
    /// The effort a request actually uses: the explicit wire value, or the
    /// provider default when the field is omitted.
    pub fn effective(&self) -> Effective<'_> {
        match (&self.wire, &self.default_level) {
            (Some(level), _) => Effective::Explicit(level),
            (None, Some(default)) => Effective::ModelDefault(default),
            (None, None) => Effective::ProviderDefault,
        }
    }

    /// Value to record on session messages for later inspection.
    pub fn wire_label(&self) -> &str {
        self.wire.as_deref().unwrap_or(AUTO)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effective<'a> {
    Explicit(&'a str),
    ModelDefault(&'a str),
    ProviderDefault,
}

/// Lowercases and trims; an empty value means `auto`.
pub fn normalize(raw: &str) -> String {
    let value = raw.trim().to_ascii_lowercase();
    if value.is_empty() {
        AUTO.to_owned()
    } else {
        value
    }
}

/// Validates syntax only (never the level set) and returns the normalized value.
pub fn validate_syntax(raw: &str) -> Result<String> {
    let value = normalize(raw);
    if value.len() > MAX_LEVEL_LEN
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        bail!(
            "{}",
            crate::i18n::tr("effort.err.syntax", &[("value", &raw)])
        );
    }
    Ok(value)
}

/// Levels a user may pick for this model, in provider order.
///
/// DeepSeek's Chat Completions protocol defines `none` as the thinking-off
/// toggle independently of the effort list, so it is offered for models with a
/// known, adjustable list.
pub fn selectable_levels(provider: &str, support: &EffortSupport) -> Vec<String> {
    match support {
        EffortSupport::Levels(levels) => {
            let mut out = levels.clone();
            if provider == "deepseek" && !out.iter().any(|l| l.eq_ignore_ascii_case("none")) {
                out.push("none".to_owned());
            }
            out
        }
        _ => Vec::new(),
    }
}

fn find_level(levels: &[String], wanted: &str) -> Option<String> {
    levels
        .iter()
        .find(|l| l.eq_ignore_ascii_case(wanted))
        .cloned()
}

/// Resolves `configured` for the model described by `caps`.
///
/// `inherited_from` is `Some((provider, model))` when the value was not chosen
/// for this role but inherited from another role's model. An inherited value is
/// only passed on when it is verifiably valid for the target model; it is never
/// forwarded blindly across models.
pub fn resolve(
    configured: &str,
    inherited_from: Option<(&str, &str)>,
    caps: &ModelCapabilities,
) -> EffortResolution {
    let configured = normalize(configured);
    let support = EffortSupport::of(caps);
    let default_level = caps.default_reasoning_effort.clone();
    let make = |status, wire| EffortResolution {
        configured: configured.clone(),
        status,
        support: support.clone(),
        default_level: default_level.clone(),
        wire,
    };
    if configured == AUTO {
        return make(EffortStatus::Auto, None);
    }
    let selectable = selectable_levels(&caps.provider, &support);
    let accepted = find_level(&selectable, &configured);
    let crosses_model = inherited_from.is_some_and(|(provider, model)| {
        !(provider.eq_ignore_ascii_case(&caps.provider) && model.eq_ignore_ascii_case(&caps.model))
    });
    if crosses_model {
        return match accepted {
            Some(level) => make(EffortStatus::Supported, Some(level)),
            None => make(EffortStatus::InheritedDropped, None),
        };
    }
    match &support {
        EffortSupport::Levels(_) => match accepted {
            Some(level) => make(EffortStatus::Supported, Some(level)),
            None => make(EffortStatus::Unsupported, None),
        },
        EffortSupport::NotAdjustable => make(EffortStatus::NotAdjustable, None),
        EffortSupport::Unknown => make(EffortStatus::Unverified, Some(configured.clone())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::merge_capabilities;

    fn caps(provider: &str, levels: Option<&[&str]>, default: Option<&str>) -> ModelCapabilities {
        let mut caps = merge_capabilities("deepseek", "x-model", None, None, None, None, None);
        caps.provider = provider.to_owned();
        caps.model = "m1".to_owned();
        caps.reasoning_efforts = levels.map(|l| l.iter().map(|s| (*s).to_owned()).collect());
        caps.default_reasoning_effort = default.map(str::to_owned);
        caps
    }

    #[test]
    fn auto_omits_the_field_and_reports_the_default() {
        let c = caps("deepseek", Some(&["low", "high", "max"]), Some("high"));
        let r = resolve("auto", None, &c);
        assert_eq!(r.status, EffortStatus::Auto);
        assert_eq!(r.wire, None);
        assert_eq!(r.effective(), Effective::ModelDefault("high"));
        assert_eq!(resolve("", None, &c).configured, "auto");
        assert_eq!(resolve("  AUTO ", None, &c).status, EffortStatus::Auto);
    }

    #[test]
    fn unknown_future_levels_are_accepted_when_the_provider_lists_them() {
        let c = caps(
            "openai",
            Some(&["low", "medium", "high", "xhigh", "ultra-2"]),
            None,
        );
        let r = resolve("ULTRA-2", None, &c);
        assert_eq!(r.status, EffortStatus::Supported);
        assert_eq!(r.wire.as_deref(), Some("ultra-2"));
    }

    #[test]
    fn unlisted_levels_are_not_sent() {
        let c = caps("openai", Some(&["low", "high"]), None);
        let r = resolve("max", None, &c);
        assert_eq!(r.status, EffortStatus::Unsupported);
        assert_eq!(r.wire, None);
        assert!(r.status.is_incompatible());
    }

    #[test]
    fn deepseek_none_is_the_protocol_thinking_toggle() {
        let c = caps("deepseek", Some(&["low", "high", "max"]), Some("high"));
        let r = resolve("none", None, &c);
        assert_eq!(r.status, EffortStatus::Supported);
        assert_eq!(r.wire.as_deref(), Some("none"));
        let o = caps("openai", Some(&["low", "high"]), None);
        assert_eq!(resolve("none", None, &o).status, EffortStatus::Unsupported);
    }

    #[test]
    fn not_adjustable_models_ignore_explicit_values() {
        let c = caps("deepseek", Some(&[]), None);
        let r = resolve("high", None, &c);
        assert_eq!(r.status, EffortStatus::NotAdjustable);
        assert_eq!(r.wire, None);
        assert_eq!(r.support, EffortSupport::NotAdjustable);
    }

    #[test]
    fn unknown_capabilities_keep_manual_configuration() {
        let c = caps("deepseek", None, None);
        let r = resolve("Max", None, &c);
        assert_eq!(r.status, EffortStatus::Unverified);
        assert_eq!(r.wire.as_deref(), Some("max"));
        assert_eq!(r.effective(), Effective::Explicit("max"));
    }

    #[test]
    fn inherited_values_never_cross_models_unverified() {
        let target = caps("openai", None, None);
        let r = resolve("high", Some(("deepseek", "other")), &target);
        assert_eq!(r.status, EffortStatus::InheritedDropped);
        assert_eq!(r.wire, None);

        let listed = caps("openai", Some(&["low", "high"]), None);
        let ok = resolve("high", Some(("deepseek", "other")), &listed);
        assert_eq!(ok.status, EffortStatus::Supported);
        let bad = resolve("max", Some(("deepseek", "other")), &listed);
        assert_eq!(bad.status, EffortStatus::InheritedDropped);

        // Same model: an inherited value behaves like a configured one.
        let same = resolve("high", Some(("openai", "m1")), &target);
        assert_eq!(same.status, EffortStatus::Unverified);
    }

    #[test]
    fn syntax_is_validated_but_the_level_set_is_open() {
        assert_eq!(validate_syntax(" XHigh ").unwrap(), "xhigh");
        assert_eq!(validate_syntax("").unwrap(), "auto");
        assert!(validate_syntax("two words").is_err());
        assert!(validate_syntax("a".repeat(33).as_str()).is_err());
        assert!(validate_syntax("high;drop").is_err());
    }
}
