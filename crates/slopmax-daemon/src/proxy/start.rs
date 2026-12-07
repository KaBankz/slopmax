//! Holding back the start of a stream until it opens.
//!
//! A refusal can arrive inside a 200 stream, right after the response is
//! created or after it has sat queued a while. Holding the first events
//! back lets the proxy see it and move to another account before the agent
//! has received anything. Once content starts (or the wait runs out) the
//! held bytes are sent first and the stream passes through untouched.

use std::time::Duration;

use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::body::Body;
use serde_json::Value;
use tokio::time::Instant;

use crate::net::body::BoxError;
use crate::wire::sse::Opener;
use crate::wire::{Dialect, Opening};

/// Longest the start is held while nothing has come: refusals arrive at
/// once, and a slow first token should not wait on this.
const WAIT: Duration = Duration::from_secs(3);
/// Longest it is held once the response says it is under way but nothing
/// telling has come. ChatGPT can keep a response queued that long before
/// refusing it as overloaded; content ends the hold at once.
const UNDER_WAY: Duration = Duration::from_secs(45);
/// Most held back before giving up and streaming.
const LIMIT: usize = 256 * 1024;

pub enum Start<B> {
    /// Stream this: the held start, then the rest of `body`, then `broke`
    /// if the upstream broke the stream off while it was held.
    Streaming {
        held: Vec<Bytes>,
        body: B,
        broke: Option<BoxError>,
    },
    /// The stream opened with a refusal; these are the bytes received,
    /// and the refusing event when it could be read.
    Refused {
        exhausted: bool,
        held: Bytes,
        event: Option<Value>,
    },
}

