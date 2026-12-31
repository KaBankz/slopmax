//! Usage and Performance: what the ledger says of a span, as figures and
//! charts. Both read the same history, so switching between them fetches
//! nothing new.

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use slopmax_client::api::ledger::{History, HistoryBucket, HistoryRange, NamedTotals, Totals};
use slopmax_client::api::{Provider, Tone};
use slopmax_common::clock::Clock;

use super::widgets::{
    BarRow, Flow, Stat, TWO_COLUMNS, axis_labels, bar_list, braille_lines, change, scaled_columns,
    shade, stacked_columns, stats, tabs,
};
use crate::app::{App, Hit, Page, RANGES, UsageMetric, range_title};

use crate::format::{self, Now};

mod breakdown;
mod daily;
mod trend;

/// What a history's cache reads come to: `96% from cache`.
pub fn cache_note(cached: Option<f64>) -> String {
    match cached {
        Some(cached) => format!("{:.0}% from cache", cached * 100.0),
        None => "no cache reads".into(),
    }
}

/// Minutes to add to the daemon's clock to read this one's: none on the
/// daemon's machine, some when the terminal UI reaches a hub in another
/// zone.
pub fn shift(history: &History, now: &Now) -> i64 {
    history
        .utc_offset
        .map_or(0, |theirs| (now.offset.as_secs() - theirs) / 60)
}

/// Hour `hour` of the daemon's day on this clock, `shift` minutes on: `9
/// AM`, or `9:30 AM` across a half-hour difference.
pub fn hour_here(hour: u32, shift: i64, clock: Clock) -> String {
    let mins = (i64::from(hour) * 60 + shift).rem_euclid(24 * 60);
    let (h, m) = ((mins / 60) as u32, (mins % 60) as u32);
    if m == 0 {
        clock.hour(h)
    } else {
        clock.hm(h, m)
    }
}

/// The labels under a history's columns: its days as they come (`Oct 3`),
/// its hours (`09:00` on the daemon's clock) as this clock reads them (`9
/// AM`).
pub fn bucket_labels(history: &History, now: &Now) -> Vec<String> {
    let shift = shift(history, now);
    history
        .buckets
        .iter()
        .map(
            |b| match b.label.strip_suffix(":00").map(str::parse::<u32>) {
                Some(Ok(hour)) if hour < 24 => hour_here(hour, shift, now.clock),
                _ => b.label.clone(),
            },
        )
        .collect()
}

/// A week of requests by weekday and hour on the daemon's clock, moved to
/// this one's by the nearest whole hour.
pub fn activity_here(activity: &[Vec<u64>], shift: i64) -> Vec<Vec<u64>> {
    let hours = (shift as f64 / 60.0).round() as i64;
    let mut out = vec![vec![0; 24]; 7];
    for (day, row) in activity.iter().enumerate().take(7) {
        for (hour, n) in row.iter().enumerate().take(24) {
            let at = (day as i64 * 24 + hour as i64 + hours).rem_euclid(7 * 24);
            out[(at / 24) as usize][(at % 24) as usize] += n;
        }
    }
    out
}

/// Today's tokens hour by hour, all 24 hours.
pub fn hourly(history: &History) -> Vec<f64> {
    let mut hours = vec![0.0; 24];
    for (i, bucket) in history.buckets.iter().enumerate() {
        let hour = bucket
            .label
            .split(':')
            .next()
            .filter(|h| h.len() == 2)
            .and_then(|h| h.parse::<usize>().ok())
            .unwrap_or(i);
        if let Some(slot) = hours.get_mut(hour) {
            *slot = bucket.tokens.iter().sum();
        }
    }
    hours
}

pub(super) fn tokens(t: &Totals) -> u64 {
    t.input + t.output + t.cache_read + t.cache_write
}

/// Preserve cents in the headline even when the tables round large amounts.
fn range_value(t: &Totals) -> String {
    if t.cost < 1000. || (t.unpriced > 0 && t.unpriced >= t.requests) {
        return format::priced(t.cost, t.unpriced, t.requests);
    }
    let cents = (t.cost * 100.).round() as u64;
    let suffix = if t.unpriced > 0 { "+" } else { "" };
    format!(
        "${}.{:02}{suffix}",
        format::grouped(cents / 100),
        cents % 100
    )
}

/// The model-name prefixes a provider serves, to color a model by.
fn serves(provider: Provider) -> &'static [&'static str] {
    match provider {
        Provider::Claude | Provider::Anthropic => &["claude-"],
        Provider::Codex | Provider::OpenAi => &["gpt-", "codex-", "o1", "o3", "o4"],
        Provider::Grok | Provider::Xai => &["grok-"],
        Provider::Compat => &[],
    }
}

