//! Invariants of the request path held to tests: every answer is recorded
//! once, as it ended, however the server drives its body; and a key held
//! to some models reaches only the model slopmax read.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, HeaderValue, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Frame, SizeHint};
use proptest::prelude::*;
use serde_json::Value;
use tokio::time::Instant;

use super::App;
use super::forward::models_named;
use super::relay::{self, Relay, Served, Settle};
use crate::config::Config;
use crate::ledger::{self, End, Entry};
use crate::net::Origins;
use crate::paths::Home;
use crate::pool::State as PoolState;
use crate::provider::ProviderId;
use crate::time::Timestamp;
use crate::wire::Dialect;
use crate::wire::rawjson::{self, Seg};

const ANSWER: &str = r#"{"type":"message","usage":{"input_tokens":10,"output_tokens":7}}"#;

fn app() -> Arc<App> {
    let dir = std::env::temp_dir().join(format!("slopmax-invariants-{}", crate::ids::token()));
    std::fs::create_dir_all(&dir).unwrap();
    App::new(
        Config::default(),
        Home::at(&dir),
        PoolState::default(),
        Origins::new([]),
    )
}

fn relay<B>(app: &Arc<App>, held: Vec<Bytes>, body: B) -> Relay<B>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: Into<crate::net::body::BoxError>,
{
    let served = Served {
        id: "acct".into(),
        provider: ProviderId::Claude,
        model: Some("claude-opus-5-5".into()),
        status: StatusCode::OK,
        started: Instant::now(),
        attempts: 1,
        agent: Some("claude"),
        session: None,
        machine: None,
    };
    let mut headers = HeaderMap::new();
    headers.insert("content-type", HeaderValue::from_static("application/json"));
    // As the proxy makes it (`Opened::relay`).
    Relay::new(
        body,
        held,
        Dialect::Messages,
        relay::shape(&headers),
        Settle::new(app.clone(), served),
        Duration::from_secs(10),
    )
    .settled_if_ended()
}

/// Sends a body as hyper's HTTP/1 server does (`proto/h1/dispatch.rs`): not
/// at all when it has ended before it starts, and dropped, unpolled, as
/// soon as it says it has ended after a chunk.
async fn serve_like_hyper<B>(mut body: B) -> Vec<u8>
where
    B: Body<Data = Bytes> + Unpin,
{
    let mut sent = Vec::new();
    if body.is_end_stream() {
        return sent;
    }
    while let Some(frame) = body.frame().await {
        let Ok(frame) = frame else { break };
        if let Ok(chunk) = frame.into_data() {
            sent.extend_from_slice(&chunk);
        }
        if body.is_end_stream() {
            break;
        }
    }
    sent
}

fn recorded(app: &App) -> Vec<Entry> {
    let entries = ledger::read(&app.home.usage(), Timestamp::UNIX_EPOCH);
    let _ = std::fs::remove_dir_all(app.home.dir());
    entries
}

/// An answer of known length (every `stream: false` answer, token counts,
/// model lists) was recorded as abandoned by the agent: hyper stops
/// polling a body that says it has ended, so the relay never saw its end
/// and was dropped mid-record. Or as cut, and so failed, when the daemon
/// was stopping.
#[tokio::test]
async fn an_answer_of_known_length_is_recorded_complete() {
    let app = app();
    let sent = serve_like_hyper(relay(&app, Vec::new(), Full::new(Bytes::from(ANSWER)))).await;
    assert_eq!(sent, ANSWER.as_bytes());
    let entries = recorded(&app);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].end, None, "complete: {:?}", entries[0].end);
    assert_eq!((entries[0].input, entries[0].output), (10, 7));
    assert!(entries[0].answered());
}

/// An empty answer of known length (a 200 with no body) is sent without
/// its body ever being polled, and was recorded as abandoned by the agent.
#[tokio::test]
async fn an_empty_answer_is_recorded_complete() {
    let app = app();
    let sent = serve_like_hyper(relay(&app, Vec::new(), Full::new(Bytes::new()))).await;
    assert!(sent.is_empty());
    let entries = recorded(&app);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].end, None, "complete: {:?}", entries[0].end);
}

