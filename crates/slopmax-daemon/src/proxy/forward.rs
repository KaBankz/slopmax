//! Forwarding with failover.
//!
//! Routing turns the request's model into steps: providers and the accounts
//! that may serve it, in order. Every account gets at most one attempt per
//! request (plus one retry after a forced token refresh, and for Codex one
//! retry without account-bound state). Failover only happens before any
//! response byte reaches the agent; once a stream starts it is passed
//! through untouched.
//!
//! An account whose API speaks the client's format gets the request as the
//! client sent it. One that speaks another format gets it translated, and
//! its answer is translated back as it streams.

use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

use bytes::Bytes;
use http::request::Parts;
use http::{HeaderMap, HeaderValue, StatusCode};
use http_body_util::LengthLimitError;
use tokio::time::Instant;

use super::relay::{self, Relay, Served, Settle};
use super::start::{self, Start};
use super::transcode::{self, Transcode, Watch};
use super::{App, Target, Who, error, json_reply};
use crate::account::Account;
use crate::agent::{self, Agent};
use crate::auth;
use crate::config::Config;
use crate::ledger::{End, Entry};
use crate::log;
use crate::net::body;
use crate::net::client::{self, Response as Upstream};
use crate::net::headers::keep_returnable;
use crate::net::server::{Request, Response};
use crate::pool::{
    Choice, DEFAULT_BLOCK, DEFAULT_THROTTLE, Pick, UNOFFERED_BLOCK, Unavailable, spent_until,
};
use crate::provider::credits::Outcome;
use crate::provider::{Provider, ProviderId, Verdict};
use crate::route::{self, NoRoute, Step, Steps};
use crate::time::{SignedDuration, Timestamp};
use crate::wire::ir::{self, Answer, Event, Part};
use crate::wire::rawjson::{self, Seg};
use crate::wire::sse::{Shape, Tap};
use crate::wire::{self, Dialect, messages, responses, translate};

/// Largest request body accepted (images make Messages bodies big).
const MAX_BODY: usize = 256 * 1024 * 1024;
/// How long to sit out an account the provider refused for other reasons.
const ACCOUNT_BLOCK: SignedDuration = SignedDuration::from_mins(30);
/// How long to wait before trying an account again after a passing server
/// error.
const TRANSIENT_WAIT: std::time::Duration = std::time::Duration::from_millis(400);
/// How long an upstream's error may take to send its body once its headers
/// are in. An error body is a few hundred bytes sent with its headers; one
/// that never comes would hold the request, and so failover to the next
/// account, until the connection closed.
const ERROR_BODY_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Whether a status says the provider failed this once, so the same
/// request may well succeed on a second try: an internal error, a bad or
/// timed-out gateway, or an overloaded service (Anthropic's 529).
fn transient(status: StatusCode) -> bool {
    matches!(status.as_u16(), 500 | 502 | 503 | 504 | 529)
}

/// The agent's request, buffered so it can be replayed on another account.
struct Inbound {
    /// When the request arrived, for the usage ledger's timings.
    started: Instant,
    target: Target,
    parts: Parts,
    /// The body as slopmax reads it: decompressed, when it came compressed.
    body: Bytes,
    /// The compressed body as it came, sent on unedited.
    sent: Option<Bytes>,
    /// Whether the body is plain JSON slopmax may inspect and edit.
    json: bool,
    agent: Option<&'static dyn Agent>,
    session: Option<String>,
    /// Its own say on session affinity, over the config's.
    affinity: Option<bool>,
    model: Option<String>,
    /// The request in common form, decoded the first time a step needs
    /// translation.
    decoded: OnceLock<Result<Arc<ir::Request>, String>>,
    /// What the ledger records as the machine it came from.
    machine: Option<String>,
}

impl Inbound {
    /// `body` is the request's as slopmax reads it, and `sent` the
    /// compressed one it came as, if slopmax could decompress it.
    fn new(
        target: Target,
        parts: Parts,
        body: Bytes,
        sent: Option<Bytes>,
        machine: Option<String>,
    ) -> Self {
        let encoded = sent.is_none() && content_encoding(&parts.headers).is_some();
        // Framing only: a full parse of a long conversation costs more than
        // everything else slopmax does with it. The scans below are exact on
        // valid JSON and harmless on anything else, which the provider
        // refuses as it would have anyway.
        let json = !encoded && rawjson::is_object(&body);
        let inspectable: &[u8] = if json { &body } else { b"" };
        let agent = agent::detect(&parts.headers);
        let session = agent::session(agent, &parts.headers, inspectable);
        let affinity = super::affinity(&parts.headers);
        let model = json
            .then(|| rawjson::find_str(&body, &[Seg::Key("model")]))
            .flatten();
        Self {
            started: Instant::now(),
            target,
            parts,
            body,
            sent,
            json,
            agent,
            session,
            affinity,
            model,
            decoded: OnceLock::new(),
            machine,
        }
    }

    /// The request in common form, decoded once; a large one on the
    /// blocking pool, so the streams sharing this thread do not wait on it.
    async fn decode(&self) -> Result<Arc<ir::Request>, String> {
        if let Some(done) = self.decoded.get() {
            return done.clone();
        }
        let (dialect, body) = (self.target.dialect, self.body.clone());
        let decoded = offload(body.len(), move || {
            translate::decode(dialect, &body).map(Arc::new)
        })
        .await;
        let _ = self.decoded.set(decoded.clone());
        decoded
    }

    /// Whether the request asks for Codex's compaction or brings back a
    /// summary slopmax sealed.
    fn compaction(&self) -> bool {
        self.json && responses::compaction::involved(&self.body)
    }

    /// The request [`Inbound::decode`] decoded.
    fn decoded(&self) -> Option<&ir::Request> {
        self.decoded.get()?.as_deref().ok()
    }

    /// Whether the request lists the models, as agents do before work.
    fn lists_models(&self) -> bool {
        let path = self.target.path.split('?').next().unwrap_or_default();
        self.parts.method == http::Method::GET && path.ends_with("/models")
    }

    /// Whether the request is an agent's housekeeping, such as listing
    /// models or counting tokens, rather than work for a model to do.
    fn housekeeping(&self) -> bool {
        self.parts.method != http::Method::POST || self.target.path.contains("/count_tokens")
    }

    /// Whether the provider rate-limits the request apart from model turns:
    /// Codex's web search has a limit of its own, so a search refused as
    /// throttled says nothing of the account's turns.
    fn limited_apart(&self) -> bool {
        let path = self.target.path.split('?').next().unwrap_or_default();
        path.ends_with("/alpha/search")
    }

    /// Whether a Chat client asked for a usage chunk at the end.
    fn wants_usage(&self) -> bool {
        let path = [Seg::Key("stream_options"), Seg::Key("include_usage")];
        self.json && rawjson::find(&self.body, &path).is_some_and(|r| &self.body[r] == b"true")
    }

    /// The body to send for `step`: as the agent sent it, except for asking
    /// for the step's model when routing renamed it (in Claude's advisor
    /// tool too), leaving out the advisor results the account cannot read
    /// (`readable` says which it can; none when it can read them all).
    /// State bound to another account is dropped after, by [`rebound`].
    fn body(&self, step: &Step, readable: Option<impl Fn(&str) -> bool>) -> Sent {
        if !self.json {
            return self.as_sent();
        }
        let mut body = Cow::Borrowed(&self.body[..]);
        if let Some(asked) = self.model.as_deref().filter(|m| *m != step.model) {
            if let Some(range) = rawjson::find(&body, &[Seg::Key("model")]) {
                let model = serde_json::to_vec(&step.model).expect("strings serialize");
                body = Cow::Owned(rawjson::splice(&body, range, &model));
            }
            if self.target.dialect == Dialect::Messages
                && let Some(renamed) = messages::rename_advisor(&body, asked, step.model)
            {
                body = Cow::Owned(renamed);
            }
        }
        if self.target.dialect == Dialect::Messages
            && let Some(readable) = readable
            && let Some(kept) = messages::strip_advisor(&body, readable)
        {
            body = Cow::Owned(kept);
        }
        match body {
            Cow::Borrowed(_) => self.as_sent(),
            Cow::Owned(edited) => Sent::Plain(edited.into()),
        }
    }

