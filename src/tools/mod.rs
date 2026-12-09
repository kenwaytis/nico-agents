//! General-purpose native tools and optional standalone DeepSeek Web tools.

pub mod bash;
pub mod edit;
pub mod image;
pub mod read;
pub mod truncate;
pub(crate) mod web;
pub mod write;

use crate::runtime::{self, Activity};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub use bash::{cleanup_temp_files, kill_all_children};

/// Fails closed when a legacy v0.3 deployment has `allow_write = false`.
///
/// In v0.3.x, `allow_write = false` restricted Nico to read-only document tools.
/// Because v0.4.0 introduces general-purpose `bash` execution with the deploying
/// OS account's privileges, `allow_write = false` can no longer guarantee a
/// read-only agent. Rather than silently granting `bash` execution, Nico refuses
/// to start until the operator explicitly confirms the v0.4.0 permission model.
pub fn check_execution_policy(allow_write: bool) -> Result<()> {
    if allow_write {
        return Ok(());
    }
    bail!("{}", crate::i18n::t("tools.legacy_allow_write"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageAttachment {
    pub mime_type: String,
    pub data: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolOutput {
    pub text: String,
    pub images: Vec<ImageAttachment>,
    pub is_error: bool,
}

impl ToolOutput {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            images: Vec::new(),
            is_error: false,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            images: Vec::new(),
            is_error: true,
        }
    }

    pub fn with_image(text: impl Into<String>, image: ImageAttachment) -> Self {
        Self {
            text: text.into(),
            images: vec![image],
            is_error: false,
        }
    }
}

/// Runtime tool policy and active model capabilities.
#[derive(Clone, Debug)]
pub struct Policy {
    pub allow_write: bool,
    pub supports_vision: bool,
    pub model_label: String,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            allow_write: true,
            supports_vision: false,
            model_label: "unknown".to_owned(),
        }
    }
}

/// Execution context for native tools within one agent run.
pub struct Store {
    pub workspace: PathBuf,
    pub sessions: PathBuf,
    policy: Policy,
    vision_enabled: AtomicBool,
    pub(crate) web: Option<web::Web>,
    /// Additional read-only directories (`imported-skills/`, configured external
    /// skill dirs, runtime state dir) protected from `write`/`edit`.
    read_only_dirs: Vec<PathBuf>,
    /// When true (Dreaming mode), `write` and `edit` are restricted to paths
    /// inside `workspace`.
    workspace_only_writes: bool,
    /// SHA-256 digests of files seen in this run (via `read`, `write`, `edit`,
    /// or core-doc injection), used by `edit` to reject stale mutations.
    seen: Mutex<HashMap<PathBuf, String>>,
}

impl Store {
    pub fn open(workspace: &Path, sessions: &Path, policy: Policy) -> Result<Self> {
        let workspace = workspace
            .canonicalize()
            .unwrap_or_else(|_| workspace.to_path_buf());
        let sessions = sessions
            .canonicalize()
            .unwrap_or_else(|_| sessions.to_path_buf());
        let vision_enabled = AtomicBool::new(policy.supports_vision);
        let imported_skills =
            canonical_or_ancestor_resolved(&workspace.join(crate::skills::IMPORTED_DIR));
        Ok(Self {
            workspace,
            sessions,
            policy,
            vision_enabled,
            web: None,
            read_only_dirs: vec![imported_skills],
            workspace_only_writes: false,
            seen: Mutex::new(HashMap::new()),
        })
    }

    /// Attaches runtime write boundaries: protects runtime state and external
    /// skill sources from `write`/`edit`, and confines Dreaming writes to the
    /// workspace. (Note: `bash` still inherits OS account permissions.)
    pub fn with_runtime_boundaries(
        mut self,
        state_dir: &Path,
        extra_skill_dirs: &[PathBuf],
        mode: crate::agent::Mode,
    ) -> Self {
        self.read_only_dirs
            .push(canonical_or_ancestor_resolved(state_dir));
        let ws_canon = canonical_or_ancestor_resolved(&self.workspace);
        let managed_skills_canon =
            canonical_or_ancestor_resolved(&self.workspace.join(crate::skills::MANAGED_DIR));
        for dir in extra_skill_dirs {
            let resolved = canonical_or_ancestor_resolved(dir);
            if resolved != ws_canon && resolved != managed_skills_canon {
                self.read_only_dirs.push(resolved);
            }
        }
        self.workspace_only_writes = mode == crate::agent::Mode::Dreaming;
        self
    }

    pub fn supports_vision(&self) -> bool {
        self.vision_enabled.load(Ordering::Relaxed)
    }

    /// Disables inline image attachments for the rest of this run (called if
    /// the provider rejects an image input for an unknown/future model).
    pub fn disable_vision(&self) {
        self.vision_enabled.store(false, Ordering::Relaxed);
    }

