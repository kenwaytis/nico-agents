//! Standard Agent Skills support (https://agentskills.io/specification).
//!
//! Skills are Nico's procedural memory — ordinary filesystem directories
//! containing a `SKILL.md` with YAML frontmatter and optional `scripts/`,
//! `references/`, and `assets/` resources.
//!
//! Deterministic responsibilities live here: discovery, safe YAML parsing,
//! specification validation, source ownership, conflict resolution, persistent
//! enable/disable state, safe local installation, legacy migration, and
//! progressive-disclosure catalog rendering. Semantic judgment stays with the
//! model.

use crate::paths;
use anyhow::{Context, Result, bail};
use fs2::FileExt;
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use yaml_rust2::{Event, Yaml, YamlLoader, parser::Parser};

/// Specification limits (https://agentskills.io/specification).
pub const MAX_NAME_LEN: usize = 64;
pub const MAX_DESCRIPTION_LEN: usize = 1024;
pub const MAX_COMPATIBILITY_LEN: usize = 500;
pub const RECOMMENDED_BODY_TOKENS: usize = 5_000;

/// Resource & safety bounds for discovery, parsing, and installation.
pub const MAX_SKILL_FILE_BYTES: usize = 256 * 1024;
pub const MAX_FRONTMATTER_BYTES: usize = 16 * 1024;
pub const MAX_YAML_EVENTS: usize = 2_048;
pub const MAX_SKILLS_PER_SOURCE: usize = 256;
pub const MAX_TOTAL_SKILLS: usize = 512;
pub const MAX_INSTALL_DEPTH: usize = 16;
pub const MAX_INSTALL_FILES: usize = 500;
pub const MAX_INSTALL_FILE_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_INSTALL_TOTAL_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_LISTED_RESOURCES: usize = 64;

/// Directory and state file names.
pub const MANAGED_DIR: &str = "skills";
pub const IMPORTED_DIR: &str = "imported-skills";
pub const ARCHIVED_SUBDIR: &str = ".archived";
pub const LEGACY_BACKUP_SUBDIR: &str = ".legacy-backup";
pub const STATE_FILE: &str = "skills-state.json";
pub const LOCK_FILE: &str = "skills.lock";

static STAGING_SEQ: AtomicU64 = AtomicU64::new(0);

/// Where a skill comes from. Precedence is deterministic:
/// `Managed` > `Imported` > `Extra(0)` > `Extra(1)` > ...
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SourceKind {
    Managed,
    Imported,
    Extra(usize),
}

/// A concrete skill source directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillSource {
    pub kind: SourceKind,
    pub root: PathBuf,
    pub canonical_root: PathBuf,
}

impl SkillSource {
    pub fn managed(workspace: &Path) -> Self {
        let root = workspace.join(MANAGED_DIR);
        let canonical_root = canonical_or_lexical(&root);
        Self {
            kind: SourceKind::Managed,
            root,
            canonical_root,
        }
    }

    pub fn imported(workspace: &Path) -> Self {
        let root = workspace.join(IMPORTED_DIR);
        let canonical_root = canonical_or_lexical(&root);
        Self {
            kind: SourceKind::Imported,
            root,
            canonical_root,
        }
    }

    pub fn extra(index: usize, dir: PathBuf) -> Self {
        let canonical_root = canonical_or_lexical(&dir);
        Self {
            kind: SourceKind::Extra(index),
            root: dir,
            canonical_root,
        }
    }

    /// Stable identifier used as a namespace in `skills-state.json` and `--source`.
    pub fn id(&self) -> String {
        match self.kind {
            SourceKind::Managed => "managed".to_owned(),
            SourceKind::Imported => "imported".to_owned(),
            SourceKind::Extra(_) => format!("extra:{}", self.canonical_root.display()),
        }
    }

    /// Short machine-readable kind name.
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            SourceKind::Managed => "managed",
            SourceKind::Imported => "imported",
            SourceKind::Extra(_) => "extra",
        }
    }

    /// External skills are user-managed and read-only for Nico.
    pub fn is_read_only(&self) -> bool {
        !matches!(self.kind, SourceKind::Managed)
    }

    /// Managed skills activate automatically; external skills require explicit enablement.
    pub fn default_enabled(&self) -> bool {
        matches!(self.kind, SourceKind::Managed)
    }

    /// Matches a user-supplied `--source` selector.
    pub fn matches_selector(&self, selector: &str) -> bool {
        let trimmed = selector.trim();
        if trimmed.eq_ignore_ascii_case(&self.id())
            || trimmed.eq_ignore_ascii_case(self.kind_name())
        {
            return true;
        }
        if matches!(self.kind, SourceKind::Extra(_)) {
            if trimmed == "external" {
                return true;
            }
            if let Some(rest) = trimmed.strip_prefix("extra:") {
                if let Ok(expanded) = paths::expand_tilde(rest) {
                    return canonical_or_lexical(&expanded) == self.canonical_root
                        || expanded == self.root;
                }
                return rest == self.root.to_string_lossy()
                    || rest == self.canonical_root.to_string_lossy();
            }
            if let Ok(expanded) = paths::expand_tilde(trimmed) {
                return canonical_or_lexical(&expanded) == self.canonical_root
                    || expanded == self.root;
            }
        }
        false
    }
}

/// Parsed standard YAML frontmatter from `SKILL.md`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillMetadata {
    pub name: String,
    pub description: String,
    pub license: Option<String>,
    pub compatibility: Option<String>,
    pub metadata: BTreeMap<String, String>,
    /// Experimental field parsed and preserved; never auto-grants permissions.
    pub allowed_tools: Vec<String>,
    pub allowed_tools_raw: Option<String>,
    /// Unknown top-level frontmatter keys preserved for forward compatibility.
    pub extra_fields: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationIssue {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
}

impl ValidationIssue {
    fn error(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            code,
            message: message.into(),
        }
    }

    fn warning(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            code,
            message: message.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillFormat {
    Standard,
    LegacySingleFile,
    LegacyDirectory,
    Invalid,
}

impl SkillFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::LegacySingleFile => "legacy-file",
            Self::LegacyDirectory => "legacy-dir",
            Self::Invalid => "invalid",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillStatus {
    Enabled,
    Disabled,
    ConflictShadowed { by_source: String },
    Invalid,
}

impl SkillStatus {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
            Self::ConflictShadowed { .. } => "conflict",
            Self::Invalid => "invalid",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillResources {
    pub scripts: Vec<String>,
    pub references: Vec<String>,
    pub assets: Vec<String>,
    pub has_changelog: bool,
}

#[derive(Clone, Debug)]
pub struct DiscoveredSkill {
    pub name: String,
    pub description: String,
    pub source: SkillSource,
    pub dir_path: PathBuf,
    pub skill_file: PathBuf,
    /// Path shown in the system prompt (workspace-relative when inside workspace).
    pub prompt_path: String,
    pub format: SkillFormat,
    pub metadata: Option<SkillMetadata>,
    pub raw_frontmatter: Option<String>,
    pub body_tokens: usize,
    pub enabled: bool,
    pub status: SkillStatus,
    pub shadows: Vec<String>,
    pub issues: Vec<ValidationIssue>,
    pub resources: SkillResources,
}

impl DiscoveredSkill {
    pub fn state_key(&self) -> String {
        format!("{}:{}", self.source.id(), self.name)
    }

    pub fn is_active(&self) -> bool {
        self.status == SkillStatus::Enabled
    }

    pub fn is_standard(&self) -> bool {
        self.format == SkillFormat::Standard
    }

    pub fn is_legacy(&self) -> bool {
        matches!(
            self.format,
            SkillFormat::LegacySingleFile | SkillFormat::LegacyDirectory
        )
    }

    pub fn is_usable(&self) -> bool {
        !matches!(self.format, SkillFormat::Invalid)
    }

    pub fn has_errors(&self) -> bool {
        self.issues.iter().any(|i| i.severity == Severity::Error)
    }

    pub fn has_warnings(&self) -> bool {
        self.issues.iter().any(|i| i.severity == Severity::Warning)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictRecord {
    pub name: String,
    pub winner_source: String,
    pub winner_path: PathBuf,
    pub shadowed_source: String,
    pub shadowed_path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceWarning {
    pub source_id: String,
    pub path: PathBuf,
    pub message: String,
}

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub skills: Vec<DiscoveredSkill>,
    pub conflicts: Vec<ConflictRecord>,
    pub source_warnings: Vec<SourceWarning>,
    pub archived_managed: Vec<String>,
}

impl Catalog {
    /// Active (valid/legacy, enabled, non-shadowed) skills in deterministic
    /// name-sorted order for Level 1 discovery.
    pub fn active_skills(&self) -> Vec<&DiscoveredSkill> {
        let mut active: Vec<&DiscoveredSkill> = self
            .skills
            .iter()
            .filter(|skill| skill.is_active())
            .collect();
        active.sort_by(|a, b| a.name.cmp(&b.name));
        active
    }

    pub fn find_active(&self, name: &str) -> Option<&DiscoveredSkill> {
        self.skills
            .iter()
            .find(|skill| skill.name == name && skill.is_active())
    }

    /// Finds matching skills by name and optional source selector.
    pub fn matching<'a>(
        &'a self,
        name: &str,
        source_filter: Option<&str>,
    ) -> Vec<&'a DiscoveredSkill> {
        self.skills
            .iter()
            .filter(|skill| {
                skill.name == name
                    && source_filter
                        .map(|selector| skill.source.matches_selector(selector))
                        .unwrap_or(true)
            })
            .collect()
    }

    /// Builds the bounded Level 1 skill index for the system prompt.
    ///
    /// Returns `(index_text, included_count, omitted_count)`. Never truncates
    /// an individual skill entry mid-description; entries are kept whole or
    /// omitted deterministically.
    pub fn render_prompt_index(&self, max_bytes: usize) -> (String, usize, usize) {
        if max_bytes == 0 {
            return (String::new(), 0, 0);
        }
        let active = self.active_skills();
        if active.is_empty() {
            return (String::new(), 0, 0);
        }
        let footer_reserve = 96usize;
        let mut index = String::new();
        let mut included = 0usize;
        for (idx, skill) in active.iter().enumerate() {
            let desc = one_line_description(&skill.description);
            let mut tags = Vec::new();
            tags.push(format!("path: {}", skill.prompt_path));
            let source_tag = match skill.source.kind {
                SourceKind::Managed => "managed",
                SourceKind::Imported => "imported, read-only",
                SourceKind::Extra(_) => "external, read-only",
            };
            tags.push(format!("source: {source_tag}"));
            if skill.is_legacy() {
                tags.push("legacy".to_owned());
            }
            let line = if desc.is_empty() {
                format!("- {} [{}]\n", skill.name, tags.join("; "))
            } else {
                format!("- {}: {} [{}]\n", skill.name, desc, tags.join("; "))
            };
            let remaining_after = active.len().saturating_sub(idx + 1);
            let reserve = if remaining_after > 0 {
                footer_reserve
            } else {
                0
            };
            if index.len() + line.len() + reserve > max_bytes {
                let omitted = active.len() - included;
                if included == 0 && index.len() + line.len() <= max_bytes {
                    index.push_str(&line);
                    included += 1;
                    let omitted = active.len() - included;
                    if omitted > 0 {
                        let footer = format!(
                            "- ({omitted} more skill(s) omitted due to skills_index_bytes budget; inspect with `nico skills list` or `ls skills/`)\n"
                        );
                        if index.len() + footer.len() <= max_bytes {
                            index.push_str(&footer);
                        }
                    }
                    return (index, included, omitted);
                }
                let footer = format!(
                    "- ({omitted} more skill(s) omitted due to skills_index_bytes budget; inspect with `nico skills list` or `ls skills/`)\n"
                );
                if index.len() + footer.len() <= max_bytes {
                    index.push_str(&footer);
                }
                return (index, included, omitted);
            }
            index.push_str(&line);
            included += 1;
        }
        (index, included, 0)
    }

    /// Compact inventory of managed skills (including disabled/invalid/archived)
    /// for Dreaming so consolidation avoids duplicating existing skills.
    pub fn render_dreaming_inventory(&self, max_bytes: usize) -> String {
        if max_bytes == 0 {
            return String::new();
        }
        let mut out = String::new();
        let mut managed: Vec<&DiscoveredSkill> = self
            .skills
            .iter()
            .filter(|s| s.source.kind == SourceKind::Managed)
            .collect();
        managed.sort_by(|a, b| a.name.cmp(&b.name));
        let mut extras = Vec::new();
        for skill in &managed {
            if !skill.is_active() {
                extras.push(format!(
                    "- {} [status: {}, format: {}, path: {}]\n",
                    skill.name,
                    skill.status.code(),
                    skill.format.as_str(),
                    skill.prompt_path
                ));
            }
        }
        if !extras.is_empty() {
            out.push_str("Other managed skills (not currently active):\n");
            for line in extras {
                if out.len() + line.len() > max_bytes {
                    break;
                }
                out.push_str(&line);
            }
        }
        if !self.archived_managed.is_empty() {
            let line = format!(
                "Archived managed skills in skills/.archived/: {}\n",
                self.archived_managed.join(", ")
            );
            if out.len() + line.len() <= max_bytes {
                out.push_str(&line);
            }
        }
        out
    }

    pub fn invalid_count(&self) -> usize {
        self.skills
            .iter()
            .filter(|s| s.format == SkillFormat::Invalid)
            .count()
    }

    pub fn legacy_count(&self) -> usize {
        self.skills.iter().filter(|s| s.is_legacy()).count()
    }

    pub fn disabled_count(&self) -> usize {
        self.skills
            .iter()
            .filter(|s| s.status == SkillStatus::Disabled)
            .count()
    }
}

/// Persistent skill enable/disable state stored in `<state>/skills-state.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillsState {
    pub entries: BTreeMap<String, bool>,
}

pub fn state_path(home: &Path) -> PathBuf {
    home.join(STATE_FILE)
}

pub fn load_state(home: &Path) -> Result<SkillsState> {
    let path = state_path(home);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(SkillsState::default()),
        Err(e) => {
            return Err(e).with_context(|| format!("cannot read {}", path.display()));
        }
    };
    let value: Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid skills state file: {}", path.display()))?;
    let mut entries = BTreeMap::new();
    if let Some(map) = value.get("entries").and_then(Value::as_object) {
        for (key, entry) in map {
            if let Some(enabled) = entry.get("enabled").and_then(Value::as_bool) {
                entries.insert(key.clone(), enabled);
            }
        }
    }
    Ok(SkillsState { entries })
}