/// Older reports lack a provider per model. Infer it only when unambiguous.
pub fn model_provider(providers: &[Provider], model: &str) -> Option<Provider> {
    let mut matches = providers
        .iter()
        .copied()
        .filter(|p| serves(*p).iter().any(|prefix| model.starts_with(prefix)));
    let provider = matches.next()?;
    (matches.next().is_none() && !providers.contains(&Provider::Compat)).then_some(provider)
}

/// The provider an agent is made for, by its name; none for `Other` and
/// `Warmups`.
pub fn agent_provider(name: &str) -> Option<Provider> {
    match name {
        "Claude Code" => Some(Provider::Claude),
        "Codex" => Some(Provider::Codex),
        "Grok Build" => Some(Provider::Grok),
        _ => None,
    }
}

/// A provider's color, as the Tokens chart gives it; the foreground for a
/// row no one provider owns.
fn provider_ink(flow: &Flow<'_>, providers: &[Provider], provider: Option<Provider>) -> Style {
    provider
        .and_then(|p| providers.iter().position(|q| *q == p))
        .map_or(flow.theme.ink(), |i| flow.theme.series(i))
}

/// How many whole days the month's pace averages: as many as the 7-day
/// range holds besides today, so it reads the same there as on 30 days.
const PACE_DAYS: usize = 6;

/// What 30 days at the recent pace would be worth, and how it was had:
/// the average of the last [`PACE_DAYS`] whole days, from the first of them
/// that held a request (today left out, as it is not over); for today, the
/// hours so far. The same figure on 7 and 30 days.
pub fn month_pace(history: &History) -> (String, String) {
    if history.total.unpriced > 0 {
        return ("—".into(), "Missing prices".into());
    }
    if history.range == HistoryRange::Today {
        let hours = history.buckets.len();
        return if hours < 3 {
            ("—".into(), "after a few hours of today".into())
        } else {
            let total: f64 = history.buckets.iter().map(|b| b.cost).sum();
            (
                format::dollars(total / hours as f64 * 24.0 * 30.0),
                "at today's pace".into(),
            )
        };
    }
    // The window first, then from its first day of use, so a request
    // older than the 7-day range can't stretch it.
    // A long range's buckets may be weeks or months: its days are apart.
    let days: Vec<(u64, f64)> = match &history.daily {
        Some(daily) => daily.days.iter().map(|d| (d.requests, d.cost)).collect(),
        None => {
            let day = |b: &HistoryBucket| (b.requests + b.failed, b.cost);
            history.buckets.iter().map(day).collect()
        }
    };
    let whole = &days[..days.len().saturating_sub(1)];
    let window = &whole[whole.len().saturating_sub(PACE_DAYS)..];
    let Some(first) = window.iter().position(|(requests, _)| *requests > 0) else {
        return ("—".into(), "needs a full day".into());
    };
    let days = &window[first..];
    let per_day = days.iter().map(|(_, cost)| cost).sum::<f64>() / days.len() as f64;
    let note = format!("based on {}", format::count(days.len() as u64, "day"));
    (format::dollars(per_day * 30.0), note)
}

/// The "When you work" grid's levels, as a contribution graph has them: 0
/// for an hour with no request, else 1 to 4 by where it ranks among the
/// busy hours, so one burst does not wash the rest out.
pub fn levels(activity: &[Vec<u64>]) -> Vec<Vec<u8>> {
    // Ranked among the distinct counts, so many quiet hours alike can't
    // share the peak's level.
    let mut busy: Vec<u64> = activity
        .iter()
        .flatten()
        .copied()
        .filter(|n| *n > 0)
        .collect();
    busy.sort_unstable();
    busy.dedup();
    activity
        .iter()
        .map(|hours| {
            hours
                .iter()
                .map(|n| {
                    if *n == 0 {
                        return 0;
                    }
                    let at_most = busy.iter().filter(|v| **v <= *n).count();
                    (4 * at_most).div_ceil(busy.len()).clamp(1, 4) as u8
                })
                .collect()
        })
        .collect()
}

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const WEEKDAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const DAY_PARTS: [&str; 4] = ["Nights", "Mornings", "Afternoons", "Evenings"];

