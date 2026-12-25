//! `slopmax status`: the accounts, their usage windows, and when limits
//! reset, from the running proxy or from disk. `--watch` follows the
//! daemon's event stream, redrawing as the report changes and as its
//! countdowns tick.

use std::fmt::Write as _;
use std::io::Write as _;
use std::time::Duration;

use anyhow::Result;

use super::{StatusArgs, print_json};
use crate::ui;
use slopmax_client::api::report::{AccountView, Condition, NextView, PoolView, Report, Window};
use slopmax_client::api::{Provider, Span};
use slopmax_core::account::Store;
use slopmax_core::config::Config;
use slopmax_core::human;
use slopmax_core::report;
use slopmax_core::time::Timestamp;

pub(super) async fn run(config: &Config, store: &Store, args: StatusArgs) -> Result<()> {
    let daemon = super::daemon(config).await?;
    if args.watch {
        return watch(config, store, daemon, args.refresh).await;
    }
    let report = match &daemon {
        Some(client) if args.refresh => client.refresh().await?,
        Some(client) => client.status().await?,
        None => offline(config, store, args.refresh).await?,
    };
    if args.json {
        print_json(&report)?;
    } else {
        print!("{}", render(&report, Timestamp::now()));
        // A hub's proxy is the hub's to update; this machine runs none.
        let running = match &daemon {
            Some(client) if config.hub.is_none() => client.health().await.map(|h| h.version),
            _ => None,
        };
        for line in update_notes(running.as_deref()) {
            println!("{}", ui::dim(line));
        }
        if config.hub.is_none()
            && slopmax_core::service::Manager::detect().is_some_and(|m| {
                m.status(super::home()).installed && m.outdated(super::home(), config.listen)
            })
        {
            println!(
                "{}",
                ui::dim(
                    "The login service was written by another slopmax version or for another \
                     listen address; `slopmax proxy install` writes it anew."
                )
            );
        }
        if let (Some(url), Some(health)) = (config.hub_url(), super::hub_health()) {
            println!("{}", ui::dim(hub_footer(url, health)));
        }
    }
    Ok(())
}

/// What `status` says of updates: a newer release, as the daemon last
/// looked it up, and a proxy that runs another version than this binary.
fn update_notes(running: Option<&str>) -> Vec<String> {
    use slopmax_core::update::{Checked, Version};
    let ours = Version::current();
    let mut notes = Vec::new();
    if let Some(newer) = Checked::read(super::home()).and_then(|c| c.newer()) {
        notes.push(format!(
            "slopmax {newer} is out (this is {ours}); `slopmax update` installs it."
        ));
    }
    if let Some(running) = running.filter(|r| Version::parse(r).is_some_and(|v| v < ours)) {
        notes.push(format!(
            "The proxy runs {running}; `slopmax update` moves it to {ours}."
        ));
    }
    notes
}

/// The line under a client's status: which hub it shows, and what the hub
/// knows this machine as.
fn hub_footer(url: &str, health: &slopmax_client::Health) -> String {
    let machine = health
        .machine
        .as_deref()
        .or(health.login.as_deref())
        .unwrap_or("unknown");
    let access = match health.access {
        Some(access) => slopmax_core::doctor::access_words(access),
        None => "by its key",
    };
    format!(
        "hub {} (slopmax {}) · this machine: {machine} ({access})",
        super::remote::host_name(url),
        health.version
    )
}

/// The report: the running proxy's, else read from disk.
pub(super) async fn report(
    config: &Config,
    store: &Store,
    daemon: Option<&slopmax_client::Client>,
) -> Result<Report> {
    match daemon {
        Some(client) => Ok(client.status().await?),
        None => offline(config, store, false).await,
    }
}

/// The report read from disk, while no daemon runs.
async fn offline(config: &Config, store: &Store, refresh: bool) -> Result<Report> {
    let now = Timestamp::now();
    let report = report::offline(config, store, super::home(), refresh).await?;
    Ok(slopmax_core::api::report(&report, config, now))
}

