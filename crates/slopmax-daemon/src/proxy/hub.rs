//! CLIProxyAPI's management API, as far as tools that show a hub's quotas
//! use it. T3 Code's usage-limit sources are one: given a hub's URL and
//! management key, they list its accounts, read each account's usage and
//! limit resets, and redeem resets.
//!
//! Those tools make their reads through `api-call`, which names a request
//! to send with an account's token. slopmax answers only the usage and
//! limit-reset requests a provider's own client makes, in that provider's
//! shape: ChatGPT's reset credits, Claude's reset grants (`cedar_ember`),
//! and Grok's reset coupons. Usage comes from the readings it already keeps,
//! and every other request is refused, so no token leaves it.

use std::sync::Arc;

use http::{HeaderMap, Method, StatusCode};
use hyper::body::Incoming;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use slopmax_api::tailnet::Access;

use super::tailnet::Seen;
use super::{App, Denied, RedeemError, caller, constant_time_eq, json_reply};
use crate as daemon;
use crate::account::Account;
use crate::config::Config;
use crate::limits::{Limits, Window};
use crate::net::body;
use crate::net::server::{Request, Response};
use crate::provider::ProviderId;
use crate::provider::credits::{Credit, Outcome};
use crate::provider::grok::credits as coupons;
use crate::time::{SignedDuration, Timestamp};

const CLAUDE_USAGE: &str = "https://api.anthropic.com/api/oauth/usage";
const CODEX_USAGE: &str = "https://chatgpt.com/backend-api/wham/usage";
const CODEX_CREDITS: &str = "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits";
const CODEX_CONSUME: &str = "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits/consume";
/// Claude's account profile: tools read the organization a reset grant is
/// spent against from it.
const CLAUDE_PROFILE: &str = "https://api.anthropic.com/api/oauth/profile";
/// Where Claude spends a reset grant: `{org}/reset_rate_limits`.
const CLAUDE_ORGS: &str = "https://api.anthropic.com/api/organizations/";
/// The program Claude's reset grants belong to.
const CLAUDE_PROGRAM: &str = "cedar_ember";
/// xAI's billing, which tools read with `?format=credits`.
const GROK_BILLING: &str = "https://cli-chat-proxy.grok.com/v1/billing";
/// How long a credit list is reused. Tools read it on every refresh, and it
/// changes only when a credit is granted or spent.
const CREDITS_FRESH: SignedDuration = SignedDuration::from_mins(5);

/// A provider's status and body, as `api-call` relays them.
type Answer = Result<Value, (StatusCode, String)>;

/// Answers a request under `/v0/management/`.
///
/// Listing the accounts and reading their usage and credits show what
/// slopmax's page shows, so whoever may look at slopmax may: a tailnet
/// login in `[tailscale] users` needs no key, as on the page. Spending a
/// credit and clearing an account's blocks change slopmax, so they need
/// whoever may manage it.
pub(super) async fn handle(app: Arc<App>, request: Request, seen: &Seen) -> Response {
    let (parts, incoming) = request.into_parts();
    if let Some(refused) = refusal(&app, &parts.headers, seen, Access::View).await {
        return refused;
    }
    let path = parts.uri.path().trim_start_matches("/v0/management/");
    match (parts.method.clone(), path) {
        (Method::GET, "auth-files") => auth_files(&app),
        (Method::POST, "api-call") => match read_json::<Call>(incoming).await {
            Some(call) => {
                if call.spends()
                    && let Some(refused) = refusal(&app, &parts.headers, seen, Access::Admin).await
                {
                    return refused;
                }
                api_call(&app, call).await
            }
            None => fail(StatusCode::BAD_REQUEST, "invalid body"),
        },
        (Method::POST, "reset-quota") => {
            if let Some(refused) = refusal(&app, &parts.headers, seen, Access::Admin).await {
                return refused;
            }
            match read_json::<Index>(incoming).await {
                Some(Index { auth_index }) => reset_quota(app, &auth_index),
                None => fail(StatusCode::BAD_REQUEST, "auth_index is required"),
            }
        }
        _ => fail(
            StatusCode::NOT_FOUND,
            "slopmax serves auth-files, api-call, and reset-quota of CLIProxyAPI's management API",
        ),
    }
}

/// The answer to a caller who may not do what `need`s, with the
/// management key or as [`caller`] takes them. A caller slopmax doesn't
/// know hears to use the management key; a tailnet login, what it lacks.
async fn refusal(
    app: &Arc<App>,
    headers: &HeaderMap,
    seen: &Seen,
    need: Access,
) -> Option<Response> {
    let config = app.config();
    if has_management_key(&config, headers) {
        return None;
    }
    match caller(app, &config, headers, seen, need).await {
        Ok(_) => None,
        Err(Denied::NoKey) => Some(fail(
            StatusCode::UNAUTHORIZED,
            "missing or invalid management key; use slopmax's api_key",
        )),
        Err(denied) => {
            let (status, message) = denied.answer();
            Some(fail(status, &message))
        }
    }
}