/// What the grid says in words, as (title, figure, note): the busiest hour,
/// the busiest day, the part of the day most requests fall in, and the
/// weekends' share. None when no request was made.
pub fn rhythm(activity: &[Vec<u64>], clock: Clock) -> Vec<(&'static str, String, String)> {
    let total: u64 = activity.iter().flatten().sum();
    if total == 0 {
        return Vec::new();
    }
    let share = |n: u64| format::percent(n as f64 / total as f64 * 100.0);
    let mut hour = (0, 0, 0);
    for (day, hours) in activity.iter().enumerate() {
        for (h, n) in hours.iter().enumerate() {
            if *n > hour.2 {
                hour = (day, h, *n);
            }
        }
    }
    let days: Vec<u64> = activity.iter().map(|h| h.iter().sum()).collect();
    // The first of the busiest, as the dashboard picks it.
    let first_most = |values: &[u64]| {
        values
            .iter()
            .enumerate()
            .fold(0, |best, (i, n)| if *n > values[best] { i } else { best })
    };
    let day = first_most(&days);
    let parts: Vec<u64> = (0..4)
        .map(|part| {
            activity
                .iter()
                .map(|h| h.iter().skip(part * 6).take(6).sum::<u64>())
                .sum()
        })
        .collect();
    let part = first_most(&parts);
    let weekend = days.get(5).copied().unwrap_or(0) + days.get(6).copied().unwrap_or(0);
    vec![
        (
            "Busiest hour",
            format!("{} {}", WEEKDAYS[hour.0.min(6)], clock.hour(hour.1 as u32)),
            format::count(hour.2, "request"),
        ),
        (
            "Busiest day",
            WEEKDAY_NAMES[day.min(6)].into(),
            format!("{} of requests", share(days[day])),
        ),
        (
            "Most active",
            DAY_PARTS[part].into(),
            format!("{} of requests", share(parts[part])),
        ),
        (
            "Weekend share",
            share(weekend),
            format::count(weekend, "request"),
        ),
    ]
}

/// The span tabs, and the history once it is read; what the page says
/// while it isn't.
fn header<'h>(app: &'h App, flow: &mut Flow<'_>) -> Option<&'h History> {
    let theme = flow.theme;
    if flow.y < flow.buf.area.bottom() {
        let ranges: Vec<_> = RANGES.iter().map(|r| (*r, range_title(*r))).collect();
        let (x, y) = (flow.x + 1, flow.y);
        let end = tabs(flow, x, y, &ranges, app.range, Hit::Range);
        if app.page == Page::Usage {
            let items = [
                (UsageMetric::Tokens, "Tokens"),
                (UsageMetric::Value, "API value"),
            ];
            let start = flow.x + flow.width.saturating_sub(19);
            if start < end + 3 {
                flow.gap();
            }
            tabs(
                flow,
                if y == flow.y { start } else { x },
                flow.y,
                &items,
                app.usage_metric,
                Hit::Metric,
            );
        }
    }
    flow.gap();
    flow.gap();
    let slot = app.data.history(app.range);
    match (&slot.value, &slot.error) {
        (Some(history), _) => Some(history),
        (None, Some(error)) => {
            flow.wrapped(error, theme.tone(Tone::Bad), 1);
            None
        }
        (None, None) => {
            flow.line(Line::from(Span::styled(
                " Reading the ledger…",
                theme.muted(),
            )));
            None
        }
    }
}

fn quiet(history: &History) -> bool {
    history.total.requests == 0 && history.total.failed == 0
}

fn nothing_yet(flow: &mut Flow<'_>) {
    let theme = flow.theme;
    flow.line(Line::from(Span::styled(
        " Nothing in this span yet",
        theme.strong(),
    )));
    flow.line(Line::from(Span::styled(
        " Requests show here once your agents go through slopmax.",
        theme.muted(),
    )));
}