    /// The body as the agent sent it.
    fn as_sent(&self) -> Sent {
        match &self.sent {
            Some(compressed) => Sent::AsItCame(compressed.clone()),
            None => Sent::AsItCame(self.body.clone()),
        }
    }

    /// The steps that may serve this request, borrowing from it, the
    /// accounts and the config.
    fn plan<'a>(
        &'a self,
        accounts: &'a [Arc<Account>],
        config: &'a Config,
    ) -> Result<Steps<'a>, NoRoute> {
        let table = route::Table {
            accounts,
            aliases: &config.aliases,
            fallbacks: &config.fallbacks,
            paid_overflow: config.paid_overflow,
        };
        match (&self.model, self.target.by_model, self.target.provider) {
            (Some(model), true, _) => route::plan(
                &table,
                &route::Request {
                    model,
                    dialect: self.target.dialect,
                    agent: self.agent.map(|a| a.id()),
                    default: self.target.provider,
                },
            ),
            // Anything else goes to the API its path belongs to.
            (_, _, Some(provider)) => {
                native_step(&table, provider, self.model.as_deref(), self.agent)
            }
            (_, _, None) => Err(NoRoute::NoModel),
        }
    }
}

/// How many times the body's top level names a `model`.
pub(super) fn models_named(body: &[u8]) -> usize {
    use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
    struct Count;
    impl<'de> Visitor<'de> for Count {
        type Value = usize;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<usize, M::Error> {
            let mut n = 0;
            while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                n += usize::from(key == "model");
                map.next_value::<IgnoredAny>()?;
            }
            Ok(n)
        }
    }
    serde_json::Deserializer::from_slice(body)
        .deserialize_map(Count)
        .unwrap_or(0)
}

/// The one step for a request routed by its path.
fn native_step<'a>(
    table: &route::Table<'a>,
    provider: ProviderId,
    model: Option<&'a str>,
    agent: Option<&dyn Agent>,
) -> Result<Steps<'a>, NoRoute> {
    if let Some(only) = provider.spec().agent_only
        && agent.map(|a| a.id()) != Some(only)
    {
        let agent = agent::find(only).map_or(only, |a| a.title());
        return Err(NoRoute::Refused { provider, agent });
    }
    let accounts = table
        .accounts
        .iter()
        .filter(|a| a.provider == provider)
        .map(|a| a.id.as_str())
        .collect();
    let mut steps = Steps::new();
    steps.push(Step {
        provider,
        model: model.unwrap_or_default(),
        accounts,
    });
    Ok(steps)
}

