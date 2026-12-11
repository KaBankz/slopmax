//! The invariants routing and the pool keep without checking, held to
//! property tests: Claude serves Claude Code alone and nothing is
//! translated into Anthropic's format, a subscription comes before the keys
//! that back it, a pick never lands on an account that may not serve, an
//! account found spent sits out, and counts upstreams report never stop
//! `state.toml` from saving.

use std::collections::BTreeMap;
use std::sync::Arc;

use http::{HeaderMap, HeaderValue, StatusCode};
use proptest::prelude::*;

use crate::account::{Account, Endpoint, Tokens};
use crate::config::Strategy;
use crate::pool::{DEFAULT_BLOCK, LONGEST_BLOCK, Pick, Pool, State, spent_until};
use crate::provider::{Billing, ProviderId, Verdict};
use crate::route::{self, Table};
use crate::time::{SignedDuration, Timestamp};
use crate::wire::translate::can_translate;
use crate::wire::{Dialect, Usage};

/// An account's standing in a pick: disabled, signed out, its hold,
/// priority, already tried, and not among the candidates.
type Standing = (bool, bool, u8, i32, bool, bool);

fn cases(default: u32) -> ProptestConfig {
    ProptestConfig::with_cases(
        std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(default),
    )
}

fn account(provider: ProviderId, n: usize) -> Account {
    Account::new(
        provider,
        Tokens {
            access_token: format!("token-{n}"),
            refresh_token: Some(format!("refresh-{n}")),
            ..Tokens::default()
        },
    )
}

fn now() -> Timestamp {
    "2026-12-03T12:00:00Z".parse().unwrap()
}

fn pick<'a>(provider: ProviderId, session: Option<&'a str>, model: Option<&'a str>) -> Pick<'a> {
    Pick {
        provider,
        session,
        affinity: None,
        housekeeping: false,
        model,
        candidates: None,
        exclude: &[],
    }
}

/// xAI says a SuperGrok account is spent with `Retry-After: 0` (or an HTTP
/// date this machine's clock has passed): the verdict's reset is now, and a
/// block until now blocked nothing, so every request went to the spent
/// account first. It sits out for the default block instead.
#[test]
fn an_account_spent_with_a_reset_already_past_sits_out() {
    let now = now();
    let mut headers = HeaderMap::new();
    headers.insert("retry-after", HeaderValue::from_static("0"));
    let verdict =
        ProviderId::Grok
            .get()
            .verdict(StatusCode::PAYMENT_REQUIRED, &headers, b"{}", None, now);
    let Verdict::Exhausted { until, .. } = verdict else {
        panic!("spent: {verdict:?}");
    };
    assert_eq!(until, Some(now), "the reset xAI gave is now");
    let grok = account(ProviderId::Grok, 0);
    let pool = Pool::new(
        Strategy::FillFirst,
        SignedDuration::from_mins(60),
        State::default(),
    );
    pool.sync(vec![grok.clone()]);
    pool.block(
        &grok.id,
        spent_until(until, now),
        None,
        "usage limit reached",
    );
    assert!(pool.pick(&pick(ProviderId::Grok, None, None), now).is_err());
    assert!(pool.state(&grok.id).is_blocked(now));
}

/// Codex reads a spent account's reset from the refusal's body. A reset
/// centuries away (a bad `resets_in_seconds`) kept the account out of the
/// pool for good; it now sits out no longer than any provider's window,
/// and serves again after that.
#[test]
fn a_spent_account_returns_however_far_off_its_reset() {
    let now = now();
    let body = br#"{"error":{"type":"usage_limit_reached","resets_in_seconds":9000000000000}}"#;
    let verdict = ProviderId::Codex.get().verdict(
        StatusCode::TOO_MANY_REQUESTS,
        &HeaderMap::new(),
        body,
        None,
        now,
    );
    let Verdict::Exhausted { until, .. } = verdict else {
        panic!("spent: {verdict:?}");
    };
    assert!(
        until.is_some_and(|at| at > now + LONGEST_BLOCK),
        "{until:?}"
    );
    let codex = account(ProviderId::Codex, 0);
    let pool = Pool::new(
        Strategy::FillFirst,
        SignedDuration::from_mins(60),
        State::default(),
    );
    pool.sync(vec![codex.clone()]);
    pool.block(
        &codex.id,
        spent_until(until, now),
        None,
        "usage limit reached",
    );
    let codex_pick = pick(ProviderId::Codex, None, None);
    assert!(pool.pick(&codex_pick, now).is_err());
    let later = now + LONGEST_BLOCK + SignedDuration::from_secs(1);
    assert!(pool.pick(&codex_pick, later).is_ok());
}