/// CLIProxyAPI also takes its key in `x-management-key`.
fn has_management_key(config: &Config, headers: &HeaderMap) -> bool {
    headers
        .get("x-management-key")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|key| constant_time_eq(key.trim().as_bytes(), config.api_key.as_bytes()))
}

async fn read_json<T: DeserializeOwned>(incoming: Incoming) -> Option<T> {
    let bytes = body::read(incoming, 64 * 1024).await.ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// An error in CLIProxyAPI's shape.
fn fail(status: StatusCode, message: &str) -> Response {
    json_reply(status, &json!({ "error": message }))
}

/// The subscription account an `auth_index` names: slopmax's account id.
fn find(app: &App, index: &str) -> Option<Account> {
    let index = index.trim();
    app.pool
        .accounts()
        .iter()
        .find(|a| a.id == index && a.provider.spec().is_subscription())
        .map(|a| Account::clone(a))
}

/// The subscription accounts, in the shape of the `auth-files` reply.
fn auth_files(app: &App) -> Response {
    let now = Timestamp::now();
    let files: Vec<Value> = app
        .pool
        .accounts()
        .iter()
        .filter(|a| a.provider.spec().is_subscription())
        .map(|account| {
            let status = match (&account.auth_error, account.disabled) {
                (Some(_), _) => "error",
                (None, true) => "disabled",
                (None, false) => "active",
            };
            let mut file = json!({
                "id": account.id,
                "auth_index": account.id,
                "name": format!("{}.json", account.id),
                "type": kind(account.provider),
                "provider": kind(account.provider),
                "label": account.name(),
                "status": status,
                "disabled": account.disabled,
                "unavailable": account.auth_error.is_some()
                    || app.pool.state(&account.id).is_blocked(now),
                "priority": account.priority,
            });
            // Clients read these as strings when present, so absent values
            // are left out rather than sent as null.
            if let Some(email) = &account.email {
                file["email"] = json!(email);
            }
            if let Some(error) = &account.auth_error {
                file["status_message"] = json!(error);
            }
            if let Some(token) = id_token(account) {
                file["id_token"] = token;
            }
            file
        })
        .collect();
    json_reply(StatusCode::OK, &json!({ "files": files }))
}

/// The `id_token` claims of an account's `auth-files` entry. Clients read
/// `chatgpt_account_id` as the account's workspace and tell apart by it
/// the logins of one email: a Codex account's ChatGPT workspace, a Claude
/// account's organization, which T3 Code also takes as the workspace of a
/// Claude Code sign-in. Without it two organizations of one email read as
/// one account.
pub(super) fn id_token(account: &Account) -> Option<Value> {
    let mut token = json!({});
    match account.provider {
        ProviderId::Codex => {
            if let Some(id) = &account.account_id {
                token["chatgpt_account_id"] = json!(id);
            }
            if let Some(plan) = &account.plan {
                token["chatgpt_plan_type"] = json!(plan);
            }
        }
        ProviderId::Claude => {
            let org = account.org_id.as_deref().map(str::trim);
            token["chatgpt_account_id"] = json!(org.filter(|o| !o.is_empty())?);
        }
        _ => return None,
    }
    Some(token)
}

/// An `api-call` request. The headers it asks for are read only for the
/// format of the answer: slopmax answers from its own state and sends with
/// its own credentials.
#[derive(Debug, Deserialize)]
struct Call {
    #[serde(alias = "authIndex", alias = "AuthIndex", default)]
    auth_index: String,
    #[serde(default)]
    method: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    header: serde_json::Map<String, Value>,
    #[serde(default)]
    data: String,
}

impl Call {
    /// The URL it names, without the query, which only picks a format: the
    /// answer is slopmax's own either way.
    fn target(&self) -> &str {
        let url = self.url.trim();
        url.split_once('?').map_or(url, |(path, _)| path)
    }

    /// Whether the query asks for `key` (as `key=1` or `key=true`).
    fn asks(&self, key: &str) -> bool {
        let query = self.url.trim().split_once('?').map_or("", |(_, q)| q);
        query.split('&').any(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, "1"));
            k == key && matches!(v, "1" | "true")
        })
    }

    /// A header it names, any case; the first value of a list.
    fn header(&self, name: &str) -> Option<&str> {
        let (_, value) = self
            .header
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))?;
        match value {
            Value::String(text) => Some(text),
            Value::Array(values) => values.first()?.as_str(),
            _ => None,
        }
    }

    /// Whether it spends a limit reset, which changes slopmax.
    fn spends(&self) -> bool {
        self.method.trim().eq_ignore_ascii_case("POST")
            && (self.target() == CODEX_CONSUME
                || self.target() == coupons::REDEEM
                || claude_claim(self.target()).is_some())
    }

    /// Whether it speaks gRPC-Web as text, base64, which a JSON string
    /// carries whole; binary gRPC-Web is passed as a string as it is.
    fn grpc_text(&self) -> bool {
        ["content-type", "accept"]
            .iter()
            .filter_map(|name| self.header(name))
            .any(|value| value.contains("grpc-web-text"))
    }
}

