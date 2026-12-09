//! Minimal scripted HTTP/1.1 server shared by the integration tests.
//!
//! Each test queues a handler; every request is recorded so tests can assert
//! what the production code actually sent on the wire.
#![allow(dead_code)]

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub content_type: String,
    /// Written as separate HTTP chunks, which lets tests fragment SSE events.
    pub chunks: Vec<Vec<u8>>,
    pub delay_before: Duration,
    pub delay_between: Duration,
}

impl Response {
    pub fn json(status: u16, value: &serde_json::Value) -> Self {
        Self::text(status, "application/json", &value.to_string())
    }
    pub fn text(status: u16, content_type: &str, body: &str) -> Self {
        Self::body(status, content_type, body.as_bytes().to_vec())
    }
    /// A response whose body is not UTF-8 (a release archive, for example).
    pub fn body(status: u16, content_type: &str, body: Vec<u8>) -> Self {
        Self {
            status,
            content_type: content_type.to_owned(),
            chunks: vec![body],
            delay_before: Duration::ZERO,
            delay_between: Duration::ZERO,
        }
    }
    pub fn sse(events: &[&str]) -> Self {
        Self {
            status: 200,
            content_type: "text/event-stream".into(),
            chunks: events.iter().map(|e| e.as_bytes().to_vec()).collect(),
            delay_before: Duration::ZERO,
            delay_between: Duration::ZERO,
        }
    }
    pub fn delayed(mut self, delay: Duration) -> Self {
        self.delay_before = delay;
        self
    }
    pub fn fragmented(mut self, delay: Duration) -> Self {
        self.delay_between = delay;
        self
    }
}

type Handler = Arc<dyn Fn(&Request) -> Response + Send + Sync>;

pub struct MockServer {
    pub url: String,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl MockServer {
    pub async fn start(handler: impl Fn(&Request) -> Response + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let handler: Handler = Arc::new(handler);
        tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    return;
                };
                let handler = handler.clone();
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    let _ = handle(socket, handler, recorded).await;
                });
            }
        });
        Self { url, requests }
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
    pub fn requests_to(&self, path: &str) -> Vec<Request> {
        self.requests()
            .into_iter()
            .filter(|r| r.path.split('?').next() == Some(path))
            .collect()
    }
    pub fn count(&self, path: &str) -> usize {
        self.requests_to(path).len()
    }
    pub fn clear(&self) {
        self.requests.lock().unwrap().clear();
    }
}

async fn handle(
    mut socket: tokio::net::TcpStream,
    handler: Handler,
    recorded: Arc<Mutex<Vec<Request>>>,
) -> std::io::Result<()> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = socket.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..n]);
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buffer[..end]).to_string();
            let mut lines = head.split("\r\n");
            let request_line = lines.next().unwrap_or("");
            let mut parts = request_line.split(' ');
            let method = parts.next().unwrap_or("").to_owned();
            let path = parts.next().unwrap_or("").to_owned();
            let headers: HashMap<String, String> = lines
                .filter_map(|line| line.split_once(':'))
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
                .collect();
            let length: usize = headers
                .get("content-length")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let mut body = buffer[end + 4..].to_vec();
            while body.len() < length {
                let n = socket.read(&mut chunk).await?;
                if n == 0 {
                    break;
                }
                body.extend_from_slice(&chunk[..n]);
            }
            body.truncate(length);
            let request = Request {
                method,
                path,
                headers,
                body: String::from_utf8_lossy(&body).to_string(),
            };
            recorded.lock().unwrap().push(request.clone());
            let response = handler(&request);
            if !response.delay_before.is_zero() {
                tokio::time::sleep(response.delay_before).await;
            }
            // Raw wire response for redirects and deliberately interrupted bodies.
            if response.status == 0 {
                for chunk in &response.chunks {
                    socket.write_all(chunk).await?;
                }
                socket.shutdown().await?;
                return Ok(());
            }
            let reason = match response.status {
                200 => "OK",
                400 => "Bad Request",
                401 => "Unauthorized",
                429 => "Too Many Requests",
                500 => "Internal Server Error",
                502 => "Bad Gateway",
                503 => "Service Unavailable",
                _ => "Status",
            };
            let head = format!(
                "HTTP/1.1 {} {}\r\ncontent-type: {}\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n",
                response.status, reason, response.content_type
            );
            socket.write_all(head.as_bytes()).await?;
            for part in &response.chunks {
                if part.is_empty() {
                    continue;
                }
                socket
                    .write_all(format!("{:x}\r\n", part.len()).as_bytes())
                    .await?;
                socket.write_all(part).await?;
                socket.write_all(b"\r\n").await?;
                socket.flush().await?;
                if !response.delay_between.is_zero() {
                    tokio::time::sleep(response.delay_between).await;
                }
            }
            socket.write_all(b"0\r\n\r\n").await?;
            socket.flush().await?;
            return Ok(());
        }
    }
}

pub fn sse_data(value: &serde_json::Value) -> String {
    format!("data: {value}\n\n")
}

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
            dream: nico_agents::config::DreamConfig::default(),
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
