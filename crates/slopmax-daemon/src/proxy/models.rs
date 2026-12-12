//! `GET /v1/models` for OpenAI-style clients: every model a connected
//! account offers them, read from each provider and kept a while.
//!
//! Claude Code and Codex list models through their own providers' APIs
//! (see `route`); this list is for everything else, so Claude models,
//! which serve Claude Code only, are not on it. Codex's own catalog is
//! gathered here too ([`codex`]), from every account that serves it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use http::{HeaderMap, HeaderValue, StatusCode, header};
use serde_json::{Value, json};

use super::{App, json_reply};
use crate::account::Account;
use crate::config::ClientKey;
use crate::log;
use crate::net::server::Response;
use crate::provider::{ProviderId, codex::BACKEND};

/// How long a provider's list is reused.
const FRESH: Duration = Duration::from_secs(600);
/// The Codex release whose catalog ChatGPT is asked for, until a Codex
/// client says which one it runs.
const CODEX_VERSION: &str = "0.159.3";
/// How long Codex's catalog is reused. Codex asks again whenever an answer
/// names a catalog tag other than the one it holds, which with plans that
/// differ is every answer, so asking must cost ChatGPT nothing then.
const CODEX_FRESH: Duration = Duration::from_secs(60);
/// How long each account has to answer: Codex gives up on its catalog
/// after five seconds.
const CODEX_WAIT: Duration = Duration::from_secs(4);

/// Whether a `/v1/models` request wants the OpenAI-style list rather than
/// Anthropic's (Claude Code) or Codex's catalog.
pub(super) fn wants_list(headers: &HeaderMap, query: &str) -> bool {
    let claude_code = headers
        .get(http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ua| ua.starts_with("claude-cli/"));
    !claude_code && !headers.contains_key("anthropic-version") && !query.contains("client_version=")
}

/// The list, narrowed to what `key` may use when a client key asks.
pub(super) async fn list(app: &Arc<App>, key: Option<&ClientKey>) -> Response {
    let version = app
        .pool
        .codex()
        .version
        .unwrap_or_else(|| CODEX_VERSION.to_owned());
    let all = app.pool.accounts();
    let accounts = all
        .iter()
        .filter(|&a| {
            !a.disabled && a.auth_error.is_none() && a.provider.spec().agent_only.is_none()
        })
        .cloned();
    let mut lists = tokio::task::JoinSet::new();
    for account in accounts {
        let (app, version) = (Arc::clone(app), version.clone());
        lists.spawn(async move {
            let models = catalog(&app, &account, &version).await;
            (account.provider.as_str(), models)
        });
    }
    let mut models: BTreeMap<String, &str> = BTreeMap::new();
    while let Some(joined) = lists.join_next().await {
        let Ok((owner, list)) = joined else { continue };
        for id in list {
            models.entry(id).or_insert(owner);
        }
    }
    for alias in app.config().aliases.keys() {
        models.entry(alias.clone()).or_insert("slopmax");
    }
    if let Some(key) = key {
        models.retain(|id, _| key.allows(id));
    }
    let data: Vec<Value> = models
        .into_iter()
        .map(|(id, owner)| json!({"id": id, "object": "model", "created": 0, "owned_by": owner}))
        .collect();
    json_reply(StatusCode::OK, &json!({"object": "list", "data": data}))
}

/// The account's models, from the cache while fresh.
async fn catalog(app: &App, account: &Account, version: &str) -> Vec<String> {
    {
        let cache = app.catalogs.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((at, models)) = cache.get(&account.id)
            && at.elapsed() < FRESH
        {
            return models.clone();
        }
    }
    let Some(account) = app.ready(account).await else {
        return Vec::new();
    };
    let provider = account.provider.get();
    match provider.catalog(&app.auth_http, &account, version).await {
        Ok(models) => {
            let mut cache = app.catalogs.lock().unwrap_or_else(|p| p.into_inner());
            cache.insert(account.id.clone(), (Instant::now(), models.clone()));
            models
        }
        Err(e) => {
            log::warn!("{}: listing its models: {e:#}", account.id);
            Vec::new()
        }
    }
}

/// Codex's catalog as Codex reads it: the models, and the tag that tells
/// it whether the list it holds is current.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Catalog {
    models: Vec<Value>,
    etag: Option<String>,
}

/// `GET /codex/models`: every model the pool's ChatGPT plans (and the
/// OpenAI keys that serve Codex) offer it, where ChatGPT answers an account
/// with its own plan's models only. A key's catalog comes from the Codex backend too, as Codex
/// itself asks with a key; the public API has none. `None` when no account
/// answered, so the request goes on as any other.
pub(super) async fn codex(
    app: &Arc<App>,
    headers: &HeaderMap,
    path: &str,
    key: Option<&ClientKey>,
) -> Option<Response> {
    // Codex apps may be offered different catalogs.
    let originator = headers
        .get("originator")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let asked = format!("{path} {originator}");
    let kept = {
        let cache = app.codex_catalogs.lock().unwrap_or_else(|p| p.into_inner());
        cache
            .get(&asked)
            .filter(|(at, _)| at.elapsed() < CODEX_FRESH)
            .map(|(_, catalog)| catalog.clone())
    };
    let catalog = match kept {
        Some(catalog) => catalog,
        None => {
            let catalog = gather(app, headers, path).await?;
            let mut cache = app.codex_catalogs.lock().unwrap_or_else(|p| p.into_inner());
            cache.retain(|_, (at, _)| at.elapsed() < CODEX_FRESH);
            cache.insert(asked, (Instant::now(), catalog.clone()));
            catalog
        }
    };
    let mut models = catalog.models;
    if let Some(key) = key {
        models.retain(|m| m["slug"].as_str().is_some_and(|slug| key.allows(slug)));
    }
    let mut response = json_reply(StatusCode::OK, &json!({ "models": models }));
    if let Some(etag) = catalog.etag.and_then(|e| HeaderValue::from_str(&e).ok()) {
        response.headers_mut().insert(header::ETAG, etag);
    }
    Some(response)
}

