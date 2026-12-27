//! Notifications: a webhook or command told when something needs the
//! user's attention, and the API's event stream, which the dashboard and
//! the terminal UI post. A watcher compares what it sees with what it saw
//! last, so every change is reported exactly once.
//!
//! What can be told is [`Kind`], one list the API, the config and every
//! front end share. Each kind comes from one of three places:
//!
//! - [`Watcher::changes`]: accounts and providers going down and back;
//! - [`Watcher::usage`]: a pool or an account crossing a share of a window;
//! - [`switched`] and [`nudges`]: sessions moved, and things worth doing
//!   before they are lost, each told once by its key.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::account::Account;
use crate::human;
use crate::net::Client;
use crate::pool::AccountState;
use crate::provider::ProviderId;
use crate::time::Timestamp;

pub use slopmax_api::NoticeKind as Kind;

/// How long a notification command may run before it is killed.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// The shares of a provider's pooled window, in percent, told unless
/// `pool_usage` says otherwise.
pub const POOL_USAGE: &[u8] = &[75, 90];
/// The shares of one account's window told unless `account_usage` says
/// otherwise: about to run dry.
pub const ACCOUNT_USAGE: &[u8] = &[90];
/// How far below a share a window must fall before crossing it again is
/// news, so a reading that wavers around it isn't told twice.
const HYSTERESIS: f64 = 5.0;

/// Settings under `[notify]` in config.toml.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Receives each event as a JSON POST.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webhook: Option<String>,
    /// Run by the shell, with the event in `SLOPMAX_*` variables.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// The events to send; those [`Kind::by_default`] when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Kind>,
    /// The percents of a provider's pooled window that send `pool-usage`.
    #[serde(skip_serializing_if = "is_pool_default")]
    pub pool_usage: Vec<u8>,
    /// The percents of an account's window that send `running-low`.
    #[serde(skip_serializing_if = "is_account_default")]
    pub account_usage: Vec<u8>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            webhook: None,
            command: None,
            events: Vec::new(),
            pool_usage: POOL_USAGE.to_vec(),
            account_usage: ACCOUNT_USAGE.to_vec(),
        }
    }
}

fn is_pool_default(v: &[u8]) -> bool {
    v == POOL_USAGE
}

fn is_account_default(v: &[u8]) -> bool {
    v == ACCOUNT_USAGE
}

/// The kinds sent when `events` names none.
pub fn default_events() -> Vec<Kind> {
    Kind::ALL.into_iter().filter(|k| k.by_default()).collect()
}

/// One notification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub event: Kind,
    /// A headline for it: `Claude pool at 90%`.
    #[serde(default)]
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderId>,
    /// The account's display name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// When the account or provider is expected back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<Timestamp>,
    pub message: String,
    pub at: Timestamp,
    /// For a nudge about unused quota: what it is worth, in dollars of
    /// the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worth: Option<f64>,
    /// The window it is about: `5h`, `7d`, or `30d`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<String>,
    /// How much of that window is used, in percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    /// For sessions moved: the account they were on (`account` is where
    /// they went), and how many.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions: Option<u64>,
}

impl Event {
    /// An event of `kind` and nothing more; the rest is filled in by its
    /// maker.
    pub fn new(kind: Kind, title: impl Into<String>, message: String, at: Timestamp) -> Self {
        Self {
            event: kind,
            title: title.into(),
            provider: None,
            account: None,
            until: None,
            message,
            at,
            worth: None,
            span: None,
            used: None,
            from: None,
            sessions: None,
        }
    }

    pub fn test(now: Timestamp) -> Self {
        Self::new(
            Kind::Test,
            "slopmax",
            "slopmax notifications are working.".into(),
            now,
        )
    }

    fn about(mut self, provider: ProviderId, account: Option<&str>) -> Self {
        self.provider = Some(provider);
        self.account = account.map(str::to_owned);
        self
    }

    fn until(mut self, until: Option<Timestamp>) -> Self {
        self.until = until;
        self
    }
}

