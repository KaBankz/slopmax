//! Proxy bugs fixed so far, restated as the general rule each broke and
//! checked over generated inputs. Each property names its fix's commit.

use std::collections::VecDeque;
use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::Bytes;
use http::Method;
use http_body_util::BodyExt;
use hyper::body::{Body, Frame};
use proptest::prelude::*;
use serde_json::json;

use super::start::{Start, hold};
use crate::account::{Account, Tokens};
use crate::limits::Refusal;
use crate::provider::ProviderId;
use crate::time::{SignedDuration, Timestamp};
use crate::wire::Dialect;

/// An upstream body that gives `chunks` and then, maybe, breaks off.
struct Chunks(VecDeque<Result<Bytes, std::io::Error>>);

impl Body for Chunks {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        Poll::Ready(self.0.pop_front().map(|r| r.map(Frame::data)))
    }
}

/// Failure codes a Codex stream may open with: the account's (spent or
/// throttled) and the request's.
const CODES: [&str; 9] = [
    "usage_limit_reached",
    "insufficient_quota",
    "credit_balance_exhausted",
    "subscription_sharing_usage_limit_exceeded",
    "server_is_overloaded",
    "turn_rate_limit_exceeded",
    "context_length_exceeded",
    "invalid_prompt",
    "server_error",
];

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
}

