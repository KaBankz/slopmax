//! Every engine bug fixed so far, restated as the general rule it broke and
//! checked over generated inputs: refusals, the pool, usage windows,
//! identities, the agents' wiring, costing, and the ledger. Each property
//! names the commit that fixed the bug it guards.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use http::{HeaderMap, HeaderValue, StatusCode};
use proptest::prelude::*;
use serde_json::{Value, json};

use crate::account::{Account, Tokens};
use crate::config::Strategy as Placement;
use crate::ledger::Entry;
use crate::limits::{self, Limits, Refusal, Window};
use crate::pool::{Pick, Pool, State};
use crate::provider::{ProviderId, Verdict};
use crate::time::{SignedDuration, Timestamp};

fn ts(secs: i64) -> Timestamp {
    Timestamp::from_second(secs).unwrap()
}

/// A moment well inside the range timestamps hold.
const NOW: i64 = 1_795_000_000;

fn headers(pairs: &[(String, String)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        if let (Ok(name), Ok(value)) = (
            http::HeaderName::try_from(name.as_str()),
            HeaderValue::from_str(value),
        ) {
            map.insert(name, value);
        }
    }
    map
}

fn account(provider: ProviderId, org: &str, added: i64) -> Account {
    let mut account = Account::new(provider, Tokens::default());
    account.org_id = Some(org.into());
    account.account_id = Some(org.into());
    account.added_at = ts(added);
    account.assign_id();
    account
}

fn pool_of(strategy: Placement, accounts: &[Account]) -> Pool {
    let pool = Pool::new(strategy, SignedDuration::from_hours(1), State::default());
    pool.sync(accounts.to_vec());
    pool
}

fn pick<'a>(
    session: Option<&'a str>,
    model: Option<&'a str>,
    exclude: &'a [Arc<Account>],
) -> Pick<'a> {
    Pick {
        provider: ProviderId::Claude,
        session,
        affinity: None,
        housekeeping: false,
        model,
        candidates: None,
        exclude,
    }
}

fn window(span: &str, used: f64, resets_at: Option<i64>) -> Window {
    Window {
        span: span.into(),
        model: None,
        used,
        resets_at: resets_at.map(ts),
    }
}

/// A reading: a window per span chosen, its use and its reset (seconds
/// from now, or none).
fn reading() -> impl Strategy<Value = Vec<(&'static str, f64, Option<i64>)>> {
    prop::collection::btree_map(
        prop::sample::select(vec!["5h", "7d", "30d"]),
        (
            prop_oneof![Just(0.0), Just(100.0), 0.0..100.0f64],
            prop::option::of(-3_600i64..3_000_000),
        ),
        1..=3,
    )
    .prop_map(|m| m.into_iter().map(|(s, (u, r))| (s, u, r)).collect())
}

fn limits_of(windows: &[(&str, f64, Option<i64>)], observed: i64) -> Limits {
    Limits {
        windows: windows
            .iter()
            .map(|(span, used, reset)| window(span, *used, reset.map(|r| NOW + r)))
            .collect(),
        observed_at: Some(ts(observed)),
        ..Default::default()
    }
}

/// A ledger row, built from JSON so fields added later take their defaults.
fn entry(at: Timestamp, model: &str, tokens: [u64; 4], agent: &str, status: u16) -> Entry {
    let provider = if model.starts_with("claude") {
        "claude"
    } else {
        "codex"
    };
    serde_json::from_value(json!({
        "at": at, "account": format!("{provider}-acct"), "provider": provider, "model": model,
        "status": status, "input": tokens[0], "output": tokens[1], "cache_read": tokens[2],
        "cache_write": tokens[3], "ms": 900, "agent": agent,
    }))
    .unwrap()
}

/// Answers today, up to `NOW`, to models priced by prompt length and not.
fn answers() -> impl Strategy<Value = Vec<Entry>> {
    let now = ts(NOW);
    let since = crate::summary::since("today", now).unwrap();
    let span = now.duration_since(since).as_secs().max(1);
    prop::collection::vec(
        (
            0..span,
            prop::sample::select(vec![
                "claude-haiku-5-5",
                "gpt-6-sol",
                "gpt-6.1-terra",
                "claude-opus-5-5",
            ]),
            (1u64..400_000, 0u64..20_000, 0u64..150_000, 0u64..50_000),
            prop::sample::select(vec!["claude", "codex"]),
        ),
        1..12,
    )
    .prop_map(move |rows| {
        rows.into_iter()
            .map(|(at, model, (i, o, r, w), agent)| {
                entry(
                    since + SignedDuration::from_secs(at),
                    model,
                    [i, o, r, w],
                    agent,
                    200,
                )
            })
            .collect()
    })
}

fn history_of(entries: &[Entry]) -> crate::history::History {
    let none = BTreeMap::new();
    let plans = BTreeMap::new();
    let prices = crate::history::Prices {
        models: &none,
        plans: &plans,
        accounts: &[],
    };
    crate::history::index::Index::of(entries).history(
        crate::history::Range::Today,
        ts(NOW),
        &prices,
        &HashMap::new(),
    )
}