/// The organization a Claude reset claim names, from its URL.
fn claude_claim(url: &str) -> Option<&str> {
    let org = url
        .strip_prefix(CLAUDE_ORGS)?
        .strip_suffix("/reset_rate_limits")?;
    (!org.is_empty() && !org.contains('/')).then_some(org)
}

async fn api_call(app: &App, call: Call) -> Response {
    let Some(account) = find(app, &call.auth_index) else {
        return fail(StatusCode::BAD_REQUEST, "no account has this auth_index");
    };
    let now = Timestamp::now();
    let method = call.method.trim().to_ascii_uppercase();
    let target = call.target();
    if account.provider == ProviderId::Grok
        && method == "POST"
        && (target == coupons::LIST || target == coupons::REDEEM)
    {
        return grok_coupons(app, &account, &call).await;
    }
    let answer = match (method.as_str(), target, account.provider) {
        ("GET", CLAUDE_USAGE, ProviderId::Claude) => match reading(app, &account) {
            Ok(limits) if call.asks(CLAUDE_PROGRAM) => {
                let mut usage = claude_usage(&limits, now);
                usage[CLAUDE_PROGRAM] = claude_grants(app, &account, &limits, now).await;
                Ok(usage)
            }
            read => read.map(|limits| claude_usage(&limits, now)),
        },
        ("GET", CLAUDE_PROFILE, ProviderId::Claude) => Ok(claude_profile(&account)),
        ("POST", url, ProviderId::Claude) if claude_claim(url).is_some() => {
            let org = claude_claim(url).unwrap_or_default();
            claude_claim_grant(app, &account, org, &call.data).await
        }
        ("GET", CODEX_USAGE, ProviderId::Codex) => {
            reading(app, &account).map(|limits| codex_usage(&account, &limits, now))
        }
        ("GET", CODEX_CREDITS, ProviderId::Codex) => credit_list(app, &account).await,
        ("GET", GROK_BILLING, ProviderId::Grok) => {
            reading(app, &account).map(|limits| grok_usage(&limits, now))
        }
        ("POST", CODEX_CONSUME, ProviderId::Codex) => consume(app, &account, &call.data).await,
        _ => {
            return fail(
                StatusCode::FORBIDDEN,
                "slopmax answers only the usage and reset-credit calls of its accounts; \
                 it does not send their tokens elsewhere",
            );
        }
    };
    let (status, body) = match answer {
        Ok(body) => (StatusCode::OK, body),
        Err((status, message)) => (status, json!({ "error": { "message": message } })),
    };
    relayed(status, "application/json", body.to_string())
}

/// What `api-call` answers: the provider's status, headers, and body.
fn relayed(status: StatusCode, content_type: &str, body: String) -> Response {
    json_reply(
        StatusCode::OK,
        &json!({
            "status_code": status.as_u16(),
            "header": { "Content-Type": [content_type] },
            "body": body,
        }),
    )
}

fn signed_out() -> (StatusCode, String) {
    (
        StatusCode::UNAUTHORIZED,
        "the account needs signing in again".into(),
    )
}

/// The account's usage windows as slopmax last read them, from its usage
/// polls and the headers of every response.
fn reading(app: &App, account: &Account) -> Result<Limits, (StatusCode, String)> {
    if account.auth_error.is_some() {
        return Err(signed_out());
    }
    let state = app.pool.state(&account.id);
    let mut limits = state.limits;
    if state
        .blocked_until
        .is_some_and(|until| until > Timestamp::now())
        && let Some(credits) = &mut limits.usage_credits
    {
        credits.available = false;
    }
    if limits.observed_at.is_none() {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "slopmax has not read this account's usage yet".into(),
        ));
    }
    Ok(limits)
}