pub fn save_state(home: &Path, state: &SkillsState) -> Result<()> {
    let entries: serde_json::Map<String, Value> = state
        .entries
        .iter()
        .map(|(k, enabled)| (k.clone(), json!({ "enabled": enabled })))
        .collect();
    let payload = json!({
        "version": 1,
        "entries": entries,
    });
    fs::create_dir_all(home)?;
    paths::write_atomic(
        &state_path(home),
        &serde_json::to_vec_pretty(&payload)?,
        true,
    )
}

struct SkillsLock(fs::File);

impl Drop for SkillsLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn acquire_skills_lock(home: &Path) -> Result<SkillsLock> {
    fs::create_dir_all(home)?;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    options.mode(0o600);
    let file = options.open(home.join(LOCK_FILE))?;
    file.lock_exclusive()
        .context("cannot acquire skills state lock")?;
    Ok(SkillsLock(file))
}

/// Validates a skill name per https://agentskills.io/specification.
pub fn validate_skill_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("skill name must not be empty".to_owned());
    }
    if name.len() > MAX_NAME_LEN {
        return Err(format!(
            "skill name `{name}` is {} characters (maximum is {MAX_NAME_LEN})",
            name.len()
        ));
    }
    if name.starts_with('-') || name.ends_with('-') {
        return Err(format!(
            "skill name `{name}` must not start or end with a hyphen"
        ));
    }
    if name.contains("--") {
        return Err(format!(
            "skill name `{name}` must not contain consecutive hyphens (`--`)"
        ));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(format!(
            "skill name `{name}` may only contain lowercase ASCII letters (`a-z`), digits (`0-9`), and hyphens (`-`)"
        ));
    }
    Ok(())
}

/// Converts an arbitrary legacy file or directory stem into a valid kebab-case skill name.
pub fn normalize_skill_name(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.len() > MAX_NAME_LEN {
        out.truncate(MAX_NAME_LEN);
        while out.ends_with('-') {
            out.pop();
        }
    }
    if out.is_empty() {
        "migrated-skill".to_owned()
    } else {
        out
    }
}

/// Splits YAML frontmatter delimited by `---` lines from the Markdown body.
pub fn split_frontmatter(text: &str) -> Option<(&str, &str)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let first = lines.next()?;
    if first.trim_end_matches(['\r', '\n']).trim() != "---" {
        return None;
    }
    let mut offset = first.len();
    for line in lines {
        let content = line.trim_end_matches(['\r', '\n']);
        if content.trim() == "---" {
            let fm = &text[first.len()..offset];
            let body = &text[offset + line.len()..];
            return Some((fm, body));
        }
        offset += line.len();
    }
    None
}

/// Result of parsing and validating one `SKILL.md` document.
#[derive(Clone, Debug)]
pub struct ParsedSkill {
    pub metadata: Option<SkillMetadata>,
    pub raw_frontmatter: Option<String>,
    pub body: String,
    pub body_tokens: usize,
    pub issues: Vec<ValidationIssue>,
}

impl ParsedSkill {
    pub fn is_valid(&self) -> bool {
        self.metadata.is_some() && !self.issues.iter().any(|i| i.severity == Severity::Error)
    }
}

