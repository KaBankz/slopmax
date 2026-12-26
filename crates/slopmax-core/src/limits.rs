//! Usage windows and refusals: the shared model providers parse into.
//!
//! Responses carry rate-limit headers and providers expose usage endpoints;
//! each provider folds its own formats into one [`Limits`] model of
//! percentage windows with reset times, which drives routing and the status
//! display. Refused requests are classified into a [`Refusal`]. The header
//! and time helpers here are shared by the provider parsers.

use http::HeaderMap;
use http::header::AsHeaderName;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::time::{SignedDuration, Timestamp};

pub use slopmax_api::report::UsageCredits;

/// A usage window, e.g. Claude's 5-hour session or ChatGPT's weekly limit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    /// Nominal length: `5h`, `7d`, or `30d`.
    pub span: String,
    /// Model the limit is scoped to, or `None` when it covers every request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Percent used, 0 to 100.
    pub used: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Timestamp>,
}

impl Window {
    pub fn new(span: &str, used: f64, resets_at: Option<Timestamp>) -> Self {
        Self {
            span: span.into(),
            model: None,
            used: used.clamp(0.0, 100.0),
            resets_at,
        }
    }

    /// Percent used at `now`; a window whose reset has passed starts over.
    pub fn used_at(&self, now: Timestamp) -> f64 {
        match self.resets_at {
            Some(at) if at <= now => 0.0,
            _ => self.used,
        }
    }

    /// The reset time, if it is still ahead.
    pub fn upcoming_reset(&self, now: Timestamp) -> Option<Timestamp> {
        self.resets_at.filter(|at| *at > now)
    }

    pub fn is_full(&self, now: Timestamp) -> bool {
        self.used_at(now) >= 100.0
    }

    /// Display label such as `5h`, `7d`, or `7d Fable`.
    pub fn label(&self) -> String {
        match &self.model {
            Some(model) => format!("{} {model}", self.span),
            None => self.span.clone(),
        }
    }

    fn same_slot(&self, other: &Window) -> bool {
        self.span == other.span && self.model == other.model
    }

    pub(crate) fn scoped_to(&self, model: &str) -> bool {
        self.model.as_deref().is_some_and(|scope| {
            model.eq_ignore_ascii_case(scope)
                || model
                    .split('-')
                    .any(|part| part.eq_ignore_ascii_case(scope))
        })
    }
}

/// Classifies a window by its length so the 5h/weekly/monthly split survives
/// plan changes (ChatGPT Pro has no 5-hour window; Team may be monthly).
pub(crate) fn span_for(seconds: i64) -> &'static str {
    const DAY: i64 = 86_400;
    match seconds {
        s if s < DAY => "5h",
        s if s >= 28 * DAY => "30d",
        _ => "7d",
    }
}

/// Last known usage windows for one account.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<Window>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<Timestamp>,
    /// Codex: banked credits that reset a rate-limit window when redeemed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_credits: Option<u32>,
    /// Paid usage on the subscription, independent of its included windows
    /// and of grants that reset them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_credits: Option<UsageCredits>,
}

/// A window that ran out its time, and how much of it was used: what was
/// left is quota the reset threw away.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lapse {
    pub span: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Percent used when it was last read before the reset.
    pub used: f64,
    pub ended_at: Timestamp,
}

/// Score for accounts with no usage data: worse than any real reading but
/// still selectable, so an unmeasured account never looks empty.
pub const UNKNOWN_SCORE: f64 = 101.0;

/// Age after which a reading without reset times no longer blocks.
const STALE_AFTER: SignedDuration = SignedDuration::from_mins(5);

/// The furthest a provider's reset is taken at its word: a little past the
/// longest window any provider has (SuperGrok's month). A reset further
/// off is a bad value. A window giving one is read as having no reset (it
/// blocks only while its reading is fresh), and is dropped by a later
/// reading that leaves it out, so it can't keep an account out for years.
pub const LONGEST_RESET: SignedDuration = SignedDuration::from_hours(31 * 24);