/// A reading in the shape of Anthropic's `GET /api/oauth/usage`.
fn claude_usage(limits: &Limits, now: Timestamp) -> Value {
    let shared = |span: &str| {
        limits
            .windows
            .iter()
            .find(|w| w.span == span && w.model.is_none())
            .map(|w| json!({ "utilization": w.used_at(now), "resets_at": reset(w, now) }))
    };
    let scoped: Vec<Value> = limits
        .windows
        .iter()
        .filter_map(|w| {
            let model = w.model.as_ref()?;
            Some(json!({
                "kind": "weekly_scoped",
                "percent": w.used_at(now),
                "resets_at": reset(w, now),
                "scope": { "model": { "display_name": model } },
            }))
        })
        .collect();
    let mut usage =
        json!({ "five_hour": shared("5h"), "seven_day": shared("7d"), "limits": scoped });
    if let Some(credits) = &limits.usage_credits {
        // T3 Code reads spend.used / spend.limit, falling back to
        // extra_usage. Keep the meter visible when a balance runs out.
        let enabled = credits.enabled.unwrap_or(credits.available);
        let percent = credits
            .used
            .zip(credits.limit)
            .filter(|(_, cap)| *cap > 0.0)
            .map(|(used, cap)| 100.0 * used / cap);
        usage["extra_usage"] = json!({
            "is_enabled": enabled,
            "monthly_limit": credits.limit.map(cents),
            "used_credits": credits.used.map(cents),
            "utilization": percent,
            "currency": credits.currency,
            "decimal_places": 2,
        });
        if credits.balance.is_some() || credits.used.is_some() || credits.limit.is_some() {
            let money = |amount| {
                json!({
                    "amount_minor": cents(amount), "currency": credits.currency, "exponent": 2
                })
            };
            usage["spend"] = json!({
                "enabled": enabled,
                "used": credits.used.map(money),
                "limit": credits.limit.map(money),
                "balance": credits.balance.map(money),
            });
        }
    }
    usage
}

fn cents(amount: f64) -> i64 {
    (amount * 100.0).round() as i64
}

fn reset(window: &Window, now: Timestamp) -> Option<String> {
    window.upcoming_reset(now).map(|at| at.to_string())
}

/// A reading in the shape of ChatGPT's `GET /wham/usage`, the shortest
/// window first.
fn codex_usage(account: &Account, limits: &Limits, now: Timestamp) -> Value {
    let mut shared: Vec<&Window> = limits
        .windows
        .iter()
        .filter(|w| w.model.is_none())
        .collect();
    shared.sort_by_key(|w| span_seconds(&w.span));
    let window = |w: &&Window| {
        json!({
            "used_percent": w.used_at(now),
            "reset_at": w.upcoming_reset(now).map(Timestamp::as_second),
            "limit_window_seconds": span_seconds(&w.span),
        })
    };
    let mut usage = json!({
        "rate_limit": {
            "primary_window": shared.first().map(window),
            "secondary_window": shared.get(1).map(window),
        },
    });
    if let Some(plan) = &account.plan {
        usage["plan_type"] = json!(plan);
    }
    if let Some(count) = limits.reset_credits {
        usage["rate_limit_reset_credits"] = json!({ "available_count": count });
    }
    if let Some(credits) = &limits.usage_credits {
        usage["credits"] = crate::provider::codex::limits::credit_json(credits);
        usage["rate_limit"]["allowed"] = json!(!limits.is_exhausted(now));
        usage["rate_limit"]["limit_reached"] = json!(limits.is_exhausted(now));
        if let Some(limit) = credits.limit {
            usage["spend_control"] = json!({
                "individual_limit": { "unit": "credit", "used": credits.used, "limit": limit }
            });
        }
    }
    usage
}

/// A reading in the shape of xAI's `GET /v1/billing?format=credits`: the
/// share of the allowance used, when the period ends and any top-up.
fn grok_usage(limits: &Limits, now: Timestamp) -> Value {
    let mut config = json!({});
    if let Some(balance) = limits.usage_credits.as_ref().and_then(|c| c.balance) {
        config["prepaidBalance"] = json!({ "val": cents(balance) });
    }
    let Some(window) = limits.windows.iter().find(|w| w.model.is_none()) else {
        return json!({ "config": config });
    };
    let kind = match window.span.as_str() {
        "30d" => "USAGE_PERIOD_TYPE_MONTHLY",
        _ => "USAGE_PERIOD_TYPE_WEEKLY",
    };
    let mut period = json!({ "type": kind });
    if let Some(end) = reset(window, now) {
        period["end"] = json!(end);
    }
    config["creditUsagePercent"] = json!(window.used_at(now));
    config["currentPeriod"] = period;
    json!({ "config": config })
}

fn span_seconds(span: &str) -> i64 {
    match span {
        "5h" => 5 * 3600,
        "30d" => 30 * 86_400,
        _ => 7 * 86_400,
    }
}

/// The account's unspent reset credits, in ChatGPT's list shape.
async fn credit_list(app: &App, account: &Account) -> Answer {
    let credits: Vec<Value> = credits(app, account)
        .await?
        .iter()
        .filter_map(|c| {
            let mut credit = json!({
                "id": c.id,
                "status": "available",
                "reset_type": "codex_rate_limits",
                "expires_at": c.expires_at?.to_string(),
            });
            if let Some(at) = c.granted_at {
                credit["granted_at"] = json!(at.to_string());
            }
            Some(credit)
        })
        .collect();
    Ok(json!({ "credits": credits }))
}