fn full_codex_window(reset: &str, at: Timestamp) -> crate::limits::Limits {
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-codex-primary-used-percent",
        HeaderValue::from_static("100"),
    );
    headers.insert(
        "x-codex-primary-window-minutes",
        HeaderValue::from_static("10080"),
    );
    headers.insert(
        "x-codex-primary-reset-at",
        HeaderValue::from_str(reset).unwrap(),
    );
    ProviderId::Codex
        .get()
        .limits(&headers, at)
        .expect("a reading")
}

/// A full window whose reset, as Codex's headers give it, lies centuries
/// off kept the account out until then. It is read as a full window with
/// no reset: out while the reading is fresh, as the provider says, and
/// back once it is not; given again, it stays out, recording no reset.
#[test]
fn a_full_window_reset_centuries_off_blocks_only_while_fresh() {
    let now = now();
    let codex = account(ProviderId::Codex, 0);
    let pool = Pool::new(
        Strategy::FillFirst,
        SignedDuration::from_mins(60),
        State::default(),
    );
    pool.sync(vec![codex.clone()]);
    let codex_pick = pick(ProviderId::Codex, None, None);
    pool.observe(&codex.id, full_codex_window("9000000000", now), now);
    assert!(
        pool.pick(&codex_pick, now + SignedDuration::from_mins(1))
            .is_err()
    );
    let again = now + SignedDuration::from_mins(4);
    pool.observe(&codex.id, full_codex_window("9000000000", again), again);
    assert!(
        pool.pick(&codex_pick, now + SignedDuration::from_mins(6))
            .is_err()
    );
    assert!(
        pool.take_lapses(now + SignedDuration::from_mins(6))
            .is_empty()
    );
    assert!(
        pool.pick(&codex_pick, now + SignedDuration::from_mins(10))
            .is_ok()
    );
    // A believable reset blocks until it, as ever.
    let week = Timestamp::from_second(now.as_second() + 7 * 86_400).unwrap();
    let other = account(ProviderId::Codex, 1);
    pool.sync(vec![other.clone()]);
    pool.observe(
        &other.id,
        full_codex_window(&week.as_second().to_string(), now),
        now,
    );
    assert!(
        pool.pick(&codex_pick, now + SignedDuration::from_hours(24))
            .is_err()
    );
}

/// Codex's usage polls are partial readings, which keep the windows they
/// leave out: one with a reset centuries off was kept, and with it the
/// account's block. A reading that leaves it out drops it.
#[test]
fn a_reading_that_leaves_out_a_far_off_window_drops_it() {
    let now = now();
    let codex = account(ProviderId::Codex, 0);
    let pool = Pool::new(
        Strategy::FillFirst,
        SignedDuration::from_mins(60),
        State::default(),
    );
    pool.sync(vec![codex.clone()]);
    pool.observe(&codex.id, full_codex_window("9000000000", now), now);
    let mut partial = HeaderMap::new();
    partial.insert(
        "x-codex-secondary-used-percent",
        HeaderValue::from_static("10"),
    );
    partial.insert(
        "x-codex-secondary-window-minutes",
        HeaderValue::from_static("300"),
    );
    let seen = now + SignedDuration::from_mins(1);
    let partial = ProviderId::Codex
        .get()
        .limits(&partial, seen)
        .expect("a reading");
    pool.observe(&codex.id, partial, seen);
    assert_eq!(pool.state(&codex.id).limits.windows.len(), 1);
    assert!(
        pool.pick(&pick(ProviderId::Codex, None, None), seen)
            .is_ok()
    );
}

/// A `state.toml` written before refusals' resets were capped may hold a
/// block centuries off: capped as it is read.
#[test]
fn a_block_saved_centuries_off_is_capped_as_it_is_read() {
    let now = Timestamp::now();
    let codex = account(ProviderId::Codex, 0);
    let saved = crate::pool::AccountState {
        blocked_until: Timestamp::from_second(9_000_000_000),
        ..Default::default()
    };
    let mut state = State::default();
    state.accounts.insert(codex.id.clone(), saved);
    let pool = Pool::new(Strategy::FillFirst, SignedDuration::from_mins(60), state);
    pool.sync(vec![codex.clone()]);
    let codex_pick = pick(ProviderId::Codex, None, None);
    assert!(
        pool.pick(&codex_pick, now + SignedDuration::from_hours(24))
            .is_err()
    );
    let later = now + LONGEST_BLOCK + SignedDuration::from_secs(1);
    assert!(pool.pick(&codex_pick, later).is_ok());
}

