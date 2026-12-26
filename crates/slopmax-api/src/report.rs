//! The status report: every account, how it stands, and each subscription's
//! accounts read as one pool. Every decision a front end shows (an
//! account's condition, the notes beside it, the tones they are colored in,
//! which account a new session would get) is made here by the daemon, so
//! the CLI and the dashboard never disagree and only format.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::tagged::tagged;
use crate::{Instant, NoticeKind, Provider, Span, Strategy, Tone};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// The version of the slopmax that built it.
    pub version: String,
    /// From a running proxy, with its live sessions, rather than read from
    /// disk.
    pub live: bool,
    pub generated_at: Instant,
    pub strategy: Strategy,
    pub accounts: Vec<AccountView>,
    pub pools: Vec<PoolView>,
    /// What is worth doing before it is lost: resets about to lapse, weeks
    /// about to reset with quota to spare.
    pub nudges: Vec<Notice>,
    /// A newer release than the one serving, once the daemon has seen one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdateView>,
}

impl Report {
    /// The route a new session with this provider would take.
    pub fn next_for(&self, provider: Provider) -> Option<&NextView> {
        self.pools
            .iter()
            .find(|p| p.provider == provider)?
            .next
            .as_ref()
    }
}

/// A newer slopmax, and how this install takes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateView {
    pub version: String,
    /// The command that updates this install: `slopmax update`, or the
    /// package manager's.
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub id: String,
    pub provider: Provider,
    /// Its label, else its email, else its id.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    pub disabled: bool,
    pub priority: i32,
    pub pinned: bool,
    /// The tool whose copy of the tokens slopmax follows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_expires_at: Option<Instant>,
    /// For keys and endpoints: where requests go.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// For keys and endpoints: the models served, as patterns.
    pub models: Vec<String>,
    pub sessions: u64,
    pub condition: Condition,
    pub notes: Vec<Note>,
    pub windows: Vec<Window>,
    /// Paid usage that can cover requests once the plan's windows fill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_credits: Option<UsageCredits>,
    /// Limit resets it holds, soonest to expire first.
    pub resets: Vec<LimitReset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<Instant>,
    pub served: Usage,
}

/// Extra usage as reported by the provider. Amounts are in units of
/// `currency` when given, otherwise in the provider's credits. A spending
/// limit is separate from a prepaid balance.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageCredits {
    pub available: bool,
    /// The provider's paid-usage setting can remain on when a cap is reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    pub unlimited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance: Option<f64>,
    /// Codex estimates for spending this balance locally or in the cloud.
    /// These are alternatives using the same funds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approx_local_messages: Option<[u64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approx_cloud_messages: Option<[u64; 2]>,
    /// Original total of the current grants, in the same units as their balance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted: Option<f64>,
    /// Consumption of the current non-promotional prepaid grants. Can
    /// overlap the provider's monthly `used` counter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_promo_used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
}

tagged! {
    /// Where an account stands, most pressing first.
    #[derive(Debug, Clone, PartialEq)]
    pub enum Condition {
        /// Its sign-in stopped working; only signing in again fixes it.
        SignInNeeded {
            error: String,
        },
        Disabled,
        /// Out of quota until then.
        Limited {
            until: Instant,
        },
        /// Briefly held back by the provider.
        Throttled {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            until: Option<Instant>,
        },
        /// Serving this many sessions.
        Active {
            sessions: u64,
        },
        Ready,
    }
}

impl Condition {
    /// As it stands at `now`: a limit or a hold whose time has passed is
    /// over, though the report was made before.
    pub fn at(&self, now: Instant) -> Condition {
        match self {
            Self::Limited { until } if *until <= now => Self::Ready,
            Self::Throttled { until: Some(until) } if *until <= now => Self::Ready,
            other => other.clone(),
        }
    }

    /// In words, as `slopmax status` says it.
    pub fn describe(&self, now: Instant) -> String {
        match self {
            Self::SignInNeeded { error } => format!("sign in again ({error})"),
            Self::Disabled => "disabled".into(),
            Self::Limited { until } => {
                format!(
                    "limited · back in {}",
                    slopmax_common::human::until(*until, now)
                )
            }
            Self::Throttled { .. } => "throttled".into(),
            Self::Active { sessions: 1 } => "● active · 1 session".into(),
            Self::Active { sessions } => format!("● active · {sessions} sessions"),
            Self::Ready => "ready".into(),
        }
    }

    pub fn tone(&self) -> Tone {
        match self {
            Self::SignInNeeded { .. } => Tone::Bad,
            Self::Disabled => Tone::Muted,
            Self::Limited { .. } | Self::Throttled { .. } => Tone::Warn,
            Self::Active { .. } | Self::Ready => Tone::Good,
        }
    }
}