/// The reply when routing finds no way to serve a request.
fn refusal(inbound: &Inbound, accounts: &[Arc<Account>], no: NoRoute) -> Response {
    let dialect = inbound.target.dialect;
    match no {
        NoRoute::Refused { provider, agent } => {
            let client = inbound
                .parts
                .headers
                .get(http::header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("an unidentified client");
            let message = format!(
                "slopmax serves {} accounts to {agent} only; this request came from {client}",
                provider.spec().title
            );
            error(Some(dialect), StatusCode::FORBIDDEN, &message)
        }
        NoRoute::NoModel => error(
            Some(dialect),
            StatusCode::BAD_REQUEST,
            "the request names no model",
        ),
        NoRoute::Unserved { model } => match unconnected(accounts, &model, inbound.target.provider)
        {
            // Not a bad model name: nothing is connected that could serve it.
            // A 404 would read to the agent as an unknown model.
            Some(message) => error(Some(dialect), StatusCode::SERVICE_UNAVAILABLE, &message),
            None => {
                let message = format!(
                    "no connected account serves the model {model:?}; `slopmax status` lists accounts and the models they serve"
                );
                error(Some(dialect), StatusCode::NOT_FOUND, &message)
            }
        },
    }
}

/// Why `model` has no account, when the reason is that none of the
/// providers that would serve it (or the path's own, `default`) has an
/// account connected at all: the fix is to connect one.
fn unconnected(
    accounts: &[Arc<Account>],
    model: &str,
    default: Option<ProviderId>,
) -> Option<String> {
    let owners: Vec<ProviderId> = ProviderId::ALL
        .into_iter()
        .filter(|p| {
            p.spec()
                .models
                .iter()
                .any(|m| crate::provider::matches(m, model))
        })
        .chain(default)
        .collect();
    if accounts.iter().any(|a| owners.contains(&a.provider)) {
        return None;
    }
    // Subscriptions come first in `ALL`: name the one most people connect.
    match owners.first() {
        Some(owner) => Some(format!(
            "slopmax has no {} account connected yet; run `slopmax login {owner}` (or `slopmax account import`)",
            owner.spec().title
        )),
        None if accounts.is_empty() => Some(
            "slopmax has no account connected yet; run `slopmax login <provider>` (or `slopmax account import`)"
                .to_owned(),
        ),
        None => None,
    }
}

/// An upstream error response, read fully so it can be classified.
struct Failure {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
    /// Whether the account's quota was spent (as opposed to other errors).
    exhausted: bool,
    /// For a translated request, the client's format to retell it in.
    client: Option<Dialect>,
    /// The provider that answered.
    provider: ProviderId,
}

impl Failure {
    async fn read(response: Upstream, provider: ProviderId) -> Self {
        let status = response.status();
        let headers = response.headers().clone();
        let body = match tokio::time::timeout(ERROR_BODY_WAIT, response.bytes()).await {
            Ok(read) => read.unwrap_or_default(),
            Err(_) => {
                log::info!("{provider}: the error's body did not arrive in time");
                Bytes::new()
            }
        };
        Self {
            status,
            headers,
            body,
            exhausted: false,
            client: None,
            provider,
        }
    }

    fn into_response(self, app: &App) -> Response {
        if let Some(client) = self.client {
            return retold(client, self.status, &self.body);
        }
        let mut response = Response::new(body::full(self.body));
        *response.status_mut() = self.status;
        let mut headers = self.headers;
        keep_returnable(&mut headers);
        app.show_pool(self.provider, &mut headers);
        *response.headers_mut() = headers;
        response
    }
}

/// An upstream error in the client's format, keeping its status and
/// message. Claude Code retries an overloaded API, so server errors reach
/// it as that. A conversation too long for the model reaches Codex with
/// OpenAI's code for it, which is what makes Codex compact its history:
/// other providers word it in a sentence.
fn retold(client: Dialect, status: StatusCode, body: &[u8]) -> Response {
    let message = error_text(body, &MESSAGE_PATHS)
        .unwrap_or_else(|| String::from_utf8_lossy(&body[..body.len().min(500)]).into_owned());
    let too_long = error_text(body, &CODE_PATHS).as_deref() == Some(wire::CONTEXT_EXCEEDED)
        || (matches!(status.as_u16(), 400 | 422) && wire::overflows_context(&message));
    if too_long && client != Dialect::Messages {
        return json_reply(
            StatusCode::BAD_REQUEST,
            &responses::context_exceeded(&message),
        );
    }
    let status = match client {
        Dialect::Messages if status.is_server_error() => {
            StatusCode::from_u16(529).expect("529 is a valid status")
        }
        _ => status,
    };
    error(Some(client), status, &message)
}

/// Where an error body keeps its message, in the providers' formats.
const MESSAGE_PATHS: [&str; 5] = [
    "/error/message",
    "/response/error/message",
    "/error",
    "/detail",
    "/message",
];

/// Where an error body keeps its code.
const CODE_PATHS: [&str; 2] = ["/error/code", "/response/error/code"];

/// The first string at one of `paths` in an error body: a JSON error, or
/// the failure event a stream opened with.
fn error_text(body: &[u8], paths: &[&str]) -> Option<String> {
    std::iter::once(body)
        .chain(
            body.split(|b| *b == b'\n')
                .filter_map(|line| line.strip_prefix(b"data:")),
        )
        .filter_map(|doc| serde_json::from_slice::<serde_json::Value>(doc.trim_ascii()).ok())
        .find_map(|value| {
            paths
                .iter()
                .find_map(|path| value.pointer(path)?.as_str().map(str::to_owned))
        })
}

/// Headers that say why an upstream refused a request.
const WHY_HEADERS: [&str; 5] = [
    "retry-after",
    "anthropic-ratelimit-unified-status",
    "anthropic-ratelimit-unified-representative-claim",
    "request-id",
    "x-request-id",
];

/// A refusal as the log shows it: the status, the error's kind and
/// message, and the headers that say why, so a refusal can be told apart
/// from another with the same status.
fn refusal_line(failure: &Failure) -> String {
    let mut line = failure.status.as_u16().to_string();
    let kind = error_text(
        &failure.body,
        &["/error/type", "/error/code", "/response/error/code"],
    );
    if let Some(kind) = kind {
        line.push(' ');
        line.push_str(&kind);
    }
    let message = error_text(&failure.body, &MESSAGE_PATHS);
    if let Some(message) = message {
        let message: String = message.chars().take(300).collect();
        line.push_str(&format!(": {message:?}"));
    }
    let why: Vec<String> = WHY_HEADERS
        .iter()
        .filter_map(|name| {
            let value = failure.headers.get(*name)?.to_str().ok()?;
            Some(format!("{name}={value}"))
        })
        .collect();
    if !why.is_empty() {
        line.push_str(&format!(" ({})", why.join(", ")));
    }
    line
}

enum Attempt {
    /// An answer for the agent, recorded as it ends.
    Served(Response),
    /// A final response for the agent, not yet recorded.
    Done(Response),
    /// The account failed; try another.
    Failed(Option<Failure>),
    /// The account's API could not be reached; try another.
    Unreachable,
}

/// Serves a request from `who`: a client key holds it to the key's
/// models, and the ledger records it under who sent it.
pub(super) async fn forward(app: Arc<App>, target: Target, request: Request, who: Who) -> Response {
    let dialect = target.dialect;
    let (parts, body) = request.into_parts();
    let body = match body::read(body, MAX_BODY).await {
        Ok(body) => body,
        Err(e) if e.is::<LengthLimitError>() => {
            return error(
                Some(dialect),
                StatusCode::PAYLOAD_TOO_LARGE,
                "request body is too large",
            );
        }
        Err(e) => {
            let message = format!("could not read the request body: {e}");
            return error(Some(dialect), StatusCode::BAD_REQUEST, &message);
        }
    };
    let Who { label, key: client } = who;
    let (body, sent) = decompressed(&parts.headers, body).await;
    let inbound = Inbound::new(target, parts, body, sent, label);
    if let Some(key) = client.as_ref().filter(|k| !k.models.is_empty()) {
        // A key held to some models must have its model read exactly.
        let model = inbound
            .model
            .as_ref()
            .filter(|_| rawjson::is_valid(&inbound.body));
        let refused = match model {
            Some(model) if !key.allows(model) => {
                format!("the key {:?} may not use {model}", key.name)
            }
            // A body naming its model twice could mean the other one to
            // the provider.
            Some(_) if models_named(&inbound.body) > 1 => {
                format!(
                    "the key {:?} may not send a request that names two models",
                    key.name
                )
            }
            Some(_) => String::new(),
            // Listing models spends nothing, and agents need it.
            None if inbound.lists_models() => String::new(),
            // A compressed or unreadable body could name any model.
            None => format!(
                "the key {:?} may use only some models, and this request names none slopmax can read",
                key.name
            ),
        };
        if !refused.is_empty() {
            return error(Some(dialect), StatusCode::FORBIDDEN, &refused);
        }
    }
    // Held for the request: its steps borrow their names from these.
    let (accounts, config) = (app.pool.accounts(), app.config());
    let mut steps = match inbound.plan(&accounts, &config) {
        Ok(steps) => steps,
        Err(no) => return refusal(&inbound, &accounts, no),
    };
    // Aliases and fallbacks may name other models than the one asked for;
    // a key held to some models reaches those alone.
    if let Some(key) = client.as_ref().filter(|k| !k.models.is_empty()) {
        steps.retain(|step| step.model.is_empty() || key.allows(step.model));
        if steps.is_empty() {
            let message = format!(
                "the key {:?} may not use the models this request is routed to",
                key.name
            );
            return error(Some(dialect), StatusCode::FORBIDDEN, &message);
        }
    }
    // Only an API that speaks Messages can count Messages tokens.
    if inbound.target.path.starts_with("/v1/messages/count_tokens")
        && !speaks(&app, &steps[0], dialect)
    {
        return count_tokens(&inbound);
    }
    let mut tried: Vec<Arc<Account>> = Vec::new();
    let mut throttled: Throttled = Vec::new();
    let mut last: Option<Failure> = None;
    let mut unavailable: Option<Unavailable> = None;
    // Whether the last account tried could not be reached at all.
    let mut unreachable = false;
    for step in &steps {
        let mut rescued = false;
        // Check before picking so a reset on a different account still
        // counts as a session move and drops the prior login's state.
        if app.config().redeem_when_exhausted
            && app
                .pool
                .can_reset_before_paid(step.provider, Timestamp::now())
        {
            rescued = true;
            rescue(&app, step.provider).await;
        }
        loop {
            // A request with a limit of its own that another account takes
            // over leaves the session on its account.
            let session = inbound
                .session
                .as_deref()
                .filter(|_| tried.is_empty() || !inbound.limited_apart());
            let pick = Pick {
                provider: step.provider,
                session,
                affinity: inbound.affinity,
                housekeeping: inbound.housekeeping(),
                model: Some(step.model).filter(|m| !m.is_empty()),
                candidates: Some(&step.accounts),
                exclude: &tried,
            };
            let choice = match app.pool.pick(&pick, Timestamp::now()) {
                Ok(choice) => choice,
                Err(none) => {
                    let spent = none.until.is_some();
                    if spent && app.config().redeem_when_exhausted && !rescued {
                        rescued = true;
                        if let Some(id) = rescue(&app, step.provider).await {
                            tried.retain(|t| t.id != id);
                            continue;
                        }
                    }
                    unavailable = Some(sooner(unavailable, none));
                    break;
                }
            };
            tried.push(Arc::clone(&choice.account));
            match attempt(&app, &inbound, step, choice, tried.len(), &mut throttled).await {
                Attempt::Served(response) => return response,
                Attempt::Done(response) => {
                    unthrottle(&app, &throttled);
                    // An error passed back is no answer: the ledger counts it
                    // as a failure.
                    if !response.status().is_success() {
                        let status = response.status();
                        failed(
                            &app,
                            &inbound,
                            step.provider,
                            tried.last().map(|a| &a.id),
                            status,
                            tried.len(),
                        );
                    }
                    return response;
                }
                Attempt::Failed(failure) => {
                    unreachable = false;
                    last = failure.or(last);
                }
                Attempt::Unreachable => unreachable = true,
            }
        }
    }
    unthrottle(&app, &throttled);
    let provider = last.as_ref().map_or(steps[0].provider, |f| f.provider);
    let response = give_up(
        &app,
        dialect,
        steps[0].provider,
        unavailable,
        last,
        unreachable,
    );
    failed(
        &app,
        &inbound,
        provider,
        tried.last().map(|a| &a.id),
        response.status(),
        tried.len(),
    );
    response
}

/// The throttles a request set: each account, and until when.
type Throttled = Vec<(String, Timestamp)>;

/// Lifts the throttles a request that no account served set, when more
/// than one account refused it: then the refusal was about the request, not
/// the accounts. Anthropic has refused a session's request on every account
/// while they served other sessions' requests, and holding them all would
/// have answered every session "busy" until the throttles ran out. The
/// request's own agent is still told to retry.
fn unthrottle(app: &App, throttled: &Throttled) {
    // A rescued account may be tried, and refuse, twice.
    let accounts: std::collections::HashSet<&str> =
        throttled.iter().map(|(id, _)| id.as_str()).collect();
    if accounts.len() < 2 {
        return;
    }
    for (id, until) in throttled {
        app.pool.lift_throttle(id, *until);
    }
    log::info!(
        "{} accounts refused one request as throttled; not holding them for other requests",
        accounts.len()
    );
}

/// Records a request that ended without an answer, with the last account
/// tried (if any was), so the ledger counts failures beside answers.
fn failed(
    app: &App,
    inbound: &Inbound,
    provider: ProviderId,
    account: Option<&String>,
    status: StatusCode,
    attempts: usize,
) {
    let entry = Entry {
        at: Timestamp::now(),
        account: account.cloned().unwrap_or_default(),
        provider,
        model: inbound.model.clone(),
        status: status.as_u16(),
        input: 0,
        output: 0,
        cache_read: 0,
        cache_write: 0,
        ms: inbound.started.elapsed().as_millis() as u64,
        first_byte_ms: None,
        attempts: attempts as u32,
        agent: inbound.agent.map(|a| a.id().to_owned()),
        session: inbound.session.clone(),
        end: None,
        machine: inbound.machine.clone(),
    };
    app.record(&entry);
}

/// Combines why two steps could not serve: the earliest return wins.
fn sooner(earlier: Option<Unavailable>, next: Unavailable) -> Unavailable {
    let Some(earlier) = earlier else {
        return next;
    };
    let until = match (earlier.until, next.until) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    Unavailable {
        until,
        busy: earlier.busy || next.busy,
        reason: earlier.reason,
    }
}

async fn attempt(
    app: &Arc<App>,
    inbound: &Inbound,
    step: &Step<'_>,
    choice: Choice,
    attempts: usize,
    throttled: &mut Throttled,
) -> Attempt {
    let id = choice.account.id.clone();
    let moved = choice.moved_from.is_some();
    if let Some(from) = &choice.moved_from {
        log::info!("{id}: takes over a session from {from}");
    }
    let Some(mut account) = app.ready(&choice.account).await else {
        return Attempt::Failed(None);
    };
    let provider = step.provider.get();
    let dialect = inbound.target.dialect;
    let model = Some(step.model).filter(|m| !m.is_empty());
    // The format to translate into, when the account's API speaks another.
    let lane = lane(provider.dialects(&account), dialect).or_else(|| {
        // Compaction the API cannot do is done here, by translation.
        let local = dialect == Dialect::Responses && !provider.compacts() && inbound.compaction();
        local.then_some(Dialect::Responses)
    });
    // Keys cannot be refreshed; a rejected one is simply set aside.
    let refreshable = account.tokens.refresh_token.is_some() || account.link.is_some();
    let mut stripped = moved;
    let mut refreshed = false;
    let mut retried = false;
    loop {
        let outbound = match outbound(app, inbound, step, &account, lane, stripped, moved).await {
            Ok(outbound) => outbound,
            Err(message) => {
                return Attempt::Done(error(Some(dialect), StatusCode::BAD_REQUEST, &message));
            }
        };
        let sent = std::time::Instant::now();
        let response = match send(app, inbound, outbound).await {
            Ok(response) => response,
            Err(e) => {
                log::warn!("{id}: upstream unreachable: {e}");
                app.pool.record_error(&id, &e.to_string());
                return Attempt::Unreachable;
            }
        };
        let now = Timestamp::now();
        if let Some(limits) = provider.limits(response.headers(), now) {
            app.pool.observe(&id, limits, now);
        }
        // The format of the upstream's answer.
        let wire = lane.unwrap_or(dialect);
        if response.status().is_success() {
            let (status, headers, body) = response.into_parts();
            let mut opened = Opened {
                held: Vec::new(),
                body,
                broke: None,
            };
            if wire.holds_start() {
                match start::hold(opened.body, wire).await {
                    Start::Streaming { held, body, broke } => {
                        opened = Opened { held, body, broke };
                    }
                    Start::Refused {
                        exhausted,
                        held,
                        event,
                    } => {
                        // The provider reads the event as it would the same
                        // refusal sent as a 429, for the wait it names.
                        let verdict = event
                            .as_ref()
                            .and_then(|event| refused(provider, event, &headers, model, now));
                        let exhausted = match verdict {
                            Some(Verdict::Exhausted { until, model }) => {
                                let until = spent_until(until, now);
                                app.pool
                                    .block(&id, until, model.as_deref(), "usage limit reached");
                                log::info!(
                                    "{id}: limited inside the stream until {until}; switching accounts"
                                );
                                true
                            }
                            Some(Verdict::Throttled { until }) => {
                                let until = until.unwrap_or(now + DEFAULT_THROTTLE);
                                app.pool.throttle(&id, until);
                                throttled.push((id.clone(), until));
                                false
                            }
                            _ if exhausted => {
                                app.pool.block(
                                    &id,
                                    now + DEFAULT_BLOCK,
                                    None,
                                    "usage limit reached",
                                );
                                log::info!("{id}: limited inside the stream; switching accounts");
                                true
                            }
                            _ => {
                                let until = now + DEFAULT_THROTTLE;
                                app.pool.throttle(&id, until);
                                throttled.push((id.clone(), until));
                                false
                            }
                        };
                        let failure = Failure {
                            status,
                            headers,
                            body: held,
                            exhausted,
                            client: lane.map(|_| dialect),
                            provider: step.provider,
                        };
                        return Attempt::Failed(Some(failure));
                    }
                }
            }
            app.pool.record_success(&id, model, now);
            if refreshable {
                auth::wake::answered(step.provider, sent);
            }
            let path = inbound.target.path.split('?').next().unwrap_or_default();
            log::info!(
                "{id} {} {path} {} → {}{}",
                inbound.parts.method,
                model.unwrap_or("-"),
                status.as_u16(),
                lane.map(|l| format!(" (as {})", l.as_str()))
                    .unwrap_or_default()
            );
            let served = Served {
                id,
                provider: step.provider,
                model: model.map(str::to_owned).or_else(|| inbound.model.clone()),
                status,
                started: inbound.started,
                attempts: attempts as u32,
                agent: inbound.agent.map(|a| a.id()),
                session: inbound.session.clone(),
                machine: inbound.machine.clone(),
            };
            let settle = Settle::new(Arc::clone(app), served);
            let response = match lane {
                None => stream_back(app, dialect, settle, headers, opened),
                Some(upstream) => {
                    translate_back(app, inbound, settle, upstream, &headers, opened).await
                }
            };
            return Attempt::Served(response);
        }

        let mut failure = Failure::read(response, step.provider).await;
        failure.client = lane.map(|_| dialect);
        log::info!("{id}: upstream returned {}", refusal_line(&failure));
        let verdict = provider.verdict(failure.status, &failure.headers, &failure.body, model, now);
        match verdict {
            Verdict::Unauthorized if !refreshed && refreshable && app.config().refresh_tokens => {
                refreshed = true;
                match auth::ensure_fresh(&app.auth_http, &app.store, &account, true).await {
                    Ok(fresh) => {
                        app.adopt(&account, &fresh);
                        account = Arc::new(fresh);
                        continue;
                    }
                    Err(e) => {
                        app.refresh_failed(&account, &e);
                        return Attempt::Failed(Some(failure));
                    }
                }
            }
            Verdict::StaleState if !stripped => {
                stripped = true;
                continue;
            }
            Verdict::Unauthorized | Verdict::Forbidden => {
                let reason = if verdict == Verdict::Unauthorized {
                    "unauthorized"
                } else {
                    "forbidden"
                };
                app.pool.block(&id, now + ACCOUNT_BLOCK, None, reason);
                return Attempt::Failed(Some(failure));
            }
            Verdict::Exhausted { until, model } => {
                failure.exhausted = true;
                let until = spent_until(until, now);
                app.pool
                    .block(&id, until, model.as_deref(), "usage limit reached");
                log::info!("{id}: limited until {until}; switching accounts");
                return Attempt::Failed(Some(failure));
            }
            // Another account may take the request. A limit of its own
            // leaves the account to the agent's turns: holding it would
            // move the session off its account, or keep a lone account's
            // turns waiting.
            Verdict::Throttled { .. } if inbound.limited_apart() => {
                return Attempt::Failed(Some(failure));
            }
            Verdict::Throttled { until } => {
                let until = until.unwrap_or(now + DEFAULT_THROTTLE);
                app.pool.throttle(&id, until);
                throttled.push((id, until));
                return Attempt::Failed(Some(failure));
            }
            // Plans differ in the models they offer. Should no account
            // offer it, the last refusal is the answer.
            Verdict::Unoffered { model: named } => {
                let model = model.unwrap_or(&named);
                app.pool.unoffered(&id, model, now + UNOFFERED_BLOCK);
                log::info!("{id}: its plan doesn't offer {model}; trying another account");
                return Attempt::Failed(Some(failure));
            }
            // Tried once more on the same account, which keeps the
            // session's cache, then on the next account. The account is not
            // set aside: an outage of the whole provider would otherwise
            // turn into slopmax refusing every request.
            Verdict::Final if transient(failure.status) && !retried => {
                retried = true;
                log::info!("{id}: retrying after a passing server error");
                tokio::time::sleep(TRANSIENT_WAIT).await;
                continue;
            }
            Verdict::Final if transient(failure.status) => {
                log::info!(
                    "{id}: answered {} twice; trying another account",
                    failure.status.as_u16()
                );
                app.pool
                    .record_error(&id, &format!("server error {}", failure.status.as_u16()));
                return Attempt::Failed(Some(failure));
            }
            Verdict::StaleState | Verdict::Final => {
                return Attempt::Done(failure.into_response(app));
            }
        }
    }
}

/// The provider's verdict on a refusal that came inside a 200 stream, read
/// as the same error sent as a 429: the event's error is the body, and its
/// headers stand over the response's.
fn refused(
    provider: &dyn Provider,
    event: &serde_json::Value,
    headers: &HeaderMap,
    model: Option<&str>,
    now: Timestamp,
) -> Option<Verdict> {
    let error = crate::limits::event_error(event)?;
    let body = serde_json::to_vec(&serde_json::json!({ "error": error })).ok()?;
    let mut headers = headers.clone();
    headers.extend(crate::limits::event_headers(event));
    Some(provider.verdict(StatusCode::TOO_MANY_REQUESTS, &headers, &body, model, now))
}

/// The format to translate a `client` request into for an API speaking
/// `speaks`, or `None` to send it as is.
fn lane(speaks: &[Dialect], client: Dialect) -> Option<Dialect> {
    if speaks.contains(&client) || speaks.is_empty() {
        return None;
    }
    speaks
        .iter()
        .copied()
        .find(|d| translate::can_translate(client, *d))
}

/// The body to send upstream.
enum Sent {
    /// As the agent sent it, compressed or not.
    AsItCame(Bytes),
    /// Edited, as plain JSON.
    Plain(Bytes),
}

/// A request's `content-encoding`, unless it says `identity`.
fn content_encoding(headers: &HeaderMap) -> Option<&[u8]> {
    headers
        .get(http::header::CONTENT_ENCODING)
        .map(HeaderValue::as_bytes)
        .filter(|v| *v != b"identity")
}

/// A compressed body decompressed, so slopmax can read it: `(body, sent)`,
/// where `sent` is the compressed body when `body` came from it. A body
/// slopmax cannot decompress stays as it came, unread.
async fn decompressed(headers: &HeaderMap, body: Bytes) -> (Bytes, Option<Bytes>) {
    let Some(encoding) = content_encoding(headers).map(<[u8]>::to_vec) else {
        return (body, None);
    };
    // Always on the blocking pool: a small compressed body can expand to
    // megabytes, so its size says nothing about the work.
    let compressed = body.clone();
    let plain = crate::blocking::run(move || {
        crate::wire::sse::decompress(&encoding, &compressed, MAX_BODY)
    })
    .await;
    match plain {
        Some(plain) => (plain.into(), Some(body)),
        None => (body, None),
    }
}

/// A request ready to go upstream.
struct Outbound {
    url: String,
    headers: HeaderMap,
    body: Bytes,
}

/// Bodies from this size are translated on the blocking pool. A 300 KB
/// conversation takes about 2 ms to decode and encode, which every stream
/// on the thread would wait out; a small one takes less than the handoff.
const OFFLOAD: usize = 64 * 1024;

/// Runs `work` inline for a small body, else on the blocking pool.
async fn offload<T: Send + 'static>(size: usize, work: impl FnOnce() -> T + Send + 'static) -> T {
    if size < OFFLOAD {
        work()
    } else {
        crate::blocking::run(work).await
    }
}