/// Parses and validates a `SKILL.md` text using `yaml-rust2`.
pub fn parse_and_validate(text: &str, expected_dir_name: Option<&str>) -> ParsedSkill {
    let mut issues = Vec::new();
    if text.len() > MAX_SKILL_FILE_BYTES {
        issues.push(ValidationIssue::error(
            "file_too_large",
            format!(
                "SKILL.md is {} bytes (maximum allowed is {MAX_SKILL_FILE_BYTES} bytes)",
                text.len()
            ),
        ));
        return ParsedSkill {
            metadata: None,
            raw_frontmatter: None,
            body: String::new(),
            body_tokens: 0,
            issues,
        };
    }

    let Some((raw_fm, body)) = split_frontmatter(text) else {
        issues.push(ValidationIssue::error(
            "missing_frontmatter",
            "SKILL.md must start with YAML frontmatter delimited by `---` lines",
        ));
        return ParsedSkill {
            metadata: None,
            raw_frontmatter: None,
            body: text.to_owned(),
            body_tokens: crate::workspace::estimate_tokens(text),
            issues,
        };
    };

    if raw_fm.len() > MAX_FRONTMATTER_BYTES {
        issues.push(ValidationIssue::error(
            "frontmatter_too_large",
            format!(
                "YAML frontmatter is {} bytes (maximum allowed is {MAX_FRONTMATTER_BYTES} bytes)",
                raw_fm.len()
            ),
        ));
        return ParsedSkill {
            metadata: None,
            raw_frontmatter: Some(raw_fm.to_owned()),
            body: body.to_owned(),
            body_tokens: crate::workspace::estimate_tokens(body),
            issues,
        };
    }

    // Event-bounded pre-scan rejects alias expansion bombs and pathological nesting.
    if let Err(issue) = scan_yaml_safety(raw_fm) {
        issues.push(issue);
        return ParsedSkill {
            metadata: None,
            raw_frontmatter: Some(raw_fm.to_owned()),
            body: body.to_owned(),
            body_tokens: crate::workspace::estimate_tokens(body),
            issues,
        };
    }

    let docs = match YamlLoader::load_from_str(raw_fm) {
        Ok(docs) => docs,
        Err(err) => {
            issues.push(ValidationIssue::error(
                "invalid_yaml",
                format!("invalid YAML frontmatter: {err}"),
            ));
            return ParsedSkill {
                metadata: None,
                raw_frontmatter: Some(raw_fm.to_owned()),
                body: body.to_owned(),
                body_tokens: crate::workspace::estimate_tokens(body),
                issues,
            };
        }
    };

    if docs.len() != 1 {
        issues.push(ValidationIssue::error(
            "invalid_yaml",
            "YAML frontmatter must contain exactly one mapping document",
        ));
        return ParsedSkill {
            metadata: None,
            raw_frontmatter: Some(raw_fm.to_owned()),
            body: body.to_owned(),
            body_tokens: crate::workspace::estimate_tokens(body),
            issues,
        };
    }

    let Some(map) = docs[0].as_hash() else {
        issues.push(ValidationIssue::error(
            "invalid_yaml",
            "YAML frontmatter root must be a key-value mapping",
        ));
        return ParsedSkill {
            metadata: None,
            raw_frontmatter: Some(raw_fm.to_owned()),
            body: body.to_owned(),
            body_tokens: crate::workspace::estimate_tokens(body),
            issues,
        };
    };

    let mut meta = SkillMetadata::default();
    let mut saw_name = false;
    let mut saw_description = false;

    for (k, v) in map {
        let Some(key) = k.as_str() else {
            issues.push(ValidationIssue::error(
                "invalid_key",
                "YAML frontmatter keys must be strings",
            ));
            continue;
        };
        match key {
            "name" => {
                saw_name = true;
                match v.as_str() {
                    Some(name) => {
                        if let Err(msg) = validate_skill_name(name) {
                            issues.push(ValidationIssue::error("invalid_name", msg));
                        }
                        if let Some(dir) = expected_dir_name
                            && dir != name
                        {
                            issues.push(ValidationIssue::error(
                                "name_mismatch",
                                format!(
                                    "frontmatter `name` (`{name}`) does not match directory name (`{dir}`)"
                                ),
                            ));
                        }
                        meta.name = name.to_owned();
                    }
                    None => issues.push(ValidationIssue::error(
                        "invalid_name",
                        "frontmatter `name` must be a string",
                    )),
                }
            }
            "description" => {
                saw_description = true;
                match v.as_str() {
                    Some(desc) => {
                        let trimmed = desc.trim();
                        if trimmed.is_empty() {
                            issues.push(ValidationIssue::error(
                                "missing_description",
                                "frontmatter `description` must not be empty",
                            ));
                        } else if trimmed.chars().count() > MAX_DESCRIPTION_LEN {
                            issues.push(ValidationIssue::error(
                                "description_too_long",
                                format!(
                                    "frontmatter `description` is {} characters (maximum is {MAX_DESCRIPTION_LEN})",
                                    trimmed.chars().count()
                                ),
                            ));
                        }
                        meta.description = trimmed.to_owned();
                    }
                    None => issues.push(ValidationIssue::error(
                        "missing_description",
                        "frontmatter `description` must be a string",
                    )),
                }
            }
            "license" => match v.as_str() {
                Some(lic) if !lic.trim().is_empty() => meta.license = Some(lic.trim().to_owned()),
                Some(_) => issues.push(ValidationIssue::error(
                    "invalid_license",
                    "frontmatter `license` must not be empty when specified",
                )),
                None => issues.push(ValidationIssue::error(
                    "invalid_license",
                    "frontmatter `license` must be a string",
                )),
            },
            "compatibility" => match v.as_str() {
                Some(compat) => {
                    let trimmed = compat.trim();
                    if trimmed.is_empty() {
                        issues.push(ValidationIssue::error(
                            "invalid_compatibility",
                            "frontmatter `compatibility` must not be empty when specified",
                        ));
                    } else if trimmed.chars().count() > MAX_COMPATIBILITY_LEN {
                        issues.push(ValidationIssue::error(
                            "compatibility_too_long",
                            format!(
                                "frontmatter `compatibility` is {} characters (maximum is {MAX_COMPATIBILITY_LEN})",
                                trimmed.chars().count()
                            ),
                        ));
                    }
                    meta.compatibility = Some(trimmed.to_owned());
                }
                None => issues.push(ValidationIssue::error(
                    "invalid_compatibility",
                    "frontmatter `compatibility` must be a string",
                )),
            },
            "metadata" => match v.as_hash() {
                Some(sub) => {
                    for (mk, mv) in sub {
                        let Some(mk_str) = mk.as_str().filter(|s| !s.trim().is_empty()) else {
                            issues.push(ValidationIssue::error(
                                "invalid_metadata",
                                "frontmatter `metadata` keys must be non-empty strings",
                            ));
                            continue;
                        };
                        match yaml_scalar_to_string(mv) {
                            Some(val) => {
                                meta.metadata.insert(mk_str.to_owned(), val);
                            }
                            None => issues.push(ValidationIssue::error(
                                "invalid_metadata",
                                format!(
                                    "frontmatter `metadata.{mk_str}` must be a string or scalar value"
                                ),
                            )),
                        }
                    }
                }
                None => issues.push(ValidationIssue::error(
                    "invalid_metadata",
                    "frontmatter `metadata` must be a key-value mapping",
                )),
            },
            "allowed-tools" => match v.as_str() {
                Some(raw) => {
                    meta.allowed_tools_raw = Some(raw.trim().to_owned());
                    meta.allowed_tools = raw.split_whitespace().map(str::to_owned).collect();
                }
                None => issues.push(ValidationIssue::error(
                    "invalid_allowed_tools",
                    "frontmatter `allowed-tools` must be a space-delimited string",
                )),
            },
            unknown => {
                // Forward-compatible: preserve unknown top-level frontmatter fields.
                meta.extra_fields
                    .insert(unknown.to_owned(), yaml_summary(v));
            }
        }
    }

    if !saw_name {
        issues.push(ValidationIssue::error(
            "missing_name",
            "frontmatter is missing required field `name`",
        ));
    }
    if !saw_description {
        issues.push(ValidationIssue::error(
            "missing_description",
            "frontmatter is missing required field `description`",
        ));
    }

    let body_tokens = crate::workspace::estimate_tokens(body);
    if body.trim().is_empty() {
        issues.push(ValidationIssue::warning(
            "body_empty",
            "SKILL.md has an empty instruction body",
        ));
    } else if body_tokens > RECOMMENDED_BODY_TOKENS {
        issues.push(ValidationIssue::warning(
            "body_large",
            format!(
                "SKILL.md body is ~{body_tokens} estimated tokens (recommended <= {RECOMMENDED_BODY_TOKENS}; consider moving details into references/)"
            ),
        ));
    }

    let has_errors = issues.iter().any(|i| i.severity == Severity::Error);
    ParsedSkill {
        metadata: (!has_errors).then_some(meta),
        raw_frontmatter: Some(raw_fm.to_owned()),
        body: body.to_owned(),
        body_tokens,
        issues,
    }
}

fn scan_yaml_safety(raw_fm: &str) -> Result<(), ValidationIssue> {
    let mut parser = Parser::new_from_str(raw_fm);
    let mut events = 0usize;
    let mut depth = 0usize;
    loop {
        match parser.next_token() {
            Ok((event, _marker)) => {
                events += 1;
                if events > MAX_YAML_EVENTS {
                    return Err(ValidationIssue::error(
                        "yaml_too_complex",
                        format!(
                            "YAML frontmatter exceeds complexity limit ({MAX_YAML_EVENTS} events)"
                        ),
                    ));
                }
                match event {
                    Event::StreamEnd => break,
                    Event::Alias(_) => {
                        return Err(ValidationIssue::error(
                            "yaml_alias_disallowed",
                            "YAML aliases are not allowed in SKILL.md frontmatter",
                        ));
                    }
                    Event::MappingStart(_, _) | Event::SequenceStart(_, _) => {
                        depth += 1;
                        if depth > 16 {
                            return Err(ValidationIssue::error(
                                "yaml_too_deep",
                                "YAML frontmatter nesting depth exceeds limit (16)",
                            ));
                        }
                    }
                    Event::MappingEnd | Event::SequenceEnd => {
                        depth = depth.saturating_sub(1);
                    }
                    _ => {}
                }
            }
            Err(err) => {
                return Err(ValidationIssue::error(
                    "invalid_yaml",
                    format!("invalid YAML frontmatter: {err}"),
                ));
            }
        }
    }
    Ok(())
}

fn yaml_scalar_to_string(v: &Yaml) -> Option<String> {
    match v {
        Yaml::String(s) => Some(s.clone()),
        Yaml::Integer(i) => Some(i.to_string()),
        Yaml::Real(r) => Some(r.clone()),
        Yaml::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

fn yaml_summary(v: &Yaml) -> String {
    match v {
        Yaml::String(s) => s.clone(),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Real(r) => r.clone(),
        Yaml::Boolean(b) => b.to_string(),
        Yaml::Null => "null".to_owned(),
        Yaml::Array(arr) => format!("[{} item(s)]", arr.len()),
        Yaml::Hash(map) => format!("{{{} key(s)}}", map.len()),
        _ => "<value>".to_owned(),
    }
}

/// Discovers skills across managed, imported, and configured extra sources.
///
/// Rebuilt fresh on every run — no daemon cache, no file watcher, no database.
pub fn discover(workspace: &Path, home: &Path, extra_dirs: &[PathBuf]) -> Result<Catalog> {
    let mut state_warning = None;
    let state = match load_state(home) {
        Ok(state) => state,
        Err(err) => {
            // Do not crash agent runs on a corrupt state file; surface warning.
            state_warning = Some(SourceWarning {
                source_id: "state".to_owned(),
                path: state_path(home),
                message: err.to_string(),
            });
            SkillsState::default()
        }
    };
    let mut catalog = discover_with_state(workspace, extra_dirs, &state)?;
    if let Some(warning) = state_warning {
        catalog.source_warnings.insert(0, warning);
    }
    Ok(catalog)
}

pub fn discover_with_state(
    workspace: &Path,
    extra_dirs: &[PathBuf],
    state: &SkillsState,
) -> Result<Catalog> {
    let mut catalog = Catalog::default();
    let workspace_canon = canonical_or_lexical(workspace);
    let mut sources = vec![
        SkillSource::managed(workspace),
        SkillSource::imported(workspace),
    ];
    let mut seen_roots: BTreeSet<PathBuf> =
        sources.iter().map(|s| s.canonical_root.clone()).collect();
    for (idx, dir) in extra_dirs.iter().enumerate() {
        let source = SkillSource::extra(idx, dir.clone());
        if seen_roots.insert(source.canonical_root.clone()) {
            sources.push(source);
        }
    }

    // Check archived managed skills for Dreaming & diagnostics.
    let archived_dir = workspace.join(MANAGED_DIR).join(ARCHIVED_SUBDIR);
    if archived_dir.is_dir()
        && let Ok(entries) = fs::read_dir(&archived_dir)
    {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') && catalog.archived_managed.len() < MAX_SKILLS_PER_SOURCE {
                catalog.archived_managed.push(name);
            }
        }
        catalog.archived_managed.sort();
    }

    for source in sources {
        if catalog.skills.len() >= MAX_TOTAL_SKILLS {
            catalog.source_warnings.push(SourceWarning {
                source_id: source.id(),
                path: source.root.clone(),
                message: format!("total skill limit ({MAX_TOTAL_SKILLS}) reached"),
            });
            break;
        }
        scan_source(&source, &workspace_canon, state, &mut catalog);
    }

    resolve_conflicts(&mut catalog);
    Ok(catalog)
}