pub fn draw_usage(app: &App, flow: &mut Flow<'_>, now: &Now) {
    let Some(history) = header(app, flow) else {
        return;
    };
    if quiet(history) {
        nothing_yet(flow);
        if !history.plans.is_empty() {
            flow.gap();
            breakdown::plans(flow, history);
        }
        if history.left.windows > 0 {
            flow.gap();
            unused(flow, history);
        }
        return;
    }
    let theme = flow.theme;
    let total = &history.total;
    let previous = history.previous.as_ref().map(|p| &p.total);
    let value_note = if total.unpriced > 0 {
        format!("{} unpriced", format::grouped(total.unpriced))
    } else {
        "at API prices".into()
    };
    stats(
        flow,
        &[
            Stat {
                title: "Processed tokens".into(),
                value: format::compact(tokens(total)),
                note: cache_note(history.cached),
                note_tone: Tone::Muted,
                change: previous.and_then(|p| change(tokens(total) as f64, tokens(p) as f64)),
            },
            Stat {
                title: "Answered".into(),
                value: format::grouped(total.requests),
                note: if history.sessions > 0 {
                    format::count(history.sessions, "conversation")
                } else {
                    "answered".into()
                },
                note_tone: Tone::Muted,
                change: previous.and_then(|p| change(total.requests as f64, p.requests as f64)),
            },
            Stat {
                title: "API value".into(),
                value: range_value(total),
                note: value_note,
                note_tone: Tone::Muted,
                change: previous
                    .filter(|p| p.unpriced == 0 && total.unpriced == 0)
                    .and_then(|p| change(total.cost, p.cost)),
            },
            {
                let (value, note) = month_pace(history);
                Stat {
                    title: "30-day pace".into(),
                    value,
                    note,
                    note_tone: Tone::Muted,
                    change: None,
                }
            },
        ],
    );
    flow.gap();

    trend::draw(app, flow, history, now);
    flow.gap();
    daily::draw(flow, history);
    breakdown::draw(app.usage_metric, flow, history);
    if let Some(summary) = &app.data.machines(app.range).value {
        let rows: Vec<NamedTotals> = summary
            .rows
            .iter()
            .filter(|r| !matches!(r.key.as_str(), "this machine" | "hub"))
            .map(|r| NamedTotals {
                name: r.key.clone(),
                provider: None,
                totals: r.totals,
            })
            .collect();
        if !rows.is_empty() {
            flow.section("Machines", None);
            named_bars(flow, &rows, &[], |_| None);
            flow.gap();
        }
    }

    // A day has no weekdays to compare.
    if app.range != HistoryRange::Today
        && history
            .activity
            .iter()
            .any(|day| day.iter().any(|n| *n > 0))
    {
        flow.section(
            "When you work",
            Some(Line::from(Span::styled("requests by hour", theme.muted()))),
        );
        let here = activity_here(&history.activity, shift(history, now));
        activity(flow, &here, now.clock);
        flow.gap();
    }

    unused(flow, history);
}

fn unused(flow: &mut Flow<'_>, history: &History) {
    let theme = flow.theme;
    let left = &history.left;
    if left.windows > 0 {
        flow.section("Unused quota at reset", None);
        let value = format::priced(left.dollars, left.unpriced, left.windows);
        flow.wrapped(
            &format!(
                "{value} estimated · {:.0}% unused across {}",
                left.unused,
                format::count(left.windows, "window")
            ),
            theme.strong(),
            1,
        );
        if left.unpriced > 0 {
            flow.wrapped(
                &format!(
                    "{} without a plan price",
                    format::count(left.unpriced, "window")
                ),
                theme.muted(),
                1,
            );
        }
        flow.gap();
        let bars: Vec<_> = left
            .accounts
            .iter()
            .map(|account| BarRow {
                name: &account.name,
                fraction: account.unused / 100.0,
                values: [
                    format!("{:.0}% unused", account.unused),
                    format::priced(
                        account.dollars,
                        account.unpriced.unwrap_or(0),
                        account.windows,
                    ),
                    format::count(account.windows, "window"),
                ],
                provider: None,
                ink: provider_ink(flow, &history.providers, Some(account.provider)),
            })
            .collect();
        bar_list(flow, &bars);
        flow.gap();
    }
}

/// How many buckets share a column, so all of them fit `width`: 90 days in
/// a narrow terminal go two or more to a column.
fn per_column(buckets: usize, width: u16) -> usize {
    buckets.div_ceil(usize::from(width).max(1)).max(1)
}

/// `values` summed `per` to a column.
fn folded(values: &[f64], per: usize) -> Vec<f64> {
    values.chunks(per).map(|c| c.iter().sum()).collect()
}

/// An area with a column's margin on the left.
fn inset(area: Rect) -> Rect {
    Rect {
        x: area.x + 1,
        width: area.width.saturating_sub(1),
        ..area
    }
}

/// Rows of names and bars, each bar in the color of the provider `owner`
/// names for the row.
fn named_bars(
    flow: &mut Flow<'_>,
    rows: &[NamedTotals],
    providers: &[Provider],
    owner: impl Fn(&str) -> Option<Provider>,
) {
    if rows.is_empty() {
        let theme = flow.theme;
        flow.line(Line::from(Span::styled(" None", theme.muted())));
        return;
    }
    let most = rows
        .iter()
        .map(|r| tokens(&r.totals))
        .max()
        .unwrap_or(1)
        .max(1);
    let bars: Vec<_> = rows
        .iter()
        .map(|row| BarRow {
            name: &row.name,
            fraction: tokens(&row.totals) as f64 / most as f64,
            values: [
                format::compact(tokens(&row.totals)),
                format::priced(row.totals.cost, row.totals.unpriced, row.totals.requests),
            ],
            provider: None,
            ink: provider_ink(flow, providers, row.provider.or_else(|| owner(&row.name))),
        })
        .collect();
    bar_list(flow, &bars);
}