/// `sent` without the state bound to another account `provider` finds in
/// it (`Provider::rebind`). That can mean parsing a conversation of
/// megabytes, so a large one is edited off the runtime thread.
async fn rebound(provider: &'static dyn Provider, inbound: &Inbound, sent: Sent) -> Sent {
    let body = match &sent {
        Sent::Plain(edited) => edited.clone(),
        Sent::AsItCame(_) => inbound.body.clone(),
    };
    match offload(body.len(), move || provider.rebind(&body)).await {
        Some(rebound) => Sent::Plain(rebound.into()),
        None => sent,
    }
}

/// The request for `account`: the client's own, or translated into `lane`.
/// `stripped` drops state bound to another account.
async fn outbound(
    app: &Arc<App>,
    inbound: &Inbound,
    step: &Step<'_>,
    account: &Account,
    lane: Option<Dialect>,
    stripped: bool,
    moved: bool,
) -> Result<Outbound, String> {
    let provider = step.provider.get();
    let base = provider.api(account).trim_end_matches('/');
    let Some(upstream) = lane else {
        // Only another account's advisor results need leaving out; with none
        // remembered the conversation isn't looked through.
        let sent = {
            let advisors = Some(app.advisors.lock().unwrap_or_else(|p| p.into_inner()))
                .filter(|advisors| advisors.others_made(&account.id));
            let readable = advisors
                .as_ref()
                .map(|advisors| |call: &str| advisors.readable(call, &account.id));
            inbound.body(step, readable)
        };
        let sent = match stripped && inbound.json {
            true => rebound(provider, inbound, sent).await,
            false => sent,
        };
        let mut headers = provider.headers(&inbound.parts.headers, account, moved);
        let body = match sent {
            Sent::AsItCame(body) => body,
            // An edited body goes as plain JSON, whatever it came as.
            Sent::Plain(body) => {
                headers.remove(http::header::CONTENT_ENCODING);
                body
            }
        };
        return Ok(Outbound {
            url: [base, inbound.target.path.as_str()].concat(),
            headers,
            body,
        });
    };
    let decoded = inbound.decode().await?;
    let replay = (!stripped).then(|| (Arc::clone(app), account.id.clone()));
    let (model, session, which) = (
        step.model.to_owned(),
        inbound.session.clone(),
        step.provider,
    );
    let body = offload(inbound.body.len(), move || {
        let mut request = ir::Request::clone(&decoded);
        request.model = model;
        if request.cache_key.is_none() {
            request.cache_key = session;
        }
        if let Some((app, id)) = replay {
            let replay = app.replay.lock().unwrap_or_else(|p| p.into_inner());
            restore_reasoning(&mut request, upstream, |call| replay.recall(call, &id));
        }
        let mut body = translate::encode(upstream, &request);
        which.get().shape(upstream, &mut body);
        Bytes::from(serde_json::to_vec(&body).expect("values serialize"))
    })
    .await;
    // A translated request carries no client headers: they describe the
    // client's format, not this one. slopmax names itself instead.
    let mut client = HeaderMap::new();
    client.insert("content-type", HeaderValue::from_static("application/json"));
    client.insert("accept", HeaderValue::from_static("text/event-stream"));
    client.insert(
        "user-agent",
        HeaderValue::from_static(concat!("slopmax/", env!("CARGO_PKG_VERSION"))),
    );
    Ok(Outbound {
        url: format!("{base}{}", translate::path(upstream)),
        headers: provider.headers(&client, account, moved),
        body,
    })
}