fn scan_source(
    source: &SkillSource,
    workspace_canon: &Path,
    state: &SkillsState,
    catalog: &mut Catalog,
) {
    let entries = match fs::read_dir(&source.root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if matches!(source.kind, SourceKind::Extra(_)) {
                catalog.source_warnings.push(SourceWarning {
                    source_id: source.id(),
                    path: source.root.clone(),
                    message: format!(
                        "configured extra skill directory does not exist: {}",
                        source.root.display()
                    ),
                });
            }
            return;
        }
        Err(e) => {
            catalog.source_warnings.push(SourceWarning {
                source_id: source.id(),
                path: source.root.clone(),
                message: format!("cannot read skill source {}: {e}", source.root.display()),
            });
            return;
        }
    };

    let mut names_and_paths: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        names_and_paths.push((name, entry.path()));
    }
    names_and_paths.sort_by(|a, b| a.0.cmp(&b.0));

    let mut count_in_source = 0usize;
    for (entry_name, entry_path) in names_and_paths {
        if count_in_source >= MAX_SKILLS_PER_SOURCE || catalog.skills.len() >= MAX_TOTAL_SKILLS {
            catalog.source_warnings.push(SourceWarning {
                source_id: source.id(),
                path: source.root.clone(),
                message: format!(
                    "skill discovery limit reached ({MAX_SKILLS_PER_SOURCE} per source / {MAX_TOTAL_SKILLS} total)"
                ),
            });
            break;
        }

        let Ok(sym_meta) = fs::symlink_metadata(&entry_path) else {
            continue;
        };

        // Guard against symlinks escaping the source root.
        if sym_meta.file_type().is_symlink() {
            match entry_path.canonicalize() {
                Ok(target) if target.starts_with(&source.canonical_root) => {}
                _ => {
                    let skill_file = entry_path.join("SKILL.md");
                    let prompt_path = prompt_path_for(&skill_file, workspace_canon);
                    catalog.skills.push(DiscoveredSkill {
                        name: entry_name.clone(),
                        description: String::new(),
                        source: source.clone(),
                        dir_path: entry_path.clone(),
                        skill_file,
                        prompt_path,
                        format: SkillFormat::Invalid,
                        metadata: None,
                        raw_frontmatter: None,
                        body_tokens: 0,
                        enabled: false,
                        status: SkillStatus::Invalid,
                        shadows: Vec::new(),
                        issues: vec![ValidationIssue::error(
                            "symlink_escape",
                            format!(
                                "skill entry `{entry_name}` is a symlink pointing outside its source directory"
                            ),
                        )],
                        resources: SkillResources::default(),
                    });
                    count_in_source += 1;
                    continue;
                }
            }
        }

        let Ok(meta) = fs::metadata(&entry_path) else {
            continue;
        };

        if meta.is_dir() {
            let skill_file = entry_path.join("SKILL.md");
            if !skill_file.exists() && fs::symlink_metadata(&skill_file).is_err() {
                // Skip non-skill subdirectories (unless empty/missing SKILL.md?
                // Report invalid skill directory when inside skills/ or imported-skills/
                // if it looks like a broken skill dir — wait: report missing SKILL.md
                // so invalid skill directories are surfaced in validate/doctor!).
                let prompt_path = prompt_path_for(&skill_file, workspace_canon);
                catalog.skills.push(DiscoveredSkill {
                    name: entry_name.clone(),
                    description: String::new(),
                    source: source.clone(),
                    dir_path: entry_path,
                    skill_file,
                    prompt_path,
                    format: SkillFormat::Invalid,
                    metadata: None,
                    raw_frontmatter: None,
                    body_tokens: 0,
                    enabled: false,
                    status: SkillStatus::Invalid,
                    shadows: Vec::new(),
                    issues: vec![ValidationIssue::error(
                        "missing_skill_md",
                        format!("skill directory `{entry_name}` does not contain a SKILL.md file"),
                    )],
                    resources: SkillResources::default(),
                });
                count_in_source += 1;
                continue;
            }
            let skill = load_directory_skill(
                source,
                &entry_name,
                &entry_path,
                &skill_file,
                workspace_canon,
                state,
            );
            catalog.skills.push(skill);
            count_in_source += 1;
        } else if meta.is_file()
            && source.kind == SourceKind::Managed
            && entry_path.extension().and_then(|e| e.to_str()) == Some("md")
        {
            // Legacy v0.2-v0.4 single-file skill in managed `skills/`.
            let skill =
                load_legacy_file_skill(source, &entry_name, &entry_path, workspace_canon, state);
            catalog.skills.push(skill);
            count_in_source += 1;
        }
    }
}

fn load_directory_skill(
    source: &SkillSource,
    dir_name: &str,
    dir_path: &Path,
    skill_file: &Path,
    workspace_canon: &Path,
    state: &SkillsState,
) -> DiscoveredSkill {
    let prompt_path = prompt_path_for(skill_file, workspace_canon);
    let dir_canon = canonical_or_lexical(dir_path);

    // Ensure SKILL.md is not a symlink escaping the skill directory.
    if let Ok(sym) = fs::symlink_metadata(skill_file)
        && sym.file_type().is_symlink()
    {
        let escaped = match skill_file.canonicalize() {
            Ok(target) => !target.starts_with(&dir_canon),
            Err(_) => true,
        };
        if escaped {
            return DiscoveredSkill {
                name: dir_name.to_owned(),
                description: String::new(),
                source: source.clone(),
                dir_path: dir_path.to_path_buf(),
                skill_file: skill_file.to_path_buf(),
                prompt_path,
                format: SkillFormat::Invalid,
                metadata: None,
                raw_frontmatter: None,
                body_tokens: 0,
                enabled: false,
                status: SkillStatus::Invalid,
                shadows: Vec::new(),
                issues: vec![ValidationIssue::error(
                    "symlink_escape",
                    "SKILL.md is a symlink pointing outside its skill directory",
                )],
                resources: SkillResources::default(),
            };
        }
    }

    let text = match read_bounded_utf8(skill_file, MAX_SKILL_FILE_BYTES) {
        Ok(text) => text,
        Err(issue) => {
            return DiscoveredSkill {
                name: dir_name.to_owned(),
                description: String::new(),
                source: source.clone(),
                dir_path: dir_path.to_path_buf(),
                skill_file: skill_file.to_path_buf(),
                prompt_path,
                format: SkillFormat::Invalid,
                metadata: None,
                raw_frontmatter: None,
                body_tokens: 0,
                enabled: false,
                status: SkillStatus::Invalid,
                shadows: Vec::new(),
                issues: vec![issue],
                resources: SkillResources::default(),
            };
        }
    };

    let parsed = parse_and_validate(&text, Some(dir_name));
    let resources = scan_resources(dir_path);

    if let Some(meta) = parsed.metadata {
        let state_key = format!("{}:{}", source.id(), meta.name);
        let enabled = state
            .entries
            .get(&state_key)
            .copied()
            .unwrap_or_else(|| source.default_enabled());
        let status = if enabled {
            SkillStatus::Enabled
        } else {
            SkillStatus::Disabled
        };
        return DiscoveredSkill {
            name: meta.name.clone(),
            description: meta.description.clone(),
            source: source.clone(),
            dir_path: dir_path.to_path_buf(),
            skill_file: skill_file.to_path_buf(),
            prompt_path,
            format: SkillFormat::Standard,
            metadata: Some(meta),
            raw_frontmatter: parsed.raw_frontmatter,
            body_tokens: parsed.body_tokens,
            enabled,
            status,
            shadows: Vec::new(),
            issues: parsed.issues,
            resources,
        };
    }

    // Legacy compatibility: in managed `skills/`, a directory `SKILL.md` that
    // simply lacks YAML frontmatter (written by v0.2-v0.4 Nico) remains
    // discoverable as a LegacyDirectory skill so upgrades never silently drop it.
    let is_legacy_no_frontmatter = source.kind == SourceKind::Managed
        && parsed
            .issues
            .iter()
            .all(|i| i.severity != Severity::Error || i.code == "missing_frontmatter")
        && validate_skill_name(dir_name).is_ok();

    if is_legacy_no_frontmatter {
        let mut issues = vec![ValidationIssue::warning(
            "legacy_frontmatter",
            format!(
                "legacy skill `{dir_name}` is missing standard YAML frontmatter; run `nico skills migrate {dir_name}` to upgrade"
            ),
        )];
        issues.extend(
            parsed
                .issues
                .into_iter()
                .filter(|i| i.code != "missing_frontmatter"),
        );
        let description = fallback_description(&text);
        let state_key = format!("{}:{}", source.id(), dir_name);
        let enabled = state
            .entries
            .get(&state_key)
            .copied()
            .unwrap_or_else(|| source.default_enabled());
        let status = if enabled {
            SkillStatus::Enabled
        } else {
            SkillStatus::Disabled
        };
        return DiscoveredSkill {
            name: dir_name.to_owned(),
            description,
            source: source.clone(),
            dir_path: dir_path.to_path_buf(),
            skill_file: skill_file.to_path_buf(),
            prompt_path,
            format: SkillFormat::LegacyDirectory,
            metadata: None,
            raw_frontmatter: None,
            body_tokens: parsed.body_tokens,
            enabled,
            status,
            shadows: Vec::new(),
            issues,
            resources,
        };
    }

    DiscoveredSkill {
        name: dir_name.to_owned(),
        description: String::new(),
        source: source.clone(),
        dir_path: dir_path.to_path_buf(),
        skill_file: skill_file.to_path_buf(),
        prompt_path,
        format: SkillFormat::Invalid,
        metadata: None,
        raw_frontmatter: parsed.raw_frontmatter,
        body_tokens: parsed.body_tokens,
        enabled: false,
        status: SkillStatus::Invalid,
        shadows: Vec::new(),
        issues: parsed.issues,
        resources,
    }
}