impl Settings {
    pub fn is_enabled(&self) -> bool {
        self.webhook.is_some() || self.command.is_some()
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The kinds sent: those `events` names, or the defaults.
    pub fn events(&self) -> Vec<Kind> {
        if self.events.is_empty() {
            default_events()
        } else {
            self.events.clone()
        }
    }

    /// What is wrong with the settings, naming the one at fault, so a
    /// mistake shows when the config loads rather than when something
    /// needs saying.
    pub fn check(&self) -> Result<(), String> {
        if let Some(url) = &self.webhook {
            let web = url.parse::<http::Uri>().is_ok_and(|uri| {
                matches!(uri.scheme_str(), Some("http" | "https")) && uri.host().is_some()
            });
            if !web {
                return Err(format!(
                    "[notify] webhook = {url:?} is not a web address; give the whole URL, starting with https://"
                ));
            }
        }
        for (name, shares) in [
            ("pool_usage", &self.pool_usage),
            ("account_usage", &self.account_usage),
        ] {
            if let Some(bad) = shares.iter().find(|p| !(1..=100).contains(*p)) {
                return Err(format!(
                    "[notify] {name} has {bad}; give percents from 1 to 100, such as [75, 90]"
                ));
            }
        }
        Ok(())
    }

    /// Whether `kind` is sent: `test` always, others as `events` says.
    pub fn wants(&self, kind: Kind) -> bool {
        kind == Kind::Test
            || if self.events.is_empty() {
                kind.by_default()
            } else {
                self.events.contains(&kind)
            }
    }

    /// Delivers `event` everywhere it is configured to go, if wanted.
    pub async fn send(&self, http: &Client, event: &Event) -> Result<()> {
        if !self.wants(event.event) {
            return Ok(());
        }
        let mut failures = Vec::new();
        if let Some(url) = &self.webhook
            && let Err(e) = post(http, url, event).await
        {
            failures.push(format!("{e:#}"));
        }
        if let Some(command) = &self.command
            && let Err(e) = run(command, event).await
        {
            failures.push(format!("{e:#}"));
        }
        if !failures.is_empty() {
            bail!("{}", failures.join("; "));
        }
        Ok(())
    }
}

/// POSTs the event as JSON. `text` and `content` repeat the message so
/// Slack- and Discord-style webhooks show it as is.
async fn post(http: &Client, url: &str, event: &Event) -> Result<()> {
    let mut body = serde_json::to_value(event)?;
    body["text"] = event.message.clone().into();
    body["content"] = event.message.clone().into();
    let response = (http.post(url).json(&body).send().await)
        .map_err(|e| anyhow::anyhow!("the notify webhook didn't answer: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        bail!("the notify webhook answered {status}");
    }
    Ok(())
}

async fn run(command: &str, event: &Event) -> Result<()> {
    let mut shell = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C");
        c
    } else {
        let mut c = tokio::process::Command::from(crate::oom::unprotected("sh"));
        c.arg("-c");
        c
    };
    shell
        .arg(command)
        .env("SLOPMAX_EVENT", event.event.as_str())
        .env(
            "SLOPMAX_PROVIDER",
            event.provider.map_or("", ProviderId::as_str),
        )
        .env("SLOPMAX_ACCOUNT", event.account.as_deref().unwrap_or(""))
        .env(
            "SLOPMAX_UNTIL",
            event.until.map(|t| t.to_string()).unwrap_or_default(),
        )
        .env("SLOPMAX_MESSAGE", &event.message)
        .env("SLOPMAX_TITLE", &event.title)
        .env("SLOPMAX_SPAN", event.span.as_deref().unwrap_or(""))
        .env(
            "SLOPMAX_USED",
            event.used.map(|u| format!("{u:.0}")).unwrap_or_default(),
        )
        .env("SLOPMAX_FROM", event.from.as_deref().unwrap_or(""))
        .env(
            "SLOPMAX_SESSIONS",
            event.sessions.map(|n| n.to_string()).unwrap_or_default(),
        )
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(COMMAND_TIMEOUT, shell.output())
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "the notify command didn't finish within {} seconds, so it was stopped",
                COMMAND_TIMEOUT.as_secs()
            )
        })?
        .map_err(|e| anyhow::anyhow!("the notify command couldn't start ({e})"))?;
    if output.status.success() {
        return Ok(());
    }
    let ended = match output.status.code() {
        Some(code) => format!("exited with {code}"),
        None => "was stopped by a signal".to_owned(),
    };
    let said = [&output.stderr, &output.stdout]
        .into_iter()
        .map(|out| String::from_utf8_lossy(out).trim().to_owned())
        .find(|out| !out.is_empty());
    match said {
        Some(said) => bail!("the notify command {ended}: {said}"),
        None => bail!("the notify command {ended} (no output)"),
    }
}

/// How long before it lapses a limit reset is worth a nudge, and a week's
/// unused quota too.
pub const NUDGE_AHEAD: crate::time::SignedDuration = crate::time::SignedDuration::from_hours(24);
/// The share of a week, in percent, left unused that is worth a nudge.
pub const UNUSED_WORTH_A_NUDGE: f64 = 25.0;

/// An account as nudges see it.
#[derive(Debug, Clone, Copy)]
pub struct Subject<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub provider: ProviderId,
    pub plan: Option<&'a str>,
    /// Disabled or signed out: nothing to nudge about.
    pub off: bool,
    pub state: &'a AccountState,
}

impl<'a> Subject<'a> {
    pub fn of(report: &'a crate::report::AccountReport) -> Self {
        Self {
            id: &report.id,
            name: &report.name,
            provider: report.provider,
            plan: report.plan.as_deref(),
            off: report.disabled || report.auth_error.is_some(),
            state: &report.state,
        }
    }
}

/// Things worth doing before they are lost: a limit reset that will lapse
/// unredeemed, and a week about to reset with quota to spare. Each comes
/// with a key that names it, so it is told once. `auto_redeem` is
/// `redeem_expiring_credits`, which spends lapsing resets by itself.
pub fn nudges(
    accounts: &[Subject],
    auto_redeem: bool,
    plan_prices: &BTreeMap<String, f64>,
    now: Timestamp,
) -> Vec<(String, Event)> {
    let horizon = now + NUDGE_AHEAD;
    let mut nudges = Vec::new();
    for account in accounts.iter().filter(|a| !a.off) {
        let event = |kind, title: String, until: Timestamp, message| {
            Event::new(kind, title, message, now)
                .about(account.provider, Some(account.name))
                .until(Some(until))
        };
        if !auto_redeem {
            for credit in account.state.unexpired_credits(now) {
                let Some(expires) = credit.expires_at.filter(|at| *at <= horizon) else {
                    continue;
                };
                let key = format!("reset:{}:{}", account.id, credit.id);
                let message = format!(
                    "A limit reset on {} expires {}; redeem it with `slopmax account redeem {}` before it is lost.",
                    account.name,
                    when(expires, now),
                    account.name,
                );
                let title = format!("Limit reset on {} expiring", account.name);
                nudges.push((key, event(Kind::ResetExpiring, title, expires, message)));
            }
        }
        let long = account
            .state
            .limits
            .windows
            .iter()
            .filter(|w| w.model.is_none() && matches!(w.span.as_str(), "7d" | "30d"));
        for window in long {
            let Some(resets) = window.upcoming_reset(now).filter(|at| *at <= horizon) else {
                continue;
            };
            let unused = 100.0 - window.used_at(now).clamp(0.0, 100.0);
            if unused < UNUSED_WORTH_A_NUDGE || account.state.is_blocked(now) {
                continue;
            }
            let dollars = crate::waste::value(
                account.provider,
                account.plan,
                &window.span,
                None,
                100.0 - unused,
                plan_prices,
            );
            let worth = dollars
                .filter(|d| *d >= 0.5)
                .map(|d| format!(", about ${d:.0} of its plan"))
                .unwrap_or_default();
            let period = if window.span == "30d" {
                "month"
            } else {
                "week"
            };
            let key = format!(
                "unused:{}:{}:{}",
                account.id,
                window.span,
                resets.as_second()
            );
            let message = format!(
                "{}'s {period} resets {} with {unused:.0}% of it unused{worth}. Work sent there before then costs nothing extra.",
                account.name,
                when(resets, now),
            );
            let title = format!("{}'s {period}: {unused:.0}% unused", account.name);
            let mut nudge = event(Kind::QuotaUnused, title, resets, message);
            nudge.worth = dollars;
            nudge.span = Some(window.span.clone());
            nudge.used = Some(100.0 - unused);
            nudges.push((key, nudge));
        }
    }
    nudges
}