/// Puts reasoning the upstream gave on an earlier turn back before the
/// calls it led to, when `recall` still has it: Responses' sealed state, or
/// the text a Chat model thought, which thinking models such as DeepSeek's
/// require back and Claude Code never saw.
fn restore_reasoning(
    request: &mut ir::Request,
    upstream: Dialect,
    recall: impl Fn(&str) -> Option<String>,
) {
    for message in &mut request.messages {
        let first_call = message
            .parts
            .iter()
            .position(|p| matches!(p, Part::Call(_)));
        let Some(at) = first_call else { continue };
        let Part::Call(call) = &message.parts[at] else {
            continue;
        };
        let Some(state) = recall(&call.id) else {
            continue;
        };
        let reasoning = match upstream {
            Dialect::Responses => ir::Reasoning {
                text: String::new(),
                opaque: Some(state),
            },
            // A client that kept the text sent it back itself.
            _ if message
                .parts
                .iter()
                .any(|p| matches!(p, Part::Reasoning(r) if !r.text.is_empty())) =>
            {
                continue;
            }
            _ => ir::Reasoning {
                text: state,
                opaque: None,
            },
        };
        message.parts.insert(at, Part::Reasoning(reasoning));
    }
}

/// Whether one of the step's accounts takes `dialect` as is.
fn speaks(app: &App, step: &Step, dialect: Dialect) -> bool {
    let provider = step.provider.get();
    app.pool
        .accounts()
        .iter()
        .filter(|a| step.accounts.contains(&a.id.as_str()))
        .any(|a| provider.dialects(a).contains(&dialect))
}

