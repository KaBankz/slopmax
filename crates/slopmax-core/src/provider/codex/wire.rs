//! Codex upstream adaptation.
//!
//! Codex requests go to the ChatGPT backend with the account's bearer token
//! and workspace id. Encrypted reasoning in the conversation is bound to the
//! account that produced it, so it is dropped when a session changes
//! accounts; the readable summaries stay.

use http::header::{ACCEPT_ENCODING, AUTHORIZATION};
use http::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;

const CHATGPT_ACCOUNT_ID: HeaderName = HeaderName::from_static("chatgpt-account-id");

/// Headers for the upstream request, with the account's `Authorization`
/// value ([`Account::bearer`]) and workspace id. `moved` drops the per-turn
/// routing token, which belongs to the previous account's backend session.
///
/// [`Account::bearer`]: crate::account::Account::bearer
pub fn upstream_headers(
    client: &HeaderMap,
    bearer: Option<HeaderValue>,
    account_id: Option<HeaderValue>,
    moved: bool,
) -> HeaderMap {
    let mut headers = crate::net::headers::forwardable(client);
    if let Some(bearer) = bearer {
        headers.insert(AUTHORIZATION, bearer);
    }
    if let Some(id) = account_id {
        headers.insert(CHATGPT_ACCOUNT_ID, id);
    }
    if moved {
        headers.remove("x-codex-turn-state");
    }
    // Uncompressed streams can be read for usage and in-stream refusals.
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    // Custom providers omit the `version` header the built-in one sends; the
    // backend gates some models on client version.
    if !headers.contains_key("version")
        && let Some(version) = client_version(client)
    {
        insert(&mut headers, "version", &version);
    }
    headers
}

/// Whether a request comes from Codex. Codex names itself in its user
/// agent (`codex_exec/…`, `codex_cli_rs/…`, `Codex Desktop/…`,
/// `@agentclientprotocol/codex-acp/…`) unless the app driving it renames
/// it: T3 Code starts it as `T3 Code/…`. Every model request it makes, over
/// HTTP or a socket, carries its window id either way.
pub fn from_codex(headers: &HeaderMap) -> bool {
    headers.contains_key("x-codex-window-id")
        || headers.contains_key("x-codex-turn-metadata")
        || product(headers).is_some_and(|(name, _)| {
            // An npm package's name keeps its scope: `@scope/codex-acp`.
            let name = name.rsplit('/').next().unwrap_or(name);
            name.to_ascii_lowercase().starts_with("codex")
        })
}

fn user_agent(headers: &HeaderMap) -> Option<&str> {
    headers.get("user-agent")?.to_str().ok()
}

/// The user agent's product name and what follows it, split at the slash
/// before the version: the name may hold one too
/// (`@agentclientprotocol/codex-acp/0.166.0`).
fn product(headers: &HeaderMap) -> Option<(&str, &str)> {
    let agent = user_agent(headers)?;
    let at = agent
        .match_indices('/')
        .map(|(at, _)| at)
        .find(|&at| agent[at + 1..].starts_with(|c: char| c.is_ascii_digit()))
        .or_else(|| agent.find('/'))?;
    Some((&agent[..at], &agent[at + 1..]))
}

/// `0.159.3` from Codex's user agent, `codex_exec/0.159.3 (Linux; x86_64) …`
/// or under another app's name, `T3 Code/0.169.0 (Mac OS 26.1; arm64) …`.
pub fn client_version(headers: &HeaderMap) -> Option<String> {
    if !from_codex(headers) {
        return None;
    }
    let (_, rest) = product(headers)?;
    let version: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    (version.split('.').count() == 3).then_some(version)
}

fn insert(headers: &mut HeaderMap, name: &'static str, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        headers.insert(HeaderName::from_static(name), value);
    }
}

/// Removes state bound to another account: `encrypted_content` on
/// reasoning items and on replayed output (Codex's output token replay seals
/// messages and tool calls too, beside their readable content), and any
/// `previous_response_id`. A compaction item is nothing but its sealed
/// summary, so it is left as it is. Returns `None` when the body carries none.
pub fn strip_account_state(body: &[u8]) -> Option<Vec<u8>> {
    if !may_carry_account_state(body) {
        return None;
    }
    let mut json: Value = serde_json::from_slice(body).ok()?;
    strip_account_state_in(&mut json).then(|| serde_json::to_vec(&json).expect("values serialize"))
}

/// Whether `body` may carry state bound to an account: a search of its
/// bytes, so a body with none, as most are, is never parsed. A body with a
/// `\u` escape anywhere may spell a key that way, so it is parsed too.
pub fn may_carry_account_state(body: &[u8]) -> bool {
    memchr::memmem::find(body, b"\"previous_response_id\"").is_some()
        || memchr::memmem::find(body, b"\"encrypted_content\"").is_some()
        || memchr::memmem::find(body, b"\\u").is_some()
}

