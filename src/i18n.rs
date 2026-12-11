//! Interface language: catalogs, lookup, interpolation.
//!
//! Everything a person reads from Nico's own mouth — help, prompts, status,
//! errors — is looked up here by a stable message key. Four catalogs
//! (`locales/*.toml`) are embedded at build time; English is the base, the
//! default and the last fallback. Nothing is downloaded, nothing is translated
//! at run time, and the operating system locale is never consulted.
//!
//! The interface language is *not* the agent's conversation language: prompts,
//! documents, memories and model replies are never touched by this module.
//!
//! Catalog format: TOML, nested tables are flattened to dotted keys
//! (`[setup]` + `title = "…"` is `setup.title`). Values may contain `{name}`
//! placeholders; a count-dependent message has `key.one` and `key.other`
//! variants, chosen by [`tn`]. Every catalog must have exactly the keys and the
//! placeholders of `en.toml` — the tests below enforce it.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

/// A supported interface language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    En,
    ZhCn,
    ZhTw,
    Ja,
}

impl Lang {
    pub const ALL: [Lang; 4] = [Lang::En, Lang::ZhCn, Lang::ZhTw, Lang::Ja];

    /// The stable code stored in `config.toml` and accepted by `--lang`.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::ZhCn => "zh-CN",
            Lang::ZhTw => "zh-TW",
            Lang::Ja => "ja",
        }
    }

    /// The language's name in its own script, as shown in menus.
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::ZhCn => "简体中文",
            Lang::ZhTw => "繁體中文",
            Lang::Ja => "日本語",
        }
    }

    /// Strict parse of a supported value, tolerant only of letter case and of
    /// `_` for `-` (`zh_cn`). Anything else is rejected, never guessed.
    pub fn parse(text: &str) -> Option<Lang> {
        let normal = text.trim().replace('_', "-").to_ascii_lowercase();
        Lang::ALL
            .into_iter()
            .find(|lang| lang.code().to_ascii_lowercase() == normal)
    }

    fn index(self) -> usize {
        self as usize
    }

    fn from_index(index: u8) -> Lang {
        Lang::ALL.get(index as usize).copied().unwrap_or(Lang::En)
    }

    fn source(self) -> &'static str {
        match self {
            Lang::En => include_str!("../locales/en.toml"),
            Lang::ZhCn => include_str!("../locales/zh-CN.toml"),
            Lang::ZhTw => include_str!("../locales/zh-TW.toml"),
            Lang::Ja => include_str!("../locales/ja.toml"),
        }
    }
}

/// All accepted language codes, for error messages.
pub fn supported() -> String {
    Lang::ALL
        .iter()
        .map(|lang| lang.code())
        .collect::<Vec<_>>()
        .join(", ")
}

type Catalog = HashMap<String, String>;

/// Parses and flattens one catalog. Malformed catalogs are a build-time bug,
/// caught by the tests; at run time a broken one degrades to "empty", which
/// falls through to English.
fn load(lang: Lang) -> Catalog {
    let mut out = Catalog::new();
    if let Ok(value) = lang.source().parse::<toml::Value>() {
        flatten("", &value, &mut out);
    }
    out
}

fn flatten(prefix: &str, value: &toml::Value, out: &mut Catalog) {
    match value {
        toml::Value::Table(table) => {
            for (key, inner) in table {
                let name = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                flatten(&name, inner, out);
            }
        }
        toml::Value::String(text) => {
            out.insert(prefix.to_owned(), text.clone());
        }
        _ => {}
    }
}

/// One catalog, parsed the first time it is actually needed. Parsing only the
/// selected language (plus English for fallback) keeps `nico --help` fast and
/// the idle memory cost proportional to what the operator chose.
fn catalog(lang: Lang) -> &'static Catalog {
    static CATALOGS: [OnceLock<Catalog>; 4] = [const { OnceLock::new() }; 4];
    CATALOGS[lang.index()].get_or_init(|| load(lang))
}