tagged! {
    /// A note beside an account's condition.
    #[derive(Debug, Clone, PartialEq)]
    pub enum Note {
        /// Chosen with `slopmax account use` for new sessions.
        Pinned,
        Priority {
            value: i32,
        },
        /// The tool whose copy of the tokens slopmax follows.
        Follows {
            tool: String,
        },
        /// Limit resets the account holds.
        Resets {
            count: u64,
        },
        /// Requests served since slopmax started, and their tokens.
        Served {
            requests: u64,
            tokens: u64,
        },
        LastError {
            text: String,
        },
    }
}

impl Note {
    /// In words, as `slopmax status` says it.
    pub fn describe(&self) -> String {
        match self {
            Self::Pinned => "pinned".into(),
            Self::Priority { value } => format!("priority {value}"),
            Self::Follows { tool } => format!("follows {tool}"),
            Self::Resets { count: 1 } => "1 limit reset".into(),
            Self::Resets { count } => format!("{count} limit resets"),
            Self::Served { requests, tokens } => {
                format!(
                    "{requests} req · {} tok",
                    slopmax_common::human::compact(*tokens)
                )
            }
            Self::LastError { text } => format!("last error: {text}"),
        }
    }

    pub fn tone(&self) -> Tone {
        match self {
            Self::Pinned | Self::Resets { .. } => Tone::Accent,
            _ => Tone::Muted,
        }
    }
}

/// A window's use: a warning from 70%, bad from 90%.
pub fn tone_of_use(used: f64) -> Tone {
    match used {
        u if u >= 90.0 => Tone::Bad,
        u if u >= 70.0 => Tone::Warn,
        _ => Tone::Good,
    }
}

/// One usage window of an account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub span: Span,
    /// The model it caps, for a window on one model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Percent used, 0 to 100.
    pub used: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Instant>,
}

impl Window {
    /// Its use at `now`: none once it has reset.
    pub fn used_at(&self, now: Instant) -> f64 {
        used_at(self.used, self.resets_at, now)
    }

    /// When it resets, if that is still ahead.
    pub fn upcoming_reset(&self, now: Instant) -> Option<Instant> {
        self.resets_at.filter(|at| *at > now)
    }

    /// `5h`, `7d`, or `7d Fable`.
    pub fn label(&self) -> String {
        match &self.model {
            Some(model) => format!("{} {model}", self.span.as_str()),
            None => self.span.as_str().into(),
        }
    }
}

fn used_at(used: f64, resets_at: Option<Instant>, now: Instant) -> f64 {
    match resets_at {
        Some(at) if at <= now => 0.0,
        _ => used,
    }
}

/// Keep the prepaid balance and its original grant together, apart from
/// the monthly spending cap, which may be much larger.
pub struct CreditSummary {
    /// Routing state alone, for views that lay out amounts separately.
    pub status: &'static str,
    pub paid: bool,
    pub text: String,
    pub monthly: Option<String>,
}

impl AccountView {
    /// Paid usage beside the condition. Once a shared window resets the
    /// account can use its plan again, even before the next report.
    pub fn credit_summary(&self, now: Instant, next: Option<&NextView>) -> Option<CreditSummary> {
        let credits = self.usage_credits.as_ref()?;
        let full = self
            .windows
            .iter()
            .any(|w| w.model.is_none() && w.used_at(now) >= 100.0);
        // A refusal takes precedence over the last reported balance.
        let condition = self.condition.at(now);
        let available = credits.available && !matches!(condition, Condition::Limited { .. });
        let needs_credits = available
            && full
            && !self.disabled
            && matches!(condition, Condition::Ready | Condition::Active { .. });
        let paid = needs_credits && next.is_none_or(|route| route.account == self.id);
        let claude = self.provider == Provider::Claude;
        let status = if !available {
            if !full
                && credits.used.unwrap_or_default() <= 0.0
                && credits.balance.unwrap_or_default() <= 0.0
                && credits.granted.unwrap_or_default() <= 0.0
            {
                return None;
            }
            "usage credits unavailable"
        } else if needs_credits && !paid {
            "Paid credits on standby"
        } else if paid && claude {
            "Using paid credits"
        } else if paid {
            "on usage credits"
        } else {
            "usage credits available"
        };
        let amount = |n: f64| match credits.currency.as_deref() {
            Some("USD") => format!("${n:.2}"),
            Some(code) => format!("{n} {code}"),
            None => n.to_string(),
        };
        let mut parts = vec![status.to_owned()];
        // The amount spent out of the current grants can differ from
        // this month's spend, which may cover other grants or lag behind.
        let grant = credits
            .balance
            .zip(credits.granted)
            .filter(|&(left, total)| claude && total > 0.0 && (0.0..=total).contains(&left));
        if let Some((left, total)) = grant {
            // Claude reports up to nine decimal places. Discard any
            // fractional noise introduced by subtraction.
            let spent = ((total - left) * 1e9).round() / 1e9;
            parts.push(format!("{} left of {}", amount(left), amount(total)));
            parts.push(format!("{} spent", amount(spent)));
        } else if available && credits.unlimited {
            parts.push("unlimited".into());
        } else if let Some(balance) = credits.balance {
            parts.push(format!("balance {}", amount(balance)));
        }
        let mut monthly = Vec::new();
        if claude {
            if grant.is_none()
                && let Some(used) = credits
                    .used
                    .filter(|u| *u > 0.0 || credits.limit != Some(0.0))
            {
                monthly.push(format!("{} spent this month", amount(used)));
            }
            if let Some(limit) = credits.limit.filter(|n| *n > 0.0) {
                monthly.push(format!("{} monthly cap", amount(limit)));
            }
        } else {
            match (credits.used, credits.limit) {
                (Some(used), Some(limit)) => {
                    parts.push(format!("{} of {} used", amount(used), amount(limit)))
                }
                (Some(used), None) => parts.push(format!("{} used", amount(used))),
                (None, Some(limit)) => parts.push(format!("{} limit", amount(limit))),
                (None, None) => {}
            }
        }
        Some(CreditSummary {
            status,
            paid,
            text: parts.join(" · "),
            monthly: (!monthly.is_empty()).then(|| monthly.join(" · ")),
        })
    }

