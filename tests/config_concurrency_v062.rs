//! v0.6.2 — concurrent configuration writers never lose each other's change.
//!
//! The CLI, the setup wizard and a running receiver answering `/model` all edit the
//! same file. Each change is locked (a small `config.toml.lock` file) around its
//! read-edit-validate-write cycle, so two writers cannot silently drop an update.

use nico_agents::{config::Config, configure, modelctl};
use std::{
    path::PathBuf,
    sync::{Arc, Barrier},
};

fn config_file(dir: &std::path::Path) -> PathBuf {
    let path = dir.join("config.toml");
    std::fs::write(
        &path,
        format!(
            "provider = \"deepseek\"\nmodel = \"deepseek-flash\"\ntimeout_secs = 120\nhome = {home:?}\nworkspace = {ws:?}\n",
            home = dir.join("state").to_string_lossy(),
            ws = dir.join("workspace").to_string_lossy(),
        ),
    )
    .unwrap();
    path
}

#[test]
fn concurrent_writers_do_not_lose_updates() {
    let dir = tempfile::tempdir().unwrap();
    let path = config_file(dir.path());
    unsafe { std::env::set_var("NICO_CONFIG", &path) };
    for var in [
        "NICO_PROVIDER",
        "NICO_MODEL",
        "NICO_REASONING_EFFORT",
        "NICO_DREAM_PROVIDER",
        "NICO_DREAM_MODEL",
        "NICO_CONTEXT_COMPACTION_PROVIDER",
        "NICO_CONTEXT_COMPACTION_MODEL",
    ] {
        unsafe { std::env::remove_var(var) };
    }

    // Six independent settings, written at the same time by six threads.
    let updates: [(&str, &str); 6] = [
        ("timeout_secs", "90"),
        ("context.core_token_budget", "5000"),
        ("context.document_bytes", "8192"),
        ("context.skills_index_bytes", "2048"),
        ("dream.idle_secs", "240"),
        ("models.cache_ttl_secs", "3600"),
    ];
    let barrier = Arc::new(Barrier::new(updates.len()));
    let mut handles = Vec::new();
    for &(key, value) in &updates {
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            for _ in 0..4 {
                configure::set(key, value).expect("concurrent set");
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    let config = Config::load().expect("configuration parses after concurrent writes");
    assert_eq!(config.timeout, 90);
    assert_eq!(config.context.core_token_budget, 5_000);
    assert_eq!(config.context.document_bytes, 8_192);
    assert_eq!(config.context.skills_index_bytes, 2_048);
    assert_eq!(config.dream.idle_secs, 240);
    assert_eq!(config.models.cache_ttl_secs, 3_600);

    // The same protection covers atomic model selections racing with a plain set:
    // a runtime `/model` (Dreaming) and a CLI effort change must both survive.
    let barrier = Arc::new(Barrier::new(3));
    let mut handles = Vec::new();
    {
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            for _ in 0..4 {
                modelctl::apply(&modelctl::Selection {
                    role: modelctl::Role::Dreaming,
                    provider: "deepseek".to_owned(),
                    model: "deepseek-v4-pro".to_owned(),
                    effort: modelctl::EffortEdit::Set("high".to_owned()),
                })
                .expect("concurrent dream selection");
            }
        }));
    }
    {
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            for _ in 0..4 {
                modelctl::apply(&modelctl::Selection {
                    role: modelctl::Role::Compaction,
                    provider: "deepseek".to_owned(),
                    model: "deepseek-flash".to_owned(),
                    effort: modelctl::EffortEdit::Set("low".to_owned()),
                })
                .expect("concurrent compaction selection");
            }
        }));
    }
    {
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            for _ in 0..4 {
                configure::set("reasoning_effort", "max").expect("concurrent effort set");
                configure::set("timeout_secs", "60").expect("concurrent timeout set");
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }

    let config = Config::load().expect("configuration parses after concurrent selections");
    assert_eq!(config.effort, "max", "a plain set was overwritten");
    assert_eq!(config.timeout, 60);
    assert_eq!(config.dream.provider.as_deref(), Some("deepseek"));
    assert_eq!(config.dream.model.as_deref(), Some("deepseek-v4-pro"));
    assert_eq!(config.dream.effort.as_deref(), Some("high"));
    assert_eq!(
        config.context.compaction.provider.as_deref(),
        Some("deepseek")
    );
    assert_eq!(
        config.context.compaction.model.as_deref(),
        Some("deepseek-flash")
    );
    assert_eq!(config.context.compaction.effort.as_deref(), Some("low"));

    // The guard is a separate `0600` file; it is never configuration data.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let lock = dir.path().join("config.toml.lock");
        let mode = std::fs::metadata(&lock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{lock:?}");
    }
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("config.toml.lock"));

    unsafe { std::env::remove_var("NICO_CONFIG") };
}
