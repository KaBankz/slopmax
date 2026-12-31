//! The ledger as the dashboard charts it: what went through slopmax over a
//! range, hour by hour or day by day; by provider, model, account, and
//! agent; what failover saved and what failed; what caching saved; how soon
//! answers began and how fast they came; and when the work happens. Worked
//! out here, as [`crate::report`] is for the accounts, so the dashboard
//! only draws it.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use slopmax_api::ledger::Grain;

use crate::ledger::{self, Entry};
use crate::pricing::Custom;
use crate::provider::ProviderId;
use crate::summary::{self, Totals};
use crate::time::Timestamp;

mod daily;
pub mod index;
mod older;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// Answers shorter than this say little about a model's speed.
const SPEED_MIN_OUTPUT: u64 = 64;
/// The agent slopmax's own warmups name, which keep a window open at
/// slopmax's hours rather than do the user's work.
const WARMUP: &str = "slopmax";

/// The span a history covers, counted in local days.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Range {
    Today,
    #[default]
    Week,
    Month,
    Quarter,
    /// Since the ledger's first day.
    All,
}

impl Range {
    pub const ALL: [Range; 5] = [
        Range::Today,
        Range::Week,
        Range::Month,
        Range::Quarter,
        Range::All,
    ];

    /// The name `summary` knows it by.
    pub fn key(self) -> &'static str {
        match self {
            Range::Today => "today",
            Range::Week => "7d",
            Range::Month => "30d",
            Range::Quarter => "90d",
            Range::All => "all",
        }
    }

    /// Whether it goes back past the month kept by the hour.
    pub fn is_long(self) -> bool {
        matches!(self, Range::Quarter | Range::All)
    }
}

/// The date of local day `day`, counted from January 1st 1970.
fn date_of(day: i64) -> (i64, u32, u32) {
    Timestamp::add_days((1970, 1, 1), day)
}

/// When local day `day` began.
fn midnight_of(day: i64) -> Timestamp {
    let (y, m, d) = date_of(day);
    Timestamp::local_midnight(y, m, d).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// What went through slopmax over a range.
#[derive(Debug, Clone, Serialize)]
pub struct History {
    pub range: Range,
    /// What each bucket covers.
    pub grain: Grain,
    /// Hours for today, days otherwise, and weeks or months once all time
    /// is long; oldest first, empty ones included.
    pub buckets: Vec<Bucket>,
    /// The providers that answered, in the order each bucket lists its
    /// tokens.
    pub providers: Vec<ProviderId>,
    /// The answers' totals, failures counted apart.
    pub total: Totals,
    pub token_costs: slopmax_api::ledger::TokenCosts,
    pub plans: Vec<slopmax_api::ledger::PlanUsage>,
    /// Answers that came from another account after the first could not
    /// give one: the requests failover saved.
    pub rescued: u64,
    /// Failures that reached no account, because every one was limited or
    /// out of rotation; the rest count against the account they reached.
    pub unplaced: u64,
    /// API-key traffic at configured rates. The request ledger has no
    /// invoices or charge amounts for subscription overages.
    pub billed: f64,
    /// Subscription quota the range's resets threw away, and what it cost.
    pub left: crate::waste::Left,
    /// What reading input from cache saved against sending it afresh, in
    /// dollars at API prices.
    pub cache_saved: f64,
    /// The share of the agents' input read from cache, from 0 to 1, when
    /// any came in; warmups, which never read it, left out.
    pub cached: Option<f32>,
    /// The agents' conversations that were answered.
    pub sessions: u64,
    /// The median time to the first byte of an answer, in milliseconds.
    pub first_byte: Option<u64>,
    /// What a month at this range's pace would be worth at API prices, when
    /// the range says enough about a month.
    pub monthly: Option<f64>,
    /// The same span before this one, up to the same time of day, for the
    /// changes since: yesterday up to this hour, or the 7 days before.
    /// Only while the daemon keeps the ledger's last month, and not for a
    /// month, which would need two.
    pub previous: Option<Previous>,
    /// The agents' answers by local weekday (Monday first) and hour;
    /// warmups, at slopmax's hours, left out.
    pub activity: [[u64; 24]; 7],
    /// Most tokens first.
    pub models: Vec<Share>,
    /// Most tokens first; an account that only failed comes last.
    pub accounts: Vec<Share>,
    /// Claude Code, Codex, slopmax's own warmups, or other agents; most
    /// tokens first.
    pub agents: Vec<Part>,
    /// Each model's median output speed, fastest first.
    pub speeds: Vec<Speed>,
    /// Day by day, over a long range only.
    pub daily: Option<slopmax_api::ledger::Daily>,
}

/// What the span before a history's came to.
#[derive(Debug, Clone, Serialize)]
pub struct Previous {
    pub total: Totals,
    pub rescued: u64,
    pub sessions: u64,
}

/// One hour or day.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Bucket {
    /// `09:00`, `Oct 3`, `Oct 5, 2026` for the week from that Monday, or
    /// `Oct 2026`.
    pub label: String,
    /// Tokens answered by each of `History::providers`, in that order.
    pub tokens: Vec<u64>,
    pub costs: Vec<f64>,
    pub unpriced: u64,
    pub requests: u64,
    pub failed: u64,
    /// Answers that needed another account.
    pub rescued: u64,
    /// The agents' conversations answered.
    pub sessions: u64,
    /// What the answers would have cost on the API, in dollars.
    pub cost: f64,
    /// The share of the agents' input read from cache, from 0 to 1, when
    /// any came in; warmups left out.
    pub cached: Option<f32>,
    /// The median and 95th percentile time to the first byte, in
    /// milliseconds, when any answer reported one.
    pub first_byte: Option<(u64, u64)>,
}