/// Counts tokens for a model Anthropic does not serve: an estimate, since
/// only the model's own API could say exactly.
fn count_tokens(inbound: &Inbound) -> Response {
    let estimate = inbound.body.len().div_ceil(4);
    json_reply(
        StatusCode::OK,
        &serde_json::json!({ "input_tokens": estimate }),
    )
}

/// Redeems a banked reset credit on a spent account of `provider`, if it
/// grants them. Returns the account that can serve again, if any.
async fn rescue(app: &App, provider: ProviderId) -> Option<String> {
    let credits = provider.get().credits()?;
    let agent = app.pool.agent(provider);
    if credits.needs_agent() && agent.is_none() {
        return None;
    }
    let _redeeming = app.redeeming.lock().await;
    let now = Timestamp::now();
    let accounts: Vec<Arc<Account>> = app
        .pool
        .accounts()
        .iter()
        .filter(|&a| a.provider == provider && !a.disabled && a.auth_error.is_none())
        .cloned()
        .collect();
    // Another request may have redeemed while this one waited for the lock.
    if let Some(free) = accounts.iter().find(|a| {
        let state = app.pool.state(&a.id);
        !state.is_blocked(now) && !state.limits.included_exhausted(now)
    }) {
        return Some(free.id.clone());
    }
    let mut spent: Vec<(Arc<Account>, Timestamp)> = accounts
        .into_iter()
        .filter_map(|a| {
            let state = app.pool.state(&a.id);
            let until = state
                .blocked_until
                .max(state.limits.exhausted_until(now))
                .or_else(|| state.limits.included_exhausted(now).then_some(now))?;
            (state.credits_left(now) > 0).then_some((a, until))
        })
        .collect();
    // Free the account that would otherwise stay blocked the longest.
    spent.sort_by_key(|(_, until)| std::cmp::Reverse(*until));
    for (picked, _) in spent {
        let Some(account) = app.ready(&picked).await else {
            continue;
        };
        // The soonest to expire, if the list is known; else the provider
        // chooses, as listing now would hold up the request.
        let state = app.pool.state(&account.id);
        let credit = state.unexpired_credits(now).next().map(|c| c.id.clone());
        match credits
            .redeem(
                &app.auth_http,
                &account,
                agent.as_deref(),
                credit.as_deref(),
                None,
            )
            .await
        {
            Ok(Outcome::Reset) => {
                log::info!("{}: redeemed a limit reset", account.id);
                app.pool
                    .record_reset(&account.id, Timestamp::now(), credit.as_deref());
                return Some(account.id.clone());
            }
            Ok(outcome) => log::info!("{}: limit reset not used ({outcome:?})", account.id),
            Err(e) => log::warn!("{}: redeeming a limit reset: {e:#}", account.id),
        }
    }
    None
}

async fn send(app: &App, inbound: &Inbound, outbound: Outbound) -> Result<Upstream, client::Error> {
    app.http
        .request(inbound.parts.method.clone(), outbound.url)
        .headers(outbound.headers)
        .body(outbound.body)
        .send()
        .await
}

/// A successful upstream answer: the start held back while it opened, the
/// rest still to come, and an error that broke it off early, if one did.
struct Opened {
    held: Vec<Bytes>,
    body: hyper::body::Incoming,
    broke: Option<body::BoxError>,
}

impl Opened {
    /// The answer as the agent receives it, read as `shape` says, and
    /// recorded when it ends.
    fn relay(self, wire: Dialect, shape: Shape, settle: Settle) -> Relay<hyper::body::Incoming> {
        let relay = Relay::new(self.body, self.held, wire, shape, settle, relay::STALL);
        match self.broke {
            Some(error) => relay.broken(error),
            None => relay,
        }
        .settled_if_ended()
    }
}

/// Streams a successful response to the agent as it came, with the
/// upstream's headers.
fn stream_back(
    app: &Arc<App>,
    dialect: Dialect,
    settle: Settle,
    mut headers: HeaderMap,
    opened: Opened,
) -> Response {
    let status = settle.status();
    let provider = settle.provider();
    let shape = relay::shape(&headers);
    keep_returnable(&mut headers);
    app.show_pool(provider, &mut headers);
    let mut out = Response::new(body::boxed(opened.relay(dialect, shape, settle)));
    *out.status_mut() = status;
    *out.headers_mut() = headers;
    out
}

