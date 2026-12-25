//! The failover loop's less traveled turns, end to end: a rejected token
//! refreshed and retried, a refresh that is refused, an endpoint that does
//! not answer, a throttled account, a stream that opens overloaded, and
//! requests routing turns away.
//!
//! The mock answers by bearer token, as in `proxy.rs`, and also stands in for
//! Anthropic's token endpoint.

use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http::{Method, StatusCode};
use serde_json::{Value, json};
use slopmax_core::account::{Account, Endpoint, Store, Tokens};
use slopmax_core::config::{Config, Strategy};
use slopmax_core::ledger;
use slopmax_core::net::body;
use slopmax_core::net::server::{self, Request, Response};
use slopmax_core::net::{Client, Origins};
use slopmax_core::paths::Home;
use slopmax_core::pool::State as PoolState;
use slopmax_core::provider::ProviderId;
use slopmax_core::time::{SignedDuration, Timestamp};
use slopmax_core::wire::Dialect;
use slopmax_daemon::proxy::{self, App};
use tokio::net::TcpListener;

const KEY: &str = "sm-test-key";

#[derive(Debug, Clone)]
struct Seen {
    path: String,
    authorization: String,
    /// What Grok Build says it is, which slopmax passes on.
    token_auth: String,
    content_encoding: String,
    body: Bytes,
}

type Log = Arc<Mutex<Vec<Seen>>>;

async fn serve<H, F>(handler: H) -> String
where
    H: Fn(Request) -> F + Clone + Send + Sync + 'static,
    F: Future<Output = Response> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(server::serve(listener, handler, std::future::pending()));
    format!("http://{addr}")
}

/// A body that never sends a byte nor ends.
struct Silent;

impl hyper::body::Body for Silent {
    type Data = Bytes;
    type Error = body::BoxError;

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, body::BoxError>>> {
        std::task::Poll::Pending
    }
}

fn reply(status: u16, content_type: &str, body: impl Into<Bytes>) -> Response {
    let mut response = Response::new(body::full(body));
    *response.status_mut() = StatusCode::from_u16(status).unwrap();
    response
        .headers_mut()
        .insert("content-type", content_type.parse().unwrap());
    response
}

const CLAUDE_STREAM: &str = concat!(
    "event: message_start\n",
    r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":1}}}"#,
    "\n\n",
);

const CODEX_STREAM: &str = concat!(
    "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r\"}}\n\n",
    "data: {\"type\":\"response.output_text.delta\",\"item_id\":\"m1\",\"delta\":\"hi\"}\n\n",
    "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\n",
);