/// A model's or an account's part of the range.
#[derive(Debug, Clone, Serialize)]
pub struct Share {
    pub name: String,
    pub provider: ProviderId,
    pub totals: Totals,
}

/// An agent's part of the range.
#[derive(Debug, Clone, Serialize)]
pub struct Part {
    pub name: &'static str,
    pub totals: Totals,
}

/// How fast a model writes, once it has begun.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Speed {
    pub model: String,
    pub provider: ProviderId,
    /// Output tokens a second, the median over its answers.
    pub tokens_per_second: f64,
}

/// Every token a request moved: input, output, and both kinds of cache.
pub fn tokens(totals: &Totals) -> u64 {
    totals.input + totals.output + totals.cache_read + totals.cache_write
}

/// The share of input read from cache, from 0 to 1, when any came in.
pub fn cached(totals: &Totals) -> Option<f32> {
    let input = totals.input + totals.cache_read + totals.cache_write;
    (input > 0).then(|| totals.cache_read as f32 / input as f32)
}

/// Reads `home`'s ledger and reset windows over `range`, from the files.
/// `names` gives accounts their display names. The daemon answers from
/// the [`index::Kept`] it keeps instead.
pub fn load(
    home: &crate::paths::Home,
    range: Range,
    now: Timestamp,
    prices: &Prices,
    names: &HashMap<String, String>,
) -> History {
    let since = summary::since(range.key(), now).unwrap_or(now);
    let mut history =
        index::Index::of(&ledger::read(&home.usage(), since)).history(range, now, prices, names);
    let lapsed = crate::waste::read_home(home, since);
    history.left = crate::waste::left(&lapsed, prices.plans, names);
    history
}

/// What usage is valued at: API prices per model, and plans' fees.
#[derive(Clone, Copy)]
pub struct Prices<'a> {
    pub models: &'a BTreeMap<String, Custom>,
    pub plans: &'a BTreeMap<String, f64>,
    pub accounts: &'a [std::sync::Arc<crate::account::Account>],
}

impl<'a> Prices<'a> {
    pub fn of(
        config: &'a crate::config::Config,
        accounts: &'a [std::sync::Arc<crate::account::Account>],
    ) -> Self {
        Self {
            models: &config.prices,
            plans: &config.plan_prices,
            accounts,
        }
    }
}

/// How fast an answer came once it began, in output tokens a second, when
/// it was long enough to say.
fn speed(entry: &Entry) -> Option<f64> {
    let writing = entry.ms.checked_sub(entry.first_byte_ms?)?;
    (entry.output >= SPEED_MIN_OUTPUT && writing > 0)
        .then(|| entry.output as f64 * 1e3 / writing as f64)
}

/// An agent as people know it: its title in the registry (`Grok Build`
/// for `grok`), `Warmups` for slopmax's own, else `Other`.
fn agent(id: Option<&str>) -> &'static str {
    match id {
        Some(WARMUP) => "Warmups",
        Some(id) => crate::agent::find(id).map_or("Other", |a| a.title()),
        None => "Other",
    }
}