    /// The credit summary on a single line.
    pub fn usage_credit_status(&self, now: Instant) -> Option<String> {
        let summary = self.credit_summary(now, None)?;
        Some(match summary.monthly {
            Some(monthly) => format!("{} · {monthly}", summary.text),
            None => summary.text,
        })
    }

    /// Its window of `span` over every request.
    pub fn window(&self, span: Span) -> Option<&Window> {
        self.windows
            .iter()
            .find(|w| w.model.is_none() && w.span == span)
    }

    /// The longer window: the week, or for plans without one, the month.
    pub fn long_window(&self) -> Option<&Window> {
        self.window(Span::Week).or_else(|| self.window(Span::Month))
    }

    /// Windows that cover one model only.
    pub fn scoped_windows(&self) -> impl Iterator<Item = &Window> {
        self.windows.iter().filter(|w| w.model.is_some())
    }

    /// Limit resets that have not expired at `now`, soonest first.
    pub fn unexpired_resets(&self, now: Instant) -> impl Iterator<Item = &LimitReset> {
        self.resets
            .iter()
            .filter(move |r| r.expires_at.is_none_or(|at| at > now))
    }
}

/// One of a pool's windows, over every account in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolWindow {
    pub span: Span,
    pub used: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Instant>,
    /// Weighted by each plan's size, when every plan's size is known.
    pub weighted: bool,
}

impl PoolWindow {
    pub fn used_at(&self, now: Instant) -> f64 {
        used_at(self.used, self.resets_at, now)
    }

    /// As one account's window, for what draws either alike.
    pub fn as_window(&self) -> Window {
        Window {
            span: self.span,
            model: None,
            used: self.used,
            resets_at: self.resets_at,
        }
    }
}

impl PoolView {
    pub fn window(&self, span: Span) -> Option<&PoolWindow> {
        self.windows.iter().find(|w| w.span == span)
    }

    /// The week, or for plans without one, the month.
    pub fn long_window(&self) -> Option<&PoolWindow> {
        self.window(Span::Week).or_else(|| self.window(Span::Month))
    }
}

/// A limit reset an account holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitReset {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted_at: Option<Instant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<Instant>,
}

/// Tokens: one request's, or everything an account served.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Usage {
    pub requests: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Usage {
    pub fn tokens(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

/// Why a new session would get an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NextReason {
    /// Chosen with `slopmax account use`.
    Pinned,
    /// The only account ready in the preferred group.
    OnlyOne,
    /// Its week resets within the day with quota to spare (reset-first).
    WeekEnding,
    /// Its used quota resets soonest (reset-first).
    ResetsFirst,
    /// First in priority order (fill-first).
    FillsFirst,
    /// The most room left.
    MostRoom,
    /// Handed a request longest ago (round-robin).
    Turn,
}

/// The account a new session would get now, and why, worded for people.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NextView {
    pub account: String,
    pub reason: NextReason,
    pub why: String,
}