impl Limits {
    /// Headers and socket events can report windows, usage credits or both.
    pub(crate) fn observed(
        windows: Vec<Window>,
        usage_credits: Option<UsageCredits>,
        now: Timestamp,
    ) -> Option<Self> {
        (!windows.is_empty() || usage_credits.is_some()).then_some(Self {
            windows,
            usage_credits,
            observed_at: Some(now),
            ..Default::default()
        })
    }

    /// Merges a newer observation. Windows it carries replace older readings
    /// of the same slot; slots it omits are kept unless their reset passed.
    pub fn merge(&mut self, mut newer: Limits) {
        let now = newer.observed_at.unwrap_or_else(Timestamp::now);
        // A rejected window can arrive with only a status header. Keep a
        // known deadline so it still reopens exactly when it should.
        for window in &mut newer.windows {
            if window.resets_at.is_none() && window.is_full(now) {
                window.resets_at = self
                    .windows
                    .iter()
                    .find(|old| old.same_slot(window))
                    .and_then(|old| old.upcoming_reset(now));
            }
        }
        self.windows.retain(|old| {
            !newer.windows.iter().any(|w| w.same_slot(old))
                && old
                    .resets_at
                    .is_none_or(|at| at > now && at <= now + LONGEST_RESET)
        });
        self.windows.extend(newer.windows);
        self.windows
            .sort_by(|a, b| (span_rank(&a.span), &a.model).cmp(&(span_rank(&b.span), &b.model)));
        self.observed_at = newer.observed_at.or(self.observed_at);
        if newer.reset_credits.is_some() {
            self.reset_credits = newer.reset_credits;
        }
        if let Some(mut credits) = newer.usage_credits {
            // A partial update may carry only a new overage verdict or
            // Codex balance. A usage poll replaces all fields in Pool::fold.
            if let Some(old) = self.usage_credits.take() {
                // A workspace balance alone cannot lift a spending cap.
                if credits.limit.is_none()
                    && old.currency.is_none()
                    && !old.available
                    && (old.limit.is_some() || old.balance.is_some_and(|n| n > 0.0))
                {
                    credits.available = false;
                }
                // Response headers omit message estimates. They remain
                // meaningful only for the balance that produced them.
                if credits.available && !credits.unlimited && credits.balance == old.balance {
                    credits.approx_local_messages =
                        credits.approx_local_messages.or(old.approx_local_messages);
                    credits.approx_cloud_messages =
                        credits.approx_cloud_messages.or(old.approx_cloud_messages);
                }
                credits.used = credits.used.or(old.used);
                credits.limit = credits.limit.or(old.limit);
                credits.enabled = credits.enabled.or(old.enabled);
                if old.currency.is_some() && credits.currency.is_none() {
                    credits.currency = old.currency;
                    if credits.balance.is_none() {
                        credits.balance = old.balance;
                        credits.granted = old.granted;
                        credits.non_promo_used = old.non_promo_used;
                    }
                    // An overage status alone cannot replenish a known
                    // empty balance or reset an exhausted monthly cap.
                    credits.available &= credits.enabled != Some(false)
                        && credits.balance.is_none_or(|b| b > 0.0)
                        && credits
                            .limit
                            .is_none_or(|cap| cap > credits.used.unwrap_or(0.0));
                }
            }
            self.usage_credits = Some(credits);
        }
    }

    /// Drops the windows `newer` doesn't carry.
    pub(crate) fn keep_slots(&mut self, newer: &Limits) {
        self.windows
            .retain(|old| newer.windows.iter().any(|w| w.same_slot(old)));
    }