/// Redraws the report as the daemon pushes it, and at least once a
/// minute for the countdowns; with no daemon, from disk every few seconds,
/// following one once it starts.
async fn watch(
    config: &Config,
    store: &Store,
    mut daemon: Option<slopmax_client::Client>,
    mut refresh: bool,
) -> Result<()> {
    // A terminal is redrawn; a pipe or file gets each report in turn, a
    // blank line apart.
    let clear = if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        "\x1b[2J\x1b[H"
    } else {
        "\n"
    };
    let draw = |report: &Report| -> Result<()> {
        print!("{clear}{}", render(report, Timestamp::now()));
        Ok(std::io::stdout().flush()?)
    };
    loop {
        let Some(client) = daemon.take() else {
            draw(&offline(config, store, refresh).await?)?;
            refresh = false;
            tokio::time::sleep(Duration::from_secs(5)).await;
            daemon = super::daemon(config).await?;
            continue;
        };
        if refresh {
            client.refresh().await?;
            refresh = false;
        }
        let Ok(mut events) = client.events().await else {
            continue;
        };
        let mut last: Option<Report> = None;
        loop {
            let tick = tokio::time::sleep(Duration::from_secs(60));
            tokio::select! {
                event = events.next() => match event {
                    Some(Ok(slopmax_client::api::events::Event::Status { report })) => {
                        draw(&report)?;
                        last = Some(*report);
                    }
                    Some(Ok(_)) => {}
                    // The daemon stopped, or the stream broke: from disk
                    // until one answers again.
                    Some(Err(_)) | None => break,
                },
                () = tick => {
                    if let Some(report) = &last {
                        draw(report)?;
                    }
                }
            }
        }
    }
}

const BAR: usize = 10;
const PLAN: usize = 9;
/// Width of a usage cell: bar, percentage, and reset countdown.
const CELL: usize = BAR + 12;

