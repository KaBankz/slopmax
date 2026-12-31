//! `slopmax usage`: token totals and API-equivalent cost from the ledger,
//! over any days, grouped by any of day, hour, model, account, agent,
//! provider and machine.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use slopmax_client::UsageQuery;
use slopmax_client::api::ledger::{
    Daily, DailyRate, History, HistoryRange, PlanUsage, UsageField, UsageRow, UsageTable,
};

use super::{Ctx, print_json};
use crate::cli::{AgentArg, Usage, UsageRange};
use crate::ui;
use slopmax_core::summary::{self, Totals};
use slopmax_core::table::{self, Span};
use slopmax_core::time::Timestamp;
use slopmax_core::{api, history, human, waste};

/// What `cost` is, for a reader of the JSON who has not read the help.
const COST_NOTE: &str = "cost is an estimate in dollars at API list prices, not what a \
                         subscription charges; tokens counts input, output, and cache reads \
                         and writes";

/// Prints the usage asked for: the hub's, on a machine that uses one, else
/// this machine's, read from its ledger.
pub async fn run(ctx: &Ctx, u: Usage) -> Result<()> {
    let config = &ctx.config;
    let by =
        u.by.iter()
            .map(|field| serde_json::from_value(field.trim().into()))
            .collect::<Result<Vec<UsageField>, _>>()
            .context("--by takes the fields its help lists")?;
    // The ledger records an account by its id.
    let account = match &u.account {
        Some(query) => {
            let client = super::daemon(config).await?;
            Some(
                super::accounts::find(config, &ctx.store, client.as_ref(), query)
                    .await?
                    .id,
            )
        }
        None => None,
    };
    let query = UsageQuery {
        range: u.range.map(|r| r.word().to_owned()),
        since: u.since.clone(),
        until: u.until.clone(),
        by,
        account,
        model: u.model.clone(),
        agent: u.agent.map(|a| AgentArg::word(a).to_owned()),
    };
    // Checked here too, so a wrong day is told in the flags' own words.
    let span = Span::of(
        query.range.as_deref(),
        query.since.as_deref(),
        query.until.as_deref(),
        Timestamp::now(),
    )
    .map_err(|e| anyhow!(e))?;
    let from_hub = config.hub.is_some();
    // What only all of a long period says: what the plans gave for their
    // fees, and the averages.
    let long = match u.range {
        Some(UsageRange::Month) => Some(HistoryRange::Month),
        Some(UsageRange::Quarter) => Some(HistoryRange::Quarter),
        Some(UsageRange::All) => Some(HistoryRange::All),
        _ => None,
    };
    let filtered = query.account.is_some() || query.model.is_some() || query.agent.is_some();
    let over = match long.filter(|_| !filtered) {
        Some(range) => over(ctx, range).await?,
        None => None,
    };
    let (table, left) = if from_hub {
        let Some(client) = super::daemon(config).await? else {
            bail!("the hub isn't answering");
        };
        (client.usage_table(&query).await?, None)
    } else {
        let names: HashMap<String, String> = ctx
            .store
            .list()
            .unwrap_or_default()
            .into_iter()
            .map(|a| (a.id.clone(), a.name()))
            .collect();
        // Quota left unused is told of all accounts and up to now.
        let whole = span.until.is_none() && !filtered;
        let left = whole.then(|| {
            let lapsed = waste::read_home(super::home(), span.since);
            waste::left(&lapsed, &config.plan_prices, &names)
        });
        let asked = table::Query {
            span,
            by: query.by.clone(),
            account: query.account.clone(),
            model: query.model.clone(),
            agent: query.agent.clone(),
        };
        let table = table::build(
            &super::home().usage(),
            &asked,
            &config.prices,
            &names,
            summary::HERE_LOCAL,
        );
        (table, left)
    };
    if u.json.json {
        let mut value = serde_json::to_value(&table)?;
        value["note"] = COST_NOTE.into();
        if let Some(left) = &left {
            value["leftOnTheTable"] = serde_json::to_value(left)?;
        }
        if let Some(over) = &over {
            value["plans"] = serde_json::to_value(&over.plans)?;
            if let Some(daily) = &over.daily {
                value["overall"] = overall(daily)?;
            }
        }
        print_json(&value)?;
        return Ok(());
    }
    let period = Period::of(&u);
    if print(&table, &period, from_hub) {
        if let Some(over) = &over {
            print_plans(&over.plans);
            if let Some(daily) = &over.daily {
                print_overall(daily);
            }
        }
        if let Some(left) = &left {
            print_left(left);
        }
    }
    Ok(())
}

