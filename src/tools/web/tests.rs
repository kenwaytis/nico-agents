use super::*;
use crate::{
    mock_http::{MockServer, Response},
    runtime::is_cancelled,
};
use std::sync::atomic::{AtomicUsize, Ordering};

const KEY: &str = "mock-deepseek-credential";
const URL: &str = "https://example.com/article";

fn web(mock: &MockServer) -> Web {
    Web::at(&mock.url, KEY, Duration::from_secs(4)).unwrap()
}

async fn search(web: &Web, args: Value) -> Result<ToolOutput> {
    web.execute("web_search", &args, None, DEFAULT_MAX_BYTES)
        .await
}

async fn fetch(web: &Web, budget: usize) -> Result<ToolOutput> {
    web.execute("web_fetch", &json!({"url":URL}), None, budget)
        .await
}

#[tokio::test]
async fn search_unicode_operators_nullable_fields_and_empty_results() {
    let query = format!(
        "{} site:example.com -site:example.net lang:ja \"記事\"",
        "📰".repeat(78)
    );
    let query = format!("{query}{}", "語".repeat(128 - query.chars().count()));
    let mock = MockServer::start(|request| {
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/v1/tools/search");
        assert_eq!(request.headers["authorization"], format!("Bearer {KEY}"));
        assert_eq!(request.headers["content-type"], "application/json");
        let args: Value = serde_json::from_str(&request.body).unwrap();
        if args["query"] == "no results" {
            assert_eq!(args, json!({"query":"no results","count":50,"need_content":false}));
            return Response::json(200, &json!({"results":[]}));
        }
        assert_eq!(args["query"].as_str().unwrap().chars().count(), 128);
        assert!(args["query"].as_str().unwrap().contains("lang:ja \"記事\""));
        assert_eq!(args["count"], 10);
        assert_eq!(args["need_content"], false);
        assert_eq!(args.as_object().unwrap().len(), 3);
        Response::json(200, &json!({"extra":true,"results":[{
            "url":URL,"title":"記事","date":null,"site_name":null,"summary":"要約",
            "snippet":"抜粋","authority":4,"rerank_score":2.4,"site_icon":"ignore me","content":"ignore me","unknown":true
        }]}))
    }).await;
    let web = web(&mock);
    let out = search(&web, json!({"query":query})).await.unwrap();
    assert!(!out.is_error);
    assert_eq!(
        serde_json::from_str::<Value>(&out.text).unwrap(),
        json!({"results":[{
            "url":URL,"title":"記事","date":null,"site_name":null,"summary":"要約",
            "snippet":"抜粋","authority":4,"rerank_score":2.4
        }]})
    );
    let out = search(&web, json!({"query":"no results","count":50}))
        .await
        .unwrap();
    assert_eq!(out.text, r#"{"results":[]}"#);
    for args in [
        json!({}),
        json!({"query":"　\n\t"}),
        json!({"query":"文".repeat(129)}),
        json!({"query":"x","count":0}),
        json!({"query":"x","count":51}),
        json!({"query":"x","count":1.5}),
        json!({"query":"x","count":null}),
    ] {
        assert!(search(&web, args).await.is_err());
    }
    assert_eq!(mock.count("/v1/tools/search"), 2);
}

#[tokio::test]
async fn fetch_preserves_markdown_and_validates_url_before_http() {
    let body = "# 文\n\n*Markdown*\r\n\n```text\n  indentation\n```\n";
    let mock = MockServer::start(move |r| {
        assert_eq!(r.path, "/v1/tools/fetch");
        assert_eq!(r.method, "POST");
        assert_eq!(r.headers["authorization"], format!("Bearer {KEY}"));
        assert_eq!(
            serde_json::from_str::<Value>(&r.body).unwrap(),
            json!({"url":URL})
        );
        Response::json(200, &json!({"title":null,"content":body,"extra":true}))
    })
    .await;
    let web = web(&mock);
    assert_eq!(
        fetch(&web, DEFAULT_MAX_BYTES).await.unwrap().text,
        format!("URL: {URL}\nTitle: \n\n{body}")
    );
    for url in [
        "",
        "example.com",
        "https:///example.com",
        "file://example.com",
        "ftp://example.com",
        "https://",
        "https://:80",
        "https://@example.com",
        "https://u@example.com",
        "https://:p@example.com",
        "https://u:p@example.com",
        "https://example.com/a b",
        "https://localhost.",
        "https://a.localhost",
        "https://a.local",
        "http://printer",
        "http://127.1",
        "http://2130706433",
        "http://0x7f000001",
        "http://%31%32%37.0.0.1",
        "http://10.0.0.1",
        "http://100.64.0.1",
        "http://172.31.0.1",
        "http://169.254.169.254",
        "http://192.168.0.1",
        "http://[::1]",
        "http://[::ffff:127.0.0.1]",
        "http://[fd00::1]",
        "http://[fe80::1]",
    ] {
        assert!(
            web.execute("web_fetch", &json!({"url":url}), None, DEFAULT_MAX_BYTES)
                .await
                .is_err(),
            "accepted {url}"
        );
    }
    let prefix = "https://example.com/";
    let max = format!("{prefix}{}", "文".repeat(8192 - prefix.len()));
    assert!(validate_url(&max).is_ok());
    assert!(validate_url(&(max + "文")).is_err());
    for url in [
        "HTTP://example.com:8080/ok",
        "https://你好.example/a?b=c",
        "https://8.8.8.8",
        "https://[2606:4700::1111]",
        "https://example.com./x@y",
    ] {
        assert!(validate_url(url).is_ok(), "rejected {url}");
    }
    assert_eq!(mock.count("/v1/tools/fetch"), 1);
}

#[tokio::test]
async fn output_budgets_preserve_utf8_and_search_citations() {
    let mock = MockServer::start(|r| if r.path.ends_with("fetch") {
        Response::json(200, &json!({"title":"例","content":"📰".repeat(DEFAULT_MAX_BYTES)}))
    } else {
        Response::json(200, &json!({"results":[{
            "url":URL,"title":"例","date":"2026-01-01T00:00:00Z","summary":"あ".repeat(600),"snippet":"extra".repeat(100)
        }]}))
    }).await;
    let web = web(&mock);
    for budget in [DEFAULT_MAX_BYTES, 301] {
        let result = fetch(&web, budget).await.unwrap().text;
        let prefix = format!("URL: {URL}\nTitle: 例\n\n");
        let body_part = result
            .strip_prefix(&prefix)
            .unwrap()
            .strip_suffix(FETCH_TRUNCATED)
            .unwrap();
        let remaining = if let Some((head, spill)) =
            body_part.split_once("\n\n[Full fetched content saved to ")
        {
            let path = spill.split(" — ").next().unwrap();
            let full = std::fs::read_to_string(path).unwrap();
            assert!(full.contains(&"📰".repeat(100)));
            head
        } else {
            body_part
        };
        assert!(remaining.chars().all(|c| c == '📰'));
        assert!(result.len() <= budget && result.len() >= budget - 3);
    }
    let result = web
        .execute("web_search", &json!({"query":"news"}), None, 220)
        .await
        .unwrap()
        .text;
    let result: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(result["truncated"], true);
    assert_eq!(result["results"][0]["url"], URL);
    assert_eq!(result["results"][0]["title"], "例");
    assert_eq!(result["results"][0]["date"], "2026-01-01T00:00:00Z");
    assert!(fetch(&web, 50).await.is_err());
    assert_eq!(mock.count("/v1/tools/fetch"), 2);
}

#[tokio::test]
async fn oversized_content_length_and_chunked_body_stop_without_retry() {
    let mock = MockServer::start(|r| {
        if r.path.ends_with("search") {
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                MAX_BODY + 1
            );
            Response::body(0, "", head.into_bytes())
        } else {
            Response::body(200, "application/json", vec![b'x'; MAX_BODY + 1])
        }
    })
    .await;
    let web = web(&mock);
    for error in [
        search(&web, json!({"query":"x"})).await.unwrap_err(),
        fetch(&web, DEFAULT_MAX_BYTES).await.unwrap_err(),
    ] {
        assert!(error.to_string().contains("2 MiB"), "{error}");
    }
    assert_eq!(mock.requests().len(), 2);
}