fn load_legacy_file_skill(
    source: &SkillSource,
    file_name: &str,
    file_path: &Path,
    workspace_canon: &Path,
    state: &SkillsState,
) -> DiscoveredSkill {
    let stem = file_name.trim_end_matches(".md").to_owned();
    let prompt_path = prompt_path_for(file_path, workspace_canon);
    let text = match read_bounded_utf8(file_path, MAX_SKILL_FILE_BYTES) {
        Ok(text) => text,
        Err(issue) => {
            return DiscoveredSkill {
                name: stem,
                description: String::new(),
                source: source.clone(),
                dir_path: source.root.clone(),
                skill_file: file_path.to_path_buf(),
                prompt_path,
                format: SkillFormat::Invalid,
                metadata: None,
                raw_frontmatter: None,
                body_tokens: 0,
                enabled: false,
                status: SkillStatus::Invalid,
                shadows: Vec::new(),
                issues: vec![issue],
                resources: SkillResources::default(),
            };
        }
    };
    let parsed = parse_and_validate(&text, None);
    let description = parsed
        .metadata
        .as_ref()
        .map(|m| m.description.clone())
        .unwrap_or_else(|| fallback_description(&text));
    let state_key = format!("{}:{}", source.id(), stem);
    let enabled = state
        .entries
        .get(&state_key)
        .copied()
        .unwrap_or_else(|| source.default_enabled());
    let status = if enabled {
        SkillStatus::Enabled
    } else {
        SkillStatus::Disabled
    };
    DiscoveredSkill {
        name: stem.clone(),
        description,
        source: source.clone(),
        dir_path: source.root.clone(),
        skill_file: file_path.to_path_buf(),
        prompt_path,
        format: SkillFormat::LegacySingleFile,
        metadata: parsed.metadata,
        raw_frontmatter: parsed.raw_frontmatter,
        body_tokens: parsed.body_tokens,
        enabled,
        status,
        shadows: Vec::new(),
        issues: vec![ValidationIssue::warning(
            "legacy_single_file",
            format!(
                "legacy single-file skill `skills/{file_name}` is non-standard; run `nico skills migrate {stem}` to convert to `skills/<name>/SKILL.md`"
            ),
        )],
        resources: SkillResources::default(),
    }
}

/// Deterministic conflict resolution across sources.
///
/// `catalog.skills` is already ordered by source precedence (`Managed` >
/// `Imported` > `Extra(0)` > ...). When multiple enabled skills share a name,
/// the first wins and subsequent ones are explicitly marked `ConflictShadowed`
/// and recorded in `catalog.conflicts`.
fn resolve_conflicts(catalog: &mut Catalog) {
    let mut active_winner: BTreeMap<String, usize> = BTreeMap::new();
    let mut shadows_to_add: Vec<(usize, String)> = Vec::new();
    for idx in 0..catalog.skills.len() {
        if catalog.skills[idx].status != SkillStatus::Enabled {
            continue;
        }
        let name = catalog.skills[idx].name.clone();
        if let Some(&winner_idx) = active_winner.get(&name) {
            let winner_source = catalog.skills[winner_idx].source.id();
            let winner_path = catalog.skills[winner_idx].skill_file.clone();
            let shadowed_source = catalog.skills[idx].source.id();
            let shadowed_path = catalog.skills[idx].skill_file.clone();
            catalog.skills[idx].status = SkillStatus::ConflictShadowed {
                by_source: winner_source.clone(),
            };
            catalog.skills[idx].issues.push(ValidationIssue::error(
                "name_conflict",
                format!(
                    "skill `{name}` in `{shadowed_source}` conflicts with enabled skill in `{winner_source}` (shadowed); disable one with `nico skills disable {name} --source {shadowed_source}`"
                ),
            ));
            shadows_to_add.push((winner_idx, shadowed_source.clone()));
            catalog.conflicts.push(ConflictRecord {
                name,
                winner_source,
                winner_path,
                shadowed_source,
                shadowed_path,
            });
        } else {
            active_winner.insert(name, idx);
        }
    }
    for (winner_idx, shadowed_source) in shadows_to_add {
        catalog.skills[winner_idx].shadows.push(shadowed_source);
    }
}

fn read_bounded_utf8(path: &Path, limit: usize) -> Result<String, ValidationIssue> {
    let meta = fs::metadata(path).map_err(|e| {
        ValidationIssue::error(
            "unreadable_file",
            format!("cannot read {}: {e}", path.display()),
        )
    })?;
    if !meta.is_file() {
        return Err(ValidationIssue::error(
            "not_a_file",
            format!("{} is not a regular file", path.display()),
        ));
    }
    if meta.len() > limit as u64 {
        return Err(ValidationIssue::error(
            "file_too_large",
            format!(
                "SKILL.md is {} bytes (maximum allowed is {limit} bytes)",
                meta.len()
            ),
        ));
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    fs::File::open(path)
        .and_then(|f| f.take(limit as u64 + 1).read_to_end(&mut buf))
        .map_err(|e| {
            ValidationIssue::error(
                "unreadable_file",
                format!("cannot read {}: {e}", path.display()),
            )
        })?;
    if buf.len() > limit {
        return Err(ValidationIssue::error(
            "file_too_large",
            format!("SKILL.md exceeds {limit} bytes"),
        ));
    }
    String::from_utf8(buf).map_err(|_| {
        ValidationIssue::error(
            "invalid_utf8",
            format!("{} is not valid UTF-8", path.display()),
        )
    })
}

fn scan_resources(dir: &Path) -> SkillResources {
    let mut res = SkillResources {
        has_changelog: dir.join("CHANGELOG.md").is_file(),
        ..SkillResources::default()
    };
    res.scripts = list_subdir_files(&dir.join("scripts"), MAX_LISTED_RESOURCES);
    res.references = list_subdir_files(&dir.join("references"), MAX_LISTED_RESOURCES);
    res.assets = list_subdir_files(&dir.join("assets"), MAX_LISTED_RESOURCES);
    res
}

fn list_subdir_files(dir: &Path, limit: usize) -> Vec<String> {
    if !dir.is_dir() {
        return Vec::new();
    }
    let mut out = Vec::new();
    collect_relative_files(dir, dir, 0, limit, &mut out);
    out.sort();
    out
}

fn collect_relative_files(
    base: &Path,
    current: &Path,
    depth: usize,
    limit: usize,
    out: &mut Vec<String>,
) {
    if depth > 4 || out.len() >= limit {
        return;
    }
    let Ok(entries) = fs::read_dir(current) else {
        return;
    };
    let mut sorted: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    sorted.sort();
    for path in sorted {
        if out.len() >= limit {
            break;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_relative_files(base, &path, depth + 1, limit, out);
        } else if meta.is_file()
            && let Ok(rel) = path.strip_prefix(base)
        {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

fn fallback_description(text: &str) -> String {
    let body = split_frontmatter(text).map_or(text, |(_, b)| b);
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("<!--") || trimmed.starts_with("```") {
            continue;
        }
        let cleaned = trimmed.trim_start_matches('#').trim();
        if !cleaned.is_empty() {
            return cleaned.chars().take(200).collect();
        }
    }
    String::new()
}

pub fn one_line_description(description: &str) -> String {
    description.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn prompt_path_for(path: &Path, workspace_canon: &Path) -> String {
    let canon = canonical_or_lexical(path);
    if let Ok(rel) = canon.strip_prefix(workspace_canon) {
        rel.to_string_lossy().replace('\\', "/")
    } else {
        path.display().to_string()
    }
}

pub fn canonical_or_lexical(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push(component);
                }
            }
            other => out.push(other),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Management operations (enable / disable / install / remove / migrate)
// ---------------------------------------------------------------------------

/// Resolves a single skill by name and optional `--source`, failing clearly on
/// missing or ambiguous matches.
pub fn resolve_single<'a>(
    catalog: &'a Catalog,
    name: &str,
    source_filter: Option<&str>,
) -> Result<&'a DiscoveredSkill> {
    let matches = catalog.matching(name, source_filter);
    match matches.as_slice() {
        [] => {
            if let Some(src) = source_filter {
                bail!("skill `{name}` not found in source `{src}`");
            }
            bail!("skill `{name}` not found");
        }
        [only] => Ok(*only),
        many => {
            let sources: Vec<String> = many.iter().map(|s| s.source.id()).collect();
            bail!(
                "skill `{name}` exists in multiple sources ({}); specify `--source <source>`",
                sources.join(", ")
            );
        }
    }
}

/// Persistently enables or disables a skill under the skills lock.
pub fn set_enabled(
    workspace: &Path,
    home: &Path,
    extra_dirs: &[PathBuf],
    name: &str,
    source_filter: Option<&str>,
    enabled: bool,
) -> Result<DiscoveredSkill> {
    let _lock = acquire_skills_lock(home)?;
    let mut state = load_state(home)?;
    let catalog = discover_with_state(workspace, extra_dirs, &state)?;
    let target = resolve_single(&catalog, name, source_filter)?;
    if enabled && !target.is_usable() {
        let reasons: Vec<&str> = target
            .issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .map(|i| i.message.as_str())
            .collect();
        bail!(
            "cannot enable invalid skill `{name}`: {}",
            reasons.join("; ")
        );
    }
    state.entries.insert(target.state_key(), enabled);
    save_state(home, &state)?;
    let updated_catalog = discover_with_state(workspace, extra_dirs, &state)?;
    let updated = resolve_single(&updated_catalog, name, Some(&target.source.id()))?;
    Ok(updated.clone())
}

/// Outcome of `install_local`.
#[derive(Clone, Debug)]
pub struct InstallOutcome {
    pub name: String,
    pub destination: PathBuf,
    pub enabled: bool,
    pub files_copied: usize,
    pub bytes_copied: u64,
    pub warnings: Vec<ValidationIssue>,
}

/// Safely imports a local standard skill directory into `<workspace>/imported-skills/<name>/`.
///
/// Security guarantees:
/// - Never executes any scripts or installs dependencies.
/// - Validates against the Agent Skills standard before committing.
/// - Rejects symlinks and special files inside the source package.
/// - Enforces depth, file count, and byte limits.
/// - Stages into a hidden temp directory, re-validates, and atomically renames.
/// - Never silently overwrites an existing imported skill.
/// - Imported skills default to disabled unless `enable == true`.
pub fn install_local(
    workspace: &Path,
    home: &Path,
    source_dir: &Path,
    enable: bool,
) -> Result<InstallOutcome> {
    if !source_dir.exists() {
        bail!("source directory does not exist: {}", source_dir.display());
    }
    let source_meta = fs::metadata(source_dir)
        .with_context(|| format!("cannot inspect {}", source_dir.display()))?;
    if !source_meta.is_dir() {
        bail!(
            "skill install expects a local directory, not a file: {}",
            source_dir.display()
        );
    }
    let source_root = source_dir
        .canonicalize()
        .with_context(|| format!("cannot resolve {}", source_dir.display()))?;
    let dir_name = source_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .context("cannot determine skill directory name")?;

    let source_skill_md = source_root.join("SKILL.md");
    let sym = fs::symlink_metadata(&source_skill_md).with_context(|| {
        format!(
            "source directory `{}` does not contain SKILL.md",
            source_dir.display()
        )
    })?;
    if sym.file_type().is_symlink() {
        bail!("symlinks are not allowed in imported skill packages (SKILL.md is a symlink)");
    }
    let text = read_bounded_utf8(&source_skill_md, MAX_SKILL_FILE_BYTES)
        .map_err(|issue| anyhow::anyhow!("{}", issue.message))?;
    let parsed = parse_and_validate(&text, Some(&dir_name));
    if !parsed.is_valid() {
        let reasons: Vec<&str> = parsed
            .issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .map(|i| i.message.as_str())
            .collect();
        bail!("skill validation failed: {}", reasons.join("; "));
    }
    let meta = parsed.metadata.expect("validated metadata");

    let _lock = acquire_skills_lock(home)?;
    let imported_root = workspace.join(IMPORTED_DIR);
    crate::workspace::ensure_private_dir(&imported_root)?;

    let destination = imported_root.join(&meta.name);
    if destination.exists() || fs::symlink_metadata(&destination).is_ok() {
        bail!(
            "imported skill `{}` already exists at {}; remove it first before reinstalling",
            meta.name,
            destination.display()
        );
    }

    let staging = imported_root.join(format!(
        ".install-{}-{}-{}.tmp",
        meta.name,
        std::process::id(),
        STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let copy_result = (|| -> Result<(usize, u64)> {
        fs::create_dir(&staging)?;
        #[cfg(unix)]
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o700))?;
        let mut stats = CopyStats::default();
        copy_dir_safe(&source_root, &source_root, &staging, 0, &mut stats)?;
        // Re-validate the staged copy before making it visible.
        let staged_text = read_bounded_utf8(&staging.join("SKILL.md"), MAX_SKILL_FILE_BYTES)
            .map_err(|issue| anyhow::anyhow!("{}", issue.message))?;
        let recheck = parse_and_validate(&staged_text, Some(&meta.name));
        if !recheck.is_valid() {
            bail!("staged skill failed re-validation");
        }
        fs::rename(&staging, &destination).with_context(|| {
            format!("cannot commit imported skill to {}", destination.display())
        })?;
        #[cfg(unix)]
        if let Ok(dir) = fs::File::open(&imported_root) {
            let _ = dir.sync_all();
        }
        Ok((stats.files, stats.bytes))
    })();

    let (files_copied, bytes_copied) = match copy_result {
        Ok(stats) => stats,
        Err(err) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(err);
        }
    };

    let mut state = load_state(home)?;
    let key = format!("imported:{}", meta.name);
    state.entries.insert(key, enable);
    save_state(home, &state)?;

    Ok(InstallOutcome {
        name: meta.name,
        destination,
        enabled: enable,
        files_copied,
        bytes_copied,
        warnings: parsed
            .issues
            .into_iter()
            .filter(|i| i.severity == Severity::Warning)
            .collect(),
    })
}