/// Requests by weekday and hour, as a contribution graph: a cell per hour
/// in four levels of the Requests blue by where it ranks among the busy
/// hours, and what the grid says in words beneath.
fn activity(flow: &mut Flow<'_>, activity: &[Vec<u64>], clock: Clock) {
    let theme = flow.theme;
    let grid = levels(activity);
    // At the narrowest widths use one glyph per hour so the evening
    // hours are never cut off. Wider views leave a gutter between cells.
    let cell = (flow.width.saturating_sub(6) as usize / 24).clamp(1, 5);
    let gutter = usize::from(cell > 1);
    let pad = (flow.width as usize).saturating_sub(6 + 24 * cell) / 2;
    // A label every six hours, each in the room of its six cells, so a
    // long one (`12 PM`) doesn't push the next along.
    let mut axis = " ".repeat(pad + 6);
    for hour in (0..24).step_by(6) {
        axis.push_str(&format!("{:<w$}", clock.axis_hour(hour), w = 6 * cell));
    }
    let axis = axis.trim_end().to_owned();
    flow.line(Line::from(Span::styled(axis, theme.muted())));
    let blue = theme.spark(3);
    for (day, hours) in WEEKDAYS.iter().zip(&grid) {
        let mut spans = vec![
            Span::raw(" ".repeat(pad)),
            Span::styled(format!("  {day} "), theme.muted()),
        ];
        for level in hours {
            let style = if *level == 0 { theme.rule() } else { blue };
            spans.push(Span::styled(shade(*level).repeat(cell - gutter), style));
            if gutter > 0 {
                spans.push(Span::raw(" "));
            }
        }
        flow.line(Line::from(spans));
    }
    let mut key = vec![
        Span::raw(" ".repeat(pad)),
        Span::styled("      less ", theme.muted()),
    ];
    for level in 0..=4 {
        let style = if level == 0 { theme.rule() } else { blue };
        key.push(Span::styled(shade(level), style));
        key.push(Span::raw(" "));
    }
    key.push(Span::styled("more", theme.muted()));
    flow.line(Line::from(key));
    flow.gap();
    let insights: Vec<_> = rhythm(activity, clock)
        .into_iter()
        .map(|(title, value, note)| Stat {
            title: title.into(),
            value,
            note,
            note_tone: Tone::Muted,
            change: None,
        })
        .collect();
    stats(flow, &insights);
}

pub fn rescue_share(history: &History) -> String {
    if history.total.requests == 0 {
        return "No answers".into();
    }
    format!(
        "{:.1}% of answers",
        history.rescued as f64 * 100.0 / history.total.requests as f64
    )
}