/// `s` as the dashboard's `encodeURIComponent` writes it.
fn uri_component(s: &str) -> String {
    let mut out = String::new();
    for byte in s.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

proptest! {
    /// 823edf1: with every account limited, T3 Code reads when Claude Code
    /// can serve again from the error's `(reset after 2h 5m 12s)`, and
    /// slopmax's said no such thing. The wait it writes reads back as the
    /// wait, to the second.
    #[test]
    fn the_wait_in_a_limit_message_reads_back(secs in 1i64..100 * 86_400) {
        let said = super::forward::reset_after(secs);
        let mut total = 0;
        let mut last_unit = 0;
        for part in said.split(' ') {
            let (n, unit) = part.split_at(part.len() - 1);
            let n: i64 = n.parse().map_err(|_| TestCaseError::fail(format!("{said:?}")))?;
            prop_assert!(n > 0, "{:?}", said);
            let (scale, rank) = match unit {
                "h" => (3_600, 1),
                "m" => (60, 2),
                "s" => (1, 3),
                _ => return Err(TestCaseError::fail(format!("{said:?}"))),
            };
            prop_assert!(rank > last_unit, "{:?}", said);
            last_unit = rank;
            total += n * scale;
        }
        prop_assert_eq!(total, secs);
    }

    /// 1384cf5: a body naming `model` twice was checked by its first and
    /// could mean the second to the provider, past a key held to some
    /// models. Every top-level `model` key counts, however it is spelled,
    /// and no nested one does.
    #[test]
    fn every_model_a_body_names_is_counted(
        fields in prop::collection::vec((
            prop::sample::select(vec!["model", "\\u006dodel", "mod\\u0065l", "models", "mode", "messages"]),
            prop::sample::select(vec![r#""gpt-6-sol""#, r#"{"model":"other"}"#, r#"[{"model":"x"}]"#, "null", "3"]),
        ), 0..6),
    ) {
        let body = format!("{{{}}}", fields.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect::<Vec<_>>().join(","));
        let named = fields.iter().filter(|(k, _)| matches!(*k, "model" | "\\u006dodel" | "mod\\u0065l")).count();
        prop_assert_eq!(super::forward::models_named(body.as_bytes()), named, "{}", body);
    }

    /// 40d9da4, 54a8252: a Codex stream that broke off while its start was
    /// held ended as if it had completed, and a refusal whose type or code
    /// named a spent quota went to the agent. Whatever the chunking, a
    /// held start gives every byte on in order, never swallows a break,
    /// and refuses only for the account's own failures.
    #[test]
    fn a_held_start_loses_nothing_and_refuses_only_for_the_account(
        failure in prop::option::of((prop::sample::select(CODES.to_vec()), any::<bool>())),
        cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..8),
        broken_at in prop::option::of(any::<prop::sample::Index>()),
    ) {
        let mut stream = String::from(concat!(
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r\"}}\n\n",
            "data: {\"type\":\"response.in_progress\",\"response\":{\"id\":\"r\"}}\n\n",
        ));
        if let Some((code, in_type)) = failure {
            let error = if in_type { json!({"type": code, "code": null}) } else { json!({"code": code}) };
            stream.push_str(&format!("data: {}\n\n", json!({"type": "error", "error": error})));
        }
        let content_at = stream.len();
        stream.push_str("data: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\ndata: {\"type\":\"response.completed\",\"response\":{}}\n\n");
        let bytes = stream.as_bytes();
        let mut bounds: Vec<usize> = cuts.iter().map(|c| c.index(bytes.len() + 1)).collect();
        bounds.extend([0, bytes.len()]);
        bounds.sort_unstable();
        bounds.dedup();
        let chunks: Vec<Bytes> = bounds.windows(2).map(|w| Bytes::copy_from_slice(&bytes[w[0]..w[1]])).collect();
        let broken_at = broken_at.map(|i| i.index(chunks.len() + 1));
        let mut body = VecDeque::new();
        for (i, chunk) in chunks.iter().enumerate() {
            if broken_at == Some(i) {
                break;
            }
            body.push_back(Ok(chunk.clone()));
        }
        if broken_at.is_some() {
            body.push_back(Err(std::io::Error::other("connection reset")));
        }
        let sent: Vec<u8> = chunks.iter().take(broken_at.unwrap_or(chunks.len())).flat_map(|c| c.to_vec()).collect();
        let account_failure = failure.filter(|(code, _)| SPENT.contains(code) || THROTTLED.contains(code));

        match runtime().block_on(hold(Chunks(body), Dialect::Responses)) {
            Start::Refused { exhausted, held, .. } => {
                let (code, _) = account_failure.ok_or_else(|| TestCaseError::fail("refused a request's own failure"))?;
                prop_assert_eq!(exhausted, SPENT.contains(&code));
                prop_assert!(sent.starts_with(&held));
                // It saw the whole refusing event before deciding.
                prop_assert!(held.len() + 1 >= content_at, "{} of {}", held.len(), content_at);
            }
            Start::Streaming { held, mut body, broke } => {
                // A refusal the stream delivered whole is never streamed.
                prop_assert!(account_failure.is_none() || sent.len() < content_at, "an account's refusal went to the agent");
                let mut got: Vec<u8> = held.concat();
                let mut broke_later = false;
                runtime().block_on(async {
                    while let Some(frame) = body.frame().await {
                        match frame {
                            Ok(frame) => got.extend_from_slice(&frame.into_data().unwrap()),
                            Err(_) => { broke_later = true; break; }
                        }
                    }
                });
                prop_assert_eq!(&got, &sent);
                prop_assert_eq!(broke.is_some() || broke_later, broken_at.is_some(), "a break was swallowed");
            }
        }
    }

    /// 5fa051e: the hub named no workspace for Claude accounts, so T3 Code
    /// merged two organizations of one email into one account and flipped
    /// between their usage. Each Claude account names its organization,
    /// so no two of one email read as one; an empty one names none.
    #[test]
    fn organizations_of_one_email_stay_apart_on_the_hub(
        orgs in prop::collection::btree_set("[0-9a-f-]{1,36}", 1..4),
        blank in "[ \t]{0,3}",
        email in "[a-z]{1,8}@[a-z]{1,8}\\.dev",
    ) {
        let read = |org: &str| {
            let mut account = Account::new(ProviderId::Claude, Tokens::default());
            account.email = Some(email.clone());
            account.org_id = Some(org.to_owned());
            account.assign_id();
            super::hub::id_token(&account).and_then(|t| t["chatgpt_account_id"].as_str().map(str::to_owned))
        };
        let named: Vec<Option<String>> = orgs.iter().map(|o| read(o)).collect();
        prop_assert!(named.iter().all(Option::is_some), "{:?}", named);
        let distinct: std::collections::BTreeSet<_> = named.iter().flatten().collect();
        prop_assert_eq!(distinct.len(), orgs.len());
        prop_assert_eq!(read(&blank), None);
    }

    /// 8d79220: a key named "work laptop" could not be revoked from the
    /// dashboard, which sends the name encoded in the path. A key of any
    /// name is found by its encoded name.
    #[test]
    fn keys_of_any_name_are_found_by_their_encoded_name(name in "\\PC{1,24}") {
        let path = format!("keys/{}", uri_component(&name));
        let route = super::api::Route::parse(&Method::DELETE, &path);
        prop_assert_eq!(route, Some(super::api::Route::RemoveKey(name)));
    }

    /// 51e504a, 4b707dc, 54a8252: over Codex's WebSocket, an overload's
    /// delay sits inside the error, "Codex is at capacity" throttles the
    /// account rather than spending it, and a spent credit balance can be
    /// named by type or code. The account sits out as long as the error
    /// asks, for the account's own failures only.
    #[test]
    fn socket_refusals_wait_as_long_as_asked(
        code in prop::option::of(prop::sample::select(CODES.to_vec())),
        kind in prop::option::of(prop::sample::select(CODES.to_vec())),
        inside in prop::option::of(1u32..100_000),
        outside in prop::option::of(1u32..100_000),
    ) {
        let now = Timestamp::from_second(1_795_000_000).unwrap();
        let mut error = json!({"message": "no"});
        if let Some(code) = code {
            error["code"] = json!(code);
        }
        if let Some(kind) = kind {
            error["type"] = json!(kind);
        }
        let named: Vec<&str> = [code, kind].into_iter().flatten().collect();
        if let Some(secs) = inside {
            error["headers"] = json!({"retry-after": secs});
        }
        let mut event = json!({"type": "error", "error": error});
        if let Some(secs) = outside {
            event["headers"] = json!({"retry-after": secs.to_string()});
        }
        let refusal = super::socket::refusal(&event, now);
        let wait = outside.or(inside).map(|s| now + SignedDuration::from_secs(i64::from(s).min(7 * 86_400)));
        if named.iter().any(|c| SPENT.contains(c)) {
            prop_assert!(matches!(refusal, Some(Refusal::Exhausted { .. })), "{:?}", refusal);
        } else if named.iter().any(|c| THROTTLED.contains(c)) {
            prop_assert_eq!(refusal, Some(Refusal::Throttled { until: wait }));
        } else {
            prop_assert_eq!(refusal, None);
        }
    }
}

/// The failure codes and types ChatGPT and OpenAI give for a spent quota or
/// credit balance, and for throttling: what the properties hold the
/// readers to, written out rather than taken from the code under test.
const SPENT: [&str; 6] = [
    "usage_limit_reached",
    "usage_limit_exceeded",
    "usage_not_included",
    "insufficient_quota",
    "credit_balance_exhausted",
    "subscription_sharing_usage_limit_exceeded",
];
const THROTTLED: [&str; 4] = [
    "turn_rate_limit_exceeded",
    "server_is_overloaded",
    "slow_down",
    "rate_limit_exceeded",
];