/// [`strip_account_state`] on a body already parsed: whether it changed.
pub fn strip_account_state_in(json: &mut Value) -> bool {
    let mut changed = json
        .as_object_mut()
        .and_then(|o| o.remove("previous_response_id"))
        .is_some();
    if let Some(items) = json.get_mut("input").and_then(Value::as_array_mut) {
        for item in items {
            let summary = matches!(
                item.get("type").and_then(Value::as_str),
                Some("compaction" | "context_compaction")
            );
            if let Some(fields) = item.as_object_mut().filter(|_| !summary) {
                changed |= fields.remove("encrypted_content").is_some();
            }
        }
    }
    changed
}

/// Names the phase of each assistant message in a conversation slopmax
/// translated, as Codex names its own: text the model went on from, to a
/// call, its reasoning or more text, was commentary, and text that ended
/// its turn was the final answer. GPT models are trained on history that
/// says which is which and answer worse when it doesn't.
pub fn mark_phases(body: &mut Value) {
    let Some(items) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    let assistant = |item: &Value| {
        item.get("type").and_then(Value::as_str) == Some("message")
            && item.get("role").and_then(Value::as_str) == Some("assistant")
    };
    for at in 0..items.len() {
        if !assistant(&items[at]) {
            continue;
        }
        let ended = items.get(at + 1).is_none_or(|next| {
            next.get("type").and_then(Value::as_str) == Some("message") && !assistant(next)
        });
        let phase = if ended { "final_answer" } else { "commentary" };
        if let Some(fields) = items[at].as_object_mut() {
            fields.entry("phase").or_insert_with(|| phase.into());
        }
    }
}

/// Whether a 403 refuses the session rather than the account: a cyber
/// access program (`x-codex-cyber-access-program: daybreak_red`) needs a
/// stronger sign-in than the session has. Set aside for it, the account,
/// and each the request then went on to, would turn away every other
/// session for half an hour, for what one session asked for.
pub fn refuses_session(body: &[u8]) -> bool {
    const CODE: &str = "daybreak_red_strong_session_required";
    let Ok(body) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    ["/error/code", "/code", "/detail/code"]
        .into_iter()
        .any(|at| body.pointer(at).and_then(Value::as_str) == Some(CODE))
}

/// Whether a 400 says the request carried state minted by another account.
/// xAI says it flat: `{"code":"invalid-argument","error":"Could not
/// decrypt the provided encrypted_content ..."}`.
pub fn rejects_account_state(body: &[u8]) -> bool {
    let text = String::from_utf8_lossy(body).to_ascii_lowercase();
    text.contains("encrypted content")
        || text.contains("invalid_encrypted_content")
        || text.contains("could not decrypt the provided encrypted_content")
        || text.contains("not issued to this caller")
        || (text.contains("item with id") && text.contains("not found"))
}

/// The model a refusal says the account's plan doesn't offer Codex:
/// `{"detail": "The 'gpt-6-sol' model is not supported when using Codex
/// with a ChatGPT account."}`. Plans differ in the models they offer, so
/// another account may serve it.
pub fn unoffered(body: &[u8]) -> Option<String> {
    unoffered_in(&serde_json::from_slice(body).ok()?)
}

/// [`unoffered`] for a body or error already read: the sentence as its
/// `detail`, its error's `message`, or its own `message`.
pub fn unoffered_in(error: &Value) -> Option<String> {
    let message = error
        .get("detail")
        .or_else(|| error.pointer("/error/message"))
        .or_else(|| error.get("message"))?
        .as_str()?
        .trim();
    // The sentence must be the whole message.
    const HEAD: &str = "the '";
    const TAIL: &str = "' model is not supported when using codex with a chatgpt account.";
    let rest = message
        .get(..HEAD.len())
        .filter(|head| head.eq_ignore_ascii_case(HEAD))
        .map(|_| &message[HEAD.len()..])?;
    let (model, tail) = rest.split_at(rest.find('\'')?);
    let tail = tail.split_whitespace().collect::<Vec<_>>().join(" ");
    (!model.is_empty() && tail.eq_ignore_ascii_case(TAIL)).then(|| model.to_owned())
}