/// The process-wide interface language. It is chosen once at startup (and again
/// by `config set language` for the confirmation message) and is otherwise
/// read-only, so a single atomic is all the state this needs.
static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set_current(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

pub fn current() -> Lang {
    Lang::from_index(CURRENT.load(Ordering::Relaxed))
}

fn lookup(lang: Lang, key: &str) -> Option<&'static str> {
    catalog(lang)
        .get(key)
        .or_else(|| catalog(Lang::En).get(key))
        .map(String::as_str)
}

/// Marks a catalog key literal stored in a variable or table so the catalog
/// completeness test verifies it. Zero runtime cost.
pub const fn key(name: &'static str) -> &'static str {
    name
}

/// A message without parameters, in the current language.
pub fn t(key: &str) -> String {
    render_in(current(), key, &[])
}

/// A message without parameters, in an explicit language.
pub fn t_in(lang: Lang, key: &str) -> String {
    render_in(lang, key, &[])
}

/// A message with named parameters: `tr("status.duration.hours", &[("h", &3), ("m", &15)])`.
pub fn tr(key: &str, args: &[(&str, &dyn Display)]) -> String {
    render_in(current(), key, args)
}

/// A message with named parameters, in an explicit language.
pub fn tr_in(lang: Lang, key: &str, args: &[(&str, &dyn Display)]) -> String {
    render_in(lang, key, args)
}

/// A count-dependent message. `key.one` is used for exactly 1 when the language
/// has one, otherwise `key.other`; `{count}` is always available.
pub fn tn(key: &str, count: u64, args: &[(&str, &dyn Display)]) -> String {
    tn_in(current(), key, count, args)
}

pub fn tn_in(lang: Lang, key: &str, count: u64, args: &[(&str, &dyn Display)]) -> String {
    let one = format!("{key}.one");
    let chosen = if count == 1 && lookup(lang, &one).is_some() {
        one
    } else {
        format!("{key}.other")
    };
    let mut all: Vec<(&str, &dyn Display)> = vec![("count", &count)];
    all.extend_from_slice(args);
    render_in(lang, &chosen, &all)
}

/// Renders a message in a specific language (tests and the language picker use
/// this; everything else goes through [`t`]).
pub fn render_in(lang: Lang, key: &str, args: &[(&str, &dyn Display)]) -> String {
    // A key that exists nowhere is a programming error that the catalog test
    // catches; users still never see a raw key.
    let template = lookup(lang, key).unwrap_or("(message unavailable)");
    interpolate(template, args)
}

fn interpolate(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) if is_name(&after[..close]) => {
                let name = &after[..close];
                match args.iter().find(|(key, _)| *key == name) {
                    Some((_, value)) => out.push_str(&value.to_string()),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn is_name(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Placeholder names used by a template, sorted and deduplicated.
#[cfg(test)]
fn placeholders(template: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) if is_name(&after[..close]) => {
                names.push(after[..close].to_owned());
                rest = &after[close + 1..];
            }
            _ => rest = after,
        }
    }
    names.sort();
    names.dedup();
    names
}

// ---------------------------------------------------------------------------
// Selecting the effective language
// ---------------------------------------------------------------------------

/// Where the effective language came from, highest priority first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    Flag,
    Environment,
    Config,
    #[default]
    Default,
}

/// Reads `language` from config text without validating anything else, so a
/// config with an unrelated problem never blocks `--help` or `config set`.
pub fn configured_language(text: &str) -> Result<Option<Lang>, String> {
    let Ok(value) = text.parse::<toml::Value>() else {
        return Ok(None);
    };
    match value.get("language") {
        None => Ok(None),
        Some(toml::Value::String(code)) => Lang::parse(code).map(Some).ok_or_else(|| code.clone()),
        Some(other) => Err(other.to_string()),
    }
}

/// Reads `language` strictly: invalid TOML syntax is reported as an error.
pub fn read_configured_language(text: &str) -> Result<Option<Lang>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let value = text.parse::<toml::Value>().map_err(|e| e.to_string())?;
    match value.get("language") {
        None => Ok(None),
        Some(toml::Value::String(code)) => Lang::parse(code).map(Some).ok_or_else(|| code.clone()),
        Some(other) => Err(other.to_string()),
    }
}