/// An upstream that reports a count past what TOML holds (any compatible
/// server may) used to make every later save of `state.toml` fail, so a
/// restart lost every session and block.
#[test]
fn any_usage_upstreams_report_still_saves() {
    let codex = account(ProviderId::Codex, 0);
    let pool = Pool::new(
        Strategy::FillFirst,
        SignedDuration::from_mins(60),
        State::default(),
    );
    pool.sync(vec![codex.clone()]);
    let huge = Usage {
        requests: 1,
        input_tokens: u64::MAX,
        output_tokens: 9_300_000_000_000_000_000,
        cache_read_tokens: i64::MAX as u64,
        cache_write_tokens: 1,
    };
    pool.add_usage(&codex.id, &huge);
    pool.add_usage(&codex.id, &huge);
    let (state, _) = pool.snapshot(now());
    let text = toml_edit::ser::to_string_pretty(&state).expect("state.toml is written");
    let read: State = toml_edit::de::from_str(&text).unwrap();
    assert_eq!(read.accounts[&codex.id].usage.input_tokens, Usage::MAX);
    assert_eq!(read.accounts[&codex.id].usage.requests, 2);
}

/// A month file's readers skip a line they cannot read ("a partial
/// write"). One that a crash or a full disk cut inside a character is not
/// UTF-8, and it used to end the reading there: every request after it in
/// the month was gone from usage, history and the pools' forecasts.
#[test]
fn a_line_cut_inside_a_character_hides_no_other() {
    use crate::ledger;
    let dir = std::env::temp_dir().join(format!("slopmax-ledger-{}", crate::ids::token()));
    std::fs::create_dir_all(&dir).unwrap();
    let line = |at: &str, model: &str| {
        format!(
            r#"{{"at":"{at}","account":"claude-1","provider":"claude","status":200,"ms":5,"model":"{model}"}}"#
        )
    };
    let torn = line("2026-10-02T00:00:01Z", "é");
    let cut = torn.find('é').unwrap() + 1;
    let mut text = format!("{}\n", line("2026-10-02T00:00:00Z", "a")).into_bytes();
    text.extend_from_slice(&torn.as_bytes()[..cut]);
    text.push(b'\n');
    text.extend_from_slice(format!("{}\n", line("2026-10-02T00:00:02Z", "b")).as_bytes());
    let path = dir.join("2026-10.jsonl");
    std::fs::write(&path, &text).unwrap();
    let since = Timestamp::UNIX_EPOCH;
    let lengths = [(path, text.len() as u64)];
    let models = |entries: Vec<ledger::Entry>| -> Vec<String> {
        entries.into_iter().filter_map(|e| e.model).collect()
    };
    assert_eq!(models(ledger::read(&dir, since)), ["a", "b"]);
    assert_eq!(models(ledger::read_upto(&dir, since, &lengths)), ["a", "b"]);
    let mut between = Vec::new();
    let from = "2026-10-01T00:00:00Z".parse().unwrap();
    ledger::between(&dir, from, now(), &lengths, |e| between.push(e));
    assert_eq!(models(between), ["a", "b"]);
    let _ = std::fs::remove_dir_all(&dir);
}