/// The dashboard's history over `range`: the proxy's, or read here while it
/// doesn't run.
async fn over(ctx: &Ctx, range: HistoryRange) -> Result<Option<History>> {
    let config = &ctx.config;
    if let Some(client) = super::daemon(config).await?
        && let Ok(history) = client.history(range).await
    {
        return Ok(Some(history));
    }
    if config.hub.is_some() {
        return Ok(None);
    }
    let accounts: Vec<_> = ctx.store.list()?.into_iter().map(Arc::new).collect();
    let names = accounts.iter().map(|a| (a.id.clone(), a.name())).collect();
    let prices = history::Prices::of(config, &accounts);
    let kept = api::history_range(range);
    let history = history::load(super::home(), kept, Timestamp::now(), &prices, &names);
    Ok(Some(api::history(&history, range)))
}

/// The day with the most tokens, by its date and place among the days.
fn biggest(daily: &Daily) -> Option<(String, usize)> {
    let (i, _) = daily
        .days
        .iter()
        .enumerate()
        .filter(|(_, day)| day.tokens > 0)
        .max_by_key(|(i, day)| (day.tokens, std::cmp::Reverse(*i)))?;
    let mut parts = daily.since.split('-').map(|n| n.parse::<i64>().ok());
    let first = (parts.next()??, parts.next()?? as u32, parts.next()?? as u32);
    let (y, m, d) = Timestamp::add_days(first, i as i64);
    Some((format!("{y:04}-{m:02}-{d:02}"), i))
}

/// `daily` without its days, which `--by day` lists, and with the biggest.
fn overall(daily: &Daily) -> Result<serde_json::Value> {
    let mut value = serde_json::to_value(daily)?;
    if let Some(fields) = value.as_object_mut() {
        fields.remove("days");
    }
    if let Some((day, i)) = biggest(daily) {
        value["biggestDay"] = serde_json::to_value(&daily.days[i])?;
        value["biggestDay"]["day"] = day.into();
    }
    Ok(value)
}

/// The days a table covers, as sentences name them.
struct Period {
    /// "today", "the last 7 days", "2026-12-14 to 2026-12-20".
    title: String,
    /// As it ends "No successful requests …".
    when: String,
}

impl Period {
    fn of(u: &Usage) -> Self {
        let title = match (&u.since, &u.until) {
            (Some(since), Some(until)) if since == until => since.clone(),
            (Some(since), Some(until)) => format!("{since} to {until}"),
            (Some(since), None) => format!("{since} until now"),
            (None, Some(until)) => format!("all time up to {until}"),
            (None, None) => match u.range.unwrap_or(UsageRange::Week) {
                UsageRange::Today => "today".to_owned(),
                UsageRange::Yesterday => "yesterday".to_owned(),
                UsageRange::All => "all time".to_owned(),
                days => format!("the last {} days", days.word().trim_end_matches('d')),
            },
        };
        let when = match title.as_str() {
            "today" | "yesterday" => title.clone(),
            "all time" => "yet".to_owned(),
            _ => format!("in {title}"),
        };
        Self { title, when }
    }
}