/// An account's condition, as far as notifications care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Condition {
    Ready,
    Limited,
    SignedOut,
    /// Disabled by the user: none of our business.
    Off,
}

/// Turns successive looks at the pool into events.
#[derive(Debug, Default)]
pub struct Watcher {
    accounts: HashMap<String, Condition>,
    exhausted: BTreeMap<ProviderId, bool>,
    primed: bool,
    /// The keys of the nudges told already.
    told: std::collections::HashSet<String>,
    /// The highest share each window has crossed (0 for none), by
    /// `pool:…` or `account:…` key.
    levels: HashMap<String, u8>,
    /// Whether [`Watcher::usage`] has taken stock.
    levels_primed: bool,
}

impl Watcher {
    /// A watcher that remembers the nudges told before, as `told` lists
    /// their keys, so a restart doesn't tell them again.
    pub fn remembering(told: impl IntoIterator<Item = String>) -> Self {
        Self {
            told: told.into_iter().collect(),
            ..Self::default()
        }
    }

    /// The keys of the nudges told so far.
    pub fn told(&self) -> Vec<String> {
        let mut told: Vec<String> = self.told.iter().cloned().collect();
        told.sort();
        told
    }

    /// The [`nudges`] not told before.
    pub fn new_nudges(&mut self, nudges: Vec<(String, Event)>) -> Vec<Event> {
        nudges
            .into_iter()
            .filter(|(key, _)| self.told.insert(key.clone()))
            .map(|(_, event)| event)
            .collect()
    }

    /// What changed since the previous call. The first call only takes
    /// stock: conditions that predate the proxy are not news.
    pub fn changes(
        &mut self,
        accounts: &[Arc<Account>],
        state_of: impl Fn(&str) -> AccountState,
        now: Timestamp,
    ) -> Vec<Event> {
        let event = |kind, title: String, provider, account: Option<&Account>, until, message| {
            let name = account.map(Account::name);
            Event::new(kind, title, message, now)
                .about(provider, name.as_deref())
                .until(until)
        };
        let mut events = Vec::new();
        for provider in ProviderId::ALL {
            let mine: Vec<(&Account, Condition, Option<Timestamp>)> = accounts
                .iter()
                .filter(|a| a.provider == provider)
                .map(|a| {
                    let until = state_of(&a.id).limited_until(now);
                    let condition = match () {
                        () if a.disabled => Condition::Off,
                        () if a.auth_error.is_some() => Condition::SignedOut,
                        () if until.is_some() => Condition::Limited,
                        () => Condition::Ready,
                    };
                    (&**a, condition, until)
                })
                .collect();
            let serving: Vec<_> = mine.iter().filter(|m| m.1 != Condition::Off).collect();
            let exhausted = !serving.is_empty() && serving.iter().all(|m| m.1 != Condition::Ready);
            let was_exhausted = self.exhausted.insert(provider, exhausted).unwrap_or(false);
            let soonest = serving.iter().filter_map(|m| m.2).min();
            let title = provider.spec().title;

            for &(account, condition, until) in &mine {
                let before = self.accounts.insert(account.id.clone(), condition);
                if !self.primed || before.is_none_or(|b| b == condition) {
                    continue;
                }
                let name = account.name();
                match condition {
                    // An exhausted pool is one event, not one per account.
                    Condition::Limited if !exhausted || was_exhausted => events.push(event(
                        Kind::Limited,
                        format!("{name} hit a usage limit"),
                        provider,
                        Some(account),
                        until,
                        format!("{name} hit a usage limit{}.", back(until, now)),
                    )),
                    Condition::Ready if before == Some(Condition::Limited) => events.push(event(
                        Kind::Available,
                        format!("{name} is back"),
                        provider,
                        Some(account),
                        None,
                        format!("{name} can serve requests again."),
                    )),
                    Condition::SignedOut => events.push(event(
                        Kind::SignedOut,
                        format!("Sign in to {name} again"),
                        provider,
                        Some(account),
                        None,
                        format!(
                            "{name} is signed out ({}); run `slopmax login {provider}` to \
                             sign in again.",
                            account.auth_error.as_deref().unwrap_or("unknown reason")
                        ),
                    )),
                    _ => {}
                }
            }
            if !self.primed || exhausted == was_exhausted {
                continue;
            }
            events.push(if exhausted {
                event(
                    Kind::Exhausted,
                    format!("Every {title} account is limited"),
                    provider,
                    None,
                    soonest,
                    format!(
                        "Every {title} account is limited or signed out, so {title} requests \
                         fail{}.",
                        match soonest {
                            Some(at) => format!(" until {}", when(at, now)),
                            None => String::new(),
                        }
                    ),
                )
            } else {
                event(
                    Kind::Recovered,
                    format!("{title} is back"),
                    provider,
                    None,
                    None,
                    format!("{title} requests are being served again."),
                )
            });
        }
        // Forget removed accounts, so a re-added one starts fresh.
        self.accounts
            .retain(|id, _| accounts.iter().any(|a| &a.id == id));
        self.primed = true;
        events
    }

