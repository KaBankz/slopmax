//! Usage: what was served, summed by day, model, account or machine, and the
//! analytics the dashboard charts.

use serde::{Deserialize, Serialize};

use crate::report::Usage;
use crate::tagged::tagged;
use crate::{Instant, Provider};

/// Who sent a request: an agent, or slopmax itself (starting a window).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Sender {
    ClaudeCode,
    Codex,
    GrokBuild,
    Slopmax,
}

impl Sender {
    /// Every sender, in the order lists show them.
    pub const ALL: [Self; 4] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::GrokBuild,
        Self::Slopmax,
    ];
}

/// How a request reached the provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    #[default]
    Http,
    Socket,
}

tagged! {
    /// A record of the usage ledger.
    #[derive(Debug, Clone, PartialEq)]
    pub enum LedgerRecord {
        Request(RequestRecord),
    }
}

/// One request slopmax answered, or failed to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestRecord {
    pub at: Instant,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub provider: Provider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub status: u16,
    pub usage: Usage,
    pub ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_byte_ms: Option<u64>,
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Sender>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub via: Via,
    /// The machine that sent it: a client key's name or a tailnet
    /// machine; left out for the hub's own key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SummaryRange {
    Today,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
    #[serde(rename = "90d")]
    Quarter,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SummaryBy {
    Day,
    Model,
    Account,
    /// The machine that sent each request.
    Machine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryRange {
    Today,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
    /// `GET /requests` lists at most a month: it refuses this and `All`.
    #[serde(rename = "90d")]
    Quarter,
    /// Every request the ledger holds.
    All,
}

/// What each bucket of a history covers. All time is by day at first, then
/// by week and by month as the ledger grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Grain {
    Hour,
    Day,
    Week,
    Month,
}

/// Requests, tokens and dollars over some span.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Totals {
    pub requests: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Dollars at API prices.
    pub cost: f64,
    /// Requests of models with no known price.
    pub unpriced: u64,
    pub failed: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryRow {
    pub key: String,
    pub totals: Totals,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub range: SummaryRange,
    pub by: SummaryBy,
    pub since: Instant,
    pub rows: Vec<SummaryRow>,
    pub total: Totals,
}

/// What a [`UsageTable`] can be grouped by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageField {
    Day,
    Hour,
    Provider,
    Model,
    Account,
    /// The agent that sent it: `claude`, `codex`, `grok`, or `other`.
    Agent,
    Machine,
}

/// One row of a [`UsageTable`]: the fields it is grouped by, then its
/// totals, all on one level, so a row reads the same whatever the grouping.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UsageRow {
    /// `2026-12-31`, in the proxy's time zone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub day: Option<String>,
    /// `2026-12-31 14:00`, in the proxy's time zone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hour: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// Requests answered; the failed ones are apart.
    pub requests: u64,
    pub failed: u64,
    /// Every token: input, output, cache reads and cache writes.
    pub tokens: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Dollars at API list prices.
    pub cost: f64,
    /// Requests of models with no known price, left out of `cost`.
    pub unpriced: u64,
}

/// `GET /usage/table`: usage between two instants, grouped by any fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageTable {
    pub since: Instant,
    /// Where it ends, that instant not included; left out for now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Instant>,
    pub by: Vec<UsageField>,
    /// In time order, then the most tokens first.
    pub rows: Vec<UsageRow>,
    pub total: UsageRow,
}

/// One account's unused quota at the resets it saw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftAccount {
    pub name: String,
    pub provider: Provider,
    pub windows: u64,
    pub unused: f64,
    pub dollars: f64,
    /// Resets on plans without a known price. Absent in older reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpriced: Option<u64>,
}

/// Quota that reset unused, valued at the plans' prices.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftOnTheTable {
    pub windows: u64,
    pub unused: f64,
    pub dollars: f64,
    pub unpriced: u64,
    pub accounts: Vec<LeftAccount>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryBucket {
    pub label: String,
    /// Tokens by provider, in the order of [`History::providers`].
    pub tokens: Vec<f64>,
    /// Known API value in the same provider order as `tokens`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub costs: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpriced: Option<u64>,
    pub requests: u64,
    pub failed: u64,
    pub rescued: u64,
    pub sessions: u64,
    pub cost: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached: Option<f64>,
    /// Median and 95th-percentile time to first byte, in ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_byte: Option<(f64, f64)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedTotals {
    pub name: String,
    /// The provider that served a model. Other groups, such as agents, omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<Provider>,
    pub totals: Totals,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountTotals {
    pub name: String,
    pub provider: Provider,
    pub totals: Totals,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Speed {
    pub model: String,
    pub provider: Provider,
    pub tokens_per_second: f64,
}

/// What the span before a history's came to, for the changes since.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviousTotals {
    pub total: Totals,
    pub rescued: u64,
    pub sessions: u64,
}

/// API equivalents, in dollars, for priced answers only.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenCosts {
    pub input: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub output: f64,
}

/// Observed usage on one current subscription, over thirty days or more.
/// The fee is a comparison at today's plan price, independent of the billing
/// cycle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanUsage {
    pub name: String,
    pub provider: Provider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_fee: Option<f64>,
    /// Past thirty days: the fee from `since` through today, by the day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fees: Option<f64>,
    /// Past thirty days: the local day the account joined (`2026-11-15`), or
    /// the first of the days counted when it joined before that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    pub totals: Totals,
}