/// Prints `table`, read here or from the hub. Returns whether it had any
/// usage.
fn print(table: &UsageTable, period: &Period, from_hub: bool) -> bool {
    let total = &table.total;
    let title = &period.title;
    let logs = if from_hub {
        "`slopmax proxy logs` on the hub"
    } else {
        "`slopmax proxy logs`"
    };
    if total.requests == 0 && total.failed == 0 {
        println!("No requests recorded for {title}.");
        return false;
    }
    if total.requests == 0 {
        println!(
            "No successful requests {}; {} failed (see {logs}).",
            period.when, total.failed
        );
        return false;
    }
    // Rows of only failed requests are all zeros; the note counts them.
    let rows: Vec<&UsageRow> = table.rows.iter().filter(|r| r.requests > 0).collect();
    // The fields grouped by, each as wide as its longest, at least "total".
    let widths: Vec<usize> = table
        .by
        .iter()
        .map(|field| {
            rows.iter()
                .map(|r| ui::visible_width(table::cell(r, *field)))
                .chain([heading(*field).len(), 5])
                .max()
                .unwrap_or(5)
        })
        .collect();
    let label = |cells: &dyn Fn(usize) -> String| -> String {
        widths
            .iter()
            .enumerate()
            .map(|(i, width)| ui::pad(&cells(i), *width))
            .collect::<Vec<_>>()
            .join("  ")
    };
    println!(
        "\n{}  {:>6}  {:>8}  {:>8}  {:>8}  {:>10}  {:>11}  {:>9}",
        ui::bold(label(&|i| heading(table.by[i]))),
        ui::dim("REQ"),
        ui::dim("TOKENS"),
        ui::dim("INPUT"),
        ui::dim("OUTPUT"),
        ui::dim("CACHE READ"),
        ui::dim("CACHE WRITE"),
        ui::dim("API COST")
    );
    let line = |label: String, r: &UsageRow| {
        format!(
            "{label}  {:>6}  {:>8}  {:>8}  {:>8}  {:>10}  {:>11}  {:>9}",
            r.requests,
            human::compact(r.tokens),
            human::compact(r.input),
            human::compact(r.output),
            human::compact(r.cache_read),
            human::compact(r.cache_write),
            cost_label(r)
        )
    };
    for row in &rows {
        let label = label(&|i| table::cell(row, table.by[i]).to_owned());
        println!("{}", line(label, row));
    }
    let totals = label(&|i| if i == 0 { "total" } else { "" }.to_owned());
    println!("{}", ui::bold(line(totals, total)));
    let mut note = format!(
        "Usage for {title}. TOKENS adds up input, output, and cache reads and writes. API \
         cost is what these requests would cost at API list prices, not what a \
         subscription charges (Anthropic's and OpenAI's prices as of 2026-12, and any set in \
         config.toml)."
    );
    if total.unpriced > 0 {
        let n = total.unpriced;
        let config = if from_hub {
            "the hub's config.toml".to_owned()
        } else {
            super::home().config().display().to_string()
        };
        note.push_str(&format!(
            "\n+ leaves out {n} request{} to models without a price; set one under \
             [prices] in {config}.",
            if n == 1 { "" } else { "s" },
        ));
    }
    if total.failed > 0 {
        let n = total.failed;
        note.push_str(&format!(
            "\n{n} request{} failed (the provider answered with an error, or no account \
             could take it) and {} left out.",
            if n == 1 { "" } else { "s" },
            if n == 1 { "is" } else { "are" },
        ));
    }
    println!("\n{}", ui::dim(note));
    true
}

/// A field's column heading.
fn heading(field: UsageField) -> String {
    let word = serde_json::to_value(field).unwrap_or_default();
    word.as_str().unwrap_or_default().to_uppercase()
}

fn cost_label(row: &UsageRow) -> String {
    Totals {
        requests: row.requests,
        unpriced: row.unpriced,
        cost: row.cost,
        ..Totals::default()
    }
    .cost_label()
}

/// Known dollars, marked when some answers had no price.
fn worth(cost: f64, unpriced: u64) -> String {
    format!("${cost:.2}{}", if unpriced > 0 { "+" } else { "" })
}