/// Tells a translated answer to the agent in its own format: streamed, or
/// collected into one reply when it did not ask for a stream.
async fn translate_back(
    app: &Arc<App>,
    inbound: &Inbound,
    settle: Settle,
    upstream: Dialect,
    headers: &HeaderMap,
    opened: Opened,
) -> Response {
    let client = inbound.target.dialect;
    let request = inbound
        .decoded()
        .expect("translated requests were decoded first");
    // Answer under the name the client asked for.
    let model = inbound
        .model
        .clone()
        .unwrap_or_else(|| request.model.clone());
    let json = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("json"));
    let watch = remembering(app, settle.account().to_owned(), upstream);
    let decoder = translate::Decoder::new(upstream, request);
    if request.stream {
        let body = body::boxed(opened.relay(upstream, relay::shape(headers), settle));
        let encoder =
            translate::Encoder::for_request(client, request, &model, inbound.wants_usage());
        let stream = Transcode::new(body, json, decoder, encoder, watch);
        let mut out = Response::new(body::boxed(stream));
        out.headers_mut().insert(
            "content-type",
            HeaderValue::from_static("text/event-stream"),
        );
        out.headers_mut()
            .insert("cache-control", HeaderValue::from_static("no-cache"));
        return out;
    }
    // Read whole, then recorded once with the status the agent gets.
    let mut tap = Tap::new(upstream, relay::shape(headers));
    let bytes = match read_whole(opened).await {
        Ok(bytes) => bytes,
        Err((end, e)) => {
            settle.record(tap.finish(), None, end, StatusCode::BAD_GATEWAY);
            let message = format!("reading the upstream answer failed: {e}");
            return error(Some(client), StatusCode::BAD_GATEWAY, &message);
        }
    };
    tap.feed(&bytes);
    let first_byte = Some(Instant::now());
    let answer = Answer::collect(transcode::events(decoder, json, &bytes, watch));
    let failed = |failure: &ir::Failure| {
        let status = StatusCode::from_u16(failure.status).unwrap_or(StatusCode::BAD_GATEWAY);
        error(Some(client), status, &failure.message)
    };
    let response = match &answer.error {
        Some(failure) if answer.text.is_empty() && answer.calls.is_empty() => failed(failure),
        _ => match translate::whole(client, request, &answer, &model) {
            Ok(reply) => json_reply(StatusCode::OK, &reply),
            Err(failure) => failed(&failure),
        },
    };
    settle.record(tap.finish(), first_byte, End::Complete, response.status());
    response
}

/// A whole answer: the held start and the rest, within the stall limit.
async fn read_whole(opened: Opened) -> Result<Bytes, (End, body::BoxError)> {
    if let Some(error) = opened.broke {
        return Err((End::UpstreamError, error));
    }
    let rest = body::read(opened.body, MAX_BODY);
    let rest = match tokio::time::timeout(relay::STALL, rest).await {
        Ok(read) => read.map_err(|e| (End::UpstreamError, e))?,
        Err(_) => return Err((End::Stalled, "the upstream sent nothing in time".into())),
    };
    if opened.held.is_empty() {
        return Ok(rest);
    }
    let mut whole = opened.held.concat();
    whole.extend_from_slice(&rest);
    Ok(whole.into())
}

/// Watches a translated answer for reasoning, to restore it before the
/// calls it led to on the next turn: Responses' sealed state, or a Chat
/// model's reasoning text.
fn remembering(app: &Arc<App>, account: String, upstream: Dialect) -> Watch {
    let app = Arc::clone(app);
    let mut pending = String::new();
    Box::new(move |event| match (event, upstream) {
        (Event::State(state), Dialect::Responses) => pending.clone_from(state),
        (Event::Reasoning(text), Dialect::Chat) => pending.push_str(text),
        (Event::Call(call), _) if !pending.is_empty() => {
            let mut replay = app.replay.lock().unwrap_or_else(|p| p.into_inner());
            replay.remember(&call.id, &account, std::mem::take(&mut pending));
        }
        _ => {}
    })
}

/// The response when no account can take the request; `unreachable` when
/// the last account tried could not be reached.
fn give_up(
    app: &App,
    dialect: Dialect,
    provider: ProviderId,
    unavailable: Option<Unavailable>,
    last: Option<Failure>,
    unreachable: bool,
) -> Response {
    let until = unavailable.as_ref().and_then(|u| u.until);
    let busy = unavailable.as_ref().is_some_and(|u| u.busy);
    match (last, until) {
        // Some account is only throttled, so back soon: the agent is told to
        // retry then. Codex ends the turn on the provider's own 429.
        (_, Some(until)) if busy => busy_now(dialect, provider, until),
        // Every account is spent: report the earliest reset, in the shape the
        // agent shows as its own usage-limit message.
        (Some(failure), Some(until)) if failure.exhausted => {
            limit_reached(dialect, provider, until)
        }
        (Some(failure), _) => failure.into_response(app),
        (None, Some(until)) => limit_reached(dialect, provider, until),
        (None, None) => {
            let reason = unavailable
                .as_ref()
                .map_or("no account could take the request", |u| u.reason.as_str());
            let message = if unreachable {
                format!("{reason}. Check your network, or run `slopmax proxy logs`.")
            } else {
                reason.to_owned()
            };
            error(Some(dialect), StatusCode::SERVICE_UNAVAILABLE, &message)
        }
    }
}

/// The answer while the provider throttles every account: an overloaded
/// error the agent retries on its own after `retry-after`. A usage-limit
/// message would end the agent's turn instead (Codex), or read as a quota
/// reset to apps that schedule the next turn from the error's text.
fn busy_now(dialect: Dialect, provider: ProviderId, until: Timestamp) -> Response {
    let wait = until.duration_since(Timestamp::now()).as_secs().max(1);
    let message = format!(
        "slopmax: every {} account is busy (retry after {}); `slopmax status` for details",
        provider.spec().title,
        reset_after(wait)
    );
    let status = match dialect {
        Dialect::Messages => StatusCode::from_u16(529).expect("529 is a valid status"),
        Dialect::Responses | Dialect::Chat => StatusCode::SERVICE_UNAVAILABLE,
    };
    let mut response = error(Some(dialect), status, &message);
    response
        .headers_mut()
        .insert("retry-after", HeaderValue::from(wait));
    response
}

fn limit_reached(dialect: Dialect, provider: ProviderId, until: Timestamp) -> Response {
    let now = Timestamp::now();
    let wait = until.duration_since(now).as_secs().max(1);
    let message = format!(
        "slopmax: every {} account is rate limited (reset after {}); `slopmax status` for details",
        provider.spec().title,
        reset_after(wait)
    );
    let (body, extra) = dialect.limit_reached(&message, until, now);
    let mut response = json_reply(StatusCode::TOO_MANY_REQUESTS, &body);
    let headers = response.headers_mut();
    headers.insert("retry-after", HeaderValue::from(wait));
    for (name, value) in extra {
        if let Ok(value) = HeaderValue::from_str(&value) {
            headers.insert(name, value);
        }
    }
    response
}