async fn credits(app: &App, account: &Account) -> Result<Vec<Credit>, (StatusCode, String)> {
    let Some(lister) = account.provider.get().credits() else {
        return Ok(Vec::new());
    };
    let now = Timestamp::now();
    let state = app.pool.state(&account.id);
    // The usage reading counts them, which saves asking when there are none.
    if state.limits.reset_credits == Some(0) {
        return Ok(Vec::new());
    }
    if state
        .credits
        .as_ref()
        .is_some_and(|list| now.duration_since(list.listed_at) < CREDITS_FRESH)
    {
        return Ok(state.unexpired_credits(now).cloned().collect());
    }
    let ready = app.ready(account).await.ok_or_else(signed_out)?;
    let agent = app.pool.agent(account.provider);
    let credits = lister
        .list(&app.auth_http, &ready, agent.as_deref())
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
    app.pool.record_credits(&account.id, credits.clone(), now);
    Ok(credits)
}

/// Claude's `cedar_ember` block, as its usage gives it when asked: the
/// account's reset grants, each with the resets it has left, the one Claude
/// spends next first. Only grants that can be spent are listed, so each
/// reads as usable now. Null when they could not be listed.
async fn claude_grants(app: &App, account: &Account, limits: &Limits, now: Timestamp) -> Value {
    let Ok(credits) = credits(app, account).await else {
        return Value::Null;
    };
    let mut grants: Vec<(Credit, usize)> = Vec::new();
    for credit in credits {
        match grants.iter_mut().find(|(g, _)| g.id == credit.id) {
            Some((_, left)) => *left += 1,
            None => grants.push((credit, 1)),
        }
    }
    let at_limit = app.pool.state(&account.id).is_blocked(now)
        || limits.windows.iter().any(|w| w.used_at(now) >= 100.0);
    let next = grants.first().map(|(g, _)| g.id.clone());
    let grants: Vec<Value> = grants
        .into_iter()
        .map(|(grant, left)| {
            let mut out = json!({
                "id": grant.id,
                "resets_total": left,
                "resets_left": left,
                "paused": false,
                "usable_now": true,
                "use_requires_limit": true,
                "starts_at": grant.granted_at.map(|at| at.to_string()),
                "ends_at": grant.expires_at.map(|at| at.to_string()),
            });
            if let Some(label) = grant.title {
                out["label"] = json!(label);
            }
            if !grant.clears.is_empty() {
                out["clears"] = json!(grant.clears);
            }
            if grant.gives_back_weekly {
                out["gives_back_weekly"] = json!(true);
            }
            out
        })
        .collect();
    if grants.is_empty() {
        return json!({ "eligible": false, "ineligible_reason": "no_grant", "grants": [] });
    }
    json!({
        "eligible": true,
        "grants": grants,
        "next_grant_id": next,
        "at_limit": at_limit,
    })
}

/// Claude's `GET /api/oauth/profile`, as far as tools read it: the account's
/// email and organization.
fn claude_profile(account: &Account) -> Value {
    let mut profile = json!({ "account": {}, "organization": {} });
    if let Some(email) = &account.email {
        profile["account"]["email"] = json!(email);
    }
    if let Some(org) = &account.org_id {
        profile["organization"]["uuid"] = json!(org);
    }
    if let Some(name) = &account.org_name {
        profile["organization"]["name"] = json!(name);
    }
    profile
}

/// Spends one reset of the grant `data` names
/// (`{"program": "cedar_ember", "grant_id": …, "request_id": …}`) through
/// the account, answering in Claude's shape. The request id goes to Claude
/// as given, so a client that asks again is answered as the first time.
async fn claude_claim_grant(app: &App, account: &Account, org: &str, data: &str) -> Answer {
    #[derive(Deserialize)]
    struct Claim {
        #[serde(default)]
        program: Option<String>,
        #[serde(default)]
        grant_id: Option<String>,
        #[serde(default)]
        request_id: Option<String>,
    }
    let own = account
        .org_id
        .as_deref()
        .is_some_and(|own| own.eq_ignore_ascii_case(org));
    if !own {
        return Err((
            StatusCode::NOT_FOUND,
            "not this account's organization".into(),
        ));
    }
    let Ok(claim) = serde_json::from_slice::<Claim>(data.as_bytes()) else {
        return Err((StatusCode::BAD_REQUEST, "invalid claim".into()));
    };
    if claim
        .program
        .as_deref()
        .is_some_and(|p| p != CLAUDE_PROGRAM)
    {
        return Err((StatusCode::BAD_REQUEST, "unknown program".into()));
    }
    let grant = claim.grant_id.as_deref();
    let outcome = match app
        .redeem(account, grant, claim.request_id.as_deref())
        .await
    {
        Ok(outcome) => outcome,
        Err(RedeemError::NoResets) => Outcome::NoCredit,
        Err(RedeemError::SignedOut) => return Err(signed_out()),
        Err(RedeemError::Failed(e)) => return Err((StatusCode::BAD_GATEWAY, format!("{e:#}"))),
    };
    let mut answer = match outcome {
        Outcome::Reset => json!({ "result": "reset" }),
        Outcome::NothingToReset => json!({ "result": "not_limited" }),
        Outcome::AlreadyRedeemed => json!({ "result": "already_used" }),
        Outcome::NoCredit => json!({ "result": "ineligible", "reason": "no_grant" }),
        Outcome::Declined => json!({ "result": "cooldown" }),
    };
    if let Some(grant) = grant {
        let now = Timestamp::now();
        let state = app.pool.state(&account.id);
        let left = state
            .unexpired_credits(now)
            .filter(|c| c.id == grant)
            .count();
        answer["resets_left"] = json!(left);
    }
    Ok(answer)
}