/// Asks each account that serves Codex for its catalog, all at once.
async fn gather(app: &Arc<App>, headers: &HeaderMap, path: &str) -> Option<Catalog> {
    let all = app.pool.accounts();
    // Keys serve Codex's models as routing has them: with no ChatGPT
    // account at all, or as paid overflow. A model only a key has is
    // listed only then, so Codex never offers one no account will take.
    let keys = app.config().paid_overflow || !all.iter().any(|a| a.provider == ProviderId::Codex);
    let mut accounts: Vec<Arc<Account>> = all
        .iter()
        .filter(|a| !a.disabled && a.auth_error.is_none())
        .filter(|a| a.provider == ProviderId::Codex || (keys && a.provider == ProviderId::OpenAI))
        .cloned()
        .collect();
    // Where a plan and a key describe a model differently, the plan's
    // entry stands.
    accounts.sort_by_key(|a| a.provider != ProviderId::Codex);
    let asks: Vec<_> = accounts
        .into_iter()
        .map(|account| {
            let (app, headers, path) = (Arc::clone(app), headers.clone(), path.to_owned());
            tokio::spawn(async move {
                tokio::time::timeout(CODEX_WAIT, ask(&app, &account, &headers, &path))
                    .await
                    .ok()
                    .flatten()
            })
        })
        .collect();
    let asked = asks.len();
    let mut answers = Vec::new();
    for ask in asks {
        if let Ok(Some(answer)) = ask.await {
            answers.push(answer);
        }
    }
    merge(answers, asked)
}

/// One account's catalog and its tag.
async fn ask(
    app: &App,
    account: &Account,
    headers: &HeaderMap,
    path: &str,
) -> Option<(Vec<Value>, Option<String>)> {
    let account = app.ready(account).await?;
    let provider = account.provider.get();
    let url = match account.provider {
        ProviderId::Codex => format!("{}{path}", provider.api(&account).trim_end_matches('/')),
        _ => format!("{BACKEND}/codex{path}"),
    };
    let mut headers = provider.headers(headers, &account, false);
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    let response = match app.auth_http.get(url).headers(headers).send().await {
        Ok(response) => response,
        Err(e) => {
            log::warn!("{}: listing Codex's models: {e}", account.id);
            return None;
        }
    };
    let status = response.status();
    if !status.is_success() {
        log::warn!("{}: listing Codex's models: {status}", account.id);
        return None;
    }
    let etag = response
        .headers()
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body: Value = serde_json::from_slice(&response.bytes().await.ok()?).ok()?;
    let models = body.get("models")?.as_array()?.clone();
    Some((models, etag))
}

/// The catalogs as one, each model once, in the order first seen. `asked`
/// is how many accounts were asked.
fn merge(answers: Vec<(Vec<Value>, Option<String>)>, asked: usize) -> Option<Catalog> {
    let first = answers.first()?.1.clone();
    // Catalogs tagged alike are the same list, and ChatGPT's tag stays, so
    // Codex finds its list current while it is. Otherwise, untagged, or when
    // an account didn't answer, the tag is the list's own, and Codex asks
    // again once this one is no longer reused.
    let alike =
        first.is_some() && answers.len() == asked && answers.iter().all(|(_, etag)| *etag == first);
    let listed = |m: &Value| m["visibility"].as_str() == Some("list");
    let mut models: Vec<Value> = Vec::new();
    let mut at: BTreeMap<String, usize> = BTreeMap::new();
    for model in answers.into_iter().flat_map(|(models, _)| models) {
        let Some(slug) = model["slug"].as_str().map(str::to_owned) else {
            continue;
        };
        match at.get(&slug) {
            None => {
                at.insert(slug, models.len());
                models.push(model);
            }
            // A model one plan hides and another lists is listed.
            Some(&i) if listed(&model) && !listed(&models[i]) => models[i] = model,
            Some(_) => {}
        }
    }
    let etag = match alike {
        true => first,
        false => {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut hasher = DefaultHasher::new();
            Value::Array(models.clone()).to_string().hash(&mut hasher);
            Some(format!("\"slopmax-{:016x}\"", hasher.finish()))
        }
    };
    Some(Catalog { models, etag })
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    #[test]
    fn claude_code_and_codex_keep_their_own_lists() {
        let mut headers = HeaderMap::new();
        assert!(wants_list(&headers, "limit=20"));
        assert!(!wants_list(&headers, "client_version=0.159.3"));
        headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
        assert!(!wants_list(&headers, ""));
        let mut claude = HeaderMap::new();
        claude.insert(
            "user-agent",
            HeaderValue::from_static("claude-cli/2.1.287 (external, cli)"),
        );
        assert!(!wants_list(&claude, "limit=1000"));
    }

    #[test]
    fn an_untagged_catalog_gets_a_tag_of_its_own() {
        let answer = (
            vec![json!({"slug": "gpt-6-sol", "visibility": "list"})],
            None,
        );
        let merged = merge(vec![answer], 1).unwrap();
        assert!(merged.etag.unwrap().starts_with("\"slopmax-"));
    }
}