/// The wait in a gateway's `(reset after 2h 5m 12s)`, to the second. Claude
/// Code tells a session keyed to a gateway nothing of the reset headers, so
/// clients that run it, such as T3 Code, read when it can serve again from
/// the error's text.
pub(super) fn reset_after(secs: i64) -> String {
    let parts: Vec<String> = [
        (secs / 3600, "h"),
        (secs % 3600 / 60, "m"),
        (secs % 60, "s"),
    ]
    .into_iter()
    .filter(|&(n, _)| n > 0)
    .map(|(n, unit)| format!("{n}{unit}"))
    .collect();
    if parts.is_empty() {
        "1s".into()
    } else {
        parts.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    async fn read(response: Response) -> (u16, Value) {
        let status = response.status().as_u16();
        let bytes = body::read_all(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    /// The message an error reply carries, whatever its format.
    fn message(body: &Value) -> &str {
        body.pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap()
    }

    #[tokio::test]
    async fn upstream_errors_are_retold_with_their_message() {
        let bodies: [&[u8]; 5] = [
            br#"{"error":{"message":"from error.message"}}"#,
            br#"{"response":{"error":{"message":"from response.error"}}}"#,
            br#"{"error":"a bare error string"}"#,
            br#"{"detail":"a detail"}"#,
            br#"{"message":"a message"}"#,
        ];
        let expected = [
            "from error.message",
            "from response.error",
            "a bare error string",
            "a detail",
            "a message",
        ];
        for (body, expected) in bodies.into_iter().zip(expected) {
            let (status, reply) = read(retold(Dialect::Chat, StatusCode::BAD_REQUEST, body)).await;
            assert_eq!(status, 400);
            assert_eq!(message(&reply), expected);
        }
    }

    #[tokio::test]
    async fn a_failure_event_inside_a_stream_is_found() {
        let stream = concat!(
            "data: {\"type\":\"response.created\"}\n\n",
            "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"overloaded now\"}}}\n\n",
        );
        let (status, reply) = read(retold(Dialect::Chat, StatusCode::OK, stream.as_bytes())).await;
        assert_eq!(status, 200);
        assert_eq!(message(&reply), "overloaded now");
    }

    #[tokio::test]
    async fn unreadable_errors_pass_their_first_500_bytes() {
        let long = "x".repeat(800);
        let (_, reply) = read(retold(
            Dialect::Chat,
            StatusCode::BAD_GATEWAY,
            long.as_bytes(),
        ))
        .await;
        assert_eq!(message(&reply).len(), 500);
    }

    #[tokio::test]
    async fn codex_hears_a_conversation_too_long_as_its_context_full() {
        let bodies: [(StatusCode, &[u8]); 4] = [
            (
                StatusCode::BAD_REQUEST,
                br#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 210000 tokens > 200000 maximum"}}"#,
            ),
            (
                StatusCode::BAD_REQUEST,
                br#"{"error":{"message":"This model's maximum context length is 131072 tokens. However, you requested 140000 tokens.","type":"invalid_request_error","code":"context_length_exceeded"}}"#,
            ),
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                br#"{"error":{"message":"Input exceeds the context window of this model"}}"#,
            ),
            (
                StatusCode::OK,
                b"data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"too much\"}}}\n\n",
            ),
        ];
        for (status, body) in bodies {
            for client in [Dialect::Responses, Dialect::Chat] {
                let (code, reply) = read(retold(client, status, body)).await;
                assert_eq!(code, 400, "{client:?} {status}");
                assert_eq!(reply["error"]["code"], "context_length_exceeded");
                assert!(!message(&reply).is_empty());
            }
            // Claude Code reads Claude's own words.
            let (_, reply) = read(retold(Dialect::Messages, status, body)).await;
            assert!(reply["error"].get("code").is_none());
        }
        // Other refusals keep their kind, and a server error isn't the
        // request's length.
        let other = br#"{"error":{"message":"tools[0].name is invalid"}}"#;
        let (_, reply) = read(retold(Dialect::Responses, StatusCode::BAD_REQUEST, other)).await;
        assert!(reply["error"].get("code").is_none());
        let busy = br#"{"error":{"message":"prompt is too long for the queue"}}"#;
        let (code, reply) = read(retold(Dialect::Responses, StatusCode::BAD_GATEWAY, busy)).await;
        assert_eq!(code, 502);
        assert!(reply["error"].get("code").is_none());
    }

    #[tokio::test]
    async fn claude_code_hears_server_errors_as_overloaded() {
        let body = br#"{"error":{"message":"upstream broke"}}"#;
        let (status, reply) = read(retold(Dialect::Messages, StatusCode::BAD_GATEWAY, body)).await;
        assert_eq!(status, 529);
        assert_eq!(reply["error"]["type"], "overloaded_error");
        assert_eq!(message(&reply), "upstream broke");
        // Other formats keep the status, as do client errors.
        let (status, _) = read(retold(Dialect::Chat, StatusCode::BAD_GATEWAY, body)).await;
        assert_eq!(status, 502);
        let (status, _) = read(retold(Dialect::Messages, StatusCode::NOT_FOUND, body)).await;
        assert_eq!(status, 404);
    }

    #[test]
    fn refusals_are_logged_with_their_reason() {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", HeaderValue::from_static("12"));
        headers.insert("request-id", HeaderValue::from_static("req_1"));
        headers.insert("authorization", HeaderValue::from_static("Bearer secret"));
        let failure = Failure {
            status: StatusCode::TOO_MANY_REQUESTS,
            headers,
            body: Bytes::from_static(
                br#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
            ),
            exhausted: false,
            client: None,
            provider: ProviderId::Claude,
        };
        assert_eq!(
            refusal_line(&failure),
            r#"429 rate_limit_error: "slow down" (retry-after=12, request-id=req_1)"#
        );
        let bare = Failure {
            headers: HeaderMap::new(),
            body: Bytes::from_static(b"<html>"),
            ..failure
        };
        assert_eq!(refusal_line(&bare), "429");
    }

    #[tokio::test]
    async fn a_busy_pool_asks_for_a_retry_and_a_spent_one_reports_its_limit() {
        let until = Timestamp::now() + SignedDuration::from_secs(90);
        for (dialect, status) in [
            (Dialect::Messages, 529),
            (Dialect::Responses, 503),
            (Dialect::Chat, 503),
        ] {
            let busy = busy_now(dialect, ProviderId::Codex, until);
            let wait: u64 = busy.headers()["retry-after"]
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            assert!((88..=90).contains(&wait), "{wait}");
            assert!(
                !busy
                    .headers()
                    .contains_key("anthropic-ratelimit-unified-status")
            );
            let (got, body) = read(busy).await;
            assert_eq!(got, status, "{dialect:?}");
            assert_ne!(body["error"]["type"], "usage_limit_reached");
            let text = message(&body);
            assert!(
                text.contains("every ChatGPT account is busy (retry after 1m"),
                "{text}"
            );
            assert!(!text.contains("reset after"), "{text}");

            let (got, body) = read(limit_reached(dialect, ProviderId::Codex, until)).await;
            assert_eq!(got, 429, "{dialect:?}");
            assert!(message(&body).contains("(reset after 1m"));
        }
    }

    #[test]
    fn waits_read_as_a_gateways_reset() {
        assert_eq!(reset_after(7512), "2h 5m 12s");
        assert_eq!(reset_after(7200), "2h");
        assert_eq!(reset_after(187_260), "52h 1m");
        assert_eq!(reset_after(42), "42s");
        assert_eq!(reset_after(0), "1s");
    }

    #[test]
    fn the_earliest_return_wins_across_steps() {
        let at = |s| Timestamp::from_second(s).unwrap();
        let none = |until: Option<Timestamp>, reason: &str| Unavailable {
            until,
            busy: false,
            reason: reason.into(),
        };
        let first = sooner(None, none(Some(at(500)), "first"));
        assert_eq!(first.until, Some(at(500)));
        let both = sooner(Some(first.clone()), none(Some(at(300)), "second"));
        assert_eq!(both.until, Some(at(300)));
        // The first step's reason is kept.
        assert_eq!(both.reason, "first");
        assert_eq!(
            sooner(Some(none(None, "a")), none(Some(at(9)), "b")).until,
            Some(at(9))
        );
        assert_eq!(sooner(Some(first), none(None, "b")).until, Some(at(500)));
    }
}