proptest! {
    /// 789ed0d: a `Retry-After` days or years away sidelined an account
    /// for good. Whatever the header says, a number, a date, or nonsense,
    /// the wait it gives is at most a week.
    #[test]
    fn retry_after_never_waits_past_a_week(
        value in prop_oneof![
            any::<f64>().prop_map(|f| f.to_string()),
            any::<u64>().prop_map(|n| n.to_string()),
            (1970i64..2262, 1u32..29, 0u32..12, 0u32..24).prop_map(|(y, d, m, h)| format!(
                "Sun, {d:02} {} {y} {h:02}:00:00 GMT",
                ["Jan","Feb","Mar","Apr","May","Jun","Jul","Aug","Sep","Oct","Nov","Dec"][m as usize])),
            "[ -~]{0,30}",
        ],
    ) {
        let now = ts(NOW);
        let at = limits::retry_after(&headers(&[("retry-after".into(), value)]), now);
        if let Some(at) = at {
            prop_assert!(at <= now + SignedDuration::from_hours(24 * 7), "{}", at);
        }
    }

    /// 4b707dc: a Claude 429 could set an account or model aside for weeks.
    /// Whatever its headers say, it never sets one aside for more than a
    /// week (and an hour for clock skew).
    #[test]
    fn claude_refusals_never_set_an_account_aside_past_a_week(
        statuses in prop::collection::vec(prop::option::of(prop::sample::select(vec!["allowed", "rejected", "allowed_warning"])), 5),
        resets in prop::collection::vec(prop::option::of(-86_400i64..60 * 86_400), 5),
        claim in prop::option::of(prop::sample::select(vec!["five_hour", "seven_day", "overage", "seven_day_overage_included"])),
        retry in prop::option::of(0i64..60 * 86_400),
    ) {
        let now = ts(NOW);
        let keys = ["", "5h-", "7d-", "7d_oi-", "overage-"];
        let mut pairs = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            if let Some(status) = statuses[i] {
                pairs.push((format!("anthropic-ratelimit-unified-{key}status"), status.to_owned()));
            }
            if let Some(reset) = resets[i] {
                pairs.push((format!("anthropic-ratelimit-unified-{key}reset"), (NOW + reset).to_string()));
            }
        }
        if let Some(claim) = claim {
            pairs.push(("anthropic-ratelimit-unified-representative-claim".into(), claim.into()));
        }
        if let Some(retry) = retry {
            pairs.push(("retry-after".into(), retry.to_string()));
        }
        let headers = headers(&pairs);
        let refusal = crate::provider::claude::limits::refusal(&headers, Some("claude-fable-5-2"), now);
        let until = match &refusal {
            Refusal::Exhausted { until, .. } | Refusal::Throttled { until } => *until,
        };
        if let Some(until) = until {
            prop_assert!(until <= now + SignedDuration::from_hours(7 * 24 + 1), "{:?} from {:?}", refusal, pairs);
        }
    }

    /// 4b707dc: when extra usage is the limit in question, Claude gives the
    /// billing month's end, the overage reset, as the unified reset too.
    /// That boundary, however near, is never taken for a window coming
    /// back: the account or model waits only for the windows that hold it.
    #[test]
    fn a_billing_boundary_is_no_windows_reset(
        end in 60i64..30 * 86_400,
        overage in prop::option::of(prop::sample::select(vec!["allowed", "rejected"])),
        window in prop::option::of((prop::sample::select(vec!["5h-", "7d-", "7d_oi-"]), 60i64..7 * 86_400)),
    ) {
        let now = ts(NOW);
        let boundary = (NOW + end).to_string();
        let mut pairs = vec![
            ("anthropic-ratelimit-unified-status".to_owned(), "rejected".to_owned()),
            ("anthropic-ratelimit-unified-reset".to_owned(), boundary.clone()),
            ("anthropic-ratelimit-unified-overage-reset".to_owned(), boundary),
            ("anthropic-ratelimit-unified-representative-claim".to_owned(), "overage".to_owned()),
        ];
        if let Some(status) = overage {
            pairs.push(("anthropic-ratelimit-unified-overage-status".into(), status.into()));
        }
        if let Some((key, at)) = window {
            pairs.push((format!("anthropic-ratelimit-unified-{key}status"), "rejected".into()));
            pairs.push((format!("anthropic-ratelimit-unified-{key}reset"), (NOW + at).to_string()));
        }
        let refusal = crate::provider::claude::limits::refusal(&headers(&pairs), Some("claude-fable-5-2"), now);
        let Refusal::Exhausted { until, .. } = refusal else {
            return Err(TestCaseError::fail(format!("{refusal:?}")));
        };
        prop_assert_eq!(until, window.map(|(_, at)| ts(NOW + at)), "{:?}", pairs);
    }

    /// cf6b0f7: a 429 saying fast mode needs usage credits belongs to the
    /// request (every account answers the same), and slopmax throttled
    /// each account in turn. Such a refusal goes to Claude Code as it is,
    /// unless a 5-hour or weekly window is spent, which always sets the
    /// account aside.
    #[test]
    fn fast_mode_refusals_belong_to_the_request(
        message in prop::sample::select(vec![
            ("Fast mode requires usage credits to be enabled.", true),
            ("Fast request rejected: extra usage is required", true),
            ("fast mode: credits are required", true),
            ("Number of requests has exceeded your rate limit", false),
            ("This request would exceed your usage credits", false),
            ("Overloaded", false),
        ]),
        padding in "[0-9 ]{0,8}",
        json_body in any::<bool>(),
        window in prop::option::of(prop::sample::select(vec!["5h-", "7d-"])),
    ) {
        let (text, fast) = message;
        let text = format!("{padding}{text}{padding}");
        let body = if json_body {
            json!({"type": "error", "error": {"type": "rate_limit_error", "message": text}}).to_string()
        } else {
            text
        };
        let mut pairs = vec![("anthropic-ratelimit-unified-status".to_owned(), "rejected".to_owned())];
        if let Some(w) = window {
            pairs.push((format!("anthropic-ratelimit-unified-{w}status"), "rejected".into()));
            pairs.push((format!("anthropic-ratelimit-unified-{w}reset"), (NOW + 3_600).to_string()));
        }
        let verdict = ProviderId::Claude.get().verdict(
            StatusCode::TOO_MANY_REQUESTS, &headers(&pairs), body.as_bytes(), Some("claude-opus-5-5"), ts(NOW));
        match (fast, window) {
            (true, None) => prop_assert_eq!(verdict, Verdict::Final),
            (_, Some(_)) => prop_assert!(matches!(verdict, Verdict::Exhausted { model: None, .. }), "{:?}", verdict),
            (false, None) => prop_assert!(verdict != Verdict::Final, "{:?}", verdict),
        }
    }

    /// 54a8252: OpenAI sends a key out of credit as
    /// `{"type":"insufficient_quota","code":"credit_balance_exhausted"}`,
    /// and slopmax read only the first of type and code, so a code it did
    /// not know passed the refusal to the agent. A ChatGPT 429 or a metered
    /// key's 400/429 is spent when either field names a spent quota.
    #[test]
    fn spent_quotas_are_read_from_the_code_or_the_type(
        code in prop::option::of(prop::sample::select(vec!["credit_balance_exhausted", "usage_limit_reached", "insufficient_quota", "rate_limit_exceeded", "billing_error"])),
        kind in prop::option::of(prop::sample::select(vec!["insufficient_quota", "usage_not_included", "billing_error", "rate_limit_error", "invalid_request_error"])),
        status in prop::sample::select(vec![400u16, 429]),
    ) {
        let now = ts(NOW);
        let mut error = json!({"message": "no"});
        if let Some(code) = code { error["code"] = json!(code); }
        if let Some(kind) = kind { error["type"] = json!(kind); }
        let body = json!({"error": error}).to_string();
        let spent = [code, kind].into_iter().flatten().any(|c| SPENT.contains(&c));
        if status == 429 {
            let refusal = crate::provider::codex::limits::refusal(429, &HeaderMap::new(), body.as_bytes(), now);
            prop_assert_eq!(matches!(refusal, Refusal::Exhausted { .. }), spent, "{}", body);
        }
        let verdict = crate::provider::keys::metered_verdict(StatusCode::from_u16(status).unwrap(), &HeaderMap::new(), body.as_bytes(), now);
        let out_of_funds = [code, kind].into_iter().flatten().any(|c| c == "credit_balance_exhausted" || c == "insufficient_quota");
        if out_of_funds {
            prop_assert!(matches!(verdict, Verdict::Exhausted { .. }), "{} {:?}", body, verdict);
        }
    }

    /// 51e504a, 33fc559: ChatGPT puts an overload's delay inside the
    /// error, not beside it, so slopmax fell back to a fixed wait and sent
    /// Codex back to the overloaded account. A failure event's headers are
    /// read from beside its error and from inside it, the event's own
    /// winning.
    #[test]
    fn failure_events_give_their_headers_from_inside_the_error_too(
        outside in prop::collection::btree_map(prop::sample::select(vec!["retry-after", "x-codex-primary-used-percent", "x-request-id"]), (0u32..100_000, any::<bool>()), 0..3),
        inside in prop::collection::btree_map(prop::sample::select(vec!["retry-after", "x-codex-primary-used-percent", "x-request-id"]), (0u32..100_000, any::<bool>()), 0..3),
        nested in any::<bool>(),
    ) {
        let as_json = |m: &BTreeMap<&str, (u32, bool)>| -> Value {
            m.iter().map(|(k, (v, text))| (k.to_string(), if *text { json!(v.to_string()) } else { json!(v) })).collect::<serde_json::Map<_, _>>().into()
        };
        let error = json!({"code": "server_is_overloaded", "headers": as_json(&inside)});
        let event = if nested {
            json!({"type": "response.failed", "response": {"error": error}, "headers": as_json(&outside)})
        } else {
            json!({"type": "error", "error": error, "headers": as_json(&outside)})
        };
        let mut expected: BTreeMap<&str, String> = inside.iter().map(|(k, (v, _))| (*k, v.to_string())).collect();
        expected.extend(outside.iter().map(|(k, (v, _))| (*k, v.to_string())));
        let got = limits::event_headers(&event);
        let got: BTreeMap<&str, String> = got.iter().map(|(k, v)| (k.as_str(), v.to_str().unwrap().to_owned())).collect();
        let expected: BTreeMap<&str, String> = expected.into_iter().collect();
        prop_assert_eq!(got.len(), expected.len());
        for (k, v) in &expected {
            prop_assert_eq!(got.get(k), Some(v));
        }
    }

    /// 4dd0ec4, 1d60e0d, 2498301: an account whose plan has no 5-hour
    /// limit (Claude's Ultra, ChatGPT's Pro) counted in the pool's 5 hours
    /// as unused, then as full while its week was spent. An account takes
    /// no part in a window it doesn't have: adding one leaves that window
    /// as it reads.
    #[test]
    fn a_pools_window_counts_only_the_accounts_that_have_it(
        others in prop::collection::vec((reading(), any::<bool>()), 0..4),
        lacking in prop::sample::select(vec!["5h", "7d", "30d"]),
        extra in reading(),
        blocked in any::<bool>(),
    ) {
        let now = ts(NOW);
        let extra: Vec<_> = extra.into_iter().filter(|(s, ..)| *s != lacking).collect();
        prop_assume!(!extra.is_empty());
        let base: Vec<(Limits, bool)> = others.iter().map(|(r, b)| (limits_of(r, NOW), *b)).collect();
        let without = limits::pooled(base.iter().map(|(l, b)| (l, *b)), now);
        let with_extra = limits_of(&extra, NOW);
        let with = limits::pooled(base.iter().map(|(l, b)| (l, *b)).chain([(&with_extra, blocked)]), now);
        let read = |p: &limits::PoolWindows| p.iter().find(|w| w.span == lacking).copied();
        prop_assert_eq!(read(&with), read(&without));
    }

    /// 1d60e0d: a blocked account counted as full in its shortest window
    /// even when a spent week was why, keeping the pool's 5 hours half full
    /// past their reset. A block a full window explains changes nothing
    /// the account's readings don't already say.
    #[test]
    fn a_block_a_full_window_explains_reads_as_the_windows_do(
        mut own in reading(),
        full_span in prop::sample::select(vec!["5h", "7d", "30d"]),
        others in prop::collection::vec((reading(), any::<bool>()), 0..3),
    ) {
        let now = ts(NOW);
        own.retain(|(s, ..)| *s != full_span);
        own.push((full_span, 100.0, Some(7_200)));
        let mine = limits_of(&own, NOW);
        prop_assert!(mine.is_exhausted(now));
        let base: Vec<(Limits, bool)> = others.iter().map(|(r, b)| (limits_of(r, NOW), *b)).collect();
        let pooled = |blocked| limits::pooled(base.iter().map(|(l, b)| (l, *b)).chain([(&mine, blocked)]), now);
        prop_assert_eq!(pooled(true), pooled(false));
    }

    /// 2536fb7: a full window with no reset time blocked an account for as
    /// long as the stale reading stood. Once a reading is five minutes old,
    /// only a full window with a reset still ahead keeps the account out,
    /// and one no further than any window lasts past the reading (a reset
    /// further off is read as none).
    #[test]
    fn stale_full_windows_never_park_an_account(windows in reading(), age in 300i64..30 * 86_400) {
        let now = ts(NOW);
        let limits = limits_of(&windows, NOW - age);
        let believable = |at: Timestamp| at <= ts(NOW - age) + limits::LONGEST_RESET;
        let reopens = limits.windows.iter().any(|w| {
            w.is_full(now) && w.upcoming_reset(now).is_some_and(believable)
        });
        prop_assert_eq!(limits.is_exhausted(now), reopens, "{:?}", limits);
    }

    /// b9cffd5: reset-first went by the earliest reset of any started
    /// window, nearly always a 5-hour one, so a busy account kept winning
    /// while another's week lapsed unused. A long window with a tenth or
    /// more to spare that resets within a day comes first.
    #[test]
    fn a_week_about_to_be_lost_is_spent_first(
        ending in (prop::sample::select(vec!["7d", "30d"]), 0.0..90.0f64, 60i64..86_400),
        busy in prop::collection::vec((0.1..99.0f64, 60i64..18_000), 1..3),
        rival_week in (0.0..100.0f64, 86_401i64..600_000),
        own_short in prop::option::of((0.1..99.0f64, 60i64..18_000)),
    ) {
        let now = ts(NOW);
        let (span, used, resets) = ending;
        let mut mine = vec![(span, used, Some(resets))];
        if let Some((u, r)) = own_short { mine.push(("5h", u, Some(r))); }
        let mut theirs = vec![("7d", rival_week.0, Some(rival_week.1))];
        theirs.push(("5h", busy[0].0, Some(busy[0].1)));
        let (mine, theirs) = (limits_of(&mine, NOW), limits_of(&theirs, NOW));
        prop_assert!(mine.urgency(now).key() < theirs.urgency(now).key());

        let saving = account(ProviderId::Claude, "saving", 2);
        let rival = account(ProviderId::Claude, "busy", 1);
        let pool = pool_of(Placement::ResetFirst, &[rival.clone(), saving.clone()]);
        pool.observe(&saving.id, mine, now);
        pool.observe(&rival.id, theirs, now);
        let chosen = pool.pick(&pick(None, None, &[]), now).unwrap();
        prop_assert_eq!(&chosen.account.id, &saving.id);
    }

    /// de5f77e: a model refused at its limit was set aside on that account
    /// under one spelling only, so `Claude-Fable-5-2` went back to the
    /// account that had just refused `claude-fable-5-2`. A model block
    /// holds however the model is capitalized, and for that model alone.
    #[test]
    fn model_blocks_hold_however_the_model_is_spelled(
        model in "[a-z][a-z0-9-]{2,20}",
        flips in prop::collection::vec(any::<bool>(), 21),
    ) {
        let now = ts(NOW);
        let a = account(ProviderId::Claude, "a", 1);
        let pool = pool_of(Placement::FillFirst, std::slice::from_ref(&a));
        pool.block(&a.id, now + SignedDuration::from_hours(2), Some(&model), "overage cap");
        let spelled: String = model.chars().zip(&flips).map(|(c, f)| if *f { c.to_ascii_uppercase() } else { c }).collect();
        prop_assert!(pool.pick(&pick(None, Some(&spelled), &[]), now).is_err());
        let other = format!("{model}-other");
        prop_assert!(pool.pick(&pick(None, Some(&other), &[]), now).is_ok());
    }

    /// 4be970a: Claude Code lists models before each session, and under
    /// round-robin that request took the next account's turn, so every
    /// session landed on the same account. Housekeeping takes no turn:
    /// the work requests go round as if it never came.
    #[test]
    fn housekeeping_takes_no_round_robin_turn(
        n in 2usize..5,
        requests in prop::collection::vec(any::<bool>(), 1..20),
    ) {
        let now = ts(NOW);
        let accounts: Vec<Account> = (0..n).map(|i| account(ProviderId::Claude, &format!("a{i}"), i as i64)).collect();
        let mixed = pool_of(Placement::RoundRobin, &accounts);
        let plain = pool_of(Placement::RoundRobin, &accounts);
        for housekeeping in requests {
            let req = Pick { housekeeping, ..pick(None, None, &[]) };
            let got = mixed.pick(&req, now).unwrap();
            if !housekeeping {
                let want = plain.pick(&pick(None, None, &[]), now).unwrap();
                prop_assert_eq!(&got.account.id, &want.account.id);
            }
        }
    }

    /// 87b32c0: when every account failed within one request, the pool
    /// said nothing of when it frees up, so the agent got a raw 429 rather
    /// than its own limit error with a reset. Accounts already tried still
    /// count toward when the pool is back.
    #[test]
    fn a_spent_pool_says_when_it_frees_up(
        blocks in prop::collection::vec((60i64..100_000, any::<bool>()), 1..5),
    ) {
        let now = ts(NOW);
        let accounts: Vec<Account> = (0..blocks.len()).map(|i| account(ProviderId::Claude, &format!("a{i}"), i as i64)).collect();
        let pool = pool_of(Placement::FillFirst, &accounts);
        let mut tried = Vec::new();
        for (account, (until, was_tried)) in accounts.iter().zip(&blocks) {
            pool.block(&account.id, now + SignedDuration::from_secs(*until), None, "limit");
            if *was_tried {
                tried.push(pool.account(&account.id).unwrap());
            }
        }
        let soonest = blocks.iter().map(|(u, _)| now + SignedDuration::from_secs(*u)).min();
        let err = pool.pick(&pick(None, None, &tried), now).unwrap_err();
        prop_assert_eq!(err.until, soonest);
    }

    /// cf6b0f7: a session's binding was dropped when its account was set
    /// aside, so the next pick could not tell it had moved, and Codex's
    /// account-bound state went to the new account. A session that lands
    /// on another account than its last is always told where it came from.
    #[test]
    fn a_moved_session_says_where_it_came_from(
        n in 2usize..4,
        ops in prop::collection::vec(prop_oneof![
            (0usize..2).prop_map(Op::Pick),
            (0usize..4, 1i64..30).prop_map(|(a, s)| Op::Block(a, s)),
        ], 1..25),
    ) {
        let accounts: Vec<Account> = (0..n).map(|i| account(ProviderId::Claude, &format!("a{i}"), i as i64)).collect();
        let pool = pool_of(Placement::FillFirst, &accounts);
        let mut last: [Option<String>; 2] = [None, None];
        for (t, op) in ops.into_iter().enumerate() {
            let now = ts(NOW + t as i64);
            match op {
                Op::Block(a, secs) => {
                    let id = &accounts[a % n].id;
                    pool.block(id, now + SignedDuration::from_secs(secs), None, "limit");
                }
                Op::Pick(s) => {
                    let session = format!("s{s}");
                    let Ok(choice) = pool.pick(&pick(Some(&session), None, &[]), now) else {
                        continue;
                    };
                    let expected = last[s].clone().filter(|prev| *prev != choice.account.id);
                    prop_assert_eq!(&choice.moved_from, &expected);
                    last[s] = Some(choice.account.id.clone());
                }
            }
        }
    }

    /// 6b6f44b: an account's last error stayed after it was signed in
    /// again; only a request it served cleared it, and fill-first may send
    /// it none for days. A usage reading that got through clears it.
    #[test]
    fn a_usage_reading_clears_the_last_error(error in "[ -~]{1,40}", windows in reading(), complete in any::<bool>()) {
        let a = account(ProviderId::Claude, "a", 1);
        let pool = pool_of(Placement::FillFirst, std::slice::from_ref(&a));
        pool.record_error(&a.id, &error);
        pool.record_reading(&a.id, limits_of(&windows, NOW), complete, ts(NOW));
        prop_assert_eq!(pool.state(&a.id).last_error, None);
    }

    /// 774bd30: after Grok's usage moved to another view, the monthly
    /// window saved before lingered beside the weekly one until its reset,
    /// and counted as unused quota. A complete reading leaves exactly the
    /// windows it carries.
    #[test]
    fn a_complete_reading_leaves_only_its_windows(before in reading(), after in reading()) {
        let a = account(ProviderId::Grok, "a", 1);
        let pool = Pool::new(Placement::FillFirst, SignedDuration::from_hours(1), State::default());
        pool.sync(vec![a.clone()]);
        pool.record_reading(&a.id, limits_of(&before, NOW), false, ts(NOW));
        pool.record_reading(&a.id, limits_of(&after, NOW), true, ts(NOW));
        let kept: BTreeSet<String> = pool.state(&a.id).limits.windows.iter().map(|w| w.span.clone()).collect();
        let sent: BTreeSet<String> = after.iter().map(|(s, ..)| s.to_string()).collect();
        prop_assert_eq!(kept, sent);
    }

    /// eda98ca: a token refresh refused with an HTML error page put the
    /// whole page in the account's last error. What an error page says is
    /// its title, or the start of its text, on one short line.
    #[test]
    fn error_pages_are_cut_to_a_line(
        title in "[A-Za-z0-9 ]{0,200}",
        page in "[A-Za-z0-9 <>/=\"\n]{0,400}",
        html in any::<bool>(),
    ) {
        let body = if html {
            format!("<!DOCTYPE html><html><head><title>{title}</title></head><body>~MARK~ {page}</body></html>")
        } else {
            format!("{title}\n{page}")
        };
        let said = crate::auth::brief(&body);
        if let Some(said) = &said {
            prop_assert!(said.chars().count() <= 121, "{}", said);
            prop_assert!(!said.contains('\n'));
            if html {
                prop_assert!(!said.contains("~MARK~"));
            }
        }
        if html {
            let words = title.split_whitespace().collect::<Vec<_>>().join(" ");
            prop_assert_eq!(said.is_none(), words.is_empty());
        }
    }

    /// 8697c60, 1a957ae: with output token replay on, Codex seals earlier
    /// messages and tool calls to the account that wrote them, and slopmax
    /// dropped only sealed reasoning on a move; and a key spelled with `\u`
    /// escapes slipped past the byte search. On a move no state sealed to
    /// another account is left, however its keys are spelled, and
    /// compaction summaries stay whole.
    #[test]
    fn no_state_sealed_to_another_account_survives_a_move(
        items in prop::collection::vec((
            prop::sample::select(vec!["reasoning", "message", "function_call", "custom_tool_call", "function_call_output", "compaction", "context_compaction"]),
            any::<bool>(),
            any::<bool>(),
        ), 0..6),
        previous in prop::option::of(any::<bool>()),
    ) {
        let key = |name: &str, escaped: bool| if escaped { name.replacen('e', "\\u0065", 1) } else { name.to_owned() };
        let mut text = String::from("{\"model\":\"gpt-6.2-sol\"");
        if let Some(escaped) = previous {
            text.push_str(&format!(",\"{}\":\"resp_1\"", key("previous_response_id", escaped)));
        }
        text.push_str(",\"input\":[");
        for (i, (kind, sealed, escaped)) in items.iter().enumerate() {
            if i > 0 { text.push(','); }
            text.push_str(&format!("{{\"type\":\"{kind}\",\"id\":\"i{i}\""));
            if *sealed {
                text.push_str(&format!(",\"{}\":\"gAAAA{i}\"", key("encrypted_content", *escaped)));
            }
            text.push('}');
        }
        text.push_str("]}");
        let original: Value = serde_json::from_str(&text).unwrap();
        let mut expected = original.clone();
        let mut changed = expected.as_object_mut().unwrap().remove("previous_response_id").is_some();
        for item in expected["input"].as_array_mut().unwrap() {
            if !matches!(item["type"].as_str(), Some("compaction" | "context_compaction")) {
                changed |= item.as_object_mut().unwrap().remove("encrypted_content").is_some();
            }
        }
        match crate::provider::codex::wire::strip_account_state(text.as_bytes()) {
            Some(out) => prop_assert_eq!(serde_json::from_slice::<Value>(&out).unwrap(), expected),
            None => prop_assert!(!changed, "{}", text),
        }
    }

    /// 5a55ef6: Claude Code's history on a GPT model went with no phase on
    /// the assistant's messages, and GPT models answer worse on history
    /// that doesn't say. Every assistant message gets one: the final answer
    /// when its turn ended there, commentary when the model went on; a
    /// phase already named stays, and nothing else changes.
    #[test]
    fn every_assistant_message_has_its_phase(
        items in prop::collection::vec(prop_oneof![
            (any::<bool>(), prop::option::of(prop::sample::select(vec!["commentary", "final_answer"]))).prop_map(|(a, p)| Item::Message(a, p)),
            prop::sample::select(vec!["function_call", "function_call_output", "reasoning", "custom_tool_call"]).prop_map(Item::Other),
        ], 0..10),
    ) {
        let to_json = |item: &Item| match item {
            Item::Message(assistant, phase) => {
                let mut m = json!({"type": "message", "role": if *assistant { "assistant" } else { "user" }, "content": []});
                if let Some(phase) = phase { m["phase"] = json!(phase); }
                m
            }
            Item::Other(kind) => json!({"type": kind}),
        };
        let mut body = json!({"input": items.iter().map(to_json).collect::<Vec<_>>()});
        crate::provider::codex::wire::mark_phases(&mut body);
        let out = body["input"].as_array().unwrap();
        for (i, item) in items.iter().enumerate() {
            match item {
                Item::Message(true, Some(phase)) => prop_assert_eq!(&out[i]["phase"], phase),
                Item::Message(true, None) => {
                    let ended = match items.get(i + 1) {
                        None => true,
                        Some(Item::Message(next, _)) => !next,
                        Some(Item::Other(_)) => false,
                    };
                    prop_assert_eq!(&out[i]["phase"], if ended { "final_answer" } else { "commentary" });
                }
                other => prop_assert_eq!(&out[i], &to_json(other)),
            }
        }
    }

    /// eecdfa9, 2ff780e: Codex driven by another app (T3 Code, the Codex
    /// desktop app) names that app in its user agent, and codex-acp's name
    /// holds a slash, so slopmax took their requests for another client's
    /// and lost Codex's version, which gates models. A request with
    /// Codex's window id is Codex's, under any name, and its version is
    /// read whatever the name holds.
    #[test]
    fn codex_is_known_under_any_apps_name(
        app in prop_oneof![
            "[A-Z][a-z0-9]{0,6}( [A-Z][a-z]{1,6})?",
            Just("@agentclientprotocol/codex-acp".to_owned()),
            Just("codex_exec".to_owned()),
            Just("Codex Desktop".to_owned()),
        ],
        version in (0u32..3, 0u32..300, 0u32..20),
        windowed in any::<bool>(),
    ) {
        let version = format!("{}.{}.{}", version.0, version.1, version.2);
        let mut pairs = vec![("user-agent".to_owned(), format!("{app}/{version} (Linux 6.1; x86_64) xterm-256color"))];
        if windowed {
            pairs.push(("x-codex-window-id".into(), "w-1".into()));
        }
        let headers = headers(&pairs);
        let named = app.rsplit('/').next().unwrap().to_ascii_lowercase().starts_with("codex");
        let codex = crate::provider::codex::wire::from_codex(&headers);
        prop_assert_eq!(codex, windowed || named);
        if codex {
            prop_assert_eq!(crate::provider::codex::wire::client_version(&headers), Some(version));
        }
    }

    /// 49b9738: run over ACP, Grok Build names the editor's client before
    /// itself, and slopmax looked only at the first product, refusing T3
    /// Code's Grok turns. Grok Build is known wherever its product appears
    /// among the user agent's, and by no other product's name.
    #[test]
    fn grok_build_is_known_wherever_it_names_itself(
        others in prop::collection::vec(prop_oneof![
            "[a-z][a-z-]{1,12}/[0-9][0-9.]{0,6}",
            Just("not-grok-shell/1.0".to_owned()),
            Just("grok-shell-ish/2.0".to_owned()),
        ], 0..4),
        own in prop::option::of((prop::sample::select(vec!["grok-shell", "grok-pager"]), "[0-9][0-9.]{0,6}")),
        at in any::<usize>(),
    ) {
        prop_assume!(others.iter().all(|t| !t.starts_with("grok-shell/") && !t.starts_with("grok-pager/")));
        let mut tokens = others.clone();
        if let Some((name, version)) = &own {
            tokens.insert(at % (tokens.len() + 1), format!("{name}/{version}"));
        }
        tokens.push("(linux; x86_64)".into());
        let headers = headers(&[("user-agent".into(), tokens.join(" "))]);
        prop_assert_eq!(crate::agent::find("grok").unwrap().detect(&headers), own.is_some(), "{}", tokens.join(" "));
    }

    /// efe2e7a: Codex's session subcommands parse their own `-c` flags,
    /// which replace the root's, so `slopmax run codex exec -c …` lost the
    /// proxy and went straight to OpenAI. slopmax's overrides sit at the
    /// level of the user's own: after a session subcommand, else first,
    /// with every argument the user gave kept in order.
    #[test]
    fn codex_overrides_sit_beside_the_users(
        first in prop::option::of(prop::sample::select(vec!["exec", "e", "review", "resume", "fork", "login", "mcp", "--version"])),
        rest in prop::collection::vec(prop_oneof![Just("-c".to_owned()), "model=\"[a-z0-9-]{1,8}\"", "[a-z]{1,6}"], 0..5),
    ) {
        let args: Vec<String> = first.map(str::to_owned).into_iter().chain(rest.iter().cloned()).collect();
        let home = crate::paths::Home::sandbox("/nonexistent-slopmax-test-home");
        let command = crate::agent::find("codex").unwrap().command(&crate::config::Config::default(), &home, &args);
        let got: Vec<String> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let session = args.first().is_some_and(|f| ["exec", "e", "review", "resume", "fork"].contains(&f.as_str()));
        let (head, user) = if session { (1, &args[1..]) } else { (0, &args[..]) };
        if session {
            prop_assert_eq!(&got[0], &args[0]);
        }
        prop_assert!(got.len() > head + user.len());
        prop_assert_eq!(got[head].as_str(), "-c");
        prop_assert!(got[head + 1].starts_with("model_provider="), "{:?}", got);
        prop_assert_eq!(&got[got.len() - user.len()..], user);
    }

    /// d03e833: ChatGPT lists reset credits of other kinds beside Codex's,
    /// and one could be spent on Codex's windows, which it does not reset.
    /// Only available credits for Codex's windows, or untyped ones from
    /// before the field, are counted, soonest-expiring first.
    #[test]
    fn only_credits_that_reset_codex_count(
        listed in prop::collection::vec((
            prop::sample::select(vec!["", "available", "AVAILABLE", "redeemed", "expired"]),
            prop::option::of(prop::sample::select(vec!["codex_rate_limits", "code_review_rate_limits", "chat_rate_limits"])),
            prop::option::of(0i64..10_000_000),
        ), 0..8),
    ) {
        let credits: Vec<Value> = listed.iter().enumerate().map(|(i, (status, kind, expires))| {
            let mut c = json!({"id": format!("c{i}"), "status": status});
            if let Some(kind) = kind { c["reset_type"] = json!(kind); }
            if let Some(e) = expires { c["expires_at"] = json!(ts(NOW + e).to_string()); }
            c
        }).collect();
        let list = serde_json::from_value(json!({"credits": credits})).unwrap();
        let got: Vec<String> = crate::provider::codex::credits::available(list).into_iter().map(|c| c.id).collect();
        let mut want: Vec<(Timestamp, usize)> = listed.iter().enumerate()
            .filter(|(_, (status, kind, _))| (status.is_empty() || status.eq_ignore_ascii_case("available"))
                && kind.is_none_or(|k| k == "codex_rate_limits"))
            .map(|(i, (_, _, e))| (e.map_or(Timestamp::MAX, |e| ts(NOW + e)), i))
            .collect();
        want.sort();
        let want: Vec<String> = want.into_iter().map(|(_, i)| format!("c{i}")).collect();
        prop_assert_eq!(got, want);
    }

    /// f161286, 57cadb7: logins with no email or identity all hashed the
    /// empty string, so each replaced the last. Distinct logins get
    /// distinct ids, one email in two organizations stays two accounts,
    /// and an id made from a non-empty identity is the one it always was.
    #[test]
    fn ids_never_collide_for_want_of_an_identity(
        tokens in prop::collection::btree_set("[A-Za-z0-9]{8,24}", 2..5),
        blank_email in prop::option::of(Just(String::new())),
        orgs in prop::collection::btree_set("[0-9a-f-]{8,36}", 2..4),
        email in "[a-z]{1,8}@[a-z]{1,8}\\.dev",
    ) {
        let mut ids = BTreeSet::new();
        for token in &tokens {
            let mut a = Account::new(ProviderId::Codex, Tokens { refresh_token: Some(token.clone()), ..Tokens::default() });
            a.email = blank_email.clone();
            a.account_id = Some(String::new());
            a.assign_id();
            ids.insert(a.id);
        }
        prop_assert_eq!(ids.len(), tokens.len());

        let mut ids = BTreeSet::new();
        for org in &orgs {
            let mut a = Account::new(ProviderId::Claude, Tokens::default());
            a.email = Some(email.clone());
            a.org_id = Some(org.clone());
            a.assign_id();
            let digest = crate::ids::sha256(org.as_bytes());
            prop_assert_eq!(&a.id, &format!("claude-{}", crate::ids::hex(&digest[..4])));
            ids.insert(a.id);
        }
        prop_assert_eq!(ids.len(), orgs.len());
    }

    /// 4b707dc: ChatGPT invalidates a sign-in about a week after issue
    /// although it claims ten days, which cost a refused request. A
    /// ChatGPT token is renewed from six days old, whenever it was issued.
    #[test]
    fn chatgpt_sign_ins_renew_before_a_week(issued in 0i64..3_000_000_000, age in 0i64..10 * 86_400) {
        let issued = ts(issued);
        let mut a = Account::new(ProviderId::Codex, Tokens {
            expires_at: Some(issued + SignedDuration::from_hours(240)),
            ..Tokens::default()
        });
        a.assign_id();
        let now = issued + SignedDuration::from_secs(age);
        prop_assert_eq!(crate::auth::due(&a, now), age >= 6 * 86_400);
    }

    /// ac9c64a: an hour's tokens were summed and then priced, so many
    /// short prompts read as one long one, and a long one was priced short.
    /// What a history says a day cost is what each of its requests cost at
    /// the prices for its own prompt.
    #[test]
    fn requests_cost_what_their_own_prompt_pays(entries in answers()) {
        let history = history_of(&entries);
        let mut totals = crate::summary::Totals::default();
        for e in &entries {
            totals.add(e, &BTreeMap::new());
        }
        let tolerance = 1e-9 * totals.cost.max(1.0);
        prop_assert!((history.total.cost - totals.cost).abs() <= tolerance, "{} vs {}", history.total.cost, totals.cost);
    }

    /// 90e65ef: agents listing models or counting tokens made rows with no
    /// tokens that inflated the request count. An agent's housekeeping
    /// counts in no total, in the history or the usage summary.
    #[test]
    fn housekeeping_counts_in_no_total(entries in answers(), chores in prop::collection::vec(0i64..3_600, 1..5)) {
        let mut with = entries.clone();
        for at in &chores {
            with.push(entry(ts(NOW - at), "claude-opus-5-5", [0, 0, 0, 0], "claude", 200));
        }
        let (a, b) = (history_of(&entries), history_of(&with));
        prop_assert_eq!(
            (a.total.requests, a.total.input, a.total.output, a.total.failed, a.total.unpriced),
            (b.total.requests, b.total.input, b.total.output, b.total.failed, b.total.unpriced)
        );
        let summed = |rows: &[Entry]| {
            let mut t = crate::summary::Totals::default();
            for e in rows { t.add(e, &BTreeMap::new()); }
            (t.requests, t.failed, t.unpriced)
        };
        prop_assert_eq!(summed(&entries), summed(&with));
    }

    /// b6dd252: slopmax's warmups run at its own hours and never read from
    /// cache, so counting them lit the same hour every day as work and
    /// dragged the cache rate down. Warmups leave when you work and the
    /// cache rate as the agents' answers make them.
    #[test]
    fn warmups_leave_activity_and_the_cache_rate_alone(entries in answers(), warmups in prop::collection::vec((0i64..3_600, 1u64..50), 1..4)) {
        let mut with = entries.clone();
        for (at, input) in &warmups {
            with.push(entry(ts(NOW - at), "gpt-6-sol", [*input, 1, 0, 0], "slopmax", 200));
        }
        let (a, b) = (history_of(&entries), history_of(&with));
        prop_assert_eq!(a.activity, b.activity);
        prop_assert_eq!(a.cached, b.cached);
    }
}