    /// The windows of this reading that `newer`, taken at `now`, shows
    /// have reset: their time passed, or a later period of the same slot
    /// began. Each is reported once, as merging then drops it.
    pub fn lapsed(&self, newer: &Limits, now: Timestamp) -> Vec<Lapse> {
        self.windows
            .iter()
            .filter_map(|old| {
                let ended = old.resets_at?;
                let next_period = newer.windows.iter().any(|w| {
                    w.same_slot(old)
                        && w.resets_at
                            .is_some_and(|at| at > ended + SignedDuration::from_hours(1))
                });
                (ended <= now || next_period).then(|| Lapse {
                    span: old.span.clone(),
                    model: old.model.clone(),
                    used: old.used,
                    ended_at: ended,
                })
            })
            .collect()
    }

    /// Windows that apply to every request, as opposed to one model.
    fn shared(&self) -> impl Iterator<Item = &Window> {
        self.windows.iter().filter(|w| w.model.is_none())
    }

    /// Highest usage across shared windows, or [`UNKNOWN_SCORE`].
    pub fn score(&self, now: Timestamp) -> f64 {
        self.shared()
            .map(|w| w.used_at(now))
            .reduce(f64::max)
            .unwrap_or(UNKNOWN_SCORE)
    }

    /// Shared windows that are full. A full window without a reset time
    /// only counts while the reading is fresh, so stale data cannot park an
    /// account forever.
    fn full(&self, now: Timestamp) -> impl Iterator<Item = &Window> {
        let fresh = self
            .observed_at
            .is_some_and(|at| now.duration_since(at) < STALE_AFTER);
        self.shared()
            .filter(move |w| w.is_full(now) && (fresh || self.reopens(w, now).is_some()))
    }

    /// When a window reopens, if ahead and believable: a reset further
    /// than [`LONGEST_RESET`] past the reading is taken as none.
    fn reopens(&self, window: &Window, now: Timestamp) -> Option<Timestamp> {
        let at = window.upcoming_reset(now)?;
        let far = self
            .observed_at
            .is_some_and(|seen| at > seen + LONGEST_RESET);
        (!far).then_some(at)
    }

    /// The last full window to reopen. A refusal can cite this deadline
    /// even if an earlier reading showed credit available.
    pub fn exhausted_until(&self, now: Timestamp) -> Option<Timestamp> {
        self.full(now).filter_map(|w| self.reopens(w, now)).max()
    }

    /// Whether another request would go beyond the included allowance.
    pub fn included_exhausted(&self, now: Timestamp) -> bool {
        self.full(now).next().is_some()
    }

    pub fn has_usage_credits(&self) -> bool {
        self.usage_credits.as_ref().is_some_and(|c| c.available)
    }

    /// A model can also have its own included allowance (Claude Fable).
    /// Only demote the account for requests that draw from that allowance.
    pub fn needs_credits(&self, model: Option<&str>, now: Timestamp) -> bool {
        if !self.has_usage_credits() {
            return false;
        }
        if self.included_exhausted(now) {
            return true;
        }
        let Some(model) = model else { return false };
        self.windows
            .iter()
            .any(|w| w.is_full(now) && w.scoped_to(model))
    }

    /// A top-up or a newly enabled allowance can lift a refusal immediately.
    /// The same positive balance can be refused again due to a spending cap.
    pub(crate) fn credits_restored(&self, newer: &Limits) -> bool {
        let Some(new) = newer.usage_credits.as_ref().filter(|c| c.available) else {
            return false;
        };
        let Some(old) = self.usage_credits.as_ref().filter(|c| c.available) else {
            return true;
        };
        new.balance > old.balance
            || new.limit.zip(old.limit).is_some_and(|(n, o)| n > o)
            || new.used.zip(old.used).is_some_and(|(n, o)| n < o)
            || (new.unlimited && !old.unlimited)
    }

    /// A full plan can still serve on provider-enabled usage credits.
    pub fn is_exhausted(&self, now: Timestamp) -> bool {
        !self.has_usage_credits() && self.included_exhausted(now)
    }