/// A subscription's working accounts (enabled and signed in) read as one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolView {
    pub provider: Provider,
    pub accounts: u64,
    /// The windows over every request.
    pub windows: Vec<PoolWindow>,
    /// Windows on one model, which stop only that model's requests.
    pub scoped: Vec<Window>,
    /// Each account's share of the pool's capacity, when every plan's size
    /// is known.
    pub shares: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<NextView>,
}

/// Something worth telling: an account limited or back, a reset about to
/// lapse.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub kind: NoticeKind,
    /// The same for the same occasion, so a notice is told once.
    pub key: String,
    /// A headline for a notification: `Claude pool at 90%`. Empty from a
    /// proxy older than titles.
    #[serde(default)]
    pub title: String,
    /// How to color it.
    #[serde(default = "warn")]
    pub tone: Tone,
    /// Whether `[notify] events` names its kind: front ends post it as a
    /// notification then, and otherwise only show it. An older proxy,
    /// which marks none, had every one posted.
    #[serde(default = "yes")]
    pub notify: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<Provider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Instant>,
    pub message: String,
    pub at: Instant,
    /// What acting on it is worth, in dollars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worth: Option<f64>,
    /// The window it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    /// How much of that window is used, in percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    /// For sessions moved: the account they were on (`account` is the one
    /// they went to), and how many.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions: Option<u64>,
}

fn warn() -> Tone {
    Tone::Warn
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RedeemOutcome {
    Reset,
    NothingToReset,
    NoCredit,
    AlreadyRedeemed,
    Declined,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedeemResult {
    pub outcome: RedeemOutcome,
    pub report: Report,
}

/// One check of `slopmax doctor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    Info,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub level: Level,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    pub title: String,
    pub findings: Vec<Finding>,
}

/// An agent's wiring to the proxy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentWiring {
    pub id: crate::AgentId,
    pub title: String,
    pub installed: bool,
    pub config_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wired_to: Option<String>,
    pub wired: bool,
    pub backed_up: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(secs: i64) -> Instant {
        Instant::from_second(secs).unwrap()
    }

    #[test]
    fn conditions_read_and_color_the_same_in_every_front_end() {
        let now = ts(1_000);
        let cases = [
            (
                Condition::SignInNeeded {
                    error: "revoked".into(),
                },
                "sign in again (revoked)",
                Tone::Bad,
            ),
            (Condition::Disabled, "disabled", Tone::Muted),
            (
                Condition::Limited { until: ts(1_090) },
                "limited · back in 1m30s",
                Tone::Warn,
            ),
            (
                Condition::Throttled { until: None },
                "throttled",
                Tone::Warn,
            ),
            (
                Condition::Active { sessions: 1 },
                "● active · 1 session",
                Tone::Good,
            ),
            (
                Condition::Active { sessions: 3 },
                "● active · 3 sessions",
                Tone::Good,
            ),
            (Condition::Ready, "ready", Tone::Good),
        ];
        for (condition, text, tone) in cases {
            assert_eq!(condition.describe(now), text);
            assert_eq!(condition.tone(), tone, "{text}");
        }
    }

    #[test]
    fn a_limit_or_hold_whose_time_has_passed_is_over() {
        let limited = Condition::Limited { until: ts(1_090) };
        assert_eq!(limited.at(ts(1_000)), limited);
        assert_eq!(limited.at(ts(1_090)), Condition::Ready);
        let held = Condition::Throttled {
            until: Some(ts(1_030)),
        };
        assert_eq!(held.at(ts(1_000)), held);
        assert_eq!(held.at(ts(1_100)), Condition::Ready);
    }

    #[test]
    fn notes_read_and_color_the_same_in_every_front_end() {
        let cases = [
            (Note::Pinned, "pinned", Tone::Accent),
            (Note::Priority { value: -2 }, "priority -2", Tone::Muted),
            (
                Note::Follows {
                    tool: "codex".into(),
                },
                "follows codex",
                Tone::Muted,
            ),
            (Note::Resets { count: 1 }, "1 limit reset", Tone::Accent),
            (Note::Resets { count: 4 }, "4 limit resets", Tone::Accent),
            (
                Note::Served {
                    requests: 12,
                    tokens: 1_500_000,
                },
                "12 req · 1.5M tok",
                Tone::Muted,
            ),
            (
                Note::LastError {
                    text: "boom".into(),
                },
                "last error: boom",
                Tone::Muted,
            ),
        ];
        for (note, text, tone) in cases {
            assert_eq!(note.describe(), text);
            assert_eq!(note.tone(), tone, "{text}");
        }
    }

    #[test]
    fn use_turns_yellow_at_70_and_red_at_90_percent() {
        assert_eq!(tone_of_use(69.9), Tone::Good);
        assert_eq!(tone_of_use(70.0), Tone::Warn);
        assert_eq!(tone_of_use(90.0), Tone::Bad);
    }
}