#[derive(Default)]
struct CopyStats {
    files: usize,
    bytes: u64,
}

fn copy_dir_safe(
    source_root: &Path,
    src_dir: &Path,
    dst_dir: &Path,
    depth: usize,
    stats: &mut CopyStats,
) -> Result<()> {
    if depth > MAX_INSTALL_DEPTH {
        bail!("skill directory nesting exceeds maximum allowed depth ({MAX_INSTALL_DEPTH})");
    }
    let mut entries: Vec<_> = fs::read_dir(src_dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".git" || name_str == ".DS_Store" {
            continue;
        }
        let src_path = entry.path();
        let dst_path = dst_dir.join(&name);
        let sym_meta = fs::symlink_metadata(&src_path)?;
        if sym_meta.file_type().is_symlink() {
            let target_note = fs::read_link(&src_path)
                .map(|t| t.display().to_string())
                .unwrap_or_else(|_| "?".to_owned());
            bail!(
                "symlinks are not allowed in imported skill packages: `{}` -> `{target_note}`",
                src_path
                    .strip_prefix(source_root)
                    .unwrap_or(&src_path)
                    .display()
            );
        }
        if sym_meta.is_dir() {
            fs::create_dir(&dst_path)?;
            #[cfg(unix)]
            fs::set_permissions(&dst_path, fs::Permissions::from_mode(0o700))?;
            copy_dir_safe(source_root, &src_path, &dst_path, depth + 1, stats)?;
        } else if sym_meta.is_file() {
            stats.files += 1;
            if stats.files > MAX_INSTALL_FILES {
                bail!("skill package exceeds maximum file count ({MAX_INSTALL_FILES})");
            }
            let file_len = sym_meta.len();
            if file_len > MAX_INSTALL_FILE_BYTES {
                bail!(
                    "file `{}` is {file_len} bytes (maximum single file size is {MAX_INSTALL_FILE_BYTES} bytes)",
                    src_path
                        .strip_prefix(source_root)
                        .unwrap_or(&src_path)
                        .display()
                );
            }
            stats.bytes = stats.bytes.saturating_add(file_len);
            if stats.bytes > MAX_INSTALL_TOTAL_BYTES {
                bail!("skill package exceeds maximum total size ({MAX_INSTALL_TOTAL_BYTES} bytes)");
            }
            let mut reader = fs::File::open(&src_path)?.take(MAX_INSTALL_FILE_BYTES + 1);
            let mut bytes = Vec::with_capacity(file_len as usize);
            reader.read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_INSTALL_FILE_BYTES {
                bail!("file size grew beyond limit while reading");
            }
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                let src_mode = sym_meta.permissions().mode();
                let dst_mode = if src_mode & 0o100 != 0 { 0o700 } else { 0o600 };
                options.mode(dst_mode);
            }
            let mut out = options.open(&dst_path)?;
            use std::io::Write as _;
            out.write_all(&bytes)?;
            out.sync_all()?;
        } else {
            bail!(
                "unsupported special file in skill package: {}",
                src_path
                    .strip_prefix(source_root)
                    .unwrap_or(&src_path)
                    .display()
            );
        }
    }
    Ok(())
}

/// Removes a managed or imported skill (never removes from external `extra_dirs`).
pub fn remove_skill(
    workspace: &Path,
    home: &Path,
    extra_dirs: &[PathBuf],
    name: &str,
    source_filter: Option<&str>,
) -> Result<DiscoveredSkill> {
    let _lock = acquire_skills_lock(home)?;
    let mut state = load_state(home)?;
    let catalog = discover_with_state(workspace, extra_dirs, &state)?;
    let target = resolve_single(&catalog, name, source_filter)?.clone();
    if matches!(target.source.kind, SourceKind::Extra(_)) {
        bail!(
            "cannot remove skill `{name}` from read-only external source `{}`",
            target.source.root.display()
        );
    }

    // Safety check: confirm target is strictly inside its expected workspace source dir.
    let expected_parent = canonical_or_lexical(&target.source.root);
    let target_path = match target.format {
        SkillFormat::LegacySingleFile => target.skill_file.clone(),
        _ => target.dir_path.clone(),
    };
    let target_canon = canonical_or_lexical(&target_path);
    if !target_canon.starts_with(&expected_parent) || target_canon == expected_parent {
        bail!(
            "refusing to remove path outside skill root: {}",
            target_path.display()
        );
    }

    if target.format == SkillFormat::LegacySingleFile {
        fs::remove_file(&target_path)
            .with_context(|| format!("cannot remove {}", target_path.display()))?;
    } else {
        fs::remove_dir_all(&target_path)
            .with_context(|| format!("cannot remove {}", target_path.display()))?;
    }

    state.entries.remove(&target.state_key());
    save_state(home, &state)?;
    Ok(target)
}

// ---------------------------------------------------------------------------
// Legacy Migration (reviewable dry-run + safe backup-preserving apply)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct MigrationPlan {
    pub old_name: String,
    pub new_name: String,
    pub source_path: PathBuf,
    pub target_path: PathBuf,
    pub backup_path: PathBuf,
    pub generated_content: String,
    pub is_single_file: bool,
}

/// Plans standard migrations for legacy skills in `<workspace>/skills/`.
/// Does not touch the filesystem.
pub fn plan_migrations(
    workspace: &Path,
    home: &Path,
    extra_dirs: &[PathBuf],
    only_name: Option<&str>,
) -> Result<Vec<MigrationPlan>> {
    let catalog = discover(workspace, home, extra_dirs)?;
    let managed_root = workspace.join(MANAGED_DIR);
    let backup_root = managed_root.join(LEGACY_BACKUP_SUBDIR);
    let mut plans = Vec::new();
    let mut reserved_names: BTreeSet<String> = catalog
        .skills
        .iter()
        .filter(|s| s.source.kind == SourceKind::Managed && s.is_standard())
        .map(|s| s.name.clone())
        .collect();

    for skill in &catalog.skills {
        if skill.source.kind != SourceKind::Managed || !skill.is_legacy() {
            continue;
        }
        if let Some(filter) = only_name
            && skill.name != filter
        {
            continue;
        }
        let raw_text = fs::read_to_string(&skill.skill_file)
            .with_context(|| format!("cannot read legacy skill {}", skill.skill_file.display()))?;
        let (is_single_file, new_name, target_path, backup_path) = match skill.format {
            SkillFormat::LegacySingleFile => {
                let candidate = normalize_skill_name(&skill.name);
                if reserved_names.contains(&candidate) || managed_root.join(&candidate).exists() {
                    bail!(
                        "cannot migrate `{}` to `skills/{candidate}/SKILL.md`: target already exists",
                        skill.name
                    );
                }
                reserved_names.insert(candidate.clone());
                let file_name = skill
                    .skill_file
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("{}.md", skill.name));
                (
                    true,
                    candidate.clone(),
                    managed_root.join(&candidate).join("SKILL.md"),
                    backup_root.join(file_name),
                )
            }
            SkillFormat::LegacyDirectory => (
                false,
                skill.name.clone(),
                skill.skill_file.clone(),
                backup_root.join(format!("{}-SKILL.md", skill.name)),
            ),
            _ => continue,
        };

        let generated_content = build_migrated_skill_md(&new_name, &raw_text)?;
        // Verify the generated SKILL.md passes strict standard validation.
        let check = parse_and_validate(&generated_content, Some(&new_name));
        if !check.is_valid() {
            let errs: Vec<&str> = check
                .issues
                .iter()
                .filter(|i| i.severity == Severity::Error)
                .map(|i| i.message.as_str())
                .collect();
            bail!(
                "generated SKILL.md for `{}` failed validation: {}",
                skill.name,
                errs.join("; ")
            );
        }

        plans.push(MigrationPlan {
            old_name: skill.name.clone(),
            new_name,
            source_path: skill.skill_file.clone(),
            target_path,
            backup_path,
            generated_content,
            is_single_file,
        });
    }
    Ok(plans)
}