#[tokio::test]
async fn every_documented_http_error_has_safe_actionable_detail() {
    let mock = MockServer::start(|r| {
        let args: Value = serde_json::from_str(&r.body).unwrap();
        let status = args["query"].as_str().unwrap().parse().unwrap();
        Response::json(status, &json!({"error":{"message":KEY}}))
    })
    .await;
    // No time for backoff: each status should come through unmodified.
    let web = Web::at(&mock.url, KEY, Duration::from_millis(800)).unwrap();
    for (code, message) in [
        (400, "invalid request"),
        (401, "API key"),
        (402, "balance"),
        (403, "safety policy"),
        (404, "no readable"),
        (408, "timed out"),
        (413, "too large"),
        (429, "rate limit"),
        (500, "service error"),
        (504, "upstream timed out"),
    ] {
        let error = search(&web, json!({"query":code.to_string()}))
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(&code.to_string()) && error.contains(message) && !error.contains(KEY),
            "{error}"
        );
    }
    assert_eq!(mock.requests().len(), 10);
}

#[tokio::test]
async fn retries_at_most_once_and_never_follows_redirects_or_replays_a_broken_200() {
    let calls = AtomicUsize::new(0);
    let mock = MockServer::start(move |r| {
        let args: Value = serde_json::from_str(&r.body).unwrap();
        match args["query"].as_str().unwrap() {
            "recover" if calls.fetch_add(1, Ordering::SeqCst) > 0 => {
                Response::json(200, &json!({"results":[]}))
            }
            "recover" | "limited" => Response::json(429, &json!({})),
            "long delay" => Response::text(
                0,
                "",
                "HTTP/1.1 429 Rate Limited\r\nRetry-After: 900\r\nContent-Length: 0\r\n\r\n",
            ),
            "redirect" => Response::text(
                0,
                "",
                "HTTP/1.1 307 Redirect\r\nLocation: /wrong\r\nContent-Length: 0\r\n\r\n",
            ),
            "interrupted" => {
                Response::text(0, "", "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{")
            }
            _ => unreachable!(),
        }
    })
    .await;
    let web = web(&mock);
    assert!(search(&web, json!({"query":"recover"})).await.is_ok());
    for (query, error) in [
        ("limited", "429"),
        ("long delay", "429"),
        ("redirect", "307"),
        ("interrupted", "interrupted"),
    ] {
        assert!(
            search(&web, json!({"query":query}))
                .await
                .unwrap_err()
                .to_string()
                .contains(error)
        );
    }
    assert_eq!(mock.count("/v1/tools/search"), 7);
    assert_eq!(mock.count("/wrong"), 0);
}