    /// How soon this account's spare capacity is lost, for spending it
    /// first; earlier sorts first. A long window (week or month) with room
    /// left that resets within [`URGENT`] comes before everything: its
    /// unused quota is the plan's fee thrown away. Then the soonest started
    /// 5-hour window, whose quota is lost at its reset too, then the
    /// soonest long window.
    pub fn urgency(&self, now: Timestamp) -> Urgency {
        let spare = |w: &&Window| !w.is_full(now);
        let long = self
            .shared()
            .filter(|w| w.span != "5h")
            .filter(spare)
            .filter_map(|w| w.upcoming_reset(now))
            .min();
        let short = self
            .shared()
            .filter(|w| w.span == "5h" && w.used_at(now) > 0.0)
            .filter(spare)
            .filter_map(|w| w.upcoming_reset(now))
            .min();
        // Worth saving only with real room left in it.
        let week_ending = self
            .shared()
            .filter(|w| w.span != "5h" && w.used_at(now) <= 100.0 - URGENT_SPARE)
            .filter_map(|w| w.upcoming_reset(now))
            .filter(|at| *at <= now + URGENT)
            .min();
        Urgency {
            week_ending,
            short,
            long,
        }
    }
}

/// How close a long window's reset must be for its spare quota to come
/// before every 5-hour window's.
pub const URGENT: SignedDuration = SignedDuration::from_hours(24);
/// The room, in percent of a long window, that makes its reset urgent.
pub const URGENT_SPARE: f64 = 10.0;

/// When an account's spare capacity is lost, as [`Limits::urgency`] orders
/// it: compare the fields in order, `None` last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Urgency {
    /// A long window with room left that resets within [`URGENT`].
    pub week_ending: Option<Timestamp>,
    /// The soonest started 5-hour window with room left.
    pub short: Option<Timestamp>,
    /// The soonest long window with room left.
    pub long: Option<Timestamp>,
}

impl Urgency {
    /// A key that sorts the most urgent first.
    pub fn key(self) -> (Timestamp, Timestamp, Timestamp) {
        let last = |at: Option<Timestamp>| at.unwrap_or(Timestamp::MAX);
        (last(self.week_ending), last(self.short), last(self.long))
    }
}

/// One window of a pool of accounts, read as if they were one account.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PoolWindow {
    /// `5h`, `7d`, or `30d`.
    pub span: &'static str,
    /// Percent used: the mean of the accounts' usage.
    pub used: f64,
    /// When capacity next comes back: the soonest reset of a window in
    /// use.
    pub resets_at: Option<Timestamp>,
}

impl PoolWindow {
    /// The window's length in minutes, as Codex states it.
    pub fn minutes(&self) -> i64 {
        match self.span {
            "5h" => 300,
            "30d" => 43_200,
            _ => 10_080,
        }
    }
}

/// The spans a pool can have a window in, shortest first.
const SPANS: [&str; 3] = ["5h", "7d", "30d"];

/// A pool's windows, shortest first: at most one per span, held inline, so
/// reading the pool on every response allocates nothing. It reads as a
/// slice of [`PoolWindow`]s.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PoolWindows {
    windows: [PoolWindow; SPANS.len()],
    len: usize,
    /// Whether any working account has spendable credit. Only native
    /// credit units (Codex) can be summed across these accounts.
    pub usage_credits: Option<UsageCredits>,
}

impl PoolWindows {
    fn push(&mut self, window: PoolWindow) {
        self.windows[self.len] = window;
        self.len += 1;
    }

    fn add_credits(&mut self, limits: &Limits, blocked: bool) {
        let Some(credits) = &limits.usage_credits else {
            return;
        };
        let pool = self.usage_credits.get_or_insert_default();
        if blocked || !credits.available {
            return;
        }
        pool.unlimited |= credits.unlimited;
        // A hidden balance makes the total unknown. Never add up
        // spending caps or amounts denominated in different currencies.
        pool.balance = if pool.unlimited || credits.currency.is_some() {
            None
        } else if pool.available {
            pool.balance
                .zip(credits.balance)
                .map(|(a, b)| a + b)
                .filter(|n| n.is_finite())
        } else {
            credits.balance
        };
        pool.available = true;
    }
}