/// Grok's reset coupons, as grok.com's billing service answers them in
/// gRPC-Web: `GetRemainingResets` lists them, `RedeemReset` spends the one
/// it names. A failure is a gRPC status, as grok.com would give it.
async fn grok_coupons(app: &App, account: &Account, call: &Call) -> Response {
    let text = call.grpc_text();
    let answer = |message: Option<Vec<u8>>, code: u32, why: &str| {
        let mut body = message.map(|m| coupons::frame(&m)).unwrap_or_default();
        body.extend(coupons::trailer(code, why));
        let (content_type, body) = if text {
            ("application/grpc-web-text+proto", coupons::to_text(&body))
        } else {
            (
                "application/grpc-web+proto",
                String::from_utf8_lossy(&body).into_owned(),
            )
        };
        relayed(StatusCode::OK, content_type, body)
    };
    let failed = |(status, message): (StatusCode, String)| {
        let code = if status == StatusCode::UNAUTHORIZED {
            coupons::UNAUTHENTICATED
        } else {
            coupons::UNAVAILABLE
        };
        answer(None, code, &message)
    };
    if call.target() == coupons::LIST {
        return match credits(app, account).await {
            Ok(listed) => answer(Some(coupons::encode_list(&listed)), coupons::OK, ""),
            Err(e) => failed(e),
        };
    }
    let token = coupons::message(&coupons::from_text(&call.data))
        .as_deref()
        .and_then(coupons::decode_redeem);
    let Some(token) = token else {
        return answer(None, 3, "a token_id is required");
    };
    match app.redeem(account, Some(&token), None).await {
        Ok(Outcome::Reset) => answer(Some(Vec::new()), coupons::OK, ""),
        Ok(Outcome::NoCredit) | Err(RedeemError::NoResets) => {
            answer(None, coupons::NOT_FOUND, "no such reset coupon")
        }
        Ok(Outcome::AlreadyRedeemed) => {
            answer(None, coupons::ALREADY_EXISTS, "the coupon was already used")
        }
        Ok(Outcome::NothingToReset | Outcome::Declined) => answer(
            None,
            coupons::FAILED_PRECONDITION,
            "the coupon can't be used now",
        ),
        Err(RedeemError::SignedOut) => failed(signed_out()),
        Err(RedeemError::Failed(e)) => answer(None, coupons::UNAVAILABLE, &format!("{e:#}")),
    }
}

/// Redeems the credit `data` names (`{"credit_id": …}`), or the soonest to
/// expire when it names none, answering in ChatGPT's shape. The client's
/// `redeem_request_id` goes to ChatGPT as given, so a client that asks
/// again, from this machine or another, is answered as it was the first time.
async fn consume(app: &App, account: &Account, data: &str) -> Answer {
    #[derive(Deserialize)]
    struct Consume {
        #[serde(default)]
        credit_id: Option<String>,
        #[serde(default)]
        redeem_request_id: Option<String>,
    }
    let Ok(asked) = serde_json::from_slice::<Consume>(data.as_bytes()) else {
        return Err((StatusCode::BAD_REQUEST, "invalid redeem request".into()));
    };
    let outcome = app
        .redeem(
            account,
            asked.credit_id.as_deref(),
            asked.redeem_request_id.as_deref(),
        )
        .await
        .map_err(|e| match e {
            RedeemError::NoResets => (
                StatusCode::BAD_REQUEST,
                "this account has no limit resets".into(),
            ),
            RedeemError::SignedOut => signed_out(),
            RedeemError::Failed(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}")),
        })?;
    Ok(json!({ "code": outcome }))
}

#[derive(Debug, Deserialize)]
struct Index {
    #[serde(alias = "authIndex", alias = "AuthIndex")]
    auth_index: String,
}