/// The same when the whole answer arrived while the start was held.
#[tokio::test]
async fn an_answer_held_whole_is_recorded_complete() {
    let app = app();
    let held = vec![Bytes::from(&ANSWER[..20]), Bytes::from(&ANSWER[20..])];
    let sent = serve_like_hyper(relay(&app, held, Full::new(Bytes::new()))).await;
    assert_eq!(sent, ANSWER.as_bytes());
    let entries = recorded(&app);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].end, None);
    assert_eq!((entries[0].input, entries[0].output), (10, 7));
}

/// A body that yields `chunks`, then says it has ended (as hyper's own does
/// once a body of known length is read), optionally after an error.
struct Known {
    chunks: Vec<Bytes>,
    fail: bool,
}

impl Body for Known {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if self.chunks.is_empty() {
            if std::mem::take(&mut self.fail) {
                return Poll::Ready(Some(Err(std::io::Error::other("reset"))));
            }
            return Poll::Ready(None);
        }
        Poll::Ready(Some(Ok(Frame::data(self.chunks.remove(0)))))
    }

    fn is_end_stream(&self) -> bool {
        self.chunks.is_empty() && !self.fail
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.chunks.iter().map(|c| c.len() as u64).sum())
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    /// However the answer is split between what was held and what follows,
    /// it reaches the agent whole and is recorded exactly once: complete
    /// when it ended, an upstream error when it broke off.
    #[test]
    fn every_answer_is_recorded_once_as_it_ended(
        cuts in prop::collection::vec(0..=ANSWER.len(), 0..4),
        held_count in 0usize..4,
        fail in any::<bool>(),
    ) {
        let mut at = cuts;
        at.extend([0, ANSWER.len()]);
        at.sort_unstable();
        at.dedup();
        let chunks: Vec<Bytes> = at.windows(2).map(|w| Bytes::from(&ANSWER[w[0]..w[1]])).collect();
        let held_count = held_count.min(chunks.len());
        let held = chunks[..held_count].to_vec();
        let rest = chunks[held_count..].to_vec();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let app = app();
        let sent = runtime.block_on(serve_like_hyper(relay(&app, held, Known { chunks: rest, fail })));
        prop_assert_eq!(&sent[..], ANSWER.as_bytes());
        let entries = recorded(&app);
        prop_assert_eq!(entries.len(), 1);
        let expected = if fail { Some(End::UpstreamError) } else { None };
        prop_assert_eq!(entries[0].end, expected);
        prop_assert_eq!((entries[0].input, entries[0].output), (10, 7));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// A key held to some models is checked against the model slopmax
    /// reads (the first `model` member, compared raw) and refused when the
    /// body names `model` twice in any spelling. Whatever members, escapes
    /// and duplicates the body has, a body that passes names, to any JSON
    /// parser, the model slopmax read.
    #[test]
    fn a_limited_key_reaches_only_the_model_read(
        members in prop::collection::vec(
            (prop::sample::select(vec![
                r#""model""#, r#""model""#, r#""model""#, r#""x""#, r#""Model""#,
            ]),
            prop::sample::select(vec![
                r#""cheap""#, r#""dear""#, r#""cheap""#, r#"{"model":"dear"}"#, "7",
            ])),
            0..4,
        ),
    ) {
        let body = format!(
            "{{{}}}",
            members.iter().map(|(k, v)| format!("{k}:{v}")).collect::<Vec<_>>().join(",")
        );
        let body = body.as_bytes();
        prop_assert!(rawjson::is_valid(body));
        let read = rawjson::find_str(body, &[Seg::Key("model")]);
        let named = models_named(body);
        if let Some(read) = read.filter(|_| named == 1) {
            let parsed: Value = serde_json::from_slice(body).unwrap();
            prop_assert_eq!(parsed["model"].as_str(), Some(read.as_str()));
        }
    }
}
