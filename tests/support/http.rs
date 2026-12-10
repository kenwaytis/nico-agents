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
    pub headers: Vec<(String, String)>,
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
            headers: Vec::new(),
            chunks: vec![body],
            delay_before: Duration::ZERO,
            delay_between: Duration::ZERO,
        }
    }
    pub fn sse(events: &[&str]) -> Self {
        Self {
            status: 200,
            content_type: "text/event-stream".into(),
            headers: Vec::new(),
            chunks: events.iter().map(|e| e.as_bytes().to_vec()).collect(),
            delay_before: Duration::ZERO,
            delay_between: Duration::ZERO,
        }
    }
    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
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
    /// Starts a mock HTTP server for inference/runtime tests.
    ///
    /// Automatic background `GET /models` and `GET /codex/models` probes return
    /// 404 without disturbing chat-scripted handlers or request counters; tests
    /// that exercise dynamic model discovery use `MockServer::start_raw`.
    pub async fn start(handler: impl Fn(&Request) -> Response + Send + Sync + 'static) -> Self {
        Self::start_with_mode(handler, false).await
    }

    /// Starts a mock HTTP server that dispatches and records every request,
    /// including `GET /models` and `GET /codex/models`.
    pub async fn start_raw(handler: impl Fn(&Request) -> Response + Send + Sync + 'static) -> Self {
        Self::start_with_mode(handler, true).await
    }

    async fn start_with_mode(
        handler: impl Fn(&Request) -> Response + Send + Sync + 'static,
        forward_models: bool,
    ) -> Self {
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
                    let _ = handle(socket, handler, recorded, forward_models).await;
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

fn is_model_discovery_request(request: &Request) -> bool {
    if request.method != "GET" {
        return false;
    }
    let path = request.path.split('?').next().unwrap_or("");
    path == "/models" || path == "/codex/models"
}

async fn handle(
    mut socket: tokio::net::TcpStream,
    handler: Handler,
    recorded: Arc<Mutex<Vec<Request>>>,
    forward_models: bool,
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
            let response = if !forward_models && is_model_discovery_request(&request) {
                Response::json(404, &serde_json::json!({"error": "not mocked"}))
            } else {
                recorded.lock().unwrap().push(request.clone());
                handler(&request)
            };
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
                304 => "Not Modified",
                400 => "Bad Request",
                401 => "Unauthorized",
                403 => "Forbidden",
                404 => "Not Found",
                429 => "Too Many Requests",
                500 => "Internal Server Error",
                502 => "Bad Gateway",
                503 => "Service Unavailable",
                _ => "Status",
            };
            let mut extra_headers = String::new();
            for (k, v) in &response.headers {
                extra_headers.push_str(&format!("{k}: {v}\r\n"));
            }
            if response.status == 304 {
                let head = format!(
                    "HTTP/1.1 304 Not Modified\r\n{extra_headers}connection: close\r\n\r\n"
                );
                socket.write_all(head.as_bytes()).await?;
                socket.flush().await?;
                return Ok(());
            }
            let head = format!(
                "HTTP/1.1 {} {}\r\ncontent-type: {}\r\n{extra_headers}transfer-encoding: chunked\r\nconnection: close\r\n\r\n",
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