pub async fn hold<B>(mut body: B, dialect: Dialect) -> Start<B>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: Into<BoxError>,
{
    let start = Instant::now();
    let mut deadline = start + WAIT;
    let mut held: Vec<Bytes> = Vec::new();
    let mut size = 0;
    let mut opener = Opener::new(dialect);
    let mut broke = None;
    while size < LIMIT {
        let frame = match tokio::time::timeout_at(deadline, body.frame()).await {
            Ok(Some(Ok(frame))) => frame,
            Ok(Some(Err(e))) => {
                broke = Some(e.into());
                break;
            }
            // Waited long enough, or the stream ended: stream what came.
            Ok(None) | Err(_) => break,
        };
        let Ok(chunk) = frame.into_data() else {
            continue;
        };
        size += chunk.len();
        let told = opener.feed(&chunk);
        held.push(chunk);
        match told {
            Opening::Wait if opener.under_way() => deadline = start + UNDER_WAY,
            Opening::Wait => {}
            Opening::Content => break,
            Opening::Refused { exhausted } => {
                return Start::Refused {
                    exhausted,
                    held: held.concat().into(),
                    event: opener.refusal(),
                };
            }
        }
    }
    Start::Streaming { held, body, broke }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::body::{self, full};

    async fn streamed(start: Start<body::Body>) -> String {
        let Start::Streaming { held, body, broke } = start else {
            panic!("should stream");
        };
        assert!(broke.is_none());
        let rest = body::read(body, usize::MAX).await.unwrap();
        String::from_utf8([held.concat(), rest.to_vec()].concat()).unwrap()
    }

    #[tokio::test]
    async fn content_streams_with_the_held_start_first() {
        let stream = "data: {\"type\":\"response.created\"}\n\ndata: {\"type\":\"response.output_item.added\"}\n\ndata: {\"type\":\"response.completed\"}\n\n";
        assert_eq!(
            streamed(hold(full(stream), Dialect::Responses).await).await,
            stream
        );
    }

    #[tokio::test]
    async fn a_spent_quota_is_caught_before_the_agent_sees_it() {
        let stream = "data: {\"type\":\"response.created\"}\n\ndata: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"usage_limit_reached\"}}}\n\n";
        match hold(full(stream), Dialect::Responses).await {
            Start::Refused {
                exhausted,
                held,
                event,
            } => {
                assert!(exhausted);
                assert_eq!(held, stream);
                assert_eq!(event.unwrap()["type"], "response.failed");
            }
            Start::Streaming { .. } => panic!("should be refused"),
        }
    }

    #[tokio::test]
    async fn a_spent_credit_balance_is_caught_before_the_agent_sees_it() {
        let stream = concat!(
            "data: {\"type\":\"response.created\",\"sequence_number\":0,\"response\":{\"id\":\"resp_paid\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
            "data: {\"type\":\"response.in_progress\",\"sequence_number\":1,\"response\":{\"id\":\"resp_paid\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
            "data: {\"type\":\"error\",\"sequence_number\":2,\"error\":{\"type\":\"insufficient_quota\",\"code\":\"credit_balance_exhausted\",\"message\":\"Your credit balance is too low to access the API.\",\"param\":null}}\n\n",
        );
        match hold(full(stream), Dialect::Responses).await {
            Start::Refused {
                exhausted, held, ..
            } => {
                assert!(exhausted);
                assert_eq!(held, stream);
            }
            Start::Streaming { .. } => panic!("should be refused"),
        }
    }

    /// A body that sends each chunk after its pause.
    struct Paced {
        chunks: std::collections::VecDeque<(Duration, &'static str)>,
        sleep: Option<std::pin::Pin<Box<tokio::time::Sleep>>>,
    }

    impl Paced {
        fn new(chunks: &[(u64, &'static str)]) -> Self {
            let chunks = chunks
                .iter()
                .map(|&(secs, chunk)| (Duration::from_secs(secs), chunk))
                .collect();
            Self {
                chunks,
                sleep: None,
            }
        }
    }

    impl Body for Paced {
        type Data = Bytes;
        type Error = std::convert::Infallible;

        fn poll_frame(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
            let Some(&(pause, chunk)) = self.chunks.front() else {
                return std::task::Poll::Ready(None);
            };
            let sleep = self
                .sleep
                .get_or_insert_with(|| Box::pin(tokio::time::sleep(pause)));
            std::task::ready!(std::future::Future::poll(sleep.as_mut(), cx));
            self.sleep = None;
            self.chunks.pop_front();
            let frame = hyper::body::Frame::data(Bytes::from_static(chunk.as_bytes()));
            std::task::Poll::Ready(Some(Ok(frame)))
        }
    }

    const CREATED: &str = "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"status\":\"queued\",\"output\":[]}}\n\n";
    const OVERLOADED: &str = "data: {\"type\":\"error\",\"error\":{\"type\":\"service_unavailable_error\",\"code\":\"server_is_overloaded\",\"message\":\"Our servers are currently overloaded.\"}}\n\n";

    #[tokio::test]
    async fn a_metadata_notice_ahead_of_an_overload_is_held() {
        let metadata = "event: response.metadata\ndata: {\"type\":\"response.metadata\",\"sequence_number\":1,\"response_id\":\"resp_1\",\"metadata\":{\"type\":\"safety_buffering\"}}\n\n";
        let heartbeat = "data: {\"type\":\"response.heartbeat\",\"sequence_number\":2}\n\n";
        let stream = [CREATED, metadata, heartbeat, OVERLOADED].concat();
        match hold(full(stream.clone()), Dialect::Responses).await {
            Start::Refused {
                exhausted, held, ..
            } => {
                assert!(!exhausted, "overload is throttling, not a spent quota");
                assert_eq!(held, stream);
            }
            Start::Streaming { .. } => panic!("the overload went to the agent"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_queued_response_is_held_until_it_says_something() {
        let body = Paced::new(&[(0, CREATED), (20, OVERLOADED)]);
        assert!(
            matches!(
                hold(body, Dialect::Responses).await,
                Start::Refused {
                    exhausted: false,
                    ..
                }
            ),
            "an overload 20s after the response was created is still caught"
        );
        // Content still ends the hold at once.
        let delta = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n";
        let at = Instant::now();
        let body = Paced::new(&[(0, CREATED), (1, delta), (60, OVERLOADED)]);
        let Start::Streaming { held, .. } = hold(body, Dialect::Responses).await else {
            panic!("should stream");
        };
        assert_eq!(held.concat(), [CREATED, delta].concat().as_bytes());
        assert_eq!(at.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn the_hold_has_bounds() {
        // Silence streams after the short wait.
        let at = Instant::now();
        let body = Paced::new(&[(10, CREATED)]);
        let Start::Streaming { held, .. } = hold(body, Dialect::Responses).await else {
            panic!("should stream");
        };
        assert!(held.is_empty());
        assert_eq!(at.elapsed(), WAIT);
        // A response under way is held only so long.
        let at = Instant::now();
        let body = Paced::new(&[(0, CREATED), (90, OVERLOADED)]);
        let Start::Streaming { held, .. } = hold(body, Dialect::Responses).await else {
            panic!("should stream");
        };
        assert_eq!(held.concat(), CREATED.as_bytes());
        assert_eq!(at.elapsed(), UNDER_WAY);
    }

    #[tokio::test]
    async fn request_failures_go_to_the_agent() {
        let stream = "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"context_length_exceeded\"}}}\n\n";
        assert_eq!(
            streamed(hold(full(stream), Dialect::Responses).await).await,
            stream
        );
    }
}