/// All time by day while it is this short, then by week up to
/// [`WEEKS_UP_TO`] days, then by month, so the columns stay wide enough to
/// read.
const DAYS_UP_TO: i64 = 92;
const WEEKS_UP_TO: i64 = 2 * 366;

/// How all time from local day `first` to `today` is bucketed.
fn grain_over(first: i64, today: i64) -> Grain {
    let days = today - first + 1;
    if days <= DAYS_UP_TO {
        Grain::Day
    } else if days <= WEEKS_UP_TO {
        Grain::Week
    } else {
        Grain::Month
    }
}

/// The Monday of local day `day`'s week: January 1st 1970 was a Thursday.
fn monday(day: i64) -> i64 {
    day - (day + 3).rem_euclid(7)
}

/// Which bucket local day `day` falls in, of those that start with `first`'s.
fn slot_of(grain: Grain, first: i64, day: i64) -> usize {
    let n = match grain {
        Grain::Hour | Grain::Day => day - first,
        Grain::Week => (monday(day) - monday(first)) / 7,
        Grain::Month => {
            let ((y0, m0, _), (y, m, _)) = (date_of(first), date_of(day));
            (y - y0) * 12 + i64::from(m) - i64::from(m0)
        }
    };
    n.max(0) as usize
}

/// Bucket `i`'s label, of those that start with local day `first`'s.
fn label(grain: Grain, first: i64, i: usize) -> String {
    let n = i as i64;
    let month = |m: u32| MONTHS[m as usize - 1];
    match grain {
        Grain::Hour => format!("{i:02}:00"),
        Grain::Day => {
            let (_, m, d) = date_of(first + n);
            format!("{} {d}", month(m))
        }
        Grain::Week => {
            let (y, m, d) = date_of(monday(first) + 7 * n);
            format!("{} {d}, {y}", month(m))
        }
        Grain::Month => {
            let (y, m, _) = date_of(first);
            let months = i64::from(m) - 1 + n;
            format!(
                "{} {}",
                MONTHS[months.rem_euclid(12) as usize],
                y + months.div_euclid(12)
            )
        }
    }
}