/// Whether a 5xx body is really a spent quota (the backend sometimes
/// reports an exhausted window as a 502).
pub fn reports_usage_limit(body: &[u8]) -> bool {
    let text = String::from_utf8_lossy(body).to_ascii_lowercase();
    text.contains("usage_limit_reached") || text.contains("usage limit has been reached")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.insert(*k, HeaderValue::from_static(v));
        }
        map
    }

    #[test]
    fn a_strong_session_refusal_is_the_sessions() {
        let code = "daybreak_red_strong_session_required";
        for body in [
            format!(r#"{{"error":{{"code":"{code}","message":"x"}}}}"#),
            format!(r#"{{"code":"{code}"}}"#),
            format!(r#"{{"detail":{{"code":"{code}"}}}}"#),
        ] {
            assert!(refuses_session(body.as_bytes()), "{body}");
        }
        assert!(!refuses_session(
            br#"{"error":{"code":"account_deactivated"}}"#
        ));
        assert!(!refuses_session(b"forbidden"));
    }

    #[test]
    fn translated_history_names_assistant_phases() {
        let text = |role: &str, text: &str| {
            serde_json::json!({"type": "message", "role": role,
                "content": [{"type": "output_text", "text": text}]})
        };
        let mut body = serde_json::json!({"input": [
            text("user", "Fix the test"),
            text("assistant", "Reading it first."),
            {"type": "function_call", "call_id": "c1", "name": "Read", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "c1", "output": "..."},
            text("assistant", "Fixed."),
            text("user", "Thanks. Now the docs"),
            text("assistant", "Looking."),
            text("assistant", "Before I"),
            {"type": "reasoning", "summary": [], "encrypted_content": "sealed"},
            {"type": "custom_tool_call", "call_id": "c2", "name": "apply_patch", "input": "..."},
            {"type": "custom_tool_call_output", "call_id": "c2", "output": "ok"},
            {"type": "message", "role": "assistant", "phase": "commentary",
                "content": [{"type": "output_text", "text": "Done."}]},
        ]});
        mark_phases(&mut body);
        let phases: Vec<Option<&str>> = body["input"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item.get("phase").and_then(Value::as_str))
            .collect();
        assert_eq!(
            phases,
            [
                None,
                Some("commentary"),
                None,
                None,
                Some("final_answer"),
                None,
                Some("commentary"),
                Some("commentary"),
                None,
                None,
                None,
                // A phase the client named stays.
                Some("commentary"),
            ]
        );
        let mut empty = serde_json::json!({"model": "gpt-6.2-sol"});
        mark_phases(&mut empty);
        assert_eq!(empty, serde_json::json!({"model": "gpt-6.2-sol"}));
    }

    #[test]
    fn codex_is_known_under_any_name() {
        for agent in [
            "codex_exec/0.169.0 (Linux; x86_64) unknown",
            "codex_cli_rs/0.169.0 (Mac OS 26.1; arm64) ghostty",
            "Codex Desktop/0.169.0 (Mac OS 26.1; arm64) unknown",
        ] {
            let request = headers(&[("user-agent", agent)]);
            assert!(from_codex(&request), "{agent}");
            assert_eq!(client_version(&request).as_deref(), Some("0.169.0"));
        }
        // T3 Code drives `codex app-server` under its own name.
        let t3 = headers(&[
            (
                "user-agent",
                "T3 Code/0.169.0 (Mac OS 26.1; arm64) unknown (t3-code; 0.1.10)",
            ),
            (
                "x-codex-window-id",
                "019a7c2e-0000-7000-8000-000000000000:0",
            ),
        ]);
        assert!(from_codex(&t3));
        assert_eq!(client_version(&t3).as_deref(), Some("0.169.0"));
        // Zed's ACP adapter runs Codex under its npm package's name.
        let acp = headers(&[(
            "user-agent",
            "@agentclientprotocol/codex-acp/0.166.0 (Mac OS 27.2.0; arm64) unknown (@agentclientprotocol/codex-acp; 2.6.0)",
        )]);
        assert!(from_codex(&acp));
        assert_eq!(client_version(&acp).as_deref(), Some("0.166.0"));
        let bare = headers(&[("user-agent", "codex_exec/0.169.0 wrapper/2.0")]);
        assert!(from_codex(&bare));
        assert_eq!(client_version(&bare).as_deref(), Some("0.169.0"));
        // Another client's version is not taken for Codex's.
        let other = headers(&[("user-agent", "OpenAI/Python 2.4.0")]);
        assert!(!from_codex(&other));
        assert_eq!(client_version(&other), None);
        assert!(!from_codex(&HeaderMap::new()));
    }

    #[test]
    fn upstream_headers_swap_credentials_and_add_version() {
        let client = headers(&[
            ("authorization", "Bearer sm-local"),
            (
                "user-agent",
                "codex_exec/0.159.3 (Amazon Linux; x86_64) unknown (codex_exec; 0.159.3)",
            ),
            ("x-codex-turn-state", "sticky"),
            ("session-id", "s"),
            ("host", "127.0.0.1:7567"),
        ]);
        let bearer = HeaderValue::from_static("Bearer tok");
        let out = upstream_headers(
            &client,
            Some(bearer),
            Some(HeaderValue::from_static("ws-1")),
            true,
        );
        assert_eq!(out["authorization"], "Bearer tok");
        assert_eq!(out["chatgpt-account-id"], "ws-1");
        assert_eq!(out["version"], "0.159.3");
        assert_eq!(out["session-id"], "s");
        assert!(!out.contains_key("x-codex-turn-state"));
        assert!(!out.contains_key("host"));
        assert_eq!(out["accept-encoding"], "identity");
    }

    #[test]
    fn strips_encrypted_reasoning_but_keeps_summaries() {
        let body = br#"{"model":"m","input":[{"type":"reasoning","summary":[{"type":"summary_text","text":"s"}],"encrypted_content":"gAAA"},{"type":"message","role":"user","content":[]}],"stream":true}"#;
        let out: Value = serde_json::from_slice(&strip_account_state(body).unwrap()).unwrap();
        assert!(out["input"][0].get("encrypted_content").is_none());
        assert_eq!(out["input"][0]["summary"][0]["text"], "s");
        // Key order is preserved for the backend's routing fields.
        let keys: Vec<&str> = out
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["model", "input", "stream"]);
        assert!(strip_account_state(br#"{"input":[]}"#).is_none());
        // Only the include list names it: nothing to strip, nothing parsed.
        let asks = br#"{"include":["reasoning.encrypted_content"],"input":[]}"#;
        assert!(!may_carry_account_state(asks));
        assert!(may_carry_account_state(br#"{"previous_response_id":"r"}"#));
        // A key spelled with an escape is still found and stripped.
        let escaped = br#"{"previous\u005fresponse_id":"r","input":[]}"#;
        assert!(may_carry_account_state(escaped));
        assert_eq!(strip_account_state(escaped).unwrap(), br#"{"input":[]}"#);
    }

    #[test]
    fn strips_replayed_output_but_keeps_compactions() {
        let body = br#"{"input":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"hi"}],"encrypted_content":"gAAA"},{"type":"function_call","name":"shell","arguments":"{}","call_id":"c1","encrypted_content":"gBBB"},{"type":"compaction","encrypted_content":"gCCC"}]}"#;
        let out: Value = serde_json::from_slice(&strip_account_state(body).unwrap()).unwrap();
        assert!(out["input"][0].get("encrypted_content").is_none());
        assert_eq!(out["input"][0]["content"][0]["text"], "hi");
        assert!(out["input"][1].get("encrypted_content").is_none());
        assert_eq!(out["input"][1]["call_id"], "c1");
        assert_eq!(out["input"][2]["encrypted_content"], "gCCC");
    }

    #[test]
    fn recognizes_account_state_rejections() {
        assert!(rejects_account_state(
            br#"{"error":{"code":"invalid_encrypted_content"}}"#
        ));
        assert!(rejects_account_state(
            b"reasoning `encrypted_content` was not issued to this caller"
        ));
        assert!(rejects_account_state(b"Item with id 'rs_123' not found."));
        assert!(!rejects_account_state(
            br#"{"error":{"code":"context_length_exceeded"}}"#
        ));
    }

    #[test]
    fn reads_the_model_a_plan_does_not_offer() {
        let said = |body: &str| unoffered(body.as_bytes());
        let sol = Some("gpt-6-sol".to_owned());
        assert_eq!(
            said(
                r#"{"detail":"The 'gpt-6-sol' model is not supported when using Codex with a ChatGPT account."}"#
            ),
            sol
        );
        // As an error's message, in other spacing and case.
        assert_eq!(
            said(
                r#"{"error":{"type":"invalid_request_error","message":" the 'gpt-6-sol' model is not  supported when using codex with a ChatGPT account. "}}"#
            ),
            sol
        );
        // Only the whole sentence: a bad request is not a plan's limit.
        for body in [
            r#"{"detail":"The 'gpt-6-sol' model is not supported when using Codex with a ChatGPT account. Try gpt-6-luna."}"#,
            r#"{"detail":"Unsupported parameter: The 'gpt-6-sol' model is not supported when using Codex with a ChatGPT account."}"#,
            r#"{"detail":"The '' model is not supported when using Codex with a ChatGPT account."}"#,
            r#"{"detail":"The 'gpt-6-sol' model does not exist"}"#,
            r#"{"error":{"code":"context_length_exceeded"}}"#,
            "The 'gpt-6-sol' model is not supported when using Codex with a ChatGPT account.",
        ] {
            assert_eq!(said(body), None, "{body}");
        }
    }
}