proptest! {
    #![proptest_config(cases(256))]

    /// Whatever the provider gave, an account found spent sits out past
    /// now (short of the end of time, where nothing is later), and for no
    /// longer than any provider's window.
    #[test]
    fn a_spent_account_always_sits_out(until in proptest::option::of(any::<i64>()), now in any::<i64>()) {
        let now = Timestamp::from_millisecond(now / 1_000_000).unwrap();
        let until = until.and_then(|ms| Timestamp::from_millisecond(ms / 1_000_000));
        let out = spent_until(until, now);
        if now < Timestamp::MAX - DEFAULT_BLOCK {
            prop_assert!(out > now);
        }
        prop_assert!(out <= now + LONGEST_BLOCK);
        if let Some(until) = until.filter(|u| *u > now) {
            prop_assert_eq!(out, until.min(now + LONGEST_BLOCK));
        }
    }

    /// Over any accounts, models (selectors, aliases and fallbacks among
    /// them), formats and clients, a plan:
    /// - offers an `agent_only` provider (Claude, SuperGrok) to its own
    ///   agent alone;
    /// - offers only accounts of the step's provider that speak the
    ///   client's format or one it translates into, never Anthropic's
    ///   for another client;
    /// - puts a subscription before the keys that back it;
    /// - never has an empty step.
    #[test]
    fn plans_keep_policy_format_and_order(
        accounts in prop::collection::vec(
            (prop::sample::select(ProviderId::ALL.to_vec()),
             prop::sample::select(vec![None, Some("work"), Some("me@x.com"), Some("openai")]),
             prop::sample::select(vec![None, Some("me@x.com")]),
             prop::sample::select(vec![Dialect::Messages, Dialect::Responses, Dialect::Chat]),
             prop::sample::select(vec![vec![], vec!["*"], vec!["gpt-*"], vec!["claude-*", "qwen/*"]])),
            0..7,
        ),
        model in prop::sample::select(vec![
            "claude-opus-5-5", "claude-fable-5", "gpt-6-sol", "grok-5", "qwen/qwen3",
            "work/gpt-6-sol", "me@x.com/claude-opus-5-5", "openai/gpt-6-sol",
            "claude/x", "anthropic/claude-opus-5-5", "gemini-3", "alias", "",
        ]),
        dialect in prop::sample::select(vec![Dialect::Messages, Dialect::Responses, Dialect::Chat]),
        agent in prop::sample::select(vec![None, Some("claude"), Some("codex"), Some("grok")]),
        alias in prop::sample::select(vec!["claude-opus-5-5", "gpt-6-sol", "grok-5", "work/x"]),
        fallback in proptest::option::of(prop::sample::select(vec!["claude-opus-5-5", "gpt-6-sol", "qwen/qwen3"])),
        paid_overflow in any::<bool>(),
    ) {
        let accounts: Vec<Arc<Account>> = accounts
            .into_iter()
            .enumerate()
            .map(|(n, (provider, label, email, endpoint_dialect, models))| {
                let mut account = account(provider, n);
                account.label = label.map(str::to_owned);
                account.email = email.map(str::to_owned);
                if provider == ProviderId::Compat {
                    account.endpoint = Some(Endpoint {
                        base_url: format!("http://compat-{n}/v1"),
                        dialect: endpoint_dialect,
                        models: models.iter().map(|m| m.to_string()).collect(),
                    });
                }
                Arc::new(account)
            })
            .collect();
        let aliases = BTreeMap::from([("alias".to_owned(), alias.to_owned())]);
        let fallbacks: BTreeMap<String, Vec<String>> = fallback
            .map(|f| (model.to_owned(), vec![f.to_owned()]))
            .into_iter()
            .collect();
        let table = Table { accounts: &accounts, aliases: &aliases, fallbacks: &fallbacks, paid_overflow };
        let default = match dialect {
            Dialect::Messages => Some(ProviderId::Claude),
            Dialect::Responses => Some(ProviderId::Codex),
            Dialect::Chat => None,
        };
        let request = route::Request { model, dialect, agent, default };
        let Ok(steps) = route::plan(&table, &request) else {
            return Ok(());
        };
        let selected = [Some(model), (model == "alias").then_some(alias), fallback]
            .into_iter()
            .flatten()
            .any(|m| m.contains('/'));
        prop_assert!(!steps.is_empty());
        for (i, step) in steps.iter().enumerate() {
            let spec = step.provider.spec();
            prop_assert!(
                spec.agent_only.is_none_or(|only| agent == Some(only)),
                "{:?} offered to {:?}", step.provider, agent
            );
            prop_assert!(!step.accounts.is_empty());
            for id in &step.accounts {
                let account = accounts.iter().find(|a| a.id == *id).unwrap();
                prop_assert_eq!(account.provider, step.provider);
                let speaks = step.provider.get().dialects(account);
                prop_assert!(
                    speaks.iter().any(|d| *d == dialect || can_translate(dialect, *d)),
                    "{} speaks {:?}, the client {:?}", id, speaks, dialect
                );
            }
            // A key that backs a subscription never comes before it, but
            // where a selector (`openai/gpt-6-sol`) asked for the key.
            for later in &steps[i + 1..] {
                if let Billing::Metered { backs: Some(sub) } = spec.billing
                    && !selected
                {
                    prop_assert!(
                        !(later.provider == sub && later.model == step.model),
                        "{:?} before the {:?} it backs", step.provider, sub
                    );
                }
            }
        }
    }

    /// Whatever the accounts' standing (disabled, signed out, blocked,
    /// throttled, blocked for the model, its plan without the model,
    /// already tried, not among the candidates, pinned, bound to the
    /// session) and the strategy, a pick lands on an account that may serve
    /// now, and finds one whenever there is one. A plan without the model
    /// is the last resort, taken only when no other account may serve or
    /// is coming back.
    #[test]
    fn a_pick_lands_on_an_account_that_may_serve(
        standings in prop::collection::vec(
            (any::<bool>(), any::<bool>(), 0u8..6, 0i32..3, any::<bool>(), any::<bool>()),
            1..6,
        ),
        strategy in prop::sample::select(Strategy::ALL.to_vec()),
        pinned in any::<prop::sample::Index>(),
        session in proptest::option::of("[ab]"),
        affinity in proptest::option::of(any::<bool>()),
        model in proptest::option::of(prop::sample::select(vec!["gpt-6-sol", "GPT-6-SOL", "gpt-6-terra"])),
    ) {
        let now = now();
        let pool = Pool::new(strategy, SignedDuration::from_mins(60), State::default());
        let accounts: Vec<Account> = standings
            .iter()
            .enumerate()
            .map(|(n, (disabled, signed_out, _, priority, _, _))| {
                let mut account = account(ProviderId::Codex, n);
                account.disabled = *disabled;
                account.auth_error = signed_out.then(|| "signed out".to_owned());
                account.priority = *priority;
                account
            })
            .collect();
        // Another provider's account, never to be picked for Codex.
        let mut all = accounts.clone();
        all.push(account(ProviderId::Grok, 99));
        pool.sync(all);
        pool.pin(ProviderId::Codex, &accounts[pinned.index(accounts.len())].id);
        // The session's account, before anything happened to it.
        if session.is_some() {
            let first = pool.pick(&pick(ProviderId::Codex, session.as_deref(), model), now);
            prop_assume!(first.is_ok() || accounts.iter().all(|a| a.disabled || a.auth_error.is_some()));
        }
        let soon = now + SignedDuration::from_mins(10);
        let past = now - SignedDuration::from_mins(10);
        for (account, (_, _, hold, _, _, _)) in accounts.iter().zip(&standings) {
            match hold {
                1 => pool.block(&account.id, soon, None, "spent"),
                2 => pool.throttle(&account.id, soon),
                3 => pool.block(&account.id, soon, Some("gpt-6-sol"), "model spent"),
                4 => pool.block(&account.id, past, None, "spent long ago"),
                5 => pool.unoffered(&account.id, "gpt-6-sol", soon),
                _ => {}
            }
        }
        let exclude: Vec<Arc<Account>> = accounts
            .iter()
            .zip(&standings)
            .filter(|(_, s)| s.4)
            .map(|(a, _)| Arc::new(a.clone()))
            .collect();
        let candidates: Vec<&str> = accounts
            .iter()
            .zip(&standings)
            .filter(|(_, s)| !s.5)
            .map(|(a, _)| a.id.as_str())
            .collect();
        let request = Pick {
            affinity,
            candidates: Some(&candidates),
            exclude: &exclude,
            ..pick(ProviderId::Codex, session.as_deref(), model)
        };
        let sol = model.is_some_and(|m| m.eq_ignore_ascii_case("gpt-6-sol"));
        let usable = |a: &Account, s: &Standing| {
            !a.disabled && a.auth_error.is_none() && !s.5
        };
        let blocked = |s: &Standing| match s.2 {
            1 | 2 => true,
            3 => sol,
            _ => false,
        };
        let lacks = |s: &Standing| s.2 == 5 && sol;
        let among = |keep: &dyn Fn(&Account, &Standing) -> bool| {
            accounts
                .iter()
                .zip(&standings)
                .filter(|(a, s)| keep(a, s))
                .map(|(a, _)| a.id.as_str())
                .collect::<Vec<&str>>()
        };
        let servable = among(&|a, s| usable(a, s) && !blocked(s) && !lacks(s) && !s.4);
        // Tried or not, a blocked account comes back, and is waited for.
        let waiting = !among(&|a, s| usable(a, s) && blocked(s)).is_empty();
        let servable = if servable.is_empty() && !waiting {
            among(&|a, s| usable(a, s) && lacks(s) && !s.4)
        } else {
            servable
        };
        match pool.pick(&request, now) {
            Ok(choice) => prop_assert!(
                servable.contains(&choice.account.id.as_str()),
                "picked {} of {:?}", choice.account.id, servable
            ),
            Err(_) => prop_assert!(servable.is_empty(), "none picked of {:?}", servable),
        }
    }
}