async fn mock(log: Log, request: Request) -> Response {
    // Other programs on the machine may probe any open port.
    if request.uri().path() == "/" {
        return reply(404, "text/plain", "");
    }
    let (parts, incoming) = request.into_parts();
    let body = body::read(incoming, usize::MAX).await.unwrap();
    let authorization = parts
        .headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let token_auth = parts
        .headers
        .get("x-xai-token-auth")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let content_encoding = parts
        .headers
        .get("content-encoding")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    log.lock().unwrap().push(Seen {
        path: parts.uri.path().to_owned(),
        authorization: authorization.clone(),
        token_auth,
        content_encoding: content_encoding.clone(),
        body: body.clone(),
    });
    let sse = "text/event-stream";
    let json = "application/json";
    match (parts.method, parts.uri.path(), authorization.as_str()) {
        (Method::POST, "/v1/oauth/token", _) => {
            let request: Value = serde_json::from_slice(&body).unwrap();
            match request["refresh_token"].as_str() {
                Some("refresh-good") => reply(
                    200,
                    json,
                    json!({ "access_token": "tok-renewed", "refresh_token": "refresh-next",
                            "expires_in": 3600 })
                    .to_string(),
                ),
                _ => reply(
                    400,
                    json,
                    r#"{"error":"invalid_grant","error_description":"refresh token revoked"}"#,
                ),
            }
        }
        (Method::GET, "/api/oauth/profile", _) => reply(200, json, "{}"),
        (Method::POST, "/v1/messages", "Bearer tok-ok" | "Bearer tok-renewed") => {
            reply(200, sse, CLAUDE_STREAM)
        }
        // A 429 whose body never comes: the headers, then silence.
        (Method::POST, "/v1/messages", "Bearer tok-stalled") => {
            let mut response = Response::new(body::boxed(Silent));
            *response.status_mut() = StatusCode::TOO_MANY_REQUESTS;
            response
                .headers_mut()
                .insert("content-type", json.parse().unwrap());
            response
        }
        // Briefly held back: a 429 that names no spent window.
        (Method::POST, "/v1/messages", "Bearer tok-busy") => reply(
            429,
            json,
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
        ),
        (Method::POST, "/v1/messages", _) => reply(
            401,
            json,
            r#"{"type":"error","error":{"type":"authentication_error","message":"invalid token"}}"#,
        ),
        (
            Method::POST,
            "/backend-api/codex/responses",
            "Bearer tok-ok" | "Bearer tok-search-limited",
        ) => reply(200, sse, CODEX_STREAM),
        (Method::POST, "/backend-api/codex/alpha/search", "Bearer tok-ok") => {
            reply(200, json, r#"{"output":"results"}"#)
        }
        // Search's own rate limit: the account's turns are untouched.
        (Method::POST, "/backend-api/codex/alpha/search", "Bearer tok-search-limited") => {
            let mut response = reply(
                429,
                json,
                r#"{"error":{"type":"rate_limit_exceeded","code":"rate_limit_exceeded","message":"Rate limit reached for search."}}"#,
            );
            response
                .headers_mut()
                .insert("retry-after", "600".parse().unwrap());
            response
        }
        (Method::POST, "/backend-api/codex/alpha/search", "Bearer tok-capacity") => reply(
            429,
            json,
            r#"{"error":{"type":"usage_limit_reached","message":"The usage limit has been reached","resets_in_seconds":3600}}"#,
        ),
        // "Codex is at capacity": throttled, not spent.
        (Method::POST, "/backend-api/codex/responses", "Bearer tok-capacity") => reply(
            429,
            json,
            r#"{"error":{"type":"rate_limit_exceeded","code":"turn_rate_limit_exceeded","message":"Codex is at capacity."}}"#,
        ),
        // Opens a 200 stream, then says the server is overloaded.
        (Method::POST, "/backend-api/codex/responses", "Bearer tok-overloaded") => reply(
            200,
            sse,
            concat!(
                "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r\"}}\n\n",
                "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"server_is_overloaded\",\"message\":\"try later\"}}}\n\n",
            ),
        ),
        // xAI's CLI chat proxy: one SuperGrok account has spent its month.
        (Method::POST, "/v1/responses", "Bearer grok-ok") => reply(200, sse, CODEX_STREAM),
        // The first poll after a 402 still reports the old balance. The
        // following poll sees a top-up while the week is still full.
        (method, path, "Bearer grok-prepaid") => {
            let topped_up = log
                .lock()
                .unwrap()
                .iter()
                .filter(|s| s.path == "/v1/billing")
                .count()
                >= 3;
            match (method, path) {
                (Method::GET, "/v1/billing") => reply(
                    200,
                    json,
                    json!({ "config": {
                        "creditUsagePercent": 100,
                        "currentPeriod": {
                            "type": "USAGE_PERIOD_TYPE_WEEKLY",
                            "end": Timestamp::now() + SignedDuration::from_hours(24),
                        },
                        "prepaidBalance": { "val": if topped_up { 25001 } else { 1 } }
                    } })
                    .to_string(),
                ),
                (Method::GET, "/v1/settings") => {
                    reply(200, json, r#"{"subscription_tier_display":"SuperGrok"}"#)
                }
                (Method::POST, "/v1/responses") if topped_up => reply(200, sse, CODEX_STREAM),
                (Method::POST, "/v1/responses") => {
                    reply(402, json, r#"{"error":"Out of credits"}"#)
                }
                _ => reply(404, json, "{}"),
            }
        }
        // Refuses reasoning another account sealed, read through any
        // compression, as xAI does.
        (Method::POST, "/v1/responses", "Bearer grok-sealed") => {
            let plain = match content_encoding.as_str() {
                "zstd" => unzstd(&body),
                _ => body.to_vec(),
            };
            if String::from_utf8_lossy(&plain).contains("encrypted_content") {
                reply(400, json, r#"{"error":"invalid encrypted content"}"#)
            } else {
                reply(200, sse, CODEX_STREAM)
            }
        }
        (Method::POST, "/v1/responses", "Bearer grok-spent") => reply(
            429,
            json,
            r#"{"code":"usage_limit_reached","error":"You have reached your usage limit"}"#,
        ),
        (Method::GET, "/v1/settings", "Bearer grok-ok" | "Bearer grok-spent") => {
            reply(200, json, r#"{"subscription_tier_display":"SuperGrok"}"#)
        }
        // A relay in front of OpenAI's Responses API: it can't read
        // reasoning another key sealed, and tags OpenAI's refusal as its own.
        (Method::POST, "/relay/v1/responses", _) => {
            if String::from_utf8_lossy(&body).contains("encrypted_content") {
                reply(
                    400,
                    json,
                    r#"{"error":{"type":"invalid_request_error","code":null,"message":"The encrypted content gAAA...Hw2I could not be verified. Reason: Encrypted content could not be decrypted or parsed. [hub-]"}}"#,
                )
            } else {
                reply(200, sse, CODEX_STREAM)
            }
        }
        (Method::POST, "/local/v1/chat/completions", _) => reply(
            200,
            json,
            json!({
                "object": "chat.completion",
                "choices": [{"index": 0, "message": {"role": "assistant", "content": "hi"}}],
                "usage": {"prompt_tokens": 4, "completion_tokens": 1}
            })
            .to_string(),
        ),
        _ => reply(404, json, "{}"),
    }
}

struct Harness {
    proxy: String,
    app: Arc<App>,
    log: Log,
    ids: Vec<String>,
    dir: std::path::PathBuf,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Harness {
    fn seen(&self, path: &str) -> Vec<Seen> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.path == path)
            .cloned()
            .collect()
    }

    fn stored(&self, id: &str) -> Account {
        self.app.store.get(id).unwrap().unwrap()
    }
}

/// An OAuth account: tried in order of `added`.
fn oauth(provider: ProviderId, name: &str, token: &str, refresh: &str, added: i64) -> Account {
    let mut account = Account::new(
        provider,
        Tokens {
            access_token: token.into(),
            refresh_token: Some(refresh.into()),
            expires_at: Some(Timestamp::now() + SignedDuration::from_hours(8)),
            ..Tokens::default()
        },
    );
    account.email = Some(format!("{name}@example.com"));
    account.account_id = Some(format!("acct-{name}"));
    account.added_at = Timestamp::from_second(added).unwrap();
    account.assign_id();
    account
}

fn endpoint(base: &str, added: i64) -> Account {
    let mut account = Account::new(
        ProviderId::Compat,
        Tokens {
            access_token: "key-local".into(),
            ..Tokens::default()
        },
    );
    account.endpoint = Some(Endpoint {
        base_url: base.into(),
        dialect: Dialect::Chat,
        models: vec!["local-model".into()],
    });
    account.added_at = Timestamp::from_second(added).unwrap();
    account.assign_id();
    account
}

async fn harness(build: impl FnOnce(&str) -> Vec<Account>, refresh_tokens: bool) -> Harness {
    let dir = std::env::temp_dir().join(format!("slopmax-failover-{}", slopmax_core::ids::token()));
    let log: Log = Arc::default();
    let upstream = serve({
        let log = log.clone();
        move |request| mock(log.clone(), request)
    })
    .await;
    let store = Store::at(dir.join("accounts"));
    let mut ids = Vec::new();
    for account in build(&upstream) {
        let (saved, _) = store.upsert(account).unwrap();
        ids.push(saved.id);
    }
    let config = Config {
        api_key: KEY.into(),
        strategy: Strategy::FillFirst,
        refresh_tokens,
        ..Config::default()
    };
    let origins = Origins::new([
        ("https://api.anthropic.com", upstream.as_str()),
        ("https://platform.claude.com", upstream.as_str()),
        ("https://chatgpt.com", upstream.as_str()),
        ("https://cli-chat-proxy.grok.com", upstream.as_str()),
    ]);
    let app = App::new(config, Home::at(&dir), PoolState::default(), origins);
    app.pool.sync(app.store.list().unwrap());
    let proxy = serve({
        let app = app.clone();
        move |request| proxy::handle(app.clone(), request)
    })
    .await;
    Harness {
        proxy,
        app,
        log,
        ids,
        dir,
    }
}

const CLAUDE_BODY: &str = r#"{"model":"claude-opus-5-5","messages":[{"role":"user","content":"hi"}],"max_tokens":100,"stream":true}"#;

async fn claude(h: &Harness, path: &str, user_agent: &str) -> (StatusCode, String) {
    let response = Client::builder()
        .build()
        .post(format!("{}{path}", h.proxy))
        .header("authorization", format!("Bearer {KEY}"))
        .header("user-agent", user_agent)
        .header("content-type", "application/json")
        .body(CLAUDE_BODY)
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.text().await.unwrap())
}

async fn claude_code(h: &Harness) -> (StatusCode, String) {
    claude(h, "/v1/messages", "claude-cli/2.1.287 (external, cli)").await
}

async fn post(h: &Harness, path: &str, body: &str) -> (StatusCode, String) {
    let response = Client::builder()
        .build()
        .post(format!("{}{path}", h.proxy))
        .header("authorization", format!("Bearer {KEY}"))
        .header("content-type", "application/json")
        .body(body.to_owned())
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.text().await.unwrap())
}

#[tokio::test]
async fn a_rejected_token_is_refreshed_and_the_request_retried() {
    let h = harness(
        |_| {
            vec![oauth(
                ProviderId::Claude,
                "a",
                "tok-stale",
                "refresh-good",
                1000,
            )]
        },
        true,
    )
    .await;
    let (status, body) = claude_code(&h).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("message_start"));

    let tried: Vec<String> = h
        .seen("/v1/messages")
        .into_iter()
        .map(|s| s.authorization)
        .collect();
    assert_eq!(tried, ["Bearer tok-stale", "Bearer tok-renewed"]);
    let refresh = h.seen("/v1/oauth/token");
    assert_eq!(refresh.len(), 1);
    let sent: Value = serde_json::from_slice(&refresh[0].body).unwrap();
    assert_eq!(sent["grant_type"], "refresh_token");

    // The rotated tokens are saved for next time.
    let saved = h.stored(&h.ids[0]);
    assert_eq!(saved.tokens.access_token, "tok-renewed");
    assert_eq!(saved.tokens.refresh_token.as_deref(), Some("refresh-next"));
    assert!(saved.auth_error.is_none());
}

#[tokio::test]
async fn a_refused_refresh_moves_on_to_the_next_account() {
    let h = harness(
        |_| {
            vec![
                oauth(
                    ProviderId::Claude,
                    "a",
                    "tok-stale",
                    "refresh-revoked",
                    1000,
                ),
                oauth(ProviderId::Claude, "b", "tok-ok", "refresh-b", 1001),
            ]
        },
        true,
    )
    .await;
    let (status, body) = claude_code(&h).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tried: Vec<String> = h
        .seen("/v1/messages")
        .into_iter()
        .map(|s| s.authorization)
        .collect();
    assert_eq!(tried, ["Bearer tok-stale", "Bearer tok-ok"]);
    // The first account is marked as needing a new login, and benched.
    let first = h.stored(&h.ids[0]);
    assert!(first.auth_error.is_some(), "{first:?}");
    let state = h.app.pool.state(&h.ids[0]);
    assert!(state.last_error.is_some());

    // A request placed afresh (its session would keep it on the second
    // anyway) skips the first without trying it or refreshing it again,
    // even before the pool reloads the accounts from disk.
    h.log.lock().unwrap().clear();
    let response = Client::builder()
        .build()
        .post(format!("{}/v1/messages", h.proxy))
        .header("authorization", format!("Bearer {KEY}"))
        .header("user-agent", "claude-cli/2.1.287 (external, cli)")
        .header("x-slopmax-affinity", "off")
        .header("content-type", "application/json")
        .body(CLAUDE_BODY)
        .send()
        .await
        .unwrap();
    let status = response.status();
    assert!(h.seen("/v1/oauth/token").is_empty(), "no second refresh");
    assert_eq!(status, StatusCode::OK);
    let tried: Vec<String> = h
        .seen("/v1/messages")
        .into_iter()
        .map(|s| s.authorization)
        .collect();
    assert_eq!(tried, ["Bearer tok-ok"]);
}

#[tokio::test]
async fn without_refreshing_a_rejected_token_benches_the_account() {
    let h = harness(
        |_| {
            vec![
                oauth(ProviderId::Claude, "a", "tok-stale", "refresh-good", 1000),
                oauth(ProviderId::Claude, "b", "tok-ok", "refresh-b", 1001),
            ]
        },
        false,
    )
    .await;
    let (status, _) = claude_code(&h).await;
    assert_eq!(status, StatusCode::OK);
    assert!(h.seen("/v1/oauth/token").is_empty());
    assert!(h.app.pool.state(&h.ids[0]).is_blocked(Timestamp::now()));
}

#[tokio::test]
async fn a_throttled_account_is_set_aside_briefly_not_blocked() {
    let h = harness(
        |_| {
            vec![
                oauth(ProviderId::Claude, "a", "tok-busy", "refresh-a", 1000),
                oauth(ProviderId::Claude, "b", "tok-ok", "refresh-b", 1001),
            ]
        },
        false,
    )
    .await;
    let (status, _) = claude_code(&h).await;
    assert_eq!(status, StatusCode::OK);
    let now = Timestamp::now();
    let busy = h.app.pool.state(&h.ids[0]);
    assert!(busy.throttled_until.is_some_and(|until| until > now));
    assert!(!busy.is_blocked(now));
}

/// An upstream that sends an error's headers and then nothing held the
/// request until the connection closed: its body was read with no deadline,
/// so the next account was never tried.
#[tokio::test]
async fn an_error_whose_body_never_comes_fails_over() {
    let h = harness(
        |_| {
            vec![
                oauth(ProviderId::Claude, "a", "tok-stalled", "refresh-a", 1000),
                oauth(ProviderId::Claude, "b", "tok-ok", "refresh-b", 1001),
            ]
        },
        false,
    )
    .await;
    let (status, body) = tokio::time::timeout(std::time::Duration::from_secs(30), claude_code(&h))
        .await
        .expect("the request moved on to the next account");
    assert_eq!(status, StatusCode::OK, "{body}");
    let seen = h.log.lock().unwrap().clone();
    let tried: Vec<_> = seen.iter().map(|s| s.authorization.as_str()).collect();
    assert_eq!(tried, ["Bearer tok-stalled", "Bearer tok-ok"]);
}

/// Throttled accounts are back soon, so the agent is asked to retry: Codex
/// ended its turn on the provider's 429 and on a usage-limit message, and
/// apps read Claude Code's `(reset after …)` as a quota reset.
#[tokio::test]
async fn only_throttled_accounts_ask_the_agent_to_retry() {
    let h = harness(
        |_| {
            vec![oauth(
                ProviderId::Claude,
                "a",
                "tok-busy",
                "refresh-a",
                1000,
            )]
        },
        false,
    )
    .await;
    let (status, body) = claude_code(&h).await;
    assert_eq!(status.as_u16(), 529, "{body}");
    assert!(body.contains("overloaded_error"), "{body}");
    assert!(
        body.contains("every Claude account is busy (retry after "),
        "{body}"
    );
}

/// Anthropic refused one session's request with a 429 on every account
/// while those accounts went on serving other sessions. Holding them all
/// answered every session "overloaded" until the throttles ran out; now
/// only the refused request's agent is asked to retry.
#[tokio::test]
async fn a_request_every_account_refuses_does_not_hold_the_pool() {
    let h = harness(
        |_| {
            vec![
                oauth(ProviderId::Claude, "a", "tok-busy", "refresh-a", 1000),
                oauth(ProviderId::Claude, "b", "tok-busy", "refresh-b", 1001),
            ]
        },
        false,
    )
    .await;
    let (status, body) = claude_code(&h).await;
    assert_eq!(status.as_u16(), 529, "{body}");
    assert!(
        body.contains("every Claude account is busy (retry after "),
        "{body}"
    );
    let now = Timestamp::now();
    for id in &h.ids {
        let state = h.app.pool.state(id);
        assert!(
            state.throttled_until.is_none_or(|until| until <= now),
            "{id} is held"
        );
    }
    // The next request goes to the accounts rather than being answered
    // "busy" without them.
    claude_code(&h).await;
    assert_eq!(h.seen("/v1/messages").len(), 4);
}

#[tokio::test]
async fn codex_at_capacity_on_every_account_retries_instead_of_ending_the_turn() {
    let h = harness(
        |_| {
            vec![
                oauth(ProviderId::Codex, "a", "tok-capacity", "refresh-a", 1000),
                oauth(ProviderId::Codex, "b", "tok-capacity", "refresh-b", 1001),
            ]
        },
        false,
    )
    .await;
    let codex = || async {
        Client::builder()
            .build()
            .post(format!("{}/codex/responses", h.proxy))
            .header("authorization", format!("Bearer {KEY}"))
            .header("content-type", "application/json")
            .body(r#"{"model":"gpt-6-sol","input":[],"stream":true}"#)
            .send()
            .await
            .unwrap()
    };
    // Both accounts refuse each request.
    for _ in 0..2 {
        let response = codex().await;
        let status = response.status();
        let wait = response.headers().get("retry-after").cloned();
        let body = response.text().await.unwrap();
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert!(wait.is_some(), "{body}");
        assert!(!body.contains("usage_limit_reached"), "{body}");
        assert!(
            body.contains("every ChatGPT account is busy (retry after "),
            "{body}"
        );
    }
    let now = Timestamp::now();
    for id in &h.ids {
        assert!(!h.app.pool.state(id).is_blocked(now));
    }
}

async fn codex(h: &Harness, path: &str, body: &str) -> (StatusCode, String) {
    let response = Client::builder()
        .build()
        .post(format!("{}/codex{path}", h.proxy))
        .header("authorization", format!("Bearer {KEY}"))
        .header("user-agent", "codex_exec/0.177.4 (Linux; x86_64)")
        .header("x-codex-window-id", "w1")
        .header("session_id", "s1")
        .header("content-type", "application/json")
        .body(body.to_owned())
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.text().await.unwrap())
}

const CODEX_SEARCH: &str =
    r#"{"model":"gpt-6.3-astra","input":[{"type":"search","query":"slopmax"}]}"#;
const CODEX_TURN: &str = r#"{"model":"gpt-6.3-astra","input":[],"stream":true}"#;

/// Codex's web search has a rate limit of its own. A search refused under
/// it held the account for turns too, moving the session to another
/// account, and keeping a lone account's turns waiting for the search's
/// `Retry-After`.
#[tokio::test]
async fn a_rate_limited_web_search_leaves_the_account_to_codex_turns() {
    let h = harness(
        |_| {
            vec![
                oauth(
                    ProviderId::Codex,
                    "a",
                    "tok-search-limited",
                    "refresh-a",
                    1000,
                ),
                oauth(ProviderId::Codex, "b", "tok-ok", "refresh-b", 1001),
            ]
        },
        false,
    )
    .await;
    // Another account searches instead.
    let (status, body) = codex(&h, "/alpha/search", CODEX_SEARCH).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let searched: Vec<_> = h
        .seen("/backend-api/codex/alpha/search")
        .into_iter()
        .map(|s| s.authorization)
        .collect();
    assert_eq!(searched, ["Bearer tok-search-limited", "Bearer tok-ok"]);
    let now = Timestamp::now();
    let state = h.app.pool.state(&h.ids[0]);
    assert!(state.throttled_until.is_none_or(|until| until <= now));
    assert!(!state.is_blocked(now));
    // The session's next turn stays on its account.
    let (status, body) = codex(&h, "/responses", CODEX_TURN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let turns = h.seen("/backend-api/codex/responses");
    assert_eq!(turns[0].authorization, "Bearer tok-search-limited");
}

#[tokio::test]
async fn a_lone_accounts_rate_limited_search_is_codexs_to_handle() {
    let h = harness(
        |_| {
            vec![oauth(
                ProviderId::Codex,
                "a",
                "tok-search-limited",
                "refresh-a",
                1000,
            )]
        },
        false,
    )
    .await;
    // ChatGPT's own answer, not a busy pool.
    let (status, body) = codex(&h, "/alpha/search", CODEX_SEARCH).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert!(body.contains("Rate limit reached for search."), "{body}");
    let (status, body) = codex(&h, "/responses", CODEX_TURN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// A search that says the account's usage is spent still sets it aside.
#[tokio::test]
async fn a_search_refused_for_spent_usage_still_sets_the_account_aside() {
    let h = harness(
        |_| {
            vec![
                oauth(ProviderId::Codex, "a", "tok-capacity", "refresh-a", 1000),
                oauth(ProviderId::Codex, "b", "tok-ok", "refresh-b", 1001),
            ]
        },
        false,
    )
    .await;
    let (status, body) = codex(&h, "/alpha/search", CODEX_SEARCH).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(h.app.pool.state(&h.ids[0]).is_blocked(Timestamp::now()));
}

#[tokio::test]
async fn an_unreachable_endpoint_fails_over_and_records_why() {
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/v1", listener.local_addr().unwrap())
    };
    let h = harness(
        |upstream| {
            vec![
                endpoint(&closed, 1000),
                endpoint(&format!("{upstream}/local/v1"), 1001),
            ]
        },
        false,
    )
    .await;
    let (status, body) = post(
        &h,
        "/v1/chat/completions",
        r#"{"model":"local-model","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("chat.completion"));
    let down = h.app.pool.state(&h.ids[0]);
    let port = closed.trim_end_matches("/v1").rsplit(':').next().unwrap();
    assert_eq!(
        down.last_error.as_deref(),
        Some(format!("couldn't connect to 127.0.0.1:{port} (connection refused)").as_str()),
        "{down:?}"
    );
}

#[tokio::test]
async fn when_every_account_is_unreachable_the_agent_hears_why() {
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/v1", listener.local_addr().unwrap())
    };
    let h = harness(|_| vec![endpoint(&closed, 1000)], false).await;
    let (status, body) = post(
        &h,
        "/v1/chat/completions",
        r#"{"model":"local-model","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let reply: Value = serde_json::from_str(&body).unwrap();
    let port = closed.trim_end_matches("/v1").rsplit(':').next().unwrap();
    assert_eq!(
        reply["error"]["message"],
        format!(
            "every Compatible API account failed: couldn't connect to 127.0.0.1:{port} \
             (connection refused). Check your network, or run `slopmax proxy logs`."
        )
    );
}

#[tokio::test]
async fn with_no_account_connected_claude_code_hears_how_to_add_one() {
    let h = harness(|_| Vec::new(), false).await;
    let (status, body) = claude_code(&h).await;
    // Not a 404, which Claude Code reads as an unknown model.
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(reply["type"], "error", "Anthropic's error shape: {body}");
    assert_eq!(
        reply["error"]["message"],
        "slopmax has no Claude account connected yet; run `slopmax login claude` (or `slopmax account import`)"
    );
    // Codex hears it in its own shape, of its own provider.
    let (status, body) = post(
        &h,
        "/codex/responses",
        r#"{"model":"gpt-6-sol","input":[],"stream":true}"#,
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert!(reply.get("type").is_none(), "{body}");
    assert_eq!(
        reply["error"]["message"],
        "slopmax has no ChatGPT account connected yet; run `slopmax login codex` (or `slopmax account import`)"
    );
    // A chat client naming no known model hears there is no account at all.
    let (status, body) = post(
        &h,
        "/v1/chat/completions",
        r#"{"model":"local-model","messages":[]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(
        body.contains("slopmax has no account connected yet"),
        "{body}"
    );
}

#[tokio::test]
async fn a_model_no_connected_account_serves_is_not_found() {
    let h = harness(
        |upstream| vec![endpoint(&format!("{upstream}/local/v1"), 1000)],
        false,
    )
    .await;
    let (status, body) = post(
        &h,
        "/v1/chat/completions",
        r#"{"model":"other-model","messages":[]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        reply["error"]["message"],
        "no connected account serves the model \"other-model\"; \
         `slopmax status` lists accounts and the models they serve"
    );
}

#[tokio::test]
async fn codex_streams_that_open_overloaded_move_on_without_benching() {
    let h = harness(
        |_| {
            vec![
                oauth(ProviderId::Codex, "a", "tok-overloaded", "refresh-a", 1000),
                oauth(ProviderId::Codex, "b", "tok-ok", "refresh-b", 1001),
            ]
        },
        false,
    )
    .await;
    let (status, body) = post(
        &h,
        "/codex/responses",
        r#"{"model":"gpt-6-sol","input":[],"stream":true}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("response.completed"), "{body}");
    assert!(!body.contains("server_is_overloaded"));
    let now = Timestamp::now();
    let first = h.app.pool.state(&h.ids[0]);
    assert!(first.throttled_until.is_some_and(|until| until > now));
    assert!(!first.is_blocked(now));
}

#[tokio::test]
async fn requests_without_a_model_are_turned_away() {
    let h = harness(
        |upstream| vec![endpoint(&format!("{upstream}/local/v1"), 1000)],
        false,
    )
    .await;
    let (status, body) = post(&h, "/v1/chat/completions", r#"{"messages":[]}"#).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("the request names no model"), "{body}");
    assert!(h.seen("/local/v1/chat/completions").is_empty());
}

#[tokio::test]
async fn claude_paths_refuse_other_clients_before_routing() {
    let h = harness(
        |_| vec![oauth(ProviderId::Claude, "a", "tok-ok", "refresh-a", 1000)],
        false,
    )
    .await;
    // A path routed by where it goes rather than by model.
    let (status, body) = claude(&h, "/claude/v1/messages/count_tokens", "curl/8.7.1").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body.contains("to Claude Code only"), "{body}");
    assert!(body.contains("this request came from curl/8.7.1"), "{body}");
    assert!(h.seen("/v1/messages/count_tokens").is_empty());
}

#[tokio::test]
async fn a_sign_in_another_process_found_revoked_is_neither_refreshed_nor_tried() {
    let h = harness(
        |_| {
            let mut due = oauth(ProviderId::Claude, "a", "tok-due", "refresh-good", 1000);
            due.tokens.expires_at = Some(Timestamp::now() + SignedDuration::from_secs(30));
            vec![
                due,
                oauth(ProviderId::Claude, "b", "tok-ok", "refresh-b", 1001),
            ]
        },
        true,
    )
    .await;
    // Another process's refresh was refused, and it marked the stored copy;
    // this proxy was not told and holds the account as it was.
    h.app
        .store
        .update(&h.ids[0], |a| {
            a.auth_error = Some("refresh token revoked".into())
        })
        .unwrap();
    let (status, body) = claude_code(&h).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(h.seen("/v1/oauth/token").is_empty(), "no refresh was sent");
    let tried: Vec<String> = h
        .seen("/v1/messages")
        .into_iter()
        .map(|s| s.authorization)
        .collect();
    assert_eq!(tried, ["Bearer tok-ok"]);
    assert!(h.app.pool.account(&h.ids[0]).unwrap().auth_error.is_some());
}

const GROK_BODY: &str = r#"{"model":"grok-4.7","input":[{"type":"message","role":"user","content":"hi"}],"store":false,"stream":true,"prompt_cache_key":"sess-1"}"#;

/// A request as Grok Build sends it through slopmax.
async fn grok_build(
    h: &Harness,
    method: Method,
    path: &str,
    user_agent: &str,
) -> (StatusCode, String) {
    let client = Client::builder().build();
    let url = format!("{}/grok/v1{path}", h.proxy);
    let request = match method {
        Method::GET => client.get(url),
        _ => client.post(url).body(GROK_BODY),
    };
    let response = request
        .header("authorization", format!("Bearer {KEY}"))
        .header("user-agent", user_agent)
        .header("x-xai-token-auth", "xai-grok-cli")
        .header("x-grok-conv-group-id", "group-1")
        .header("content-type", "application/json")
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.text().await.unwrap())
}

const GROK_BUILD: &str = "grok-shell/1.0.77 (linux; x86_64)";

fn unzstd(bytes: &[u8]) -> Vec<u8> {
    use std::io::Read;
    let mut out = Vec::new();
    ruzstd::decoding::StreamingDecoder::new(bytes)
        .unwrap()
        .read_to_end(&mut out)
        .unwrap();
    out
}

/// A Grok Build request with its body zstd-compressed, as Grok Build sends
/// its model turns once xAI's settings say the API takes them so.
async fn grok_build_compressed(h: &Harness, body: &str) -> (StatusCode, String, Vec<u8>) {
    let zstd = ruzstd::encoding::compress_to_vec(
        body.as_bytes(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    let response = Client::builder()
        .build()
        .post(format!("{}/grok/v1/responses", h.proxy))
        .header("authorization", format!("Bearer {KEY}"))
        .header("user-agent", GROK_BUILD)
        .header("x-grok-conv-group-id", "group-1")
        .header("content-type", "application/json")
        .header("content-encoding", "zstd")
        .body(zstd.clone())
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.text().await.unwrap(), zstd)
}

#[tokio::test]
async fn compressed_grok_build_turns_are_read_and_sent_on_as_they_came() {
    let h = harness(
        |_| vec![oauth(ProviderId::Grok, "ok", "grok-ok", "r", 1000)],
        false,
    )
    .await;
    let (status, body, zstd) = grok_build_compressed(&h, GROK_BODY).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let sent = h.seen("/v1/responses").pop().unwrap();
    assert_eq!(sent.content_encoding, "zstd");
    assert_eq!(sent.body, zstd, "the body goes on byte for byte");
    // The ledger knows the model, so the request is named and priced.
    let usage = h.dir.join("usage");
    let mut entries = Vec::new();
    for _ in 0..50 {
        entries = ledger::read(&usage, Timestamp::UNIX_EPOCH);
        if !entries.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let entry = entries.first().expect("the turn is recorded");
    assert_eq!(entry.model.as_deref(), Some("grok-4.7"));
    assert_eq!(entry.agent.as_deref(), Some("grok"));
    assert_eq!(entry.session.as_deref(), Some("group-1"));
}

#[tokio::test]
async fn a_compressed_body_slopmax_edits_goes_on_plain() {
    let h = harness(
        |_| vec![oauth(ProviderId::Grok, "ok", "grok-sealed", "r", 1000)],
        false,
    )
    .await;
    let sealed = r#"{"model":"grok-4.7","input":[{"type":"reasoning","encrypted_content":"from-another-account","summary":[]},{"type":"message","role":"user","content":"hi"}],"stream":true}"#;
    let (status, body, zstd) = grok_build_compressed(&h, sealed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tried = h.seen("/v1/responses");
    assert_eq!(tried.len(), 2, "refused once, then sent without the state");
    assert_eq!(
        (tried[0].content_encoding.as_str(), &tried[0].body[..]),
        ("zstd", &zstd[..])
    );
    assert_eq!(
        tried[1].content_encoding, "",
        "an edited body is plain JSON"
    );
    let resent: Value = serde_json::from_slice(&tried[1].body).unwrap();
    assert_eq!(resent["model"], "grok-4.7");
    assert!(resent["input"][0].get("encrypted_content").is_none());
}

#[tokio::test]
async fn reasoning_a_responses_endpoint_cannot_read_is_left_out() {
    let h = harness(
        |upstream| {
            let mut relay = endpoint(&format!("{upstream}/relay/v1"), 1000);
            let endpoint = relay.endpoint.as_mut().unwrap();
            endpoint.dialect = Dialect::Responses;
            endpoint.models = vec!["relay-model".into()];
            vec![relay]
        },
        false,
    )
    .await;
    let sealed = r#"{"model":"relay-model","input":[{"type":"reasoning","encrypted_content":"from-another-key","summary":[]},{"type":"message","role":"user","content":"hi"}],"stream":true}"#;
    let (status, body) = post(&h, "/v1/responses", sealed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("response.completed"), "{body}");
    let tried = h.seen("/relay/v1/responses");
    assert_eq!(tried.len(), 2, "refused once, then sent without the state");
    let resent: Value = serde_json::from_slice(&tried[1].body).unwrap();
    assert!(resent["input"][0].get("encrypted_content").is_none());
    assert_eq!(resent["input"][1]["content"], "hi");
    // The request's fault, not the key's.
    assert!(h.app.pool.state(&h.ids[0]).last_error.is_none());
}

#[tokio::test]
async fn grok_build_recovers_from_a_credit_refusal_when_the_balance_increases() {
    let h = harness(
        |_| vec![oauth(ProviderId::Grok, "paid", "grok-prepaid", "r", 1000)],
        false,
    )
    .await;
    let id = &h.ids[0];
    slopmax_daemon::poll_all(&h.app, true).await;
    let state = h.app.pool.state(id);
    assert!(state.limits.included_exhausted(Timestamp::now()));
    assert!(!state.is_blocked(Timestamp::now()));

    // The remaining cent cannot cover the turn. The same balance on
    // the next poll must not undo the provider's refusal.
    for _ in 0..2 {
        let (status, body) = grok_build(&h, Method::POST, "/responses", GROK_BUILD).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
        assert_eq!(h.seen("/v1/responses").len(), 1);
        assert!(h.app.pool.state(id).is_blocked(Timestamp::now()));
        slopmax_daemon::poll_all(&h.app, true).await;
    }

    let state = h.app.pool.state(id);
    assert!(state.limits.included_exhausted(Timestamp::now()));
    assert_eq!(state.limits.usage_credits.unwrap().balance, Some(250.01));
    let (status, body) = grok_build(&h, Method::POST, "/responses", GROK_BUILD).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("response.completed"));
    assert_eq!(h.seen("/v1/responses").len(), 2);
}

#[tokio::test]
async fn grok_build_moves_past_a_spent_supergrok_account() {
    let h = harness(
        |_| {
            vec![
                oauth(ProviderId::Grok, "spent", "grok-spent", "r1", 1000),
                oauth(ProviderId::Grok, "ok", "grok-ok", "r2", 2000),
            ]
        },
        false,
    )
    .await;
    let (status, body) = grok_build(&h, Method::POST, "/responses", GROK_BUILD).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("response.completed"));
    let tried: Vec<(String, String)> = h
        .seen("/v1/responses")
        .into_iter()
        .map(|s| (s.authorization, s.token_auth))
        .collect();
    assert_eq!(
        tried,
        [
            ("Bearer grok-spent".into(), "xai-grok-cli".into()),
            ("Bearer grok-ok".into(), "xai-grok-cli".into()),
        ]
    );

    // The session stays on the account that served it, and the spent one
    // sits out.
    let (status, _) = grok_build(&h, Method::POST, "/responses", GROK_BUILD).await;
    assert_eq!(status, StatusCode::OK);
    let last = h.seen("/v1/responses").pop().unwrap();
    assert_eq!(last.authorization, "Bearer grok-ok");
    assert_eq!(h.seen("/v1/responses").len(), 3);

    // Grok Build's housekeeping reaches the proxy with an account's token.
    let (status, body) = grok_build(&h, Method::GET, "/settings", GROK_BUILD).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("SuperGrok"));
}

#[tokio::test]
async fn grok_build_driven_by_an_editor_is_still_grok_build() {
    let h = harness(
        |_| vec![oauth(ProviderId::Grok, "ok", "grok-ok", "r", 1000)],
        false,
    )
    .await;
    // How T3 Code's requests through Grok Build's ACP agent name themselves.
    let acp = "grok-code-extension/1.0.77 grok-shell/1.0.77 (linux; x86_64)";
    let (status, body) = grok_build(&h, Method::POST, "/responses", acp).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        h.seen("/v1/responses").pop().unwrap().authorization,
        "Bearer grok-ok"
    );
}

#[tokio::test]
async fn supergrok_accounts_serve_grok_build_alone() {
    let h = harness(
        |_| vec![oauth(ProviderId::Grok, "ok", "grok-ok", "r", 1000)],
        false,
    )
    .await;
    for path in ["/responses", "/settings"] {
        let method = if path == "/settings" {
            Method::GET
        } else {
            Method::POST
        };
        let (status, body) = grok_build(&h, method, path, "codex_exec/0.169.0").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
        assert!(body.contains("Grok accounts to Grok Build only"), "{body}");
    }
    // Asked for by model on a plain /v1 path, as another client would.
    let (status, body) = post(&h, "/v1/responses", GROK_BODY).await;
    assert!(status.is_client_error(), "{status}: {body}");
    assert!(h.seen("/v1/responses").is_empty());
}