/// `reset-quota`: lifts slopmax's blocks on the account and reads its usage
/// again to learn what the windows hold now.
fn reset_quota(app: Arc<App>, index: &str) -> Response {
    let Some(account) = find(&app, index) else {
        return fail(StatusCode::NOT_FOUND, "no account has this auth_index");
    };
    let models = app.pool.clear_blocks(&account.id);
    let id = account.id.clone();
    if app.config().poll_mins > 0 && account.auth_error.is_none() {
        let polling = Arc::clone(&app);
        app.spawn(async move { daemon::poll_one(&polling, &account).await });
    }
    json_reply(
        StatusCode::OK,
        &json!({ "status": "ok", "auth_index": id, "models": models }),
    )
}

/// The kind CLIProxyAPI gives an account's login file: SuperGrok sign-ins
/// are its `xai` logins.
fn kind(provider: ProviderId) -> &'static str {
    match provider {
        ProviderId::Grok => "xai",
        other => other.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::Tokens;
    use crate::time::SignedDuration;

    fn call(method: &str, url: &str, header: Value) -> Call {
        serde_json::from_value(json!({
            "auth_index": "a", "method": method, "url": url, "header": header,
        }))
        .unwrap()
    }

    #[test]
    fn calls_that_spend_a_reset_are_told_from_reads() {
        let org = "https://api.anthropic.com/api/organizations/org-1/reset_rate_limits";
        assert_eq!(claude_claim(org), Some("org-1"));
        assert_eq!(
            claude_claim("https://api.anthropic.com/api/organizations//reset_rate_limits"),
            None
        );
        assert_eq!(
            claude_claim("https://api.anthropic.com/api/organizations/a/b/reset_rate_limits"),
            None
        );
        for url in [org, CODEX_CONSUME, coupons::REDEEM] {
            assert!(call("post", url, json!({})).spends(), "{url}");
            assert!(!call("GET", url, json!({})).spends(), "{url}");
        }
        for url in [coupons::LIST, CODEX_CREDITS, CLAUDE_USAGE] {
            assert!(!call("POST", url, json!({})).spends(), "{url}");
        }
    }

    #[test]
    fn calls_say_what_they_ask_for_in_the_query_and_headers() {
        let usage = call(
            "GET",
            "https://api.anthropic.com/api/oauth/usage?cedar_ember=1&skip_spend=1",
            json!({ "accept": ["application/grpc-web-text"] }),
        );
        assert_eq!(usage.target(), CLAUDE_USAGE);
        assert!(usage.asks("cedar_ember"));
        assert!(!usage.asks("ember"));
        assert!(!call("GET", CLAUDE_USAGE, json!({})).asks("cedar_ember"));
        assert!(usage.grpc_text());
        let binary = call(
            "POST",
            coupons::LIST,
            json!({ "Content-Type": "application/grpc-web+proto" }),
        );
        assert!(!binary.grpc_text());
        assert_eq!(
            binary.header("content-type"),
            Some("application/grpc-web+proto")
        );
    }

    #[test]
    fn supergrok_logins_list_as_cliproxyapis_xai_kind() {
        assert_eq!(kind(ProviderId::Grok), "xai");
        assert_eq!(kind(ProviderId::Codex), "codex");
    }

    #[test]
    fn logins_name_their_workspace_or_organization() {
        let mut claude = Account::new(ProviderId::Claude, Tokens::default());
        assert_eq!(id_token(&claude), None);
        claude.org_id = Some(" ".into());
        assert_eq!(id_token(&claude), None);
        claude.org_id = Some("org-1".into());
        assert_eq!(
            id_token(&claude),
            Some(json!({ "chatgpt_account_id": "org-1" }))
        );

        let mut codex = Account::new(ProviderId::Codex, Tokens::default());
        assert_eq!(id_token(&codex), Some(json!({})));
        codex.account_id = Some("ws-1".into());
        codex.plan = Some("pro".into());
        assert_eq!(
            id_token(&codex),
            Some(json!({ "chatgpt_account_id": "ws-1", "chatgpt_plan_type": "pro" }))
        );

        let grok = Account::new(ProviderId::Grok, Tokens::default());
        assert_eq!(id_token(&grok), None);
    }

    #[test]
    fn a_zero_or_reached_cap_keeps_the_monthly_meter_enabled() {
        let now = Timestamp::now();
        for cap in [0, 5000] {
            let limits = crate::provider::claude::limits::from_usage(
                &json!({
                    "extra_usage": {
                        "is_enabled":true, "monthly_limit":cap, "used_credits":cap
                    }
                }),
                now,
            );
            assert!(!limits.has_usage_credits());
            let usage = claude_usage(&limits, now);
            assert_eq!(usage["extra_usage"]["is_enabled"], true);
            assert_eq!(usage["spend"]["enabled"], true);
            assert_eq!(usage["spend"]["used"]["amount_minor"], cap);
            assert_eq!(usage["spend"]["limit"]["amount_minor"], cap);
            assert!(usage["spend"]["balance"].is_null());
        }
    }

    #[test]
    fn hub_reports_credit_balances_separately_from_spending_caps_and_resets() {
        let now = Timestamp::now();
        let mut limits = Limits {
            windows: vec![Window::new("7d", 100.0, None)],
            usage_credits: Some(crate::limits::UsageCredits {
                available: true,
                currency: Some("USD".into()),
                balance: Some(250.0),
                limit: Some(300.0),
                used: Some(5.0),
                ..Default::default()
            }),
            observed_at: Some(now),
            ..Default::default()
        };
        let claude = claude_usage(&limits, now);
        assert_eq!(claude["spend"]["balance"]["amount_minor"], 25000);
        assert_eq!(claude["extra_usage"]["monthly_limit"], 30000);
        assert_eq!(claude["extra_usage"]["used_credits"], 500);
        assert_eq!(
            grok_usage(&limits, now)["config"]["prepaidBalance"]["val"],
            25000
        );
        limits.usage_credits.as_mut().unwrap().currency = None;
        limits.reset_credits = Some(1);
        let account = Account::new(ProviderId::Codex, Tokens::default());
        let codex = codex_usage(&account, &limits, now);
        assert_eq!(codex["credits"]["balance"], "250");
        assert_eq!(codex["rate_limit"]["allowed"], true);
        assert_eq!(codex["rate_limit_reset_credits"]["available_count"], 1);
        assert_eq!(codex["spend_control"]["individual_limit"]["limit"], 300.0);
    }

    #[test]
    fn readings_take_the_providers_shapes() {
        let now = Timestamp::from_second(1_000_000).unwrap();
        let at = |hours| now + SignedDuration::from_hours(hours);
        let limits = Limits {
            windows: vec![
                Window::new("7d", 49.0, Some(at(70))),
                Window::new("5h", 43.0, Some(at(2))),
                Window {
                    model: Some("Fable".into()),
                    ..Window::new("7d", 58.0, Some(at(70)))
                },
            ],
            observed_at: Some(now),
            reset_credits: Some(2),
            ..Default::default()
        };

        let claude = claude_usage(&limits, now);
        assert_eq!(claude["five_hour"]["utilization"], 43.0);
        assert_eq!(claude["five_hour"]["resets_at"], at(2).to_string());
        assert_eq!(claude["seven_day"]["utilization"], 49.0);
        assert_eq!(claude["limits"][0]["kind"], "weekly_scoped");
        assert_eq!(claude["limits"][0]["percent"], 58.0);
        assert_eq!(
            claude["limits"][0]["scope"]["model"]["display_name"],
            "Fable"
        );

        let mut account = Account::new(ProviderId::Codex, Tokens::default());
        let codex = codex_usage(&account, &limits, now);
        // A missing plan is left out: clients reject a null one.
        assert!(codex.get("plan_type").is_none());
        let primary = &codex["rate_limit"]["primary_window"];
        assert_eq!(primary["used_percent"], 43.0);
        assert_eq!(primary["reset_at"], at(2).as_second());
        assert_eq!(primary["limit_window_seconds"], 18_000);
        let secondary = &codex["rate_limit"]["secondary_window"];
        assert_eq!(secondary["limit_window_seconds"], 604_800);
        assert_eq!(codex["rate_limit_reset_credits"]["available_count"], 2);
        account.plan = Some("pro".into());
        assert_eq!(codex_usage(&account, &limits, now)["plan_type"], "pro");

        let grok = Limits {
            windows: vec![Window::new("7d", 25.0, Some(at(70)))],
            observed_at: Some(now),
            ..Default::default()
        };
        let usage = grok_usage(&grok, now);
        assert_eq!(usage["config"]["creditUsagePercent"], 25.0);
        let period = &usage["config"]["currentPeriod"];
        assert_eq!(period["type"], "USAGE_PERIOD_TYPE_WEEKLY");
        assert_eq!(period["end"], at(70).to_string());
        let unlimited = Limits {
            windows: Vec::new(),
            ..grok
        };
        assert_eq!(grok_usage(&unlimited, now), json!({ "config": {} }));

        // Once a window resets, it reads as unused with no reset ahead.
        let later = at(3);
        let claude = claude_usage(&limits, later);
        assert_eq!(claude["five_hour"]["utilization"], 0.0);
        assert_eq!(claude["five_hour"]["resets_at"], Value::Null);
        let codex = codex_usage(&account, &limits, later);
        assert_eq!(
            codex["rate_limit"]["primary_window"]["reset_at"],
            Value::Null
        );
    }
}