    pub fn model_label(&self) -> &str {
        &self.policy.model_label
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, String>> {
        self.seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn canonical_key(&self, path: &Path) -> PathBuf {
        path.canonicalize()
            .unwrap_or_else(|_| lexical_normalize(path))
    }

    pub fn remember_file(&self, path: &Path, content: &str) {
        self.seen()
            .insert(self.canonical_key(path), runtime::digest(content));
    }

    pub fn remember_digest_for_path(&self, path: &Path, digest: String) {
        self.seen().insert(self.canonical_key(path), digest);
    }

    /// Records a workspace core document already loaded into the system prompt.
    pub fn remember_digest(&self, workspace_rel: &str, digest: &str) {
        let full = self.workspace.join(workspace_rel);
        self.seen()
            .insert(self.canonical_key(&full), digest.to_owned());
    }

    /// Rejects `edit` if the file changed after this run read/wrote it.
    pub fn ensure_current(&self, path: &Path, current: &str, display_path: &str) -> Result<()> {
        let key = self.canonical_key(path);
        let Some(expected) = self.seen().get(&key).cloned() else {
            return Ok(());
        };
        if runtime::digest(current) != expected {
            bail!(
                "`{display_path}` changed since you read it in this run; read it again before editing"
            );
        }
        Ok(())
    }

    /// Resolves a user/model-provided path relative to the workspace (or as an
    /// absolute path / `~/...`). Strips an optional leading `@`.
    pub fn resolve_path(&self, raw: &str) -> Result<PathBuf> {
        if raw.is_empty() {
            bail!("`path` must not be empty");
        }
        if raw.contains('\0') {
            bail!("`path` contains a NUL byte");
        }
        let trimmed = raw.strip_prefix('@').unwrap_or(raw);
        let expanded = crate::paths::expand_tilde(trimmed)?;
        let resolved = if expanded.is_absolute() {
            expanded
        } else {
            self.workspace.join(expanded)
        };
        Ok(lexical_normalize(&resolved))
    }

    /// Semantic guardrails for `write` and `edit`:
    /// - refuses mutation when `allow_write = false` (defense in depth; startup
    ///   already fails closed via `check_execution_policy`)
    /// - prevents accidental direct `write`/`edit` of user-owned workspace core
    ///   documents (`AGENTS.md`, `SOUL.md`, `DREAM.md`), append-only
    ///   conversation history (`sessions/`), read-only external/imported skills,
    ///   and runtime state directories (`skills-state.json`, `dream-state.json`).
    /// - in Dreaming mode, confines `write`/`edit` strictly inside `<workspace>`.
    ///
    /// Note: OS account permissions are the real security boundary because `bash`
    /// runs with the deploying account's privileges.
    pub fn check_writable_target(&self, resolved: &Path, display_path: &str) -> Result<()> {
        check_execution_policy(self.policy.allow_write)?;
        let check_path = canonical_or_ancestor_resolved(resolved);
        if check_path == self.sessions || check_path.starts_with(&self.sessions) {
            bail!(
                "`{display_path}` is inside the read-only conversation history directory; do not modify raw session records"
            );
        }
        for name in crate::workspace::PROTECTED_DOCS {
            let protected = self.workspace.join(name);
            let protected_canon = canonical_or_ancestor_resolved(&protected);
            if check_path == protected_canon {
                bail!(
                    "`{name}` is owned by the user and is read-only for `write`/`edit`; propose changes to the user instead"
                );
            }
        }
        for dir in &self.read_only_dirs {
            if check_path == *dir || check_path.starts_with(dir) {
                bail!(
                    "`{display_path}` is inside a read-only external skill or runtime state directory; do not modify it directly"
                );
            }
        }
        if self.workspace_only_writes {
            let ws_canon = canonical_or_ancestor_resolved(&self.workspace);
            if check_path != ws_canon && !check_path.starts_with(&ws_canon) {
                bail!(
                    "`{display_path}` is outside the workspace; Dreaming may only write or edit documents inside the workspace"
                );
            }
        }
        Ok(())
    }

    pub(crate) fn definitions(&self) -> Value {
        let mut defs = definitions();
        if self.web.is_some()
            && let Value::Array(tools) = &mut defs
        {
            tools.extend(web::definitions());
        }
        defs
    }

    pub(crate) fn web_guidance(&self) -> &str {
        if self.web.is_some() {
            web::GUIDANCE
        } else {
            ""
        }
    }

    /// Execute a native tool outside a budgeted agent turn.
    pub async fn execute(
        &self,
        name: &str,
        arguments: &str,
        cancel: Option<&(Activity, u64)>,
    ) -> Result<ToolOutput> {
        self.execute_budgeted(name, arguments, cancel, truncate::DEFAULT_MAX_BYTES)
            .await
    }

    pub(crate) async fn execute_budgeted(
        &self,
        name: &str,
        arguments: &str,
        cancel: Option<&(Activity, u64)>,
        budget: usize,
    ) -> Result<ToolOutput> {
        let args: Value =
            serde_json::from_str(arguments).context("tool arguments must be a JSON object")?;
        if !args.is_object() {
            bail!("tool arguments must be a JSON object");
        }
        match name {
            "bash" => {
                check_execution_policy(self.policy.allow_write)?;
                bash::execute(self, &args, cancel).await
            }
            "read" => read::execute(self, &args),
            "write" => write::execute(self, &args),
            "edit" => edit::execute(self, &args),
            "web_search" | "web_fetch" => {
                self.web
                    .as_ref()
                    .context("Web tools are not available in this run.")?
                    .execute(name, &args, cancel, budget)
                    .await
            }
            other => bail!("unknown tool `{other}`"),
        }
    }
}

/// Canonicalizes `path` if it exists, or resolves the deepest existing ancestor
/// and re-attaches the remaining relative components (so nested non-existent
/// paths under symlinked directories are still compared accurately).
fn canonical_or_ancestor_resolved(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    let normalized = lexical_normalize(path);
    let mut suffix = Vec::new();
    let mut cursor = normalized.as_path();
    while let Some(name) = cursor.file_name() {
        suffix.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            break;
        };
        if let Ok(mut canon) = parent.canonicalize() {
            for part in suffix.into_iter().rev() {
                canon.push(part);
            }
            return canon;
        }
        cursor = parent;
    }
    normalized
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component);
                }
            }
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn arg<'a>(args: &'a Value, name: &str) -> Result<&'a Value> {
    args.get(name)
        .with_context(|| format!("missing required argument `{name}`"))
}