    /// The shares of a window crossed since the previous call: a pool's
    /// (`pool_usage`), and an account's (`account_usage`), about to run
    /// dry. The first call only takes stock. A provider with one working
    /// account is told of by its pool alone, which is that account.
    pub fn usage(
        &mut self,
        report: &crate::report::Report,
        settings: &Settings,
        now: Timestamp,
    ) -> Vec<Event> {
        let mut events = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for pool in &report.pools {
            let title = pool.provider.spec().title;
            for window in pool.windows.iter().filter(|w| w.model.is_none()) {
                let key = format!("pool:{}:{}", pool.provider, window.span);
                let used = window.used_at(now);
                seen.insert(key.clone());
                let Some(share) = self.crossed(key, used, &settings.pool_usage) else {
                    continue;
                };
                let period = period(&window.span);
                let resets = window.upcoming_reset(now);
                let back = resets
                    .map(|at| format!(" Capacity starts coming back {}.", when(at, now)))
                    .unwrap_or_default();
                let across = match pool.accounts {
                    1 => String::new(),
                    n => format!(" across its {n} accounts"),
                };
                let mut event = Event::new(
                    Kind::PoolUsage,
                    format!("{title} pool at {share}%"),
                    format!("{title} has used {used:.0}% of its {period}{across}.{back}"),
                    now,
                )
                .about(pool.provider, None)
                .until(resets);
                event.span = Some(window.span.clone());
                event.used = Some(used);
                events.push(event);
            }
        }
        for account in &report.accounts {
            let pooled = report
                .pools
                .iter()
                .find(|p| p.provider == account.provider)
                .map_or(0, |p| p.accounts);
            // A lone account's windows are its pool's: a share the pool
            // tells of too is left to it, when pool notices are sent.
            let lone = pooled < 2 && settings.wants(Kind::PoolUsage);
            // Limited, signed out or off: other notices tell of it.
            let quiet =
                account.disabled || account.auth_error.is_some() || account.state.is_blocked(now);
            let windows =
                account.state.limits.windows.iter().filter(|w| {
                    w.model.is_none() && matches!(w.span.as_str(), "5h" | "7d" | "30d")
                });
            for window in windows {
                let key = format!("account:{}:{}", account.id, window.span);
                let used = window.used_at(now);
                seen.insert(key.clone());
                let crossed = self.crossed(key, used, &settings.account_usage);
                let pooled_too = |share: &u8| lone && settings.pool_usage.contains(share);
                let Some(share) = crossed.filter(|s| !quiet && !pooled_too(s)) else {
                    continue;
                };
                let period = period(&window.span);
                let resets = window.upcoming_reset(now);
                let reset = resets
                    .map(|at| format!(", which resets {}", when(at, now)))
                    .unwrap_or_default();
                let mut event = Event::new(
                    Kind::RunningLow,
                    format!("{} at {share}% of its {period}", account.name),
                    format!(
                        "{} has used {used:.0}% of its {period}{reset}. slopmax moves its \
                         sessions to another account when it runs out.",
                        account.name
                    ),
                    now,
                )
                .about(account.provider, Some(&account.name))
                .until(resets);
                event.span = Some(window.span.clone());
                event.used = Some(used);
                events.push(event);
            }
        }
        self.levels.retain(|key, _| seen.contains(key));
        self.levels_primed = true;
        events
    }

    /// The share `used` has newly crossed, the highest of them; `None`
    /// when it crossed none, or this is the first look. Falling back
    /// below a share counts only once it is [`HYSTERESIS`] below, or the
    /// window is unused again (it reset).
    fn crossed(&mut self, key: String, used: f64, shares: &[u8]) -> Option<u8> {
        let highest = |used: f64| {
            shares
                .iter()
                .copied()
                .filter(|s| used >= f64::from(*s))
                .max()
                .unwrap_or(0)
        };
        let now = highest(used);
        let primed = self.levels_primed;
        match self.levels.insert(key.clone(), now) {
            // A window first seen after stock was taken: an account just
            // added, or read for the first time, is news.
            None if !primed => None,
            None => (now > 0).then_some(now),
            Some(before) if now > before => Some(now),
            Some(before) if now < before => {
                let kept = match used <= 0.0 {
                    true => 0,
                    false => highest(used + HYSTERESIS).min(before).max(now),
                };
                self.levels.insert(key, kept);
                None
            }
            Some(_) => None,
        }
    }
}

/// A session moved to another account, as the one it was on couldn't
/// serve it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub provider: ProviderId,
    /// The accounts it left and went to, by id.
    pub from: String,
    pub to: String,
    pub why: Why,
}

/// Why a session's account couldn't serve it, as the move found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// Out of quota until then.
    Limited(Timestamp),
    /// Held back by the provider (throttled), or its model capped, until
    /// then.
    HeldBack(Timestamp),
    /// It failed this request, with the error it showed.
    Failed(Option<String>),
    /// Signed out, turned off, removed, or not one the request may use.
    Unusable,
}