/// Resolves the effective language: `--lang`, then `NICO_LANG`, then the
/// config file, then English. A bad `--lang`/`NICO_LANG` is an error; a bad
/// value in the config file is *ignored here* (English is used) and reported by
/// `doctor` and `config`, so that the repair commands stay usable.
pub fn resolve(
    flag: Option<&str>,
    environment: Option<&str>,
    config_text: &str,
) -> Result<(Lang, Source), String> {
    if let Some(code) = flag {
        return Lang::parse(code)
            .map(|lang| (lang, Source::Flag))
            .ok_or_else(|| code.to_owned());
    }
    if let Some(code) = environment.filter(|value| !value.trim().is_empty()) {
        return Lang::parse(code)
            .map(|lang| (lang, Source::Environment))
            .ok_or_else(|| code.to_owned());
    }
    match configured_language(config_text) {
        Ok(Some(lang)) => Ok((lang, Source::Config)),
        _ => Ok((Lang::En, Source::Default)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;

    #[test]
    fn codes_round_trip_and_unknowns_are_rejected() {
        for lang in Lang::ALL {
            assert_eq!(Lang::parse(lang.code()), Some(lang));
        }
        assert_eq!(Lang::parse("ZH_cn"), Some(Lang::ZhCn));
        assert_eq!(Lang::parse(" ja "), Some(Lang::Ja));
        assert_eq!(Lang::parse("fr"), None);
        assert_eq!(Lang::parse("zh"), None);
        assert_eq!(Lang::parse(""), None);
    }

    #[test]
    fn catalogs_parse() {
        for lang in Lang::ALL {
            let value = lang.source().parse::<toml::Value>();
            assert!(value.is_ok(), "{} does not parse: {:?}", lang.code(), value);
            assert!(!load(lang).is_empty());
        }
    }

    #[test]
    fn every_language_has_exactly_the_english_keys() {
        let english = catalog(Lang::En);
        let base: BTreeSet<_> = english.keys().collect();
        for lang in Lang::ALL {
            let keys: BTreeSet<_> = catalog(lang).keys().collect();
            let missing: Vec<_> = base.difference(&keys).collect();
            let extra: Vec<_> = keys.difference(&base).collect();
            assert!(
                missing.is_empty() && extra.is_empty(),
                "{}: missing {missing:?}, extra {extra:?}",
                lang.code()
            );
        }
    }

    #[test]
    fn placeholders_match_english_and_no_value_is_empty() {
        let english = catalog(Lang::En);
        for lang in Lang::ALL {
            for (key, text) in catalog(lang) {
                assert!(
                    !text.trim().is_empty(),
                    "{} {key}: empty translation",
                    lang.code()
                );
                assert_eq!(
                    placeholders(text),
                    placeholders(&english[key]),
                    "{} {key}: placeholders differ from English",
                    lang.code()
                );
            }
        }
    }

    #[test]
    fn plural_keys_come_in_complete_sets() {
        let english = catalog(Lang::En);
        for key in english.keys() {
            if let Some(base) = key.strip_suffix(".one") {
                assert!(
                    english.contains_key(&format!("{base}.other")),
                    "{key} has no .other"
                );
            }
        }
    }

    fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    fn extract_keys(text: &str, markers: &[(&str, bool)], out: &mut BTreeSet<String>) {
        for &(marker, check_word_boundary) in markers {
            let mut rest = text;
            let mut offset = 0usize;
            while let Some(at) = rest.find(marker) {
                let abs = offset + at;
                let boundary_ok = !check_word_boundary
                    || abs == 0
                    || !text.as_bytes()[abs - 1].is_ascii_alphanumeric()
                        && text.as_bytes()[abs - 1] != b'_';
                let after = &rest[at + marker.len()..];
                if boundary_ok && let Some(end) = after.find('"') {
                    let key = &after[..end];
                    if !key.is_empty() && !key.contains('{') {
                        out.insert(key.to_owned());
                    }
                }
                offset = abs + marker.len();
                rest = after;
            }
        }
    }

    /// Extract catalog keys passed to `t*` / `key` helpers even across line wraps
    /// or `*_in(lang, "key")` calls where `cargo fmt` split the arguments.
    fn extract_rust_keys(text: &str, out: &mut BTreeSet<String>) {
        let fn_names = [
            ("i18n::t_in(", true, false),
            ("i18n::tr_in(", true, false),
            ("i18n::tn_in(", true, false),
            ("i18n::t_both(", false, false),
            ("i18n::tr_both(", false, false),
            ("i18n::tn_both(", false, false),
            ("i18n::t(", false, false),
            ("i18n::tr(", false, false),
            ("i18n::tn(", false, false),
            ("i18n::key(", false, false),
            ("t_in(", true, true),
            ("tr_in(", true, true),
            ("tn_in(", true, true),
            ("t_both(", false, true),
            ("tr_both(", false, true),
            ("tn_both(", false, true),
            ("t(", false, true),
            ("tr(", false, true),
            ("tn(", false, true),
            ("key(", false, true),
        ];
        for (marker, has_lang_arg, check_word_boundary) in fn_names {
            let mut rest = text;
            let mut offset = 0usize;
            while let Some(at) = rest.find(marker) {
                let abs = offset + at;
                let boundary_ok = !check_word_boundary
                    || abs == 0
                    || (!text.as_bytes()[abs - 1].is_ascii_alphanumeric()
                        && text.as_bytes()[abs - 1] != b'_'
                        && text.as_bytes()[abs - 1] != b'.');
                let quote_ok = abs == 0 || text.as_bytes()[abs - 1] != b'"';
                let after = &rest[at + marker.len()..];
                if boundary_ok && quote_ok {
                    let mut arg = after.trim_start();
                    if has_lang_arg {
                        if let Some(comma) = arg.find(',') {
                            arg = arg[comma + 1..].trim_start();
                        } else {
                            arg = "";
                        }
                    }
                    if let Some(quoted) = arg.strip_prefix('"')
                        && let Some(end) = quoted.find('"')
                    {
                        let key = &quoted[..end];
                        if !key.is_empty()
                            && key.contains('.')
                            && key
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
                        {
                            out.insert(key.to_owned());
                        }
                    }
                }
                offset = abs + marker.len();
                rest = after;
            }
        }
    }

    /// Every key referenced from the source exists, and every catalog key is
    /// referenced: no dead strings, no missing ones.
    #[test]
    fn source_references_and_catalog_agree() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        rust_files(&root.join("src"), &mut files);
        let mut used = BTreeSet::new();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            extract_rust_keys(&text, &mut used);
        }
        // `help_text` builds `help.<topic>` dynamically for each supported topic.
        for topic in [
            "main",
            "setup",
            "status",
            "doctor",
            "config",
            "auth",
            "chat",
            "serve",
            "service",
            "logs",
            "update",
            "uninstall",
            "dream",
            "compact",
            "models",
            "model",
            "effort",
            "task",
            "quarantine",
            "skills",
        ] {
            used.insert(format!("help.{topic}"));
        }
        // `installer.*` keys are synced into `install.sh` by `scripts/sync-installer-i18n.py`.
        let install_sh = std::fs::read_to_string(root.join("install.sh")).unwrap();
        let mut installer_used = BTreeSet::new();
        extract_keys(
            &install_sh,
            &[("tr \"installer.", false), ("msg \"installer.", false)],
            &mut installer_used,
        );
        for k in &installer_used {
            used.insert(format!("installer.{k}"));
        }

        let english = catalog(Lang::En);
        for key in &used {
            let present =
                english.contains_key(key) || english.contains_key(&format!("{key}.other"));
            assert!(present, "source uses unknown message key `{key}`");
        }
        let unused: Vec<_> = english
            .keys()
            .filter(|key| {
                let base = key
                    .strip_suffix(".one")
                    .or_else(|| key.strip_suffix(".other"))
                    .unwrap_or(key);
                !used.contains(*key)
                    && !used.contains(base)
                    && !used
                        .iter()
                        .any(|u| u.ends_with('.') && key.starts_with(u.as_str()))
            })
            .collect();
        assert!(unused.is_empty(), "unused message keys: {unused:?}");
    }

    #[test]
    fn installer_block_in_install_sh_matches_catalogs() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let install_sh = std::fs::read_to_string(root.join("install.sh")).unwrap();
        let begin =
            "# --- BEGIN GENERATED I18N (do not edit; run scripts/sync-installer-i18n.py) ---";
        let end = "# --- END GENERATED I18N ---";
        let start = install_sh.find(begin).expect("BEGIN marker in install.sh");
        let stop = install_sh.find(end).expect("END marker in install.sh") + end.len();
        let actual = &install_sh[start..stop];

        let mut expected_lines = vec![
            begin.to_owned(),
            "i18n_raw() {".to_owned(),
            "    case \"${INSTALL_LANG:-en}:$1\" in".to_owned(),
        ];
        for lang in Lang::ALL {
            let messages = catalog(lang);
            let mut installer_keys: Vec<_> = messages
                .keys()
                .filter(|k| k.starts_with("installer."))
                .collect();
            installer_keys.sort();
            for key in installer_keys {
                let quoted = format!("'{}'", messages[key].replace('\'', "'\"'\"'"));
                expected_lines.push(format!(
                    "        {}:{key}) printf '%s' {quoted} ;;",
                    lang.code()
                ));
            }
        }
        expected_lines.push("        *) printf '%s' \"$1\" ;;".to_owned());
        expected_lines.push("    esac".to_owned());
        expected_lines.push("}".to_owned());
        expected_lines.push(end.to_owned());
        let expected = expected_lines.join("\n");
        assert_eq!(
            actual, expected,
            "install.sh generated i18n block differs from locales/*.toml; run scripts/sync-installer-i18n.py"
        );
    }

    #[test]
    fn interpolation_and_fallback() {
        assert_eq!(
            interpolate("a {x} b {y}", &[("x", &1), ("y", &"z")]),
            "a 1 b z"
        );
        assert_eq!(interpolate("keep {unknown}", &[]), "keep {unknown}");
        assert_eq!(interpolate("odd { brace", &[]), "odd { brace");
        // A key absent from a language falls back to English; a key absent
        // everywhere never leaks as a raw key.
        assert_eq!(
            render_in(Lang::Ja, "no.such.key", &[]),
            "(message unavailable)"
        );
    }

    #[test]
    fn english_is_default_and_priority_is_respected() {
        let cfg = "language = \"ja\"\n";
        assert_eq!(
            resolve(None, None, "").unwrap(),
            (Lang::En, Source::Default)
        );
        assert_eq!(
            resolve(None, None, cfg).unwrap(),
            (Lang::Ja, Source::Config)
        );
        assert_eq!(
            resolve(None, Some("zh-TW"), cfg).unwrap(),
            (Lang::ZhTw, Source::Environment)
        );
        assert_eq!(
            resolve(Some("zh-CN"), Some("zh-TW"), cfg).unwrap(),
            (Lang::ZhCn, Source::Flag)
        );
        assert!(resolve(Some("fr"), None, cfg).is_err());
        // Empty NICO_LANG means unset; a broken config value falls back to
        // English instead of blocking the repair commands.
        assert_eq!(resolve(None, Some(" "), cfg).unwrap().0, Lang::Ja);
        assert_eq!(
            resolve(None, None, "language = \"xx\"\n").unwrap().0,
            Lang::En
        );
        assert_eq!(resolve(None, None, "garbage [[").unwrap().0, Lang::En);
    }

    #[test]
    fn plurals_choose_one_or_other() {
        let n1 = tn_in(Lang::En, "doctor.plural.problems", 1, &[]);
        let n2 = tn_in(Lang::En, "doctor.plural.problems", 2, &[]);
        assert!(
            n1.starts_with("1 problem") && !n1.starts_with("1 problems"),
            "{n1}"
        );
        assert!(n2.starts_with("2 problems"), "{n2}");
        let ja1 = tn_in(Lang::Ja, "doctor.plural.problems", 1, &[]);
        assert!(ja1.contains('1'), "{ja1}");
    }
}