pub(crate) fn text_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str> {
    arg(args, name)?
        .as_str()
        .with_context(|| format!("argument `{name}` must be a string"))
}

pub(crate) fn optional_index(args: &Value, name: &str) -> Result<Option<usize>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_u64() {
            Some(number) => Ok(Some(usize::try_from(number)?)),
            None => bail!("argument `{name}` must be a non-negative integer"),
        },
    }
}

/// Tool schemas handed to the model. Strictly four general-purpose tools:
/// `bash`, `read`, `write`, `edit`.
pub fn definitions() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "bash",
                "description": "Execute a bash command in a fresh non-interactive shell with the workspace as the working directory. Returns combined stdout and stderr. Output is truncated to the last 2000 lines or 32KB (whichever is hit first); if truncated, the full output is saved to a temporary file that you can inspect with read. Optionally specify a timeout in seconds (default 120, max 600).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "command": {
                            "type": "string",
                            "description": "Bash command to execute"
                        },
                        "timeout": {
                            "type": "number",
                            "description": "Optional timeout in seconds (default 120, max 600)"
                        }
                    },
                    "required": ["command"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "read",
                "description": "Read the contents of a file (relative to the workspace or absolute). Supports UTF-8 text files and common images (png, jpg, gif, webp, bmp). Text output is truncated to 2000 lines or 32KB (whichever is hit first). Use 1-based offset and limit to paginate large files.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Path to the file to read (relative to workspace or absolute)"
                        },
                        "offset": {
                            "type": "integer",
                            "description": "1-based line number to start reading from"
                        },
                        "limit": {
                            "type": "integer",
                            "description": "Maximum number of lines to read"
                        }
                    },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "write",
                "description": "Create a new UTF-8 text file. Automatically creates missing parent directories. Fails if the target file already exists (never overwrites). Use edit to modify existing files, or bash if a full rewrite is needed.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Path to the new file to create (relative to workspace or absolute)"
                        },
                        "content": {
                            "type": "string",
                            "description": "UTF-8 text content for the new file"
                        }
                    },
                    "required": ["path", "content"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "edit",
                "description": "Edit an existing UTF-8 text file using exact text replacement. Supports one or more non-overlapping edits matched against the original file content. Fails atomically with no changes if any oldText is missing, ambiguous, or overlaps another edit. Returns a concise diff.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Path to the existing text file to edit (relative to workspace or absolute)"
                        },
                        "edits": {
                            "type": "array",
                            "description": "One or more targeted exact replacements matched against the original file",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "oldText": {
                                        "type": "string",
                                        "description": "Exact text to replace; must match uniquely in the original file"
                                    },
                                    "newText": {
                                        "type": "string",
                                        "description": "Replacement text"
                                    }
                                },
                                "required": ["oldText", "newText"]
                            },
                            "minItems": 1
                        }
                    },
                    "required": ["path", "edits"]
                }
            }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_definitions_are_strictly_the_four_general_purpose_tools() {
        let names: Vec<String> = definitions()
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["function"]["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(names, vec!["bash", "read", "write", "edit"]);
    }

    #[test]
    fn sensitive_env_detection_catches_api_keys_and_nico_secrets() {
        assert!(bash::is_sensitive_env("DEEPSEEK_API_KEY"));
        assert!(bash::is_sensitive_env("OPENAI_API_KEY"));
        assert!(bash::is_sensitive_env("NICO_TOKEN"));
        assert!(bash::is_sensitive_env("NICO_BOT_SECRET"));
        assert!(!bash::is_sensitive_env("PATH"));
        assert!(!bash::is_sensitive_env("HOME"));
        assert!(!bash::is_sensitive_env("NICO_WORKSPACE"));
    }
}