/// Renders the report as a table grouped by provider.
fn render(report: &Report, now: Timestamp) -> String {
    let mut out = String::new();
    if report.accounts.is_empty() {
        out.push_str(
            "No accounts yet. Connect one with `slopmax login claude`, `slopmax login codex`\n\
             or `slopmax login grok`, or bring existing logins over with `slopmax account import`.\n",
        );
        return out;
    }
    let name_width = report
        .accounts
        .iter()
        .map(|a| ui::visible_width(&a.name))
        .max()
        .unwrap_or(0)
        .clamp(7, 36);
    let mut index = 0;
    for provider in Provider::ALL {
        let accounts: Vec<&AccountView> = report
            .accounts
            .iter()
            .filter(|a| a.provider == provider)
            .collect();
        if accounts.is_empty() {
            continue;
        }
        if !provider.is_subscription() {
            index = metered(&mut out, provider, &accounts, index, name_width, now);
            continue;
        }
        let _ = writeln!(
            out,
            "\n{}  {}  {}  {}  {}",
            ui::bold(ui::pad(&provider.as_str().to_uppercase(), name_width + 4)),
            ui::dim(ui::pad("PLAN", PLAN)),
            ui::dim(ui::pad("5H", CELL)),
            ui::dim(ui::pad("WEEK", CELL)),
            ui::dim("STATUS"),
        );
        let pool = report.pools.iter().find(|p| p.provider == provider);
        let next = pool.and_then(|p| p.next.as_ref());
        for &account in &accounts {
            index += 1;
            let name: String = account.name.chars().take(name_width).collect();
            let _ = writeln!(
                out,
                "{} {}  {}  {}  {}  {}",
                ui::dim(format!("{index:>2}")),
                ui::pad(&name, name_width + 1),
                ui::pad(account.plan.as_deref().unwrap_or("—"), PLAN),
                window_cell(account.window(Span::FiveHours), now),
                window_cell(account.long_window(), now),
                status_cell(account, now, next),
            );
            scoped_rows(&mut out, account.scoped_windows(), name_width, now);
        }
        pool_row(&mut out, pool, name_width, now);
        if let Some(next) = next {
            let name = accounts
                .iter()
                .find(|a| a.id == next.account)
                .map_or(next.account.as_str(), |a| a.name.as_str());
            let _ = writeln!(
                out,
                "   {}",
                ui::dim(format!("next session → {name}, {}", next.why))
            );
        }
    }
    if !report.nudges.is_empty() {
        let _ = writeln!(out);
        for nudge in &report.nudges {
            let _ = writeln!(out, "{} {}", ui::yellow("•"), nudge.message);
        }
    }
    let _ = writeln!(
        out,
        "\n{}",
        ui::dim(format!(
            "strategy {} · {}",
            report.strategy.as_str(),
            if report.live {
                "proxy running"
            } else {
                "proxy not running (last known state)"
            }
        ))
    );
    let following: Vec<&str> = report
        .accounts
        .iter()
        .filter_map(|a| a.follows.as_deref())
        .collect();
    if let Some(tool) = following.first() {
        let n = following.len();
        let _ = writeln!(
            out,
            "{}",
            ui::dim(format!(
                "{n} account{} follow{} {tool}, which renews {}: `slopmax account adopt all` takes {} over once it is stopped",
                if n == 1 { "" } else { "s" },
                if n == 1 { "s" } else { "" },
                if n == 1 {
                    "its sign-in"
                } else {
                    "their sign-ins"
                },
                if n == 1 { "it" } else { "them" },
            ))
        );
    }
    // Only the proxy keeps usage current, so with it stopped an account
    // never read stays blank.
    let unknown = report
        .accounts
        .iter()
        .filter(|a| {
            a.provider.is_subscription()
                && !a.disabled
                && a.windows.is_empty()
                && !matches!(a.condition, Condition::SignInNeeded { .. })
        })
        .count();
    if !report.live && unknown > 0 {
        let _ = writeln!(
            out,
            "{}",
            ui::dim(format!(
                "no usage known yet for {unknown} account{}: `slopmax status --refresh` reads it now, `slopmax proxy start` keeps it current",
                if unknown == 1 { "" } else { "s" }
            ))
        );
    }
    out
}

/// Rows for pay-per-token accounts, which have models instead of windows.
/// Returns the last row number used.
fn metered(
    out: &mut String,
    provider: Provider,
    accounts: &[&AccountView],
    mut index: usize,
    name_width: usize,
    now: Timestamp,
) -> usize {
    let width = CELL * 2 + 2;
    let _ = writeln!(
        out,
        "\n{}  {}  {}  {}",
        ui::bold(ui::pad(&provider.as_str().to_uppercase(), name_width + 4)),
        ui::dim(ui::pad("BILLING", PLAN)),
        ui::dim(ui::pad("MODELS", width)),
        ui::dim("STATUS"),
    );
    for account in accounts {
        index += 1;
        let name: String = account.name.chars().take(name_width).collect();
        let mut models = account.models.join(", ");
        if models.chars().count() > width {
            models = models.chars().take(width - 1).collect::<String>() + "…";
        }
        let _ = writeln!(
            out,
            "{} {}  {}  {}  {}",
            ui::dim(format!("{index:>2}")),
            ui::pad(&name, name_width + 1),
            ui::pad("per token", PLAN),
            ui::pad(&models, width),
            status_cell(account, now, None),
        );
    }
    index
}

/// Windows that cover one model, each under its column.
fn scoped_rows<'a>(
    out: &mut String,
    windows: impl Iterator<Item = &'a Window>,
    name_width: usize,
    now: Timestamp,
) {
    for scoped in windows {
        // Under the matching column: the row prefix is the index and name,
        // then the plan, then each usage cell.
        let five_hour_column = name_width + 4 + 2 + PLAN + 2;
        let column = match scoped.span {
            Span::FiveHours => five_hour_column,
            _ => five_hour_column + CELL + 2,
        };
        let label = format!("└ {}", scoped.label());
        let _ = writeln!(
            out,
            "   {}{}",
            ui::dim(ui::pad(&label, column - 3)),
            window_cell(Some(scoped), now),
        );
    }
}