#[tokio::test]
async fn deadline_covers_body_and_cancellation_stops_request_and_backoff() {
    let mock = MockServer::start(|r| {
        let args: Value = serde_json::from_str(&r.body).unwrap();
        if args["query"] == "retry" {
            Response::json(500, &json!({}))
        } else {
            Response::json(200, &json!({"results":[]})).fragmented(Duration::from_secs(5))
        }
    })
    .await;
    let fast = Web::at(&mock.url, KEY, Duration::from_millis(200)).unwrap();
    let err = search(&fast, json!({"query":"body"})).await.unwrap_err();
    assert!(err.to_string().contains("timed out"));
    let web = web(&mock);
    for query in ["body", "retry"] {
        let previous = mock.count("/v1/tools/search");
        let activity = Activity::new();
        let cancel = (activity.clone(), activity.mark());
        let args = json!({"query":query});
        let request = web.execute("web_search", &args, Some(&cancel), DEFAULT_MAX_BYTES);
        let signal = async {
            while mock.count("/v1/tools/search") == previous {
                sleep(Duration::from_millis(5)).await;
            }
            activity.poke();
        };
        let (result, _) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(request, signal)
        })
        .await
        .unwrap();
        assert!(is_cancelled(&result.unwrap_err()));
        assert_eq!(mock.count("/v1/tools/search"), previous + 1);
    }
}

#[tokio::test]
async fn web_inputs_and_output_cannot_echo_the_active_key() {
    let mock =
        MockServer::start(|_| Response::json(200, &json!({"title":"title","content":KEY}))).await;
    let web = web(&mock);
    assert!(search(&web, json!({"query":KEY})).await.is_err());
    assert_eq!(mock.requests().len(), 0);
    let error = fetch(&web, DEFAULT_MAX_BYTES)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("credential") && !error.contains(KEY));
}