/// What one local day came to, beside what the plans cost for it.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DayTotals {
    pub tokens: u64,
    pub requests: u64,
    /// Dollars at API prices, for the answers with a known price.
    pub cost: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unpriced: u64,
    /// The part of `cost` the current subscriptions answered.
    pub covered: f64,
    /// What those subscriptions' plans cost for the day.
    pub fees: f64,
}

/// What a day comes to on average, over whole days (today is not over).
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyRate {
    /// The days averaged, idle ones included.
    pub days: u64,
    pub tokens: f64,
    pub requests: f64,
    pub cost: f64,
    /// Answers in those days without a known price, left out of `cost`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unpriced: u64,
}

/// The calendar year under way: what it has come to, and what it ends at if
/// its remaining days keep the recent pace.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YearToDate {
    pub year: i64,
    pub tokens: u64,
    pub cost: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unpriced: u64,
    pub projected_tokens: f64,
    pub projected_cost: f64,
}

/// Every day of a long range since its first with a request, and what they
/// say together.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Daily {
    /// The local day of the first of `days`: `2026-11-15`.
    pub since: String,
    /// Every local day through today, idle ones included.
    pub days: Vec<DayTotals>,
    /// Days an agent was answered on.
    pub active_days: u64,
    /// Active days in a row up to today, or to yesterday while today has
    /// none yet.
    pub streak: u64,
    pub longest_streak: u64,
    /// Over every whole day. Absent on the first day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub average: Option<DailyRate>,
    /// Over the last 30 whole days, or as many as there are: what the
    /// projections go by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pace: Option<DailyRate>,
    /// Over all time only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<YearToDate>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub range: HistoryRange,
    /// What each bucket covers. Absent from daemons before 0.30, whose
    /// buckets are hours for today and days otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grain: Option<Grain>,
    pub buckets: Vec<HistoryBucket>,
    pub providers: Vec<Provider>,
    pub total: Totals,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_costs: Option<TokenCosts>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plans: Vec<PlanUsage>,
    pub rescued: u64,
    pub unplaced: u64,
    pub billed: f64,
    pub left: LeftOnTheTable,
    pub cache_saved: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached: Option<f64>,
    pub sessions: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_byte: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly: Option<f64>,
    /// The same span before this one, up to the same time of day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<PreviousTotals>,
    /// Requests by weekday (Monday first) and hour.
    pub activity: Vec<Vec<u64>>,
    /// The daemon's UTC offset in seconds when it answered: the local days
    /// and hours the buckets and `activity` count by are its clock's, which
    /// a front end in another zone shifts to its own. Absent from daemons
    /// before 0.23.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utc_offset: Option<i64>,
    pub models: Vec<NamedTotals>,
    pub accounts: Vec<AccountTotals>,
    pub agents: Vec<NamedTotals>,
    pub speeds: Vec<Speed>,
    /// Day by day, and the averages and projections from it: past thirty
    /// days only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily: Option<Box<Daily>>,
}

/// How a streamed answer ended, when not by completing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RequestEnd {
    /// The upstream broke it off.
    UpstreamError,
    /// The agent hung up first, as when its user interrupts it.
    ClientGone,
    /// The upstream went quiet for too long.
    Stalled,
    /// The proxy stopped while it streamed.
    Cut,
}

/// Which requests `GET /requests` lists by how they went.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RequestOutcome {
    #[default]
    All,
    Answered,
    Failed,
    /// Answered by another account after the first could not.
    Rescued,
}

/// One request of the ledger, with what it was worth.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestRow {
    /// Always a request, tagged as the event stream tags it.
    pub record: LedgerRecord,
    /// Dollars at API prices, for a model with a known price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<RequestEnd>,
}

/// What the requests of a range can be filtered by: every account, model
/// and agent that appears in it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestFacets {
    pub accounts: Vec<String>,
    pub models: Vec<String>,
    pub agents: Vec<Sender>,
}

/// `GET /requests`: a page of the ledger's requests over a range, newest
/// first, filtered, with the totals of every request that matched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPage {
    pub range: HistoryRange,
    pub since: Instant,
    pub rows: Vec<RequestRow>,
    /// Where this page starts among the matches.
    pub offset: u64,
    /// Every request that matched, on this page or not.
    pub matched: u64,
    pub failed: u64,
    pub rescued: u64,
    pub tokens: u64,
    pub cost: f64,
    pub facets: RequestFacets,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn usage_groups_by_machine() {
        assert_eq!(serde_json::to_value(SummaryBy::Machine).unwrap(), "machine");
        assert_eq!(
            serde_json::from_value::<SummaryBy>(json!("machine")).unwrap(),
            SummaryBy::Machine
        );
    }

    #[test]
    fn a_record_names_its_machine_only_when_known() {
        let wire = json!({
            "_tag": "Request",
            "at": "2026-10-02T00:00:00Z",
            "provider": "claude",
            "status": 200,
            "usage": { "requests": 1, "input": 10, "output": 5, "cacheRead": 0, "cacheWrite": 0 },
            "ms": 900,
            "attempts": 1,
            "via": "http"
        });
        let LedgerRecord::Request(record) = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(record.machine, None);
        assert_eq!(
            serde_json::to_value(LedgerRecord::Request(record.clone())).unwrap(),
            wire
        );
        let laptop = RequestRecord {
            machine: Some("laptop".into()),
            ..record
        };
        let sent = serde_json::to_value(LedgerRecord::Request(laptop.clone())).unwrap();
        assert_eq!(sent["machine"], "laptop");
        assert_eq!(
            serde_json::from_value::<LedgerRecord>(sent).unwrap(),
            LedgerRecord::Request(laptop)
        );
    }
}