/// One event for each pair of accounts sessions moved between, saying why
/// they left, from the report taken after.
pub fn switched(moves: &[Move], report: &crate::report::Report, now: Timestamp) -> Vec<Event> {
    // The latest move of each pair says why.
    let mut pairs: Vec<(&Move, u64)> = Vec::new();
    for m in moves {
        let same = |p: &Move| p.provider == m.provider && p.from == m.from && p.to == m.to;
        match pairs.iter_mut().find(|(p, _)| same(p)) {
            Some((p, n)) => {
                *p = m;
                *n += 1;
            }
            None => pairs.push((m, 1)),
        }
    }
    let find = |id: &str| report.accounts.iter().find(|a| a.id == id);
    let name = |id: &str| find(id).map_or_else(|| id.to_owned(), |a| a.name.clone());
    pairs
        .into_iter()
        .map(|(m, n)| {
            let title = m.provider.spec().title;
            let (from, to) = (name(&m.from), name(&m.to));
            let why = match &m.why {
                Why::Limited(at) => {
                    format!("{from} hit a usage limit and is back {}", when(*at, now))
                }
                Why::HeldBack(at) => format!("the provider held {from} back until {}", clock(*at)),
                Why::Failed(Some(error)) => format!("{from} failed ({error})"),
                Why::Failed(None) => format!("{from} failed the request"),
                Why::Unusable => match find(&m.from) {
                    Some(a) if a.auth_error.is_some() => format!("{from} is signed out"),
                    Some(a) if a.disabled => format!("{from} was turned off"),
                    Some(_) => format!("{from} couldn't take the request"),
                    None => format!("{from} was removed"),
                },
            };
            let sessions = match n {
                1 => format!("A {title} session"),
                n => format!("{n} {title} sessions"),
            };
            // The time the message gives, for a front end to show on its
            // own clock.
            let until = match &m.why {
                Why::Limited(at) | Why::HeldBack(at) => Some(*at),
                _ => None,
            };
            let mut event = Event::new(
                Kind::Switched,
                format!("{title} switched to {to}"),
                format!("{sessions} moved from {from} to {to}: {why}."),
                now,
            )
            .about(m.provider, Some(&to))
            .until(until);
            event.from = Some(from);
            event.sessions = Some(n);
            event
        })
        .collect()
}

/// A newer slopmax, told once a version, and how this install takes it.
pub fn update(version: &str, command: &str, now: Timestamp) -> (String, Event) {
    let event = Event::new(
        Kind::Update,
        format!("slopmax {version} is out"),
        format!("slopmax {version} is out; `{command}` installs it."),
        now,
    );
    (format!("update:{version}"), event)
}

/// A window's length in words: `5-hour window`, `week`, `month`.
fn period(span: &str) -> &'static str {
    match span {
        "5h" => "5-hour window",
        "30d" => "month",
        _ => "week",
    }
}

fn back(until: Option<Timestamp>, now: Timestamp) -> String {
    until
        .filter(|at| *at > now)
        .map(|at| format!("; back {}", when(at, now)))
        .unwrap_or_default()
}

/// `in 2h05m (14:00)`, on the local clock.
fn when(at: Timestamp, now: Timestamp) -> String {
    format!("in {} ({})", human::until(at, now), clock(at))
}