/// Most tokens first; what moved none (an account that only failed) last.
fn ranked(groups: BTreeMap<(String, ProviderId), Totals>) -> Vec<Share> {
    let mut shares: Vec<Share> = groups
        .into_iter()
        .map(|((name, provider), totals)| Share {
            name,
            provider,
            totals,
        })
        .collect();
    shares.sort_by_key(|s| std::cmp::Reverse((tokens(&s.totals), s.totals.failed)));
    shares
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::SignedDuration;

    /// The history of `entries` over `range`, as the index reads it.
    fn build(
        entries: &[Entry],
        range: Range,
        _since: Timestamp,
        now: Timestamp,
        models: &BTreeMap<String, Custom>,
        names: &HashMap<String, String>,
    ) -> History {
        let plans = BTreeMap::new();
        let prices = Prices {
            models,
            plans: &plans,
            accounts: &[],
        };
        index::Index::of(entries).history(range, now, &prices, names)
    }

    fn entry(at: Timestamp, provider: ProviderId, model: &str, input: u64) -> Entry {
        Entry {
            at,
            account: format!("{}-1", provider.as_str()),
            provider,
            model: Some(model.into()),
            status: 200,
            input,
            output: 10,
            cache_read: 0,
            cache_write: 0,
            ms: 900,
            first_byte_ms: Some(input),
            attempts: 1,
            agent: None,
            session: None,
            end: None,
            machine: None,
        }
    }

    #[test]
    fn days_fill_their_buckets_by_provider() {
        let now = Timestamp::now();
        let since = summary::since("7d", now).unwrap();
        // Now, not a fixed hour of today: before that hour it would be in
        // the future, and not counted.
        let today = now;
        let entries = vec![
            entry(
                since + SignedDuration::from_hours(1),
                ProviderId::Claude,
                "claude-opus-5-5",
                100,
            ),
            entry(today, ProviderId::Claude, "claude-opus-5-5", 300),
            entry(today, ProviderId::Codex, "gpt-6-sol", 50),
        ];
        let names = HashMap::from([("claude-1".to_owned(), "me@x.dev".to_owned())]);
        let history = build(&entries, Range::Week, since, now, &BTreeMap::new(), &names);
        assert_eq!(history.buckets.len(), 7);
        assert_eq!(history.providers, [ProviderId::Claude, ProviderId::Codex]);
        assert_eq!(history.buckets[0].tokens, [110, 0]);
        assert_eq!(history.buckets[6].tokens, [310, 60]);
        assert_eq!(history.buckets[6].requests, 2);
        assert!(history.buckets[1..6].iter().all(|b| b.requests == 0));
        assert_eq!(history.total.requests, 3);
        // The busiest first, under its display name.
        assert_eq!(history.models[0].name, "claude-opus-5-5");
        assert_eq!(history.accounts[0].name, "me@x.dev");
        assert_eq!(history.accounts[1].name, "codex-1");
        let week: u64 = history.activity.iter().flatten().sum();
        assert_eq!(week, 3);
    }

    #[test]
    fn failover_failures_and_housekeeping_count_apart() {
        let now = Timestamp::now();
        let since = summary::since("today", now).unwrap();
        // Now, not a minute ago: in an hour's first minute, that would be
        // the hour before, and not the last bucket.
        let at = now;
        let rescued = Entry {
            attempts: 2,
            ..entry(at, ProviderId::Claude, "claude-opus-5-5", 100)
        };
        let failed = Entry {
            status: 429,
            input: 0,
            output: 0,
            first_byte_ms: None,
            ..entry(at, ProviderId::Claude, "claude-opus-5-5", 0)
        };
        // Spent before any account could be tried.
        let refused = Entry {
            account: String::new(),
            ..failed.clone()
        };
        // An agent listing models.
        let listing = Entry {
            model: None,
            input: 0,
            output: 0,
            ..entry(at, ProviderId::Claude, "-", 0)
        };
        let entries = [rescued, failed, refused, listing];
        let history = build(
            &entries,
            Range::Today,
            since,
            now,
            &BTreeMap::new(),
            &HashMap::new(),
        );
        assert_eq!((history.total.requests, history.total.failed), (1, 2));
        assert_eq!(history.rescued, 1);
        let bucket = history.buckets.last().unwrap();
        assert_eq!((bucket.requests, bucket.failed, bucket.rescued), (1, 2, 1));
        // The account the failure reached counts it; no account, no row.
        assert_eq!(history.accounts.len(), 1);
        assert_eq!(history.accounts[0].totals.failed, 1);
        assert_eq!(history.unplaced, 1, "the failure no account took");
        assert_eq!(history.models.len(), 1);
    }

    #[test]
    fn api_keys_bill_what_subscriptions_only_value() {
        let now = Timestamp::now();
        let since = summary::since("today", now).unwrap();
        let at = since.max(now - SignedDuration::from_mins(1));
        let subscription = entry(at, ProviderId::Claude, "claude-opus-5-5", 1_000_000);
        let key = entry(at, ProviderId::Anthropic, "claude-opus-5-5", 1_000_000);
        let history = build(
            &[subscription, key],
            Range::Today,
            since,
            now,
            &BTreeMap::new(),
            &HashMap::new(),
        );
        // 1M input at $4 and 10 output: both valued, one of them billed.
        let each = 4.0 + 10.0 * 20.0 / 1e6;
        assert!((history.total.cost - 2.0 * each).abs() < 1e-9);
        assert!((history.billed - each).abs() < 1e-9);
    }

    #[test]
    fn monthly_comparison_matches_ids_and_counts_idle_plans_and_custom_prices() {
        use crate::account::Account;
        use std::sync::Arc;
        let now = Timestamp::now();
        let account = |id: &str, provider: ProviderId, plan: &str| {
            let mut a = Account::new(provider, Default::default());
            a.id = id.to_string();
            a.label = Some("Same label".into());
            a.plan = Some(plan.into());
            Arc::new(a)
        };
        let accounts = [
            account("claude-1", ProviderId::Claude, "pro"),
            account("idle", ProviderId::Claude, "unknown"),
            account("key", ProviderId::Anthropic, "pro"),
        ];
        let model = "claude-opus-5-5";
        let mut index = index::Index::of(&[
            entry(now, ProviderId::Claude, model, 1_000_000),
            Entry {
                account: "removed".into(),
                ..entry(now, ProviderId::Claude, model, 50_000)
            },
            Entry {
                account: "key".into(),
                ..entry(now, ProviderId::Anthropic, model, 5_000)
            },
            entry(now, ProviderId::Claude, "missing-price", 100),
        ]);
        let prices = Prices {
            accounts: &accounts,
            plans: &BTreeMap::from([("claude/pro".into(), 17.)]),
            models: &BTreeMap::new(),
        };
        let names = HashMap::new();
        assert!(
            index
                .history(Range::Week, now, &prices, &names)
                .plans
                .is_empty()
        );
        let h = index.history(Range::Month, now, &prices, &names);
        assert_eq!(h.plans.len(), 2);
        assert_eq!(h.plans[0].monthly_fee, Some(17.));
        assert_eq!(h.plans[0].totals.input, 1_000_100);
        assert_eq!(h.plans[0].totals.unpriced, 1);
        assert_eq!(h.plans[1].monthly_fee, None);
        assert_eq!(h.plans[1].totals.requests, 0);
        assert_eq!(h.buckets.last().unwrap().unpriced, 1);
    }

    #[test]
    fn long_prompts_cost_each_request_at_its_own_prices() {
        let now = Timestamp::now();
        let since = summary::since("today", now).unwrap();
        let at = since.max(now - SignedDuration::from_mins(1));
        // Two short Haiku prompts, more than 100K tokens together, in the
        // same hour as a long one that is mostly read from cache.
        let short = entry(at, ProviderId::Claude, "claude-haiku-5-5", 60_000);
        let long = Entry {
            cache_read: 120_000,
            cache_write: 10_000,
            ..entry(at, ProviderId::Claude, "claude-haiku-5-5", 20_000)
        };
        let gpt = Entry {
            cache_read: 250_000,
            ..entry(at, ProviderId::Codex, "gpt-6-sol", 50_000)
        };
        let entries = [short.clone(), short, long, gpt];
        let history = build(
            &entries,
            Range::Today,
            since,
            now,
            &BTreeMap::new(),
            &HashMap::new(),
        );
        let shorts = 2. * (60_000. * 0.10 + 10. * 0.50);
        let long = 20_000. * 0.50 + 120_000. * 0.05 + 10_000. * 0.625 + 10. * 2.50;
        let gpt = 50_000. * 4. + 250_000. * 0.40 + 10. * 15.;
        let expected = (shorts + long + gpt) / 1e6;
        let prices = history.token_costs;
        assert!((prices.input - 222_000. / 1e6).abs() < 1e-12);
        assert!((prices.cache_write - 6_250. / 1e6).abs() < 1e-12);
        assert!((prices.cache_read - 106_000. / 1e6).abs() < 1e-12);
        assert!(
            (prices.input + prices.output + prices.cache_write + prices.cache_read - expected)
                .abs()
                < 1e-12
        );
        // The hour before this one, in the first minute of an hour.
        let hour = history.buckets.iter().find(|b| b.requests > 0).unwrap();
        let costs = &hour.costs;
        assert!((costs[0] - (shorts + long) / 1e6).abs() < 1e-12);
        assert!((costs[1] - gpt / 1e6).abs() < 1e-12);
        assert!(
            (history.total.cost - expected).abs() < 1e-12,
            "{}",
            history.total.cost
        );
        // The ledger summary costs them the same.
        let mut totals = Totals::default();
        for e in &entries {
            totals.add(e, &BTreeMap::new());
        }
        assert!((totals.cost - history.total.cost).abs() < 1e-12);
        let haiku = history
            .models
            .iter()
            .find(|m| m.name == "claude-haiku-5-5")
            .unwrap();
        assert_eq!(haiku.totals.requests, 3);
        assert!((haiku.totals.cost - (shorts + long) / 1e6).abs() < 1e-12);
        // A cache read saved what the long prompt's input would have cost.
        let saved = (120_000. * (0.50 - 0.05) + 250_000. * (4. - 0.40)) / 1e6;
        assert!((history.cache_saved - saved).abs() < 1e-12);
    }

    #[test]
    fn caching_speed_sessions_and_agents() {
        let now = Timestamp::now();
        let since = summary::since("7d", now).unwrap();
        let at = now - SignedDuration::from_mins(1);
        let prices = BTreeMap::from([(
            "m".to_owned(),
            Custom {
                input: 10.,
                output: 0.,
                cache_read: Some(1.),
                cache_write: None,
            },
        )]);
        let answer = |session: &str| Entry {
            cache_read: 1_000_000,
            output: 1_000,
            ms: 11_000,
            first_byte_ms: Some(1_000),
            agent: Some("claude".into()),
            session: Some(session.into()),
            ..entry(at, ProviderId::Claude, "m", 0)
        };
        let warmup = Entry {
            agent: Some("slopmax".into()),
            ..entry(at, ProviderId::Codex, "gpt-6-sol", 5)
        };
        let entries = [answer("a"), answer("a"), answer("b"), warmup];
        let history = build(&entries, Range::Week, since, now, &prices, &HashMap::new());
        // Three million tokens read from cache at $1 instead of $10.
        assert!((history.cache_saved - 27.).abs() < 1e-9);
        assert_eq!(history.sessions, 2);
        assert_eq!(history.speeds[0].model, "m");
        // Read from bins, which keep it within 0.1%.
        assert!((history.speeds[0].tokens_per_second - 100.).abs() < 0.1);
        let agents: Vec<&str> = history.agents.iter().map(|a| a.name).collect();
        assert_eq!(agents, ["Claude Code", "Warmups"]);
        assert!(history.monthly.is_some());
        // The warmup is neither work nor input that missed the cache.
        let work: u64 = history.activity.iter().flatten().sum();
        assert_eq!(work, 3);
        assert_eq!(history.cached, Some(1.));
        assert_eq!(history.buckets.last().unwrap().cached, Some(1.));
    }

    #[test]
    fn agents_go_by_their_titles() {
        assert_eq!(agent(Some("claude")), "Claude Code");
        assert_eq!(agent(Some("codex")), "Codex");
        assert_eq!(agent(Some("grok")), "Grok Build");
        assert_eq!(agent(Some(WARMUP)), "Warmups");
        assert_eq!(agent(Some("someone-else")), "Other");
        assert_eq!(agent(None), "Other");
    }

    #[test]
    fn an_hour_of_warmups_alone_has_no_cache_rate() {
        let now = Timestamp::now();
        let since = summary::since("today", now).unwrap();
        let warmup = Entry {
            agent: Some(WARMUP.into()),
            ..entry(
                since.max(now - SignedDuration::from_mins(1)),
                ProviderId::Codex,
                "gpt-6-sol",
                9,
            )
        };
        let history = build(
            &[warmup],
            Range::Today,
            since,
            now,
            &BTreeMap::new(),
            &HashMap::new(),
        );
        assert_eq!(history.total.requests, 1);
        assert_eq!(history.buckets.last().unwrap().cached, None);
        assert_eq!(history.cached, None);
        assert!(history.activity.iter().flatten().all(|&n| n == 0));
    }

    #[test]
    fn today_counts_hours_up_to_now() {
        let midnight = summary::since("today", Timestamp::now()).unwrap();
        let now = midnight + SignedDuration::from_mins(5 * 60 + 30);
        let history = build(
            &[],
            Range::Today,
            midnight,
            now,
            &BTreeMap::new(),
            &HashMap::new(),
        );
        let labels: Vec<&str> = history.buckets.iter().map(|b| b.label.as_str()).collect();
        assert_eq!(
            labels,
            ["00:00", "01:00", "02:00", "03:00", "04:00", "05:00"]
        );
        assert!(history.providers.is_empty());
    }

    #[test]
    fn work_falls_on_the_local_weekday_and_hour() {
        let now = Timestamp::now();
        let at = now - SignedDuration::from_mins(1);
        let entries = [entry(at, ProviderId::Claude, "m", 5)];
        let history = build(
            &entries,
            Range::Week,
            at,
            now,
            &BTreeMap::new(),
            &HashMap::new(),
        );
        let local = at.as_second() + at.local_offset().as_secs();
        // The first day, January 1st 1970, was a Thursday.
        let weekday = (local.div_euclid(86_400) + 3).rem_euclid(7) as usize;
        let hour = (local.rem_euclid(86_400) / 3_600) as usize;
        assert_eq!(history.activity[weekday][hour], 1);
        assert_eq!(history.activity.iter().flatten().sum::<u64>(), 1);
    }
}