/// The pool as the agents see it, when it has more than one account.
fn pool_row(out: &mut String, pool: Option<&PoolView>, name_width: usize, now: Timestamp) {
    let Some(pool) = pool.filter(|p| p.accounts > 1) else {
        return;
    };
    let _ = writeln!(
        out,
        "   {}  {}  {}  {}  {}",
        ui::pad(&ui::bold("pool"), name_width + 1),
        ui::pad(&ui::dim(format!("{} accts", pool.accounts)), PLAN),
        window_cell(
            pool.window(Span::FiveHours).map(|w| w.as_window()).as_ref(),
            now
        ),
        window_cell(pool.long_window().map(|w| w.as_window()).as_ref(), now),
        ui::dim("what the agents see"),
    );
    scoped_rows(out, pool.scoped.iter(), name_width, now);
}

fn window_cell(window: Option<&Window>, now: Timestamp) -> String {
    let Some(window) = window else {
        return ui::pad(&ui::dim("—"), CELL);
    };
    let used = window.used_at(now);
    let reset = window
        .upcoming_reset(now)
        .filter(|_| used > 0.0)
        .map(|at| human::until(at, now))
        .unwrap_or_default();
    let cell = format!(
        "{} {} {}",
        ui::bar(used, BAR),
        ui::by_level(used, format!("{:>3.0}%", used)),
        ui::dim(reset)
    );
    ui::pad(&cell, CELL)
}