/// `14:00` (or `2:00 PM`), on the local clock.
fn clock(at: Timestamp) -> String {
    let (hour, minute) = at.time_of_day(at.local_offset());
    crate::clock::Clock::local().hm(hour, minute)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::account::Tokens;
    use crate::time::SignedDuration;

    fn account(provider: ProviderId, email: &str) -> Account {
        let mut a = Account::new(provider, Tokens::default());
        a.email = Some(email.into());
        a.assign_id();
        a
    }

    fn limited(until: Timestamp) -> AccountState {
        AccountState {
            blocked_until: Some(until),
            ..AccountState::default()
        }
    }

    #[test]
    fn reports_each_change_once() {
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let later = now + SignedDuration::from_hours(2);
        let a = account(ProviderId::Claude, "a@x.dev");
        let b = account(ProviderId::Claude, "b@x.dev");
        let accounts = [Arc::new(a.clone()), Arc::new(b.clone())];
        let mut states: HashMap<String, AccountState> = HashMap::new();
        let mut watcher = Watcher::default();
        let mut look = |states: &HashMap<String, AccountState>, accounts: &[Arc<Account>]| {
            watcher.changes(
                accounts,
                |id| states.get(id).cloned().unwrap_or_default(),
                now,
            )
        };

        // The first look takes stock, even of a limited account.
        states.insert(a.id.clone(), limited(later));
        assert!(look(&states, &accounts).is_empty());
        assert!(look(&states, &accounts).is_empty());

        // The last ready account going down is one event for the provider.
        states.insert(b.id.clone(), limited(later));
        let events = look(&states, &accounts);
        let kinds: Vec<Kind> = events.iter().map(|e| e.event).collect();
        assert_eq!(kinds, [Kind::Exhausted]);
        assert_eq!(events[0].until, Some(later));
        assert!(
            events[0].message.starts_with("Every Claude account"),
            "{}",
            events[0].message
        );
        assert!(look(&states, &accounts).is_empty());

        // One coming back is both its own news and the provider's.
        states.remove(&a.id);
        let kinds: Vec<Kind> = look(&states, &accounts).iter().map(|e| e.event).collect();
        assert_eq!(kinds, [Kind::Available, Kind::Recovered]);

        // A sign-out names the fix.
        let mut signed_out = a.clone();
        signed_out.auth_error = Some("refresh token revoked".into());
        let events = look(&states, &[Arc::new(signed_out), Arc::new(b.clone())]);
        let kinds: Vec<Kind> = events.iter().map(|e| e.event).collect();
        assert_eq!(kinds, [Kind::SignedOut, Kind::Exhausted]);
        assert!(
            events[0].message.contains("slopmax login claude"),
            "{}",
            events[0].message
        );
    }

    fn report_of(
        accounts: &[&Account],
        states: &HashMap<String, AccountState>,
        now: Timestamp,
    ) -> crate::report::Report {
        crate::report::build(
            accounts.iter().map(|a| (*a).clone()).collect(),
            |id| states.get(id).cloned().unwrap_or_default(),
            &crate::pool::Pins::new(),
            &HashMap::new(),
            crate::config::Strategy::default(),
            true,
            now,
        )
    }

    fn using(used: f64, resets: Timestamp, now: Timestamp) -> AccountState {
        AccountState {
            limits: crate::limits::Limits {
                windows: vec![crate::limits::Window {
                    span: "5h".into(),
                    model: None,
                    used,
                    resets_at: Some(resets),
                }],
                observed_at: Some(now),
                ..Default::default()
            },
            ..AccountState::default()
        }
    }

    #[test]
    fn usage_tells_each_share_crossed_once_for_accounts_and_pools() {
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let resets = now + SignedDuration::from_hours(3);
        let a = account(ProviderId::Claude, "a@x.dev");
        let b = account(ProviderId::Claude, "b@x.dev");
        let settings = Settings::default();
        let mut watcher = Watcher::default();
        let mut states = HashMap::new();
        let mut look = |states: &HashMap<String, AccountState>| {
            let report = report_of(&[&a, &b], states, now);
            watcher
                .usage(&report, &settings, now)
                .into_iter()
                .map(|e| (e.event, e.title, e.message))
                .collect::<Vec<_>>()
        };
        // The first look takes stock, even of a window past a share.
        states.insert(a.id.clone(), using(80.0, resets, now));
        states.insert(b.id.clone(), using(50.0, resets, now));
        assert_eq!(look(&states), []);

        // a about to run dry; the pool, at 71%, is not there yet.
        states.insert(a.id.clone(), using(92.0, resets, now));
        let told = look(&states);
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].0, Kind::RunningLow);
        assert_eq!(told[0].1, "a@x.dev at 90% of its 5-hour window");
        assert!(
            told[0]
                .2
                .starts_with("a@x.dev has used 92% of its 5-hour window, which resets in 3h"),
            "{}",
            told[0].2
        );
        assert_eq!(look(&states), []);

        // b too, and the pool past both of its shares: told once, at 90.
        states.insert(b.id.clone(), using(95.0, resets, now));
        let told = look(&states);
        let kinds: Vec<(Kind, &str)> = told.iter().map(|t| (t.0, t.1.as_str())).collect();
        assert_eq!(
            kinds,
            [
                (Kind::PoolUsage, "Claude pool at 90%"),
                (Kind::RunningLow, "b@x.dev at 90% of its 5-hour window"),
            ]
        );
        assert!(told[0].2.contains("across its 2 accounts"), "{}", told[0].2);

        // Wavering just under a share isn't news; falling well under and
        // coming back is.
        states.insert(a.id.clone(), using(88.0, resets, now));
        assert_eq!(look(&states), []);
        states.insert(a.id.clone(), using(93.0, resets, now));
        assert_eq!(look(&states), []);
        states.insert(a.id.clone(), using(10.0, resets, now));
        assert_eq!(look(&states), []);
        states.insert(a.id.clone(), using(91.0, resets, now));
        let kinds: Vec<Kind> = look(&states).iter().map(|t| t.0).collect();
        // The pool fell back under its shares with it, and is back too.
        assert_eq!(kinds, [Kind::PoolUsage, Kind::RunningLow]);

        // A limited account is told of as limited, not as running low.
        states.insert(a.id.clone(), using(10.0, resets, now));
        look(&states);
        let mut blocked = using(99.0, resets, now);
        blocked.blocked_until = Some(resets);
        states.insert(a.id.clone(), blocked);
        let kinds: Vec<Kind> = look(&states).iter().map(|t| t.0).collect();
        assert!(!kinds.contains(&Kind::RunningLow), "{kinds:?}");
    }

    #[test]
    fn shares_rearm_at_a_reset_and_follow_a_changed_list() {
        let mut watcher = Watcher {
            levels_primed: true,
            ..Watcher::default()
        };
        let key = || "account:a:5h".to_owned();
        // A share at 5% stays latched through readings just under it, but
        // a reset (nothing used) lets it be told again.
        assert_eq!(watcher.crossed(key(), 6.0, &[5]), Some(5));
        assert_eq!(watcher.crossed(key(), 2.0, &[5]), None);
        assert_eq!(watcher.crossed(key(), 6.0, &[5]), None);
        assert_eq!(watcher.crossed(key(), 0.0, &[5]), None);
        assert_eq!(watcher.crossed(key(), 6.0, &[5]), Some(5));
        // Past 50 under [50]; the list becomes [90]: 91 is news.
        assert_eq!(watcher.crossed(key(), 70.0, &[50]), Some(50));
        assert_eq!(watcher.crossed(key(), 70.0, &[90]), None);
        assert_eq!(watcher.crossed(key(), 91.0, &[90]), Some(90));
    }

    #[test]
    fn a_lone_account_is_told_of_by_its_pool() {
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let resets = now + SignedDuration::from_hours(3);
        let a = account(ProviderId::Codex, "a@x.dev");
        let settings = Settings::default();
        let mut watcher = Watcher::default();
        let mut states = HashMap::new();
        states.insert(a.id.clone(), using(10.0, resets, now));
        watcher.usage(&report_of(&[&a], &states, now), &settings, now);
        states.insert(a.id.clone(), using(95.0, resets, now));
        let told = watcher.usage(&report_of(&[&a], &states, now), &settings, now);
        let kinds: Vec<Kind> = told.iter().map(|e| e.event).collect();
        assert_eq!(kinds, [Kind::PoolUsage]);
        assert_eq!(told[0].title, "ChatGPT pool at 90%");
        assert_eq!(told[0].used, Some(95.0));
        assert_eq!(told[0].span.as_deref(), Some("5h"));

        // A share of the account's the pool doesn't have is the account's
        // to tell.
        let own = Settings {
            account_usage: vec![80],
            ..Settings::default()
        };
        let mut watcher = Watcher::default();
        states.insert(a.id.clone(), using(79.0, resets, now));
        watcher.usage(&report_of(&[&a], &states, now), &own, now);
        states.insert(a.id.clone(), using(81.0, resets, now));
        let told = watcher.usage(&report_of(&[&a], &states, now), &own, now);
        let kinds: Vec<Kind> = told.iter().map(|e| e.event).collect();
        assert_eq!(kinds, [Kind::RunningLow]);

        // With no pool notices, the account itself is told of.
        let quiet_pool = Settings {
            pool_usage: Vec::new(),
            ..Settings::default()
        };
        let mut watcher = Watcher::default();
        states.insert(a.id.clone(), using(10.0, resets, now));
        watcher.usage(&report_of(&[&a], &states, now), &quiet_pool, now);
        states.insert(a.id.clone(), using(95.0, resets, now));
        let told = watcher.usage(&report_of(&[&a], &states, now), &quiet_pool, now);
        let kinds: Vec<Kind> = told.iter().map(|e| e.event).collect();
        assert_eq!(kinds, [Kind::RunningLow]);
    }

    #[test]
    fn moved_sessions_are_told_by_pair_with_why() {
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let a = account(ProviderId::Claude, "a@x.dev");
        let b = account(ProviderId::Claude, "b@x.dev");
        let mut gone = account(ProviderId::Claude, "c@x.dev");
        gone.auth_error = Some("revoked".into());
        let mut states = HashMap::new();
        states.insert(a.id.clone(), limited(now + SignedDuration::from_hours(1)));
        let report = report_of(&[&a, &b, &gone], &states, now);
        let moved = |from: &Account, to: &Account, why| Move {
            provider: ProviderId::Claude,
            from: from.id.clone(),
            to: to.id.clone(),
            why,
        };
        let back = now + SignedDuration::from_hours(1);
        let told = switched(
            &[
                moved(&a, &b, Why::Failed(Some("boom".into()))),
                moved(&gone, &b, Why::Unusable),
                // The latest move of a pair says why.
                moved(&a, &b, Why::Limited(back)),
            ],
            &report,
            now,
        );
        assert_eq!(told.len(), 2);
        assert_eq!(told[0].title, "Claude switched to b@x.dev");
        assert!(
            told[0].message.starts_with(
                "2 Claude sessions moved from a@x.dev to b@x.dev: a@x.dev hit a usage limit and is back in 1h"
            ),
            "{}",
            told[0].message
        );
        assert_eq!(told[0].sessions, Some(2));
        assert_eq!(told[0].from.as_deref(), Some("a@x.dev"));
        assert_eq!(told[0].account.as_deref(), Some("b@x.dev"));
        assert_eq!(
            told[1].message,
            "A Claude session moved from c@x.dev to b@x.dev: c@x.dev is signed out."
        );
    }

    #[test]
    fn an_update_is_told_once_a_version() {
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let mut watcher = Watcher::default();
        let (key, event) = update("0.21.0", "slopmax update", now);
        assert_eq!(key, "update:0.21.0");
        assert_eq!(event.title, "slopmax 0.21.0 is out");
        assert_eq!(
            watcher.new_nudges(vec![(key.clone(), event.clone())]).len(),
            1
        );
        assert!(watcher.new_nudges(vec![(key, event)]).is_empty());
    }

    #[test]
    fn shares_must_be_percents() {
        let with = |pool_usage: Vec<u8>| Settings {
            pool_usage,
            ..Settings::default()
        };
        assert!(with(vec![50, 100]).check().is_ok());
        assert!(with(Vec::new()).check().is_ok());
        assert_eq!(
            with(vec![0]).check().unwrap_err(),
            "[notify] pool_usage has 0; give percents from 1 to 100, such as [75, 90]"
        );
        let parsed: Settings =
            toml_edit::de::from_str("pool_usage = [50]\naccount_usage = []").unwrap();
        assert_eq!(
            (parsed.pool_usage, parsed.account_usage),
            (vec![50], vec![])
        );
        // The defaults stay out of a written config.
        let written = toml_edit::ser::to_string(&Settings::default()).unwrap();
        assert_eq!(written.trim(), "");
    }

    #[test]
    fn disabled_accounts_are_ignored() {
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let a = account(ProviderId::Codex, "a@x.dev");
        let mut off = account(ProviderId::Codex, "b@x.dev");
        off.disabled = true;
        let mut watcher = Watcher::default();
        let ready = |_: &str| AccountState::default();
        assert!(
            watcher
                .changes(&[Arc::new(a.clone()), Arc::new(off.clone())], ready, now)
                .is_empty()
        );
        let limited_id = a.id.clone();
        let blocked = |id: &str| {
            if id == limited_id {
                limited(now + SignedDuration::from_mins(5))
            } else {
                AccountState::default()
            }
        };
        let kinds: Vec<Kind> = watcher
            .changes(&[Arc::new(a), Arc::new(off)], blocked, now)
            .iter()
            .map(|e| e.event)
            .collect();
        assert_eq!(kinds, [Kind::Exhausted]);
    }

    #[test]
    fn settings_filter_events() {
        let mut settings = Settings::default();
        assert!(!settings.is_enabled());
        assert!(settings.wants(Kind::Exhausted) && !settings.wants(Kind::Limited));
        settings.events = vec![Kind::Limited];
        assert!(settings.wants(Kind::Limited) && !settings.wants(Kind::Exhausted));
        assert!(settings.wants(Kind::Test));
        let parsed: Settings =
            toml_edit::de::from_str("command = \"true\"\nevents = [\"signed-out\"]").unwrap();
        assert_eq!(parsed.events, [Kind::SignedOut]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn commands_get_the_event_in_variables() {
        let dir = std::env::temp_dir().join(format!("slopmax-notify-{}", crate::ids::token()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out");
        let settings = Settings {
            command: Some(format!(
                "printf '%s|%s' \"$SLOPMAX_EVENT\" \"$SLOPMAX_MESSAGE\" > '{}'",
                out.display()
            )),
            ..Settings::default()
        };
        let http = Client::builder().build();
        let event = Event::test(Timestamp::now());
        settings.send(&http, &event).await.unwrap();
        let text = std::fs::read_to_string(&out).unwrap();
        assert_eq!(text, "test|slopmax notifications are working.");

        let failing = Settings {
            command: Some("echo nope >&2; exit 3".into()),
            ..Settings::default()
        };
        let error = failing.send(&http, &event).await.unwrap_err().to_string();
        assert_eq!(error, "the notify command exited with 3: nope");
        let silent = Settings {
            command: Some("exit 3".into()),
            ..Settings::default()
        };
        let error = silent.send(&http, &event).await.unwrap_err().to_string();
        assert_eq!(error, "the notify command exited with 3 (no output)");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn webhook_failures_say_what_happened() {
        let http = Client::builder().plain_http().build();
        let event = Event::test(Timestamp::now());
        let refused = Settings {
            webhook: Some("http://127.0.0.1:9/hook".into()),
            ..Settings::default()
        };
        let error = refused.send(&http, &event).await.unwrap_err().to_string();
        assert!(
            error
                == "the notify webhook didn't answer: couldn't connect to 127.0.0.1:9 (connection refused)",
            "{error}"
        );
        let mock = crate::testkit::Mock::start(|_| crate::testkit::reply(404, "")).await;
        let missing = Settings {
            webhook: Some(format!("{}/hook", mock.url)),
            ..Settings::default()
        };
        let error = missing.send(&http, &event).await.unwrap_err().to_string();
        assert_eq!(error, "the notify webhook answered 404 Not Found");
    }

    #[test]
    fn webhooks_must_be_web_addresses() {
        let with = |url: &str| Settings {
            webhook: Some(url.into()),
            ..Settings::default()
        };
        assert!(with("https://hooks.example/x").check().is_ok());
        assert!(with("http://127.0.0.1:9/hook").check().is_ok());
        for bad in ["not a url", "hooks.example/x", "ftp://x/y", "https://"] {
            let error = with(bad).check().unwrap_err();
            assert!(
                error.starts_with(&format!("[notify] webhook = {bad:?} is not a web address")),
                "{error}"
            );
        }
    }

    #[test]
    fn nudges_name_lapsing_resets_and_spare_weeks_once_each() {
        use crate::limits::{Limits, Window};
        use crate::pool::CreditList;
        use crate::provider::credits::Credit;
        let now = Timestamp::from_second(1_000_000).unwrap();
        let hours = |h: i64| now + SignedDuration::from_hours(h);
        let credit = |id: &str, expires| Credit {
            id: id.into(),
            title: None,
            granted_at: None,
            expires_at: Some(expires),
            ..Credit::default()
        };
        let state = AccountState {
            credits: Some(CreditList {
                credits: vec![credit("soon", hours(5)), credit("later", hours(72))],
                listed_at: now,
                counted: None,
            }),
            limits: Limits {
                windows: vec![
                    Window {
                        span: "5h".into(),
                        model: None,
                        used: 0.0,
                        resets_at: Some(hours(2)),
                    },
                    Window {
                        span: "7d".into(),
                        model: None,
                        used: 40.0,
                        resets_at: Some(hours(10)),
                    },
                    Window {
                        span: "7d".into(),
                        model: Some("Fable".into()),
                        used: 0.0,
                        resets_at: Some(hours(10)),
                    },
                ],
                observed_at: Some(now),
                ..Default::default()
            },
            ..AccountState::default()
        };
        let subject = Subject {
            id: "claude-1",
            name: "work@x.dev",
            provider: ProviderId::Claude,
            plan: Some("max 20x"),
            off: false,
            state: &state,
        };
        let plans = BTreeMap::new();
        let found = nudges(&[subject], false, &plans, now);
        let kinds: Vec<Kind> = found.iter().map(|(_, e)| e.event).collect();
        assert_eq!(kinds, [Kind::ResetExpiring, Kind::QuotaUnused]);
        let reset = &found[0].1;
        assert!(
            reset.message.contains("slopmax account redeem work@x.dev"),
            "{}",
            reset.message
        );
        assert_eq!(reset.until, Some(hours(5)));
        // 60% of a $200 plan's week: about $28.
        let spare = &found[1].1.message;
        assert!(
            spare.contains("60% of it unused, about $28 of its plan"),
            "{spare}"
        );
        let worth = found[1].1.worth.unwrap();
        assert!((worth - 200.0 * 12.0 / 52.0 * 0.6).abs() < 1e-9, "{worth}");

        // With auto-redeem on, slopmax spends the reset itself.
        let found = nudges(&[subject], true, &plans, now);
        assert_eq!(found.len(), 1);

        // Each is told once.
        let mut watcher = Watcher::default();
        assert_eq!(
            watcher
                .new_nudges(nudges(&[subject], false, &plans, now))
                .len(),
            2
        );
        assert!(
            watcher
                .new_nudges(nudges(&[subject], false, &plans, now))
                .is_empty()
        );
        let mut restarted = Watcher::remembering(watcher.told());
        assert!(
            restarted
                .new_nudges(nudges(&[subject], false, &plans, now))
                .is_empty()
        );

        // A week nearly spent, an account switched off, or a week far from
        // its reset is not worth a word.
        let mut spent = state.clone();
        spent.limits.windows[1].used = 90.0;
        let nearly = Subject {
            state: &spent,
            ..subject
        };
        assert_eq!(nudges(&[nearly], true, &plans, now).len(), 0);
        let off = Subject {
            off: true,
            ..subject
        };
        assert!(nudges(&[off], false, &plans, now).is_empty());
        assert!(
            nudges(
                &[subject],
                true,
                &plans,
                now - SignedDuration::from_hours(48)
            )
            .is_empty()
        );
    }
}