pub fn draw_performance(app: &App, flow: &mut Flow<'_>, now: &Now) {
    let Some(history) = header(app, flow) else {
        return;
    };
    if quiet(history) {
        nothing_yet(flow);
        return;
    }
    let theme = flow.theme;
    let total = &history.total;
    let asked = total.requests + total.failed;
    stats(
        flow,
        &[
            Stat {
                title: "Answered".into(),
                value: if asked == 0 {
                    "—".into()
                } else {
                    format!("{:.1}%", total.requests as f64 / asked as f64 * 100.0)
                },
                note: match total.failed {
                    0 => "none failed".into(),
                    n => format!("{} failed", format::grouped(n)),
                },
                note_tone: if total.failed > 0 {
                    Tone::Bad
                } else {
                    Tone::Good
                },
                change: None,
            },
            Stat {
                title: "Saved by failover".into(),
                value: format::grouped(history.rescued),
                note: rescue_share(history),
                note_tone: Tone::Muted,
                change: None,
            },
            Stat {
                title: "From cache".into(),
                value: history
                    .cached
                    .map_or("—".into(), |c| format!("{:.0}%", c * 100.0)),
                note: format!("saving {}", format::dollars(history.cache_saved)),
                note_tone: Tone::Muted,
                change: None,
            },
            Stat {
                title: "First byte".into(),
                value: history
                    .first_byte
                    .map_or("—".into(), |ms| format!("{:.2} s", ms / 1000.0)),
                note: "median wait".into(),
                note_tone: Tone::Muted,
                change: None,
            },
        ],
    );
    flow.gap();
    if history.unplaced > 0 {
        flow.wrapped(
            &format!(
                "{} of {} failures never reached an account",
                format::grouped(history.unplaced),
                format::grouped(total.failed)
            ),
            theme.tone(Tone::Warn),
            1,
        );
        flow.gap();
    }
    let labels = bucket_labels(history, now);

    flow.section(
        "Reliability",
        Some(Line::from(vec![
            Span::styled("█", theme.spark(3)),
            Span::styled(" answered  ", theme.muted()),
            Span::styled("█", theme.tone(Tone::Bad)),
            Span::styled(" failed  ", theme.muted()),
            Span::styled("█", theme.tone(Tone::Warn)),
            Span::styled(" rescued", theme.muted()),
        ])),
    );
    // The three on one scale, so a failure or two stays a sliver.
    let per = per_column(history.buckets.len(), flow.width.saturating_sub(1));
    let columns = |pick: fn(&HistoryBucket) -> u64| {
        let values: Vec<f64> = history.buckets.iter().map(|b| pick(b) as f64).collect();
        folded(&values, per)
    };
    let (answered, failed, rescued) = (
        columns(|b| b.requests),
        columns(|b| b.failed),
        columns(|b| b.rescued),
    );
    let column_labels: Vec<String> = labels.iter().step_by(per).cloned().collect();
    let most = answered
        .iter()
        .chain(&failed)
        .chain(&rescued)
        .copied()
        .fold(0.0, f64::max);
    flow.line(Line::from(Span::styled(
        format!(" Peak {}", format::count(most as u64, "request")),
        theme.muted(),
    )));
    let area = inset(flow.take(5));
    let ink = theme.ink();
    let blue = theme.spark(3);
    scaled_columns(flow.buf, area, &answered, most, |_| blue, true);
    let row = inset(flow.take(1));
    let bad = theme.tone(Tone::Bad);
    scaled_columns(flow.buf, row, &failed, most, |_| bad, true);
    let row = inset(flow.take(1));
    let warn = theme.tone(Tone::Warn);
    scaled_columns(flow.buf, row, &rescued, most, |_| warn, true);
    flow.line(Line::from(Span::styled(
        format!(" {}", axis_labels(&column_labels, area.width)),
        theme.muted(),
    )));
    flow.gap();

    let wide = flow.width >= TWO_COLUMNS;
    let widths = if wide {
        flow.even(2, 4)
    } else {
        vec![flow.width]
    };
    flow.columns(&widths, 4, |i, column| {
        if i == 0 {
            column.section("Input from cache", None);
            cache_chart(column, history, &labels);
        }
        if i == 1 || !wide {
            if !wide {
                column.gap();
            }
            column.section(
                "Time to first byte",
                Some(Line::from(vec![
                    Span::styled("━", ink),
                    Span::styled(" p50  ", theme.muted()),
                    Span::styled("━", theme.muted()),
                    Span::styled(" p95", theme.muted()),
                ])),
            );
            first_byte_chart(column, history, &labels);
        }
    });
    flow.gap();

    if !history.speeds.is_empty() {
        flow.section(
            "Output speed",
            Some(Line::from(Span::styled("tokens a second", theme.muted()))),
        );
        let most = history
            .speeds
            .iter()
            .map(|s| s.tokens_per_second)
            .fold(0.0, f64::max)
            .max(f64::EPSILON);
        let bars: Vec<_> = history
            .speeds
            .iter()
            .take(8)
            .map(|speed| BarRow {
                name: &speed.model,
                fraction: speed.tokens_per_second / most,
                values: [format!("{:.0} tok/s", speed.tokens_per_second)],
                provider: Some(speed.provider.title()),
                ink: provider_ink(flow, &history.providers, Some(speed.provider)),
            })
            .collect();
        bar_list(flow, &bars);
    }
}

/// How much input came from the cache, bucket by bucket, as a line zoomed
/// to where it moves.
fn cache_chart(flow: &mut Flow<'_>, history: &History, labels: &[String]) {
    let theme = flow.theme;
    let cached: Vec<Option<f64>> = history.buckets.iter().map(|b| b.cached).collect();
    let (lo, hi) = cached
        .iter()
        .flatten()
        .copied()
        .fold(None, |span: Option<(f64, f64)>, v| match span {
            Some((lo, hi)) => Some((lo.min(v), hi.max(v))),
            None => Some((v, v)),
        })
        .unwrap_or((0.0, 1.0));
    // A rate that never moves sits mid-chart.
    let (lo, hi) = if hi - lo < 0.002 {
        ((lo - 0.01).max(0.0), (hi + 0.01).min(1.0))
    } else {
        (lo, hi)
    };
    let mark = |v: f64| {
        if hi - lo < 0.05 {
            format!("{:.1}%", v * 100.0)
        } else {
            format!("{:.0}%", v * 100.0)
        }
    };
    line_chart(
        flow,
        4,
        &[(cached, theme.ink())],
        (lo, hi),
        (mark(hi), mark(lo)),
        labels,
    );
    flow.line(Line::from(Span::styled(
        format!(" {}", cache_note(history.cached)),
        theme.muted(),
    )));
}