impl std::ops::Deref for PoolWindows {
    type Target = [PoolWindow];

    fn deref(&self) -> &[PoolWindow] {
        &self.windows[..self.len]
    }
}

/// The windows of a pool of accounts, each given by its limits and whether
/// it sits out. Each window reads as the accounts' use of it: a blocked
/// account counts once, in the window that blocked it, which is full
/// already. Only a block no window accounts for (a refusal that came
/// before the reading did) counts as full in the account's shortest
/// window. Accounts without a window, by plan or for want of a reading,
/// are left out of its mean.
pub fn pooled<'a, I>(accounts: I, now: Timestamp) -> PoolWindows
where
    I: IntoIterator<Item = (&'a Limits, bool)>,
    I::IntoIter: Clone,
{
    pooled_by(accounts.into_iter().map(|(l, b)| (l, b, 1.0)), now)
}

/// [`pooled`], each account weighted by its share of the pool's capacity,
/// so a large plan's usage counts for more than a small one's. The
/// accounts are gone through once for each span.
pub fn pooled_by<'a, I>(accounts: I, now: Timestamp) -> PoolWindows
where
    I: IntoIterator<Item = (&'a Limits, bool, f64)>,
    I::IntoIter: Clone,
{
    let accounts = accounts.into_iter();
    let mut windows = PoolWindows::default();
    for span in SPANS {
        // Sums start from -0.0, as `Iterator::sum` does.
        let mut weight = -0.0;
        let mut weighted = -0.0;
        let mut resets_at: Option<Timestamp> = None;
        for (limits, blocked, share) in accounts.clone() {
            if span == SPANS[0] {
                windows.add_credits(limits, blocked);
            }
            let Some(shortest) = limits.shared().map(|w| span_rank(&w.span)).min() else {
                continue;
            };
            // Blocked, with no full window to say why.
            let unexplained = blocked && !limits.included_exhausted(now);
            let (used, reset) = match limits.shared().find(|w| w.span == span) {
                Some(window) => {
                    let used = match unexplained {
                        true if shortest == span_rank(span) => 100.0,
                        _ => window.used_at(now),
                    };
                    (used, window.upcoming_reset(now))
                }
                // A plan without the window has no such limit (Claude's
                // Ultra and ChatGPT's Pro have no 5-hour one), so it has
                // no part in the window: the pool's 5 hours are those of
                // the accounts that have them.
                None => continue,
            };
            weight += share;
            weighted += used * share;
            // The soonest reset of a window in use.
            if let Some(reset) = reset.filter(|_| used > 0.0) {
                resets_at = Some(resets_at.map_or(reset, |at| at.min(reset)));
            }
        }
        if weight <= 0.0 {
            continue;
        }
        windows.push(PoolWindow {
            span,
            used: weighted / weight,
            resets_at,
        });
    }
    windows
}

fn span_rank(span: &str) -> u8 {
    match span {
        "5h" => 0,
        "7d" => 1,
        _ => 2,
    }
}

pub(crate) fn header(headers: &HeaderMap, name: impl AsHeaderName) -> Option<&str> {
    headers.get(name)?.to_str().ok().map(str::trim)
}

pub(crate) fn header_f64(headers: &HeaderMap, name: impl AsHeaderName) -> Option<f64> {
    header(headers, name)?
        .parse()
        .ok()
        .filter(|v: &f64| v.is_finite())
}

/// Parses a unix-seconds timestamp header.
pub(crate) fn header_time(headers: &HeaderMap, name: impl AsHeaderName) -> Option<Timestamp> {
    let secs = header_f64(headers, name)?;
    Timestamp::from_second(secs as i64)
}

/// The longest wait a `Retry-After` is taken at: longer ones are a
/// misreading, or would sideline an account for good.
const RETRY_AFTER_CAP: SignedDuration = SignedDuration::from_hours(24 * 7);

/// `Retry-After` as seconds or an HTTP date, at most a week away. A value
/// that is not a finite number of seconds or a date is ignored.
pub fn retry_after(headers: &HeaderMap, now: Timestamp) -> Option<Timestamp> {
    let raw = header(headers, "retry-after")?;
    let at = match raw.parse::<f64>() {
        Ok(secs) if secs.is_finite() => now + SignedDuration::from_secs_f64(secs.max(0.0)),
        Ok(_) => return None,
        Err(_) => Timestamp::from_http_date(raw)?,
    };
    Some(at.min(now + RETRY_AFTER_CAP))
}

pub(crate) fn parse_time(value: &Value) -> Option<Timestamp> {
    match value {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => Timestamp::from_second(n.as_f64()? as i64),
        _ => None,
    }
}

/// The error a stream's failure event carries: `response.error` in a
/// Responses `response.failed`, else the event's own `error`.
pub fn event_error(event: &Value) -> Option<&Value> {
    event
        .pointer("/response/error")
        .or_else(|| event.get("error"))
}

/// The response headers a failure event carries, as Codex reads them:
/// beside the event's error, or, as ChatGPT sends an overload, inside it.
/// The event's own win over the error's.
pub fn event_headers(event: &Value) -> HeaderMap {
    let mut headers = HeaderMap::new();
    let fields = [event_error(event), Some(event)]
        .into_iter()
        .flatten()
        .filter_map(|v| v.get("headers").and_then(Value::as_object));
    for (name, value) in fields.flatten() {
        let value = match value {
            Value::String(text) => text.clone(),
            Value::Number(number) => number.to_string(),
            _ => continue,
        };
        if let (Ok(name), Ok(value)) = (
            http::HeaderName::try_from(name.as_str()),
            http::HeaderValue::try_from(value),
        ) {
            headers.insert(name, value);
        }
    }
    headers
}

/// Why an upstream refused a request.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// The account's quota is spent. `until` is when it should come back,
    /// if known; `model` limits the block to one model.
    Exhausted {
        until: Option<Timestamp>,
        model: Option<String>,
    },
    /// Short-lived throttling; the account itself is fine.
    Throttled { until: Option<Timestamp> },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(secs: i64) -> Timestamp {
        Timestamp::from_second(secs).unwrap()
    }

    #[test]
    fn retry_after_reads_seconds_and_dates_and_waits_a_week_at_most() {
        let now = ts(1_000_000);
        let after = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert("retry-after", value.parse().unwrap());
            retry_after(&headers, now)
        };
        assert_eq!(after("30"), Some(ts(1_000_030)));
        assert_eq!(after("-5"), Some(now));
        assert_eq!(after("Thu, 01 Jan 1970 12:00:00 GMT"), Some(ts(12 * 3_600)));
        let week = ts(1_000_000 + 7 * 86_400);
        assert_eq!(after("99999999999"), Some(week));
        assert_eq!(after("1e300"), Some(week));
        assert_eq!(after("Fri, 31 Dec 2261 23:59:59 GMT"), Some(week));
        assert_eq!(after("NaN"), None);
        assert_eq!(after("inf"), None);
        assert_eq!(after("soon"), None);
    }

    #[test]
    fn elapsed_windows_start_over() {
        let mut limits = Limits {
            windows: vec![Window::new("5h", 100.0, Some(ts(500)))],
            ..Limits::default()
        };
        assert!(limits.is_exhausted(ts(400)));
        assert_eq!(limits.exhausted_until(ts(400)), Some(ts(500)));
        assert!(!limits.is_exhausted(ts(600)));
        assert_eq!(limits.score(ts(600)), 0.0);

        // A newer reading drops elapsed windows it does not mention.
        limits.merge(Limits {
            windows: vec![Window::new("7d", 10.0, None)],
            observed_at: Some(ts(600)),
            ..Default::default()
        });
        assert_eq!(limits.windows.len(), 1);
        assert_eq!(limits.windows[0].span, "7d");
    }

    #[test]
    fn pools_read_as_one_account() {
        let now = ts(1000);
        let account = |five_hour: f64, reset: i64, week: f64| Limits {
            windows: vec![
                Window::new("5h", five_hour, Some(ts(reset))),
                Window::new("7d", week, Some(ts(90_000))),
            ],
            observed_at: Some(now),
            ..Default::default()
        };
        let busy = account(90.0, 4000, 60.0);
        let fresh = account(10.0, 2000, 20.0);
        let idle = account(0.0, 1500, 0.0);
        let pool = pooled([(&busy, false), (&fresh, false), (&idle, false)], now);
        assert_eq!(pool.len(), 2);
        assert_eq!(pool[0].span, "5h");
        assert!(
            (pool[0].used - 100.0 / 3.0).abs() < 1e-9,
            "{}",
            pool[0].used
        );
        // The soonest reset of a window in use; the idle one frees nothing.
        assert_eq!(pool[0].resets_at, Some(ts(2000)));
        assert!((pool[1].used - 80.0 / 3.0).abs() < 1e-9);
        assert_eq!(pool[0].minutes(), 300);
        assert_eq!(pool[1].minutes(), 10_080);

        // A block no full window explains counts as full in the account's
        // shortest window.
        let pool = pooled([(&fresh, true), (&idle, false)], now);
        assert_eq!(pool[0].used, 50.0);
        assert_eq!(pool[1].used, 10.0);
        // One a full window explains counts there alone: the week is spent,
        // and the 5 hours read as they are.
        let spent_week = account(30.0, 4000, 100.0);
        let pool = pooled([(&spent_week, true), (&idle, false)], now);
        assert_eq!(pool[0].used, 15.0);
        assert_eq!(pool[1].used, 50.0);
        // Accounts never measured are left out.
        let unknown = Limits::default();
        let pool = pooled([(&busy, false), (&unknown, false)], now);
        assert_eq!(pool[0].used, 90.0);
        assert!(pooled([(&unknown, false)], now).is_empty());
        // Weighted, a large plan's usage counts for more.
        let weighted = pooled_by([(&busy, false, 0.8), (&fresh, false, 0.2)], now);
        let plain = pooled([(&busy, false), (&fresh, false)], now);
        assert!(
            weighted[0].used > plain[0].used,
            "{weighted:?} vs {plain:?}"
        );
    }

    #[test]
    fn a_plan_without_a_five_hour_limit_has_no_part_in_the_pools_five_hours() {
        let now = ts(1000);
        let weekly_only = |week: f64| Limits {
            windows: vec![Window::new("7d", week, Some(ts(90_000)))],
            observed_at: Some(now),
            ..Default::default()
        };
        let capped = Limits {
            windows: vec![
                Window::new("5h", 100.0, Some(ts(4000))),
                Window::new("7d", 40.0, Some(ts(90_000))),
            ],
            observed_at: Some(now),
            ..Default::default()
        };
        let ultra = weekly_only(20.0);
        // The capped account's 5 hours are spent, and they are the only 5
        // hours the pool has: they read full, not half.
        let pool = pooled([(&capped, false), (&ultra, false)], now);
        assert_eq!(pool[0].span, "5h");
        assert_eq!(pool[0].used, 100.0);
        assert_eq!(pool[0].resets_at, Some(ts(4000)));
        assert_eq!(pool[1].used, 30.0);
        // Blocked by a refusal its week doesn't show, the week counts as
        // full; the 5 hours are still the capped account's alone.
        let pool = pooled([(&capped, false), (&ultra, true)], now);
        assert_eq!(pool[0].used, 100.0);
        assert_eq!(pool[1].used, 70.0);
        // Blocked by its spent week, beside an account a fifth into its 5
        // hours: the pool's 5 hours read that fifth, and its week shows the
        // block. Before, the 5 hours read a tenth, as if the weekly-only
        // plan had 5 hours to spare.
        let fresh = Limits {
            windows: vec![
                Window::new("5h", 20.0, Some(ts(4000))),
                Window::new("7d", 20.0, Some(ts(90_000))),
            ],
            observed_at: Some(now),
            ..Default::default()
        };
        let pool = pooled([(&weekly_only(100.0), true), (&fresh, false)], now);
        assert_eq!((pool[0].span, pool[0].used), ("5h", 20.0));
        assert_eq!((pool[1].span, pool[1].used), ("7d", 60.0));
        // Weighted, the 5 hours still read the capped account's alone.
        let pool = pooled_by([(&fresh, false, 0.2), (&ultra, false, 0.8)], now);
        assert_eq!((pool[0].span, pool[0].used), ("5h", 20.0));
        // With no account limited over 5 hours, the pool has no such window.
        let pool = pooled([(&ultra, false), (&weekly_only(60.0), false)], now);
        assert_eq!(pool.len(), 1);
        assert_eq!(pool[0].span, "7d");
        assert_eq!(pool[0].used, 40.0);
    }

    #[test]
    fn unknown_usage_scores_above_full() {
        assert_eq!(Limits::default().score(ts(0)), UNKNOWN_SCORE);
        assert!(!Limits::default().is_exhausted(ts(0)));
    }

    #[test]
    fn a_window_lapses_once_its_reset_passes_or_a_new_period_shows() {
        let ts = |s| Timestamp::from_second(s).unwrap();
        let week = 7 * 86_400;
        let old = Limits {
            windows: vec![
                Window::new("5h", 30.0, Some(ts(10_000))),
                Window::new("7d", 60.0, Some(ts(50_000))),
            ],
            observed_at: Some(ts(1_000)),
            ..Default::default()
        };
        // Before either reset, a reading of the same period lapses nothing.
        let same = Limits::observed(
            vec![Window::new("7d", 61.0, Some(ts(50_000)))],
            None,
            ts(2_000),
        )
        .unwrap();
        assert!(old.lapsed(&same, ts(2_000)).is_empty());
        // The 5-hour window's time passed: it lapsed at 30% used.
        let lapsed = old.lapsed(&same, ts(20_000));
        assert_eq!(lapsed.len(), 1);
        assert_eq!((lapsed[0].span.as_str(), lapsed[0].used), ("5h", 30.0));
        assert_eq!(lapsed[0].ended_at, ts(10_000));
        // A reading of next week's window shows this week's ended, even if
        // the clock says otherwise.
        let next = Limits::observed(
            vec![Window::new("7d", 2.0, Some(ts(50_000 + week)))],
            None,
            ts(3_000),
        )
        .unwrap();
        let lapsed = old.lapsed(&next, ts(3_000));
        assert_eq!(lapsed.len(), 1);
        assert_eq!((lapsed[0].span.as_str(), lapsed[0].used), ("7d", 60.0));
    }

    #[test]
    fn urgency_orders_started_windows_with_headroom() {
        // A week with room left that ends within the day comes first.
        let ending = Limits {
            windows: vec![
                Window::new("5h", 40.0, Some(ts(2000))),
                Window::new("7d", 60.0, Some(ts(9000))),
            ],
            ..Limits::default()
        };
        assert_eq!(ending.urgency(ts(1000)).week_ending, Some(ts(9000)));
        assert_eq!(ending.urgency(ts(1000)).short, Some(ts(2000)));
        // With too little room left, a week ending is nothing to save.
        let spent = Limits {
            windows: vec![
                Window::new("5h", 40.0, Some(ts(2000))),
                Window::new("7d", 95.0, Some(ts(9000))),
            ],
            ..Limits::default()
        };
        assert_eq!(spent.urgency(ts(1000)).week_ending, None);
        assert_eq!(spent.urgency(ts(1000)).short, Some(ts(2000)));
    }
}