pub(super) fn status_cell(
    account: &AccountView,
    now: Timestamp,
    next: Option<&NextView>,
) -> String {
    let condition = account.condition.at(now);
    // What went wrong stays in `--json` and `slopmax doctor`; here, the fix.
    let text = match &condition {
        Condition::SignInNeeded { .. } => {
            format!(
                "signed out: run `slopmax login {}`",
                account.provider.as_str()
            )
        }
        other => other.describe(now),
    };
    let parts: Vec<String> = std::iter::once(ui::toned(condition.tone(), text))
        .chain(account.credit_summary(now, next).map(|credits| {
            let text = if credits.paid {
                ui::bold(ui::yellow(credits.text))
            } else {
                ui::dim(credits.text)
            };
            match credits.monthly {
                Some(monthly) => format!("{text} · {}", ui::dim(monthly)),
                None => text,
            }
        }))
        .chain(
            account
                .notes
                .iter()
                .map(|note| ui::toned(note.tone(), note.describe())),
        )
        .collect();
    parts.join(&ui::dim(" · "))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use slopmax_core::account::{Account, Tokens};
    use slopmax_core::config::Strategy;
    use slopmax_core::limits::{Limits, Window};
    use slopmax_core::pool::{AccountState, Pins};
    use slopmax_core::provider::ProviderId;

    /// The report as the API answers it.
    fn build(
        accounts: Vec<Account>,
        state_of: impl Fn(&str) -> AccountState,
        pins: &Pins,
        sessions: &HashMap<String, usize>,
        strategy: Strategy,
        live: bool,
        now: Timestamp,
    ) -> Report {
        let report = report::build(accounts, state_of, pins, sessions, strategy, live, now);
        slopmax_core::api::report(&report, &Config::default(), now)
    }

    fn ts(secs: i64) -> Timestamp {
        Timestamp::from_second(secs).unwrap()
    }

    #[test]
    fn pools_get_a_row_of_their_own() {
        let now = ts(1_000);
        let account = |email: &str, used: f64| {
            let mut account = Account::new(ProviderId::Claude, Tokens::default());
            account.email = Some(email.into());
            account.org_id = Some(email.into());
            account.assign_id();
            let state = AccountState {
                limits: Limits {
                    windows: vec![Window {
                        span: "5h".into(),
                        model: None,
                        used,
                        resets_at: Some(ts(4_600)),
                    }],
                    observed_at: Some(now),
                    ..Default::default()
                },
                ..AccountState::default()
            };
            (account, state)
        };
        let accounts = [account("a@x.dev", 80.0), account("b@x.dev", 20.0)];
        let states: HashMap<String, AccountState> = accounts
            .iter()
            .map(|(a, s)| (a.id.clone(), s.clone()))
            .collect();
        let report = build(
            accounts.iter().map(|(a, _)| a.clone()).collect(),
            |id| states[id].clone(),
            &Pins::new(),
            &HashMap::new(),
            Strategy::ResetFirst,
            true,
            now,
        );
        let text = render(&report, now);
        let pool = text.lines().find(|l| l.contains("pool")).unwrap();
        assert!(pool.contains(" 50%"), "{pool}");
        assert!(pool.contains("2 accts"), "{pool}");
    }

    #[test]
    fn renders_windows_status_and_scoped_limits() {
        let mut account = Account::new(ProviderId::Claude, Tokens::default());
        account.email = Some("me@x.dev".into());
        account.plan = Some("max 20x".into());
        account.org_id = Some("org".into());
        account.assign_id();
        let state = AccountState {
            limits: Limits {
                windows: vec![
                    Window {
                        span: "5h".into(),
                        model: None,
                        used: 100.0,
                        resets_at: Some(ts(4600)),
                    },
                    Window {
                        span: "7d".into(),
                        model: None,
                        used: 47.0,
                        resets_at: Some(ts(90_000)),
                    },
                    Window {
                        span: "7d".into(),
                        model: Some("Fable".into()),
                        used: 58.0,
                        resets_at: Some(ts(90_000)),
                    },
                ],
                observed_at: Some(ts(1000)),
                ..Default::default()
            },
            ..AccountState::default()
        };
        let report = build(
            vec![account],
            |_| state.clone(),
            &Pins::new(),
            &HashMap::new(),
            Strategy::ResetFirst,
            true,
            ts(1000),
        );
        let text = render(&report, ts(1000));
        assert!(text.contains("CLAUDE"), "{text}");
        assert!(text.contains("me@x.dev"));
        assert!(text.contains("max 20x"));
        assert!(text.contains("100%"));
        assert!(text.contains(" 47%"));
        assert!(text.contains("└ 7d Fable"));
        assert!(text.contains("limited · back in 1h00m"), "{text}");
    }

    #[test]
    fn usage_credits_and_limit_resets_are_distinct() {
        let now = ts(1_000);
        let account = Account::new(ProviderId::Claude, Tokens::default());
        let mut report = build(
            vec![account],
            |_| AccountState {
                limits: Limits {
                    windows: vec![Window::new("7d", 100.0, Some(ts(4_600)))],
                    observed_at: Some(now),
                    reset_credits: Some(1),
                    usage_credits: Some(slopmax_core::limits::UsageCredits {
                        available: true,
                        currency: Some("USD".into()),
                        used: Some(3.25),
                        limit: Some(250.0),
                        ..Default::default()
                    }),
                },
                ..Default::default()
            },
            &Pins::new(),
            &HashMap::new(),
            Strategy::FillFirst,
            true,
            now,
        );
        let text = render(&report, now);
        assert!(
            text.contains("Using paid credits · $3.25 spent this month · $250.00 monthly cap"),
            "{text}"
        );
        assert!(text.contains("1 limit reset"), "{text}");
        assert!(render(&report, ts(4_600)).contains("usage credits available"));
        let json = serde_json::to_value(&report.accounts[0]).unwrap();
        assert_eq!(
            json["usageCredits"],
            serde_json::json!({
                "available": true, "unlimited": false, "currency": "USD",
                "used": 3.25, "limit": 250.0
            })
        );
        let credits = report.accounts[0].usage_credits.as_mut().unwrap();
        credits.balance = Some(84.50);
        credits.granted = Some(100.0);
        let text = render(&report, now);
        assert!(
            text.contains(
                "Using paid credits · $84.50 left of $100.00 · $15.50 spent · $250.00 monthly cap"
            ),
            "{text}"
        );
        assert!(!text.contains("$3.25"), "{text}");

        let mut included = report.accounts[0].clone();
        included.id = "included".into();
        included.name = "Included".into();
        included.windows[0].used = 10.0;
        included.usage_credits = None;
        report.pools[0].next = Some(NextView {
            account: included.id.clone(),
            reason: slopmax_client::api::report::NextReason::OnlyOne,
            why: "the only account with included quota".into(),
        });
        report.accounts.push(included);
        let text = render(&report, now);
        assert!(text.contains("next session → Included"), "{text}");
        assert!(
            text.contains("Paid credits on standby · $84.50 left of $100.00"),
            "{text}"
        );
        assert!(!text.contains("Using paid credits"), "{text}");
        report.pools[0].next.as_mut().unwrap().account = report.accounts[0].id.clone();
        let text = render(&report, now);
        assert!(text.contains("Using paid credits"), "{text}");
        assert!(!text.contains("on standby"), "{text}");
    }

    #[test]
    fn a_stopped_proxy_says_how_to_read_unknown_usage() {
        let account = |email: &str| {
            let mut account = Account::new(ProviderId::Codex, Tokens::default());
            account.email = Some(email.into());
            account.account_id = Some(email.into());
            account.assign_id();
            account
        };
        let accounts = vec![account("a@x.dev"), account("b@x.dev")];
        let hint = "no usage known yet for 2 accounts: `slopmax status --refresh`";
        for (live, shown) in [(false, true), (true, false)] {
            let report = build(
                accounts.clone(),
                |_| AccountState::default(),
                &Pins::new(),
                &HashMap::new(),
                Strategy::FillFirst,
                live,
                ts(1000),
            );
            let text = render(&report, ts(1000));
            assert_eq!(text.contains(hint), shown, "{text}");
        }
    }

    #[test]
    fn followed_accounts_say_how_to_take_them_over() {
        let mut account = Account::new(ProviderId::Codex, Tokens::default());
        account.email = Some("a@x.dev".into());
        account.account_id = Some("a".into());
        account.assign_id();
        let render_with = |account: Account| {
            let report = build(
                vec![account],
                |_| AccountState::default(),
                &Pins::new(),
                &HashMap::new(),
                Strategy::FillFirst,
                true,
                ts(1000),
            );
            render(&report, ts(1000))
        };
        assert!(!render_with(account.clone()).contains("slopmax account adopt all"));
        account.link = Some(slopmax_core::account::Link {
            tool: "cliproxyapi".into(),
            path: "/cpa/codex-a.json".into(),
        });
        let text = render_with(account);
        assert!(
            text.contains(
                "1 account follows cliproxyapi, which renews its sign-in: `slopmax account adopt all`"
            ),
            "{text}"
        );
    }

    #[test]
    fn a_clients_status_names_its_hub() {
        let health = slopmax_client::Health {
            version: "1.2.3".into(),
            pid: None,
            owner: Some(false),
            access: Some(slopmax_client::api::tailnet::Access::View),
            via: Some("tailnet".into()),
            login: Some("me@github".into()),
            machine: Some("mac".into()),
        };
        assert_eq!(
            hub_footer("https://hub.example.ts.net:7567", &health),
            "hub hub (slopmax 1.2.3) · this machine: mac (use and view)"
        );
    }

    #[test]
    fn empty_report_explains_next_steps() {
        let report = build(
            Vec::new(),
            |_| AccountState::default(),
            &Pins::new(),
            &HashMap::new(),
            Strategy::FillFirst,
            false,
            ts(0),
        );
        assert!(render(&report, ts(0)).contains("slopmax login claude"));
    }
}