/// The wait for the first byte, bucket by bucket: the median, and the
/// slowest tenth's.
fn first_byte_chart(flow: &mut Flow<'_>, history: &History, labels: &[String]) {
    let theme = flow.theme;
    let p50: Vec<Option<f64>> = history
        .buckets
        .iter()
        .map(|b| b.first_byte.map(|(p50, _)| p50))
        .collect();
    let p95: Vec<Option<f64>> = history
        .buckets
        .iter()
        .map(|b| b.first_byte.map(|(_, p95)| p95))
        .collect();
    let slowest = p95
        .iter()
        .chain(&p50)
        .flatten()
        .copied()
        .fold(0.0, f64::max);
    let words = match history.first_byte {
        Some(ms) => {
            line_chart(
                flow,
                4,
                &[(p95, theme.muted()), (p50, theme.ink())],
                (0.0, slowest.max(1.0)),
                (format::millis(slowest), "0".into()),
                labels,
            );
            format!(
                " median {} · slowest p95 {}",
                format::millis(ms),
                format::millis(slowest)
            )
        }
        None => " no streamed answers".into(),
    };
    flow.line(Line::from(Span::styled(words, theme.muted())));
}

/// Lines through a value (or none) per bucket, over `lo..hi`, `height`
/// rows tall: the top and bottom marked on the left, the buckets'
/// labels beneath.
fn line_chart(
    flow: &mut Flow<'_>,
    height: u16,
    series: &[(Vec<Option<f64>>, Style)],
    (lo, hi): (f64, f64),
    (top, bottom): (String, String),
    labels: &[String],
) {
    let theme = flow.theme;
    let area = flow.take(height);
    let gutter = top.chars().count().max(bottom.chars().count()) as u16 + 2;
    let plot = Rect {
        x: area.x + gutter,
        width: area.width.saturating_sub(gutter + 1),
        ..area
    };
    if plot.height == 0 || plot.width == 0 {
        return;
    }
    let muted = theme.muted();
    let at = |mark: &str, y: u16| {
        let w = mark.chars().count() as u16;
        (area.x + gutter.saturating_sub(w + 1), y)
    };
    let (x, y) = at(&top, plot.y);
    flow.buf.set_string(x, y, &top, muted);
    let (x, y) = at(&bottom, plot.bottom() - 1);
    flow.buf.set_string(x, y, &bottom, muted);
    let n = labels.len().max(1);
    let x_of = |i: usize| {
        if n > 1 {
            i as f64 / (n - 1) as f64
        } else {
            0.5
        }
    };
    let span = (hi - lo).max(f64::EPSILON);
    let points: Vec<Vec<(f64, f64)>> = series
        .iter()
        .map(|(values, _)| {
            values
                .iter()
                .enumerate()
                .filter_map(|(i, v)| v.map(|v| (x_of(i), (v - lo) / span)))
                .collect()
        })
        .collect();
    let lines: Vec<(&[(f64, f64)], Style)> = points
        .iter()
        .zip(series)
        .map(|(points, (_, style))| (points.as_slice(), *style))
        .collect();
    braille_lines(flow.buf, plot, &lines);
    // Each label under its point, as many as fit apart.
    let mut axis = vec![' '; plot.width as usize];
    let mut free = 0;
    for (i, label) in labels.iter().enumerate() {
        let w = label.chars().count();
        let centre = (x_of(i) * f64::from(plot.width - 1)).round() as usize;
        let from = centre
            .saturating_sub(w / 2)
            .min(axis.len().saturating_sub(w));
        if from < free || from + w > axis.len() {
            continue;
        }
        for (j, c) in label.chars().enumerate() {
            axis[from + j] = c;
        }
        free = from + w + 1;
    }
    let axis: String = axis.into_iter().collect();
    flow.line(Line::from(vec![
        Span::raw(" ".repeat(gutter as usize)),
        Span::styled(axis.trim_end().to_owned(), muted),
    ]));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_month_at_this_pace_averages_the_last_whole_days() {
        let mut history: History = super::super::tests::fixture("usage.history.ok");
        assert_eq!(
            month_pace(&history),
            ("—".into(), "needs a full day".into())
        );
        // Days of $20, $30, $40 and today: today is left out.
        let n = history.buckets.len();
        for (bucket, cost) in history.buckets[n - 4..]
            .iter_mut()
            .zip([20.0, 30.0, 40.0, 5.0])
        {
            bucket.cost = cost;
            bucket.requests = 1;
        }
        assert_eq!(
            month_pace(&history),
            ("$900.00".into(), "based on 3 days".into())
        );
        // A full week reads the same on 7 days (six whole days besides
        // today) as on 30 (a seventh before them, left out on both).
        let day = |cost: f64| HistoryBucket {
            cost,
            requests: 1,
            ..history.buckets[0].clone()
        };
        let mut month = history.clone();
        month.range = HistoryRange::Month;
        month.buckets = [999.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 5.0]
            .map(day)
            .to_vec();
        let mut week = month.clone();
        week.range = HistoryRange::Week;
        week.buckets.remove(0);
        assert_eq!(
            month_pace(&month),
            ("$1,050".into(), "based on 6 days".into())
        );
        assert_eq!(month_pace(&week), month_pace(&month));
        // A request older than the 7-day range, then idle days: 30 days
        // reads as 7 do.
        let mut sparse = week.clone();
        sparse.range = HistoryRange::Month;
        for (bucket, cost) in sparse
            .buckets
            .iter_mut()
            .zip([0.0, 0.0, 0.0, 20.0, 30.0, 40.0])
        {
            bucket.cost = cost;
            bucket.requests = u64::from(cost > 0.0);
        }
        let short = sparse.clone();
        sparse.buckets.insert(0, day(999.0));
        assert_eq!(month_pace(&sparse), month_pace(&short));
        assert_eq!(
            month_pace(&sparse),
            ("$900.00".into(), "based on 3 days".into())
        );
        history.range = HistoryRange::Today;
        history.buckets.truncate(2);
        assert_eq!(
            month_pace(&history),
            ("—".into(), "after a few hours of today".into())
        );
    }

    #[test]
    fn the_grid_levels_hours_by_rank_and_says_when_the_work_falls() {
        assert_eq!(
            levels(&[vec![0, 1, 2, 3, 4, 100]]),
            vec![vec![0, 1, 2, 3, 4, 4]]
        );
        assert_eq!(levels(&[vec![5, 5, 5, 0]]), vec![vec![4, 4, 4, 0]]);
        assert_eq!(
            levels(&[vec![1, 1, 1, 1, 1, 1, 1, 1, 1, 25]]),
            vec![vec![2, 2, 2, 2, 2, 2, 2, 2, 2, 4]]
        );
        let week: Vec<Vec<u64>> = (0..7)
            .map(|day| {
                (0..24)
                    .map(|hour| match (day, hour) {
                        (1, 20) => 9,
                        (5, 3) => 1,
                        _ => 0,
                    })
                    .collect()
            })
            .collect();
        assert_eq!(
            rhythm(&week, Clock::H24),
            vec![
                ("Busiest hour", "Tue 20:00".into(), "9 requests".into()),
                ("Busiest day", "Tuesday".into(), "90% of requests".into()),
                ("Most active", "Evenings".into(), "90% of requests".into()),
                ("Weekend share", "10%".into(), "1 request".into()),
            ]
        );
        assert_eq!(rhythm(&week, Clock::H12)[0].1, "Tue 8 PM");
        assert!(rhythm(&[vec![0, 0]], Clock::H24).is_empty());
    }

    #[test]
    fn the_daemons_hours_read_on_this_clock() {
        // A daemon on UTC, read from New York in winter: five hours back.
        assert_eq!(hour_here(15, -300, Clock::H12), "10 AM");
        assert_eq!(hour_here(2, -300, Clock::H24), "21:00");
        // India is half an hour off the hour.
        assert_eq!(hour_here(9, 330, Clock::H12), "2:30 PM");
        let mut week = vec![vec![0; 24]; 7];
        week[0][2] = 4; // Monday 02:00 UTC is Sunday 21:00 in New York.
        week[6][23] = 1; // Sunday 23:00 is Monday 04:00 in Tokyo.
        let ny = activity_here(&week, -300);
        assert_eq!(ny[6][21], 4);
        assert_eq!(ny.iter().flatten().sum::<u64>(), 5);
        assert_eq!(activity_here(&week, 9 * 60)[0][8], 1);
        assert_eq!(activity_here(&week, 0), week);
    }

    #[test]
    fn models_and_agents_take_the_provider_they_belong_to() {
        let providers = [Provider::Claude, Provider::Codex, Provider::Grok];
        assert_eq!(
            model_provider(&providers, "claude-opus-5-5"),
            Some(Provider::Claude)
        );
        assert_eq!(
            model_provider(&[Provider::Anthropic], "claude-opus-5-5"),
            Some(Provider::Anthropic)
        );
        assert_eq!(
            model_provider(&providers, "gpt-6.1-sol"),
            Some(Provider::Codex)
        );
        assert_eq!(
            model_provider(&[Provider::Claude, Provider::Anthropic], "claude-opus-5-5"),
            None
        );
        assert_eq!(
            model_provider(&[Provider::Compat, Provider::Codex], "gpt-6"),
            None
        );
        assert_eq!(model_provider(&providers, "unknown"), None);
        assert_eq!(agent_provider("Grok Build"), Some(Provider::Grok));
        assert_eq!(agent_provider("Other"), None);
    }
}