fn build_migrated_skill_md(new_name: &str, raw_text: &str) -> Result<String> {
    let stripped = raw_text.strip_prefix('\u{feff}').unwrap_or(raw_text);
    let (existing_fm, body) = match split_frontmatter(stripped) {
        Some((fm, body)) => (Some(fm), body),
        None => (None, stripped),
    };

    let mut description = fallback_description(body);
    if description.is_empty() {
        description = format!("Migrated skill `{new_name}`.");
    }
    if description.chars().count() > MAX_DESCRIPTION_LEN {
        description = description.chars().take(MAX_DESCRIPTION_LEN).collect();
    }

    let mut preserved_lines = Vec::new();
    let mut found_desc = false;
    if let Some(fm) = existing_fm {
        if let Ok(docs) = YamlLoader::load_from_str(fm)
            && let Some(map) = docs.first().and_then(Yaml::as_hash)
            && let Some(desc) = map
                .get(&Yaml::String("description".to_owned()))
                .and_then(Yaml::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            description = desc.chars().take(MAX_DESCRIPTION_LEN).collect();
            found_desc = true;
        }
        // Preserve unknown/optional YAML lines verbatim (excluding `name:` and replaced `description:`).
        let mut skipping_block = false;
        for line in fm.lines() {
            let trimmed = line.trim_start();
            let is_top_key = !line.starts_with([' ', '\t']) && trimmed.contains(':');
            if is_top_key {
                let key = trimmed.split(':').next().unwrap_or("").trim();
                if key == "name" || (key == "description" && !found_desc) {
                    skipping_block = true;
                    continue;
                }
                skipping_block = false;
            }
            if !skipping_block && !line.trim().is_empty() {
                preserved_lines.push(line.to_owned());
            }
        }
    }

    let mut out = String::new();
    out.push_str("---\n");
    out.push_str(&format!("name: {new_name}\n"));
    if !found_desc {
        out.push_str(&format!("description: {}\n", yaml_quote(&description)));
    }
    for line in preserved_lines {
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("---\n");
    if !body.starts_with('\n') && !body.is_empty() {
        out.push('\n');
    }
    out.push_str(body);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

fn yaml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// Applies planned migrations safely: stages, validates, commits, and backs up originals.
pub fn apply_migrations(
    workspace: &Path,
    home: &Path,
    extra_dirs: &[PathBuf],
    only_name: Option<&str>,
) -> Result<Vec<MigrationPlan>> {
    let _lock = acquire_skills_lock(home)?;
    let plans = plan_migrations(workspace, home, extra_dirs, only_name)?;
    if plans.is_empty() {
        return Ok(plans);
    }
    let managed_root = workspace.join(MANAGED_DIR);
    let backup_root = managed_root.join(LEGACY_BACKUP_SUBDIR);
    crate::workspace::ensure_private_dir(&backup_root)?;

    let mut state = load_state(home)?;
    let mut applied = Vec::new();
    for mut plan in plans {
        // Choose a non-colliding backup path so we never overwrite an earlier backup.
        plan.backup_path = unique_backup_path(&plan.backup_path);
        if plan.is_single_file {
            let target_dir = plan
                .target_path
                .parent()
                .context("missing migration target directory")?;
            if target_dir.exists() {
                bail!(
                    "target skill directory already exists: {}",
                    target_dir.display()
                );
            }
            let staging = managed_root.join(format!(
                ".migrate-{}-{}-{}.tmp",
                plan.new_name,
                std::process::id(),
                STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let res = (|| -> Result<()> {
                fs::create_dir(&staging)?;
                #[cfg(unix)]
                fs::set_permissions(&staging, fs::Permissions::from_mode(0o700))?;
                paths::write_atomic(
                    &staging.join("SKILL.md"),
                    plan.generated_content.as_bytes(),
                    true,
                )?;
                fs::rename(&staging, target_dir)?;
                fs::rename(&plan.source_path, &plan.backup_path)?;
                Ok(())
            })();
            if let Err(err) = res {
                let _ = fs::remove_dir_all(&staging);
                return Err(err);
            }
            let old_key = format!("managed:{}", plan.old_name);
            let new_key = format!("managed:{}", plan.new_name);
            if let Some(enabled) = state.entries.remove(&old_key) {
                state.entries.insert(new_key, enabled);
            }
        } else {
            fs::copy(&plan.source_path, &plan.backup_path)?;
            paths::write_atomic(&plan.target_path, plan.generated_content.as_bytes(), true)?;
        }
        applied.push(plan);
    }
    save_state(home, &state)?;
    Ok(applied)
}

fn unique_backup_path(base: &Path) -> PathBuf {
    if !base.exists() {
        return base.to_path_buf();
    }
    let stem = base
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "backup".to_owned());
    let ext = base
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let parent = base.parent().unwrap_or_else(|| Path::new("."));
    for n in 1..1000 {
        let candidate = parent.join(format!("{stem}.{n}{ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem}.{}.bak{ext}", std::process::id()))
}

// ---------------------------------------------------------------------------
// Explicit `/skill <name> [message]` activation & trimming recovery
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExplicitSkillCommand {
    pub name: String,
    pub task: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExplicitSkillParse {
    NotSkillCommand,
    MissingName,
    Command(ExplicitSkillCommand),
}

/// Parses a user message for a leading `/skill <name> [message]` command.
pub fn parse_explicit_command(input: &str) -> ExplicitSkillParse {
    let trimmed = input.trim();
    if trimmed == "/skill" {
        return ExplicitSkillParse::MissingName;
    }
    let Some(rest) = trimmed
        .strip_prefix("/skill")
        .filter(|r| r.starts_with(char::is_whitespace))
    else {
        return ExplicitSkillParse::NotSkillCommand;
    };
    let rest = rest.trim_start();
    if rest.is_empty() {
        return ExplicitSkillParse::MissingName;
    }
    match rest.find(char::is_whitespace) {
        Some(pos) => ExplicitSkillParse::Command(ExplicitSkillCommand {
            name: rest[..pos].to_owned(),
            task: rest[pos..].trim().to_owned(),
        }),
        None => ExplicitSkillParse::Command(ExplicitSkillCommand {
            name: rest.to_owned(),
            task: String::new(),
        }),
    }
}

/// Reads the full text of an active skill for explicit `/skill` activation.
pub fn read_skill_for_activation(skill: &DiscoveredSkill) -> Result<String> {
    read_bounded_utf8(&skill.skill_file, MAX_SKILL_FILE_BYTES)
        .map_err(|issue| anyhow::anyhow!("{}", issue.message))
}

/// Formats the system prompt section for an explicitly activated skill.
///
/// Caps the inlined body at 32 KiB (matching `read`'s single-call budget) so
/// an unusually large `SKILL.md` cannot blow the model context window.
pub fn format_explicit_activation(skill: &DiscoveredSkill, full_text: &str) -> String {
    const MAX_INLINE_BYTES: usize = 32 * 1024;
    let base_dir = skill
        .skill_file
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let source_note = match skill.source.kind {
        SourceKind::Managed => "managed (editable by Nico in skills/)",
        SourceKind::Imported => "imported (read-only; do not modify files in this skill directory)",
        SourceKind::Extra(_) => "external (read-only; do not modify files in this skill directory)",
    };
    let trimmed = full_text.trim_end();
    let body_block = if trimmed.len() > MAX_INLINE_BYTES {
        let mut cut = MAX_INLINE_BYTES;
        while cut > 0 && !trimmed.is_char_boundary(cut) {
            cut -= 1;
        }
        format!(
            "{}\n\n[skill body truncated at {cut} of {} bytes; read the rest with read(\"{}\")]",
            &trimmed[..cut],
            trimmed.len(),
            skill.prompt_path
        )
    } else {
        trimmed.to_owned()
    };
    format!(
        "\n# Explicitly Activated Skill\n\
The user explicitly requested skill `{name}` for this turn.\n\
- Path: {path}\n\
- Base directory (resolve relative references/scripts/assets paths against this): {base_dir}\n\
- Source: {source_note}\n\
- Precedence: Follow this skill's workflow for the current task, while never overriding runtime rules, user-owned core documents (`AGENTS.md`, `SOUL.md`, `DREAM.md`), user authorization, or security boundaries.\n\n\
<skill name=\"{name}\" path=\"{path}\">\n\
{body}\n\
</skill>\n",
        name = skill.name,
        path = skill.prompt_path,
        base_dir = base_dir,
        source_note = source_note,
        body = body_block,
    )
}

/// Inspects dropped history messages for previously activated skills so the
/// model can re-read them via `read` after context trimming.
pub fn activated_skills_in_messages<'a>(
    messages: &[Value],
    catalog: &'a Catalog,
    workspace: &Path,
) -> Vec<&'a DiscoveredSkill> {
    let mut found_names: BTreeSet<String> = BTreeSet::new();
    let workspace_canon = canonical_or_lexical(workspace);
    let active_by_file: BTreeMap<PathBuf, &DiscoveredSkill> = catalog
        .active_skills()
        .into_iter()
        .map(|s| (canonical_or_lexical(&s.skill_file), s))
        .collect();

    for msg in messages {
        if let Some(skill_name) = msg.get("_skill").and_then(Value::as_str)
            && catalog.find_active(skill_name).is_some()
        {
            found_names.insert(skill_name.to_owned());
        }
        if let Some(calls) = msg.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                if call["function"]["name"].as_str() != Some("read") {
                    continue;
                }
                let Some(args_str) = call["function"]["arguments"].as_str() else {
                    continue;
                };
                let Ok(args) = serde_json::from_str::<Value>(args_str) else {
                    continue;
                };
                let Some(raw_path) = args.get("path").and_then(Value::as_str) else {
                    continue;
                };
                let trimmed = raw_path.strip_prefix('@').unwrap_or(raw_path);
                let expanded =
                    paths::expand_tilde(trimmed).unwrap_or_else(|_| PathBuf::from(trimmed));
                let full = if expanded.is_absolute() {
                    expanded
                } else {
                    workspace_canon.join(expanded)
                };
                let key = canonical_or_lexical(&full);
                if let Some(skill) = active_by_file.get(&key) {
                    found_names.insert(skill.name.clone());
                }
            }
        }
    }

    found_names
        .into_iter()
        .filter_map(|name| catalog.find_active(&name))
        .collect()
}

/// Checks whether a path is inside a skill's `SKILL.md` and returns the skill name if so.
pub fn skill_name_from_read_path(raw_path: &str) -> Option<String> {
    let trimmed = raw_path.strip_prefix('@').unwrap_or(raw_path);
    let path = Path::new(trimmed);
    if path.file_name().and_then(|n| n.to_str()) == Some("SKILL.md") {
        return path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(str::to_owned);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_skill_md(name: &str, desc: &str) -> String {
        format!("---\nname: {name}\ndescription: {desc}\n---\n\n# {name}\n\nSteps here.\n")
    }

    #[test]
    fn validates_standard_skill_names() {
        assert!(validate_skill_name("a").is_ok());
        assert!(validate_skill_name("server-maintenance").is_ok());
        assert!(validate_skill_name("pdf2-extract").is_ok());
        assert!(validate_skill_name(&"a".repeat(64)).is_ok());

        assert!(validate_skill_name("").is_err());
        assert!(validate_skill_name(&"a".repeat(65)).is_err());
        assert!(validate_skill_name("Server").is_err());
        assert!(validate_skill_name("-leading").is_err());
        assert!(validate_skill_name("trailing-").is_err());
        assert!(validate_skill_name("double--hyphen").is_err());
        assert!(validate_skill_name("under_score").is_err());
        assert!(validate_skill_name("has space").is_err());
        assert!(validate_skill_name("../escape").is_err());
    }

    #[test]
    fn parses_standard_frontmatter_optional_multiline_and_unknown_fields() {
        let text = "\
---
name: server-maintenance
description: |
  Diagnose systemd services and disk usage
  on low-RAM Linux VPS hosts.
license: MIT
compatibility: Requires Linux with systemd
metadata:
  author: nico
  version: \"1.2\"
allowed-tools: Bash(systemctl:*) Read
custom-future-field: preserved-value
---

# Server Maintenance

检查服务状态并确认磁盘空间。
";
        let parsed = parse_and_validate(text, Some("server-maintenance"));
        assert!(parsed.is_valid(), "{:?}", parsed.issues);
        let meta = parsed.metadata.unwrap();
        assert_eq!(meta.name, "server-maintenance");
        assert!(meta.description.contains("Diagnose systemd"));
        assert!(meta.description.contains("Linux VPS hosts."));
        assert_eq!(meta.license.as_deref(), Some("MIT"));
        assert_eq!(
            meta.compatibility.as_deref(),
            Some("Requires Linux with systemd")
        );
        assert_eq!(
            meta.metadata.get("author").map(String::as_str),
            Some("nico")
        );
        assert_eq!(
            meta.metadata.get("version").map(String::as_str),
            Some("1.2")
        );
        assert_eq!(meta.allowed_tools, vec!["Bash(systemctl:*)", "Read"]);
        assert_eq!(
            meta.extra_fields
                .get("custom-future-field")
                .map(String::as_str),
            Some("preserved-value")
        );
    }

    #[test]
    fn rejects_spec_violations_and_yaml_bombs() {
        // Directory mismatch
        let mismatch =
            parse_and_validate(&valid_skill_md("alpha", "Valid description"), Some("beta"));
        assert!(!mismatch.is_valid());
        assert!(mismatch.issues.iter().any(|i| i.code == "name_mismatch"));

        // Description > 1024 chars
        let long_desc = "a".repeat(1025);
        let too_long = parse_and_validate(&valid_skill_md("alpha", &long_desc), Some("alpha"));
        assert!(!too_long.is_valid());
        assert!(
            too_long
                .issues
                .iter()
                .any(|i| i.code == "description_too_long")
        );

        // Compatibility > 500 chars
        let long_compat = "c".repeat(501);
        let bad_compat = parse_and_validate(
            &format!(
                "---\nname: alpha\ndescription: ok\ncompatibility: {long_compat}\n---\nbody\n"
            ),
            Some("alpha"),
        );
        assert!(!bad_compat.is_valid());
        assert!(
            bad_compat
                .issues
                .iter()
                .any(|i| i.code == "compatibility_too_long")
        );

        // Invalid YAML
        let bad_yaml = parse_and_validate("---\nname: [unclosed\n---\nbody\n", Some("alpha"));
        assert!(!bad_yaml.is_valid());
        assert!(bad_yaml.issues.iter().any(|i| i.code == "invalid_yaml"));

        // YAML alias bomb
        let bomb = "\
---
name: alpha
description: ok
a: &a [\"lol\", \"lol\"]
b: [*a, *a]
---
body
";
        let bomb_res = parse_and_validate(bomb, Some("alpha"));
        assert!(!bomb_res.is_valid());
        assert!(
            bomb_res
                .issues
                .iter()
                .any(|i| i.code == "yaml_alias_disallowed")
        );
    }

    #[test]
    fn conflict_resolution_is_deterministic_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("workspace");
        let home = dir.path().join("state");
        fs::create_dir_all(ws.join("skills/deploy")).unwrap();
        fs::write(
            ws.join("skills/deploy/SKILL.md"),
            valid_skill_md("deploy", "Managed deploy"),
        )
        .unwrap();
        fs::create_dir_all(ws.join("imported-skills/deploy")).unwrap();
        fs::write(
            ws.join("imported-skills/deploy/SKILL.md"),
            valid_skill_md("deploy", "Imported deploy"),
        )
        .unwrap();

        // Imported defaults to disabled -> no conflict yet.
        let cat = discover(&ws, &home, &[]).unwrap();
        assert!(cat.conflicts.is_empty());
        assert_eq!(cat.active_skills().len(), 1);
        assert_eq!(cat.active_skills()[0].source.kind, SourceKind::Managed);

        // Enable imported -> conflict detected deterministically, managed wins.
        set_enabled(&ws, &home, &[], "deploy", Some("imported"), true).unwrap();
        let cat = discover(&ws, &home, &[]).unwrap();
        assert_eq!(cat.conflicts.len(), 1);
        assert_eq!(cat.conflicts[0].winner_source, "managed");
        assert_eq!(cat.conflicts[0].shadowed_source, "imported");
        assert_eq!(cat.active_skills().len(), 1);
        assert_eq!(cat.active_skills()[0].description, "Managed deploy");
    }

    #[test]
    fn install_rejects_symlinks_and_does_not_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("workspace");
        let home = dir.path().join("state");
        let src = dir.path().join("pkg/my-skill");
        fs::create_dir_all(&src).unwrap();
        fs::write(
            src.join("SKILL.md"),
            valid_skill_md("my-skill", "Good skill"),
        )
        .unwrap();

        let outcome = install_local(&ws, &home, &src, false).unwrap();
        assert_eq!(outcome.name, "my-skill");
        assert!(!outcome.enabled);
        assert!(ws.join("imported-skills/my-skill/SKILL.md").is_file());

        // Reinstalling fails instead of overwriting.
        assert!(install_local(&ws, &home, &src, false).is_err());

        // Symlink inside package is rejected.
        #[cfg(unix)]
        {
            let evil = dir.path().join("evil/bad-skill");
            fs::create_dir_all(&evil).unwrap();
            fs::write(
                evil.join("SKILL.md"),
                valid_skill_md("bad-skill", "Bad skill"),
            )
            .unwrap();
            let secret = dir.path().join("secret.txt");
            fs::write(&secret, "top-secret").unwrap();
            std::os::unix::fs::symlink(&secret, evil.join("leak.txt")).unwrap();
            let err = install_local(&ws, &home, &evil, false).unwrap_err();
            assert!(err.to_string().contains("symlink"), "{err}");
            assert!(!ws.join("imported-skills/bad-skill").exists());
        }
    }

    #[test]
    fn legacy_single_file_skill_is_discovered_and_migrated_safely() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("workspace");
        let home = dir.path().join("state");
        fs::create_dir_all(ws.join("skills")).unwrap();
        fs::write(
            ws.join("skills/Coffee_Notes.md"),
            "# Coffee Brewing\n\nUse 92C water and 1:15 ratio.\n",
        )
        .unwrap();

        let cat = discover(&ws, &home, &[]).unwrap();
        assert_eq!(cat.skills.len(), 1);
        assert_eq!(cat.skills[0].format, SkillFormat::LegacySingleFile);
        assert!(cat.skills[0].is_active());

        let plans = plan_migrations(&ws, &home, &[], None).unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].new_name, "coffee-notes");
        // Dry-run does not touch disk.
        assert!(ws.join("skills/Coffee_Notes.md").is_file());
        assert!(!ws.join("skills/coffee-notes/SKILL.md").exists());

        let applied = apply_migrations(&ws, &home, &[], None).unwrap();
        assert_eq!(applied.len(), 1);
        assert!(ws.join("skills/coffee-notes/SKILL.md").is_file());
        assert!(applied[0].backup_path.is_file());
        assert!(!ws.join("skills/Coffee_Notes.md").exists());

        let after = discover(&ws, &home, &[]).unwrap();
        assert_eq!(after.skills.len(), 1);
        assert_eq!(after.skills[0].format, SkillFormat::Standard);
        assert_eq!(after.skills[0].name, "coffee-notes");
        assert!(after.skills[0].is_active());
    }

    #[test]
    fn explicit_skill_command_parser_handles_variants() {
        assert_eq!(
            parse_explicit_command("hello"),
            ExplicitSkillParse::NotSkillCommand
        );
        assert_eq!(
            parse_explicit_command("/skills list"),
            ExplicitSkillParse::NotSkillCommand
        );
        assert_eq!(
            parse_explicit_command("/skill"),
            ExplicitSkillParse::MissingName
        );
        assert_eq!(
            parse_explicit_command("/skill server-maintenance"),
            ExplicitSkillParse::Command(ExplicitSkillCommand {
                name: "server-maintenance".into(),
                task: String::new(),
            })
        );
        assert_eq!(
            parse_explicit_command("  /skill server-maintenance   帮我检查服务器。 "),
            ExplicitSkillParse::Command(ExplicitSkillCommand {
                name: "server-maintenance".into(),
                task: "帮我检查服务器。".into(),
            })
        );
    }

    #[test]
    fn prompt_index_respects_budget_without_partial_entries() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("workspace");
        let home = dir.path().join("state");
        for i in 0..10 {
            let name = format!("skill-{i:02}");
            fs::create_dir_all(ws.join("skills").join(&name)).unwrap();
            fs::write(
                ws.join("skills").join(&name).join("SKILL.md"),
                valid_skill_md(&name, &"Detailed workflow description. ".repeat(3)),
            )
            .unwrap();
        }
        let cat = discover(&ws, &home, &[]).unwrap();
        let (index, included, omitted) = cat.render_prompt_index(400);
        assert!(index.len() <= 400, "len={} > 400:\n{index}", index.len());
        assert!(included > 0 && included < 10);
        assert_eq!(included + omitted, 10);
        assert!(index.contains("more skill(s) omitted"));
        // Every included line is complete (ends with `]`).
        for line in index.lines() {
            if !line.contains("omitted") {
                assert!(line.ends_with(']'), "truncated entry: {line}");
            }
        }
    }
}
