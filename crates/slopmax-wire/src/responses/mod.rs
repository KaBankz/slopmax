//! OpenAI Responses.

pub mod compaction;
pub mod events;
pub mod reply;
pub mod request;

pub use request::freeform_schema;

use serde_json::{Value, json};

use super::{Opening, Outcome};
use slopmax_common::time::Timestamp;

pub fn error(kind: &str, message: &str) -> Value {
    json!({ "error": { "type": kind, "message": message } })
}

/// A request past the model's context window, as OpenAI says it, so Codex
/// compacts its history instead of failing the turn.
pub fn context_exceeded(message: &str) -> Value {
    json!({ "error": {
        "type": "invalid_request_error",
        "code": crate::CONTEXT_EXCEEDED,
        "message": message,
    } })
}

/// Codex shows `usage_limit_reached` as its usage-limit message and waits
/// until `resets_at`.
pub fn limit_reached(
    message: &str,
    until: Timestamp,
    now: Timestamp,
) -> (Value, Vec<(&'static str, String)>) {
    let body = json!({ "error": {
        "type": "usage_limit_reached",
        "message": message,
        "resets_at": until.as_second(),
        "resets_in_seconds": until.duration_since(now).as_secs().max(1),
    } });
    (body, Vec::new())
}

/// Whether an event of `kind` says only that the response is under way:
/// lifecycle events, and the metadata notices and heartbeats ChatGPT can
/// send before a refusal. None of them shows the agent anything.
pub fn quiet(kind: &[u8]) -> bool {
    matches!(
        kind,
        b"response.created"
            | b"response.in_progress"
            | b"response.queued"
            | b"response.metadata"
            | b"response.heartbeat"
    )
}

/// Quiet events say nothing yet; a failure coded as a spent quota or
/// throttling is the account's, anything else (context length, policy) is
/// the request's and goes to the agent.
pub fn opening(event: &Value) -> Opening {
    match event.get("type").and_then(Value::as_str) {
        Some(kind) if quiet(kind.as_bytes()) => Opening::Wait,
        Some("response.failed" | "error") => {
            if failure_codes(event).any(spent) {
                Opening::Refused { exhausted: true }
            } else if failure_codes(event).any(throttled) {
                Opening::Refused { exhausted: false }
            } else {
                Opening::Content
            }
        }
        _ => Opening::Content,
    }
}

/// A failure code or type that means the account's quota or credit is
/// spent. ChatGPT says a spent Subscription Sharing limit with type
/// `invalid_request_error` and the code
/// `subscription_sharing_usage_limit_exceeded`: the whole account's, not
/// the request's.
pub fn spent(code: &str) -> bool {
    matches!(
        code,
        "usage_limit_reached"
            | "usage_limit_exceeded"
            | "usage_not_included"
            | "insufficient_quota"
            | "credit_balance_exhausted"
            | "subscription_sharing_usage_limit_exceeded"
    )
}

/// A failure code that throttles the account for a while: "Codex is at
/// capacity", overload, rate limits.
pub fn throttled(code: &str) -> bool {
    matches!(
        code,
        "turn_rate_limit_exceeded" | "server_is_overloaded" | "slow_down" | "rate_limit_exceeded"
    )
}

fn count(usage: &Value, outcome: &mut Outcome) {
    let number = |path: &str| usage.pointer(path).and_then(Value::as_u64).unwrap_or(0);
    let cached = number("/input_tokens_details/cached_tokens");
    let total = &mut outcome.usage;
    // Cached tokens are counted inside input_tokens.
    total.input_tokens = number("/input_tokens").saturating_sub(cached);
    total.cache_read_tokens = cached;
    total.output_tokens = number("/output_tokens");
}

/// A failure's `code` and `type`. Both count: OpenAI sends a spent
/// credit balance as `{"type":"insufficient_quota","code":"credit_balance_exhausted"}`.
fn failure_codes(event: &Value) -> impl Iterator<Item = &str> {
    let error = event
        .pointer("/response/error")
        .or_else(|| event.get("error"));
    ["code", "type"]
        .into_iter()
        .filter_map(move |key| error?.get(key)?.as_str())
}

/// The fields of a stream event [`observe`] reads, borrowed.
#[derive(serde::Deserialize)]
struct Event<'a> {
    #[serde(rename = "type", borrow)]
    kind: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    response: Option<Response<'a>>,
    #[serde(borrow)]
    error: Option<Failure<'a>>,
}

#[derive(serde::Deserialize)]
struct Response<'a> {
    usage: Option<Counts>,
    #[serde(borrow)]
    error: Option<Failure<'a>>,
}

#[derive(serde::Deserialize)]
struct Counts {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    input_tokens_details: Option<Details>,
}

#[derive(serde::Deserialize)]
struct Details {
    cached_tokens: Option<u64>,
}

#[derive(serde::Deserialize)]
struct Failure<'a> {
    #[serde(borrow)]
    code: Option<std::borrow::Cow<'a, str>>,
    #[serde(rename = "type", borrow)]
    kind: Option<std::borrow::Cow<'a, str>>,
}

/// [`observe`] on a stream event's raw JSON, without building a value.
/// `false` when the event has another shape, for [`observe`] to read.
pub fn observe_raw(data: &[u8], outcome: &mut Outcome) -> bool {
    let Ok(event) = serde_json::from_slice::<Event>(data) else {
        return false;
    };
    match &*event.kind {
        "response.completed" | "response.incomplete" | "response.done" => {
            if let Some(usage) = event.response.and_then(|r| r.usage) {
                let cached = usage
                    .input_tokens_details
                    .and_then(|d| d.cached_tokens)
                    .unwrap_or(0);
                let total = &mut outcome.usage;
                // Cached tokens are counted inside input_tokens.
                total.input_tokens = usage.input_tokens.unwrap_or(0).saturating_sub(cached);
                total.cache_read_tokens = cached;
                total.output_tokens = usage.output_tokens.unwrap_or(0);
            }
        }
        "response.failed" | "error" => {
            let failure = event.response.and_then(|r| r.error).or(event.error);
            outcome.exhausted |=
                failure.is_some_and(|f| [f.code, f.kind].iter().flatten().any(|code| spent(code)));
        }
        _ => {}
    }
    true
}

/// The final `response.*` event carries usage (as does a whole `response`
/// object from a non-streaming request); a failure coded as a spent quota
/// means it ran out mid-stream.
pub fn observe(event: &Value, outcome: &mut Outcome) {
    if event.get("object").and_then(Value::as_str) == Some("response") {
        if let Some(usage) = event.get("usage") {
            count(usage, outcome);
        }
        return;
    }
    match event.get("type").and_then(Value::as_str) {
        Some("response.completed" | "response.incomplete" | "response.done") => {
            if let Some(usage) = event.pointer("/response/usage") {
                count(usage, outcome);
            }
        }
        Some("response.failed" | "error") => {
            outcome.exhausted |= failure_codes(event).any(spent);
        }
        _ => {}
    }
}