/// What each subscription answered at API prices, beside its fee.
fn print_plans(plans: &[PlanUsage]) {
    // Over a longer period, the fees since each account joined.
    let fee = |p: &PlanUsage| p.fees.or(p.monthly_fee);
    let priced: Vec<&PlanUsage> = plans.iter().filter(|p| fee(p).is_some()).collect();
    if priced.is_empty() {
        return;
    }
    let value: f64 = priced.iter().map(|p| p.totals.cost).sum();
    let unpriced = priced.iter().map(|p| p.totals.unpriced).sum();
    let fees: f64 = priced.iter().filter_map(|p| fee(p)).sum();
    let ratio = if fees > 0.0 {
        format!(" ({:.2}×)", value / fees)
    } else {
        String::new()
    };
    println!(
        "\n{} {}, for {}{ratio}",
        ui::bold("Subscriptions: worth"),
        ui::bold(format!("{} at API prices", worth(value, unpriced))),
        ui::bold(format!("${fees:.2} in fees")),
    );
    for plan in plans {
        let fee = fee(plan).map_or("no known price".to_owned(), |fee| format!("${fee:.2}"));
        println!(
            "  {}  {:>9}  {}",
            ui::pad(&plan.name, 28),
            worth(plan.totals.cost, plan.totals.unpriced),
            ui::dim(format!("{}, {fee}", plan.plan.as_deref().unwrap_or("plan"))),
        );
    }
    println!(
        "{}",
        ui::dim(
            "Fees are the plans' list prices, for a month or for the days since an account joined. \
             Set what you pay under [plan_prices]."
        )
    );
}

/// The averages, records and where the year is heading.
fn print_overall(daily: &Daily) {
    let rate = |r: &DailyRate| {
        format!(
            "{} tokens, {} a day",
            human::compact(r.tokens as u64),
            worth(r.cost, r.unpriced)
        )
    };
    if let Some(average) = &daily.average {
        let mut line = format!("{} over {} whole days", rate(average), average.days);
        if let Some(pace) = daily.pace.as_ref().filter(|p| p.days < average.days) {
            line.push_str(&format!("; {} over the last {}", rate(pace), pace.days));
        }
        println!("\n{} {line}", ui::bold("Average:"));
    }
    if let Some((day, i)) = biggest(daily) {
        let most = &daily.days[i];
        println!(
            "{} {day}, {} tokens, {}. Active {} of {} days, {} in a row now, {} at most.",
            ui::bold("Biggest day:"),
            human::compact(most.tokens),
            worth(most.cost, most.unpriced),
            daily.active_days,
            daily.days.len(),
            daily.streak,
            daily.longest_streak,
        );
    }
    if let Some(year) = &daily.year {
        println!(
            "{} {} tokens, {} so far; at this pace, {} and {} by its end.",
            ui::bold(format!("{}:", year.year)),
            human::compact(year.tokens),
            worth(year.cost, year.unpriced),
            human::compact(year.projected_tokens as u64),
            worth(year.projected_cost, year.unpriced),
        );
    }
}

/// What the weeks that reset left unused, and what that part of the plans
/// cost.
fn print_left(left: &waste::Left) {
    if left.windows == 0 {
        return;
    }
    let windows = format!(
        "{} weekly window{}",
        left.windows,
        if left.windows == 1 { "" } else { "s" }
    );
    println!(
        "
{} {}, {:.0}% unused on average, across {windows}",
        ui::bold("Left on the table:"),
        ui::bold(format!("${:.2}", left.dollars)),
        left.unused,
    );
    for account in left.accounts.iter().filter(|a| a.unused >= 0.5) {
        println!(
            "  {}  {:>7}  {}",
            ui::pad(&account.name, 28),
            format!("${:.2}", account.dollars),
            ui::dim(format!(
                "{:.0}% unused over {}",
                account.unused, account.windows
            )),
        );
    }
    let mut note = "What each plan costs for the part of its weekly quota a reset threw away. \
                    `slopmax status` shows what is left this week."
        .to_owned();
    if left.unpriced > 0 {
        note.push_str(" Plans without a known price are left out; set them under [plan_prices].");
    }
    println!("{}", ui::dim(note));
}