/// 78a26d7: processes started together on a fresh home each made and
/// wrote their own `api_key`, the last write winning, so a proxy could hold
/// a key no client had. A race, so an example rather than a property: every
/// first run started at once ends up with the one key the file holds.
#[test]
fn first_runs_started_together_agree_on_the_key() {
    let dir = crate::testkit::temp_dir("prop-first-key");
    let path = dir.join("config.toml");
    let start = std::sync::Barrier::new(8);
    let keys: Vec<String> = std::thread::scope(|s| {
        let runs: Vec<_> = (0..8)
            .map(|_| {
                s.spawn(|| {
                    start.wait();
                    crate::config::Config::load_from(&path).unwrap().api_key
                })
            })
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let kept = crate::config::Config::load_from(&path).unwrap().api_key;
    assert!(kept.starts_with("sm-"), "{kept}");
    assert!(keys.iter().all(|k| *k == kept), "{keys:?} against {kept}");
}

/// An action on the pool, for [`a_moved_session_says_where_it_came_from`].
#[derive(Debug, Clone)]
enum Op {
    /// A request from session `s0` or `s1`.
    Pick(usize),
    /// Sets an account aside for some seconds.
    Block(usize, i64),
}

/// An input item, for [`every_assistant_message_has_its_phase`].
#[derive(Debug, Clone)]
enum Item {
    /// A message: the assistant's or not, with the phase it names.
    Message(bool, Option<&'static str>),
    Other(&'static str),
}

proptest! {
    /// 789ed0d, 5fe4608: a crash could leave a torn last line that the next
    /// entry joined, losing it; and a reset window written both to the
    /// ledger and to the older windows.jsonl counted twice. Every whole
    /// line written reads back, requests as requests and windows as
    /// windows, each once, whatever was torn in between.
    #[test]
    fn the_ledger_reads_back_every_whole_line(
        first in prop::collection::vec((0i64..86_400, any::<bool>()), 0..5),
        second in prop::collection::vec((0i64..86_400, any::<bool>()), 1..5),
        torn in any::<usize>(),
        legacy_too in prop::collection::vec(any::<bool>(), 10),
    ) {
        let dir = crate::testkit::temp_dir("prop-ledger");
        let usage = dir.join("usage");
        let legacy = dir.join("windows.jsonl");
        // A month's first day, so every line lands in one file.
        let month = ts(1_793_491_200);
        let mut requests = Vec::new();
        let mut windows = Vec::new();
        let mut write = |batch: &[(i64, bool)], n: usize| {
            let ledger = crate::ledger::Ledger::at(usage.clone());
            for (i, (at, is_window)) in batch.iter().enumerate() {
                let at = month + SignedDuration::from_secs(*at) + SignedDuration::from_millis((n * 10 + i) as i64);
                if *is_window {
                    let record = crate::waste::Record {
                        ended_at: at, account: format!("codex-{n}{i}"), provider: ProviderId::Codex,
                        plan: Some("plus".into()), span: "7d".into(), model: None, used: 40.0,
                    };
                    ledger.record_windows(std::slice::from_ref(&record));
                    windows.push(record);
                } else {
                    let e = entry(at, "gpt-6-sol", [10, 2, 0, 0], "codex", 200);
                    ledger.record(&e);
                    requests.push(e);
                }
            }
            ledger.sync();
        };
        write(&first, 0);
        // A crash mid-write: part of a line, with no newline after it.
        let line = serde_json::to_string(&entry(month, "gpt-6-sol", [1, 1, 0, 0], "codex", 200)).unwrap();
        let cut = torn % line.len();
        let file = usage.join(crate::ledger::month_name(month));
        if cut > 0 {
            use std::io::Write;
            std::fs::create_dir_all(&usage).unwrap();
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&file).unwrap();
            f.write_all(&line.as_bytes()[..cut]).unwrap();
        }
        write(&second, 1);
        // Some windows written to the older file too, as before 5fe4608.
        let again: Vec<_> = windows.iter().zip(&legacy_too).filter(|(_, t)| **t).map(|(w, _)| w.clone()).collect();
        crate::waste::append(&legacy, &again).unwrap();

        let read = crate::ledger::read(&usage, month);
        requests.sort_by_key(|e| e.at);
        prop_assert_eq!(read, requests);
        let read = crate::waste::read_both(&usage, &legacy, month);
        windows.sort_by_key(|w| w.ended_at);
        prop_assert_eq!(read, windows);
    }
}

/// The failure codes and types ChatGPT and OpenAI give for a spent quota or
/// credit balance: what the properties hold the readers to, written out
/// rather than taken from the code under test.
const SPENT: [&str; 6] = [
    "usage_limit_reached",
    "usage_limit_exceeded",
    "usage_not_included",
    "insufficient_quota",
    "credit_balance_exhausted",
    "subscription_sharing_usage_limit_exceeded",
];
