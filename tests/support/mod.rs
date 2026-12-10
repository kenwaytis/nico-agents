//! Shared fixtures for Nico integration tests.
#![allow(dead_code)]

mod http;
#[allow(unused_imports)]
pub use http::*;

// --- Shared fixtures for the v0.2.0 integration tests ---------------------

use nico_agents::agent::Settings;

/// A DeepSeek streaming reply: content, finish, done.
pub fn sse_text(content: &str) -> Response {
    Response::sse(&[
        &sse_data(&serde_json::json!({"choices":[{"delta":{"content":content}}]})),
        &sse_data(&serde_json::json!({"choices":[{"delta":{},"finish_reason":"stop"}]})),
        "data: [DONE]\n\n",
    ])
}

/// A DeepSeek streaming reply containing one tool call.
pub fn sse_tool(id: &str, name: &str, arguments: &str) -> Response {
    Response::sse(&[
        &sse_data(
            &serde_json::json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":id,"function":{"name":name,"arguments":arguments}}]}}]}),
        ),
        &sse_data(&serde_json::json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})),
        "data: [DONE]\n\n",
    ])
}

pub fn body(request: &Request) -> serde_json::Value {
    serde_json::from_str(&request.body).unwrap_or(serde_json::Value::Null)
}

/// Content of the system prompt as the provider received it.
pub fn system_prompt(request: &Request) -> String {
    body(request)["messages"]
        .as_array()
        .and_then(|messages| messages.first())
        .and_then(|message| message["content"].as_str())
        .unwrap_or("")
        .to_owned()
}

/// Content of the most recent tool result in the request.
pub fn last_tool_result(request: &Request) -> String {
    body(request)["messages"]
        .as_array()
        .and_then(|messages| {
            messages
                .iter()
                .rev()
                .find(|message| message["role"] == "tool")
        })
        .and_then(|message| message["content"].as_str())
        .unwrap_or("")
        .to_owned()
}

/// A workspace plus runtime state under one temporary directory.
pub struct Fixture {
    pub dir: tempfile::TempDir,
}

impl Fixture {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self { dir }
    }
    pub fn settings(&self, base: &str, provider: &str, model: &str) -> Settings {
        Settings {
            provider: provider.to_owned(),
            model: model.to_owned(),
            effort: "low".into(),
            timeout: 5,
            home: self.dir.path().join("state"),
            workspace: self.dir.path().join("workspace"),
            sessions: self.dir.path().join("state/sessions"),
            deepseek_base: base.to_owned(),
            openai_base: base.to_owned(),
            openai_auth_base: base.to_owned(),
            allow_write: true,
            context: nico_agents::config::ContextConfig::default(),
            models: nico_agents::config::ModelsConfig::default(),
            dream: nico_agents::config::DreamConfig::default(),
            skills: nico_agents::config::SkillsConfig::default(),
            web_enabled: false,
            credentials_dir: Some(self.dir.path().join("creds")),
            deepseek_key: Some("test-key".into()),
        }
    }
    pub fn path(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }
    pub fn workspace_file(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join("workspace").join(name)
    }
}

// --- Release fixtures for the update tests --------------------------------

/// Builds a `.tar.gz` in memory with the given `(name, bytes)` regular files.
pub fn tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write as _;
    let mut tar = Vec::new();
    for (name, data) in entries {
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[100..107].copy_from_slice(b"0000755");
        header[108..115].copy_from_slice(b"0000000");
        header[116..123].copy_from_slice(b"0000000");
        header[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
        header[136..147].copy_from_slice(b"00000000000");
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        for byte in header[148..156].iter_mut() {
            *byte = b' ';
        }
        let checksum: u32 = header.iter().map(|byte| *byte as u32).sum();
        header[148..156].copy_from_slice(format!("{checksum:06o}\0 ").as_bytes());
        tar.extend_from_slice(&header);
        tar.extend_from_slice(data);
        tar.extend(std::iter::repeat_n(0u8, (512 - data.len() % 512) % 512));
    }
    tar.extend(std::iter::repeat_n(0u8, 1024));
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&tar).unwrap();
    encoder.finish().unwrap()
}

/// `SHA256SUMS` text for one asset.
pub fn sha256sums(name: &str, bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}  {name}\n", Sha256::digest(bytes))
}
