//! A provider's page: its accounts read as one pool, each account with its
//! windows, what they have served, and how its requests went over the
//! last day, and where the pool is heading at the pace it fills.

use ratatui::layout::{Constraint, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Row, Sparkline, SparklineBar, Table, Widget};
use slopmax_client::api::ledger::{History, HistoryRange};
use slopmax_client::api::pools::{AccountDetail, Point, PoolDetail, Trend};
use slopmax_client::api::report::{
    AccountView, Condition, Note, PoolView, Report, Window, tone_of_use,
};
use slopmax_client::api::{Provider, Span as WindowSpan, Tone};

use super::widgets::{
    BarRow, Flow, TWO_COLUMNS, axis_labels, bar_list, braille_lines, column_chart, dot, remaining,
    wrap_hard,
};
use super::{credits, usage};
use crate::app::{App, Hit, held_resets, serving};
use crate::format::{self, Now};

/// Every kind of window the accounts report: those over every request
/// first, shortest first, then those on one model.
pub fn slots(accounts: &[&AccountView]) -> Vec<(WindowSpan, Option<String>)> {
    let mut found: Vec<(WindowSpan, Option<String>)> = Vec::new();
    for account in accounts {
        for window in &account.windows {
            let slot = (window.span, window.model.clone());
            if !found.contains(&slot) {
                found.push(slot);
            }
        }
    }
    found.sort_by(|a, b| (a.1.is_some(), a.0, &a.1).cmp(&(b.1.is_some(), b.0, &b.1)));
    found
}

fn holds(window: &Window, slot: &(WindowSpan, Option<String>)) -> bool {
    window.span == slot.0 && window.model == slot.1
}

/// Read exactly what agents see. Re-averaging display rows would count
/// signed-out accounts, miss plan weights and ignore provider-wide blocks.
pub fn pool_window(
    report: &Report,
    provider: Provider,
    span: WindowSpan,
    model: Option<&str>,
) -> Option<Window> {
    let matches = |w: &&Window| w.span == span && w.model.as_deref() == model;
    if let Some(pool) = report.pools.iter().find(|p| p.provider == provider) {
        return match model {
            None => pool.window(span).map(|w| w.as_window()),
            Some(_) => pool.scoped.iter().find(matches).cloned(),
        };
    }
    let mut accounts = report.accounts.iter().filter(|a| a.provider == provider);
    let only = accounts.next()?;
    if accounts.next().is_some() || !serving(only) {
        return None;
    }
    only.windows.iter().find(matches).cloned()
}

/// Shares can be present but identical, for instance on two Max plans.
pub(super) fn pool_basis(pool: &PoolView) -> &'static str {
    let mut shares = pool.shares.values();
    if shares
        .next()
        .is_some_and(|first| shares.any(|s| s != first))
    {
        "Larger plans count more"
    } else {
        "Each account counts equally"
    }
}

/// A pooled reset is the first account reset. Until a new report arrives
/// it cannot tell us how much the other accounts have left.
pub(super) fn pool_row(flow: &mut Flow<'_>, provider: Provider, window: &Window, now: &Now) {
    let theme = flow.theme;
    let title = format::window_title(provider, window.span, window.model.as_deref());
    if window.resets_at.is_some_and(|at| at <= now.at) {
        flow.wrapped(&format!("{title} · Awaiting update"), theme.muted(), 2);
        return;
    }
    let reset = window.upcoming_reset(now.at).map(|at| {
        let wait = now.countdown(at);
        match pool_detail_width(flow.width) {
            0 => format!("Reset {wait}"),
            12 => format!("↻ {wait:>6}"),
            _ => format!("↻ {wait:>6}   {}", now.clock(at)),
        }
    });
    pool_meter(flow, &title, window.used, reset);
}

pub(super) fn pool_indent(width: u16) -> u16 {
    match width {
        88.. => 18,
        42.. => 17,
        _ => 11,
    }
}

/// The last column holds a countdown and, when space permits, the local time.
pub(super) fn pool_detail_width(width: u16) -> usize {
    match width {
        64.. => 24,
        46.. => 12,
        _ => 0,
    }
}

/// Shared geometry for time windows and prepaid grants. Only time windows reset.
pub(super) fn pool_meter(flow: &mut Flow<'_>, title: &str, used: f64, detail: Option<String>) {
    let theme = flow.theme;
    let width = flow.width as usize;
    let name = pool_indent(flow.width) as usize;
    let detail_width = pool_detail_width(flow.width);
    let gutter = if detail_width > 0 {
        detail_width + 2
    } else {
        0
    };
    let long = Line::from(title).width() + 3 > name;
    if long {
        flow.wrapped(title, theme.muted(), 2);
    }
    let mut line = vec![Span::styled(
        format!("  {:<w$}", if long { "" } else { title }, w = name - 2),
        theme.muted(),
    )];
    let bar = width.saturating_sub(name + 10 + gutter);
    line.extend(remaining(theme, used, bar as u16, false));
    let left = format::quota_left(used);
    line.push(Span::styled(
        format!(" {left:>4} left"),
        theme.strong().patch(theme.tone(tone_of_use(used))),
    ));
    let mut row = Line::from(line);
    if let Some(text) = detail {
        if row.width() + Line::from(text.as_str()).width() + 2 > width {
            flow.line(row);
            flow.wrapped(&text, theme.muted(), 2);
            return;
        }
        row.spans
            .push(Span::styled(format!("  {text}"), theme.muted()));
    }
    flow.line(row);
}

/// Where a new session would go and why, with the selected account for
/// its credit details. Warn when no account can take a new session.
pub fn next_line<'a>(
    report: &'a Report,
    provider: Provider,
    now: &Now,
) -> (String, Tone, Option<&'a AccountView>) {
    let accounts: Vec<&AccountView> = report
        .accounts
        .iter()
        .filter(|a| a.provider == provider)
        .collect();
    if let Some(next) = report.next_for(provider) {
        let account = accounts.iter().copied().find(|a| a.id == next.account);
        let name = account.map_or(next.account.as_str(), |a| a.name.as_str());
        return (
            format!("→ Next session   {name} · {}", next.why),
            Tone::Muted,
            account,
        );
    }
    // A limit that has passed holds nothing back.
    let back = accounts
        .iter()
        .filter(|a| !a.disabled)
        .filter_map(|a| match a.condition.at(now.at) {
            Condition::Limited { until } => Some((until, a.name.as_str())),
            _ => None,
        })
        .min_by_key(|(until, _)| *until);
    match back {
        Some((until, name)) => (
            format!(
                "No new sessions until {} · {name} returns first",
                now.clock(until)
            ),
            Tone::Warn,
            None,
        ),
        None => ("No available accounts".into(), Tone::Warn, None),
    }
}

pub fn draw(app: &App, provider: Provider, flow: &mut Flow<'_>, now: &Now) {
    let theme = flow.theme;
    let Some(report) = &app.data.report else {
        flow.line(Line::from(Span::styled(
            "Looking for slopmax…",
            theme.muted(),
        )));
        return;
    };
    let accounts = app.accounts();
    let readings = app.data.pool(provider);
    let pool = readings.and_then(|s| s.value.as_ref());
    let subscription = provider.is_subscription();
    let windows = slots(&accounts);
    // Fold a lone account's reset and pace into the summary. Keep both
    // readings when a proxy block makes the pool differ from that account.
    let totals: Vec<_> = windows
        .iter()
        .filter_map(|(span, model)| pool_window(report, provider, *span, model.as_deref()))
        .collect();
    let single = accounts.len() == 1;
    let folded = subscription
        && single
        && !totals.is_empty()
        && totals.len() == accounts[0].windows.len()
        && totals
            .iter()
            .all(|w| accounts[0].windows.contains(w) && w.resets_at.is_none_or(|at| at > now.at));
    if subscription && !totals.is_empty() {
        summary(flow, &totals, &accounts, report, provider, now, folded);
    }
    if subscription && !single && credits::pool(flow, &accounts) {
        flow.gap();
    }
    let pinned = accounts.iter().any(|a| a.pinned);
    let trailing = pinned.then(|| {
        Line::from(vec![
            Span::styled("a", theme.strong()),
            Span::styled("  Auto routing", theme.muted()),
        ])
    });
    flow.section(
        if !subscription {
            "Keys"
        } else if single {
            "Account"
        } else {
            "Accounts"
        },
        trailing,
    );
    if subscription && report.next_for(provider).is_none() && accounts.len() > 1 {
        let (text, tone, _) = next_line(report, provider, now);
        flow.wrapped(&text, theme.tone(tone), 2);
        flow.gap();
    }
    for (i, account) in accounts.iter().enumerate() {
        let top = flow.y;
        let selected = i == app.cursor;
        identity(flow, account, report, selected, now, single);
        if flow.width >= 88 && !folded {
            flow.gap();
        }
        if subscription {
            if !folded {
                allowances(flow, account, &windows, now);
            }
            account_extras(flow, account, report, now, folded);
        } else {
            endpoint(flow, account);
        }
        if let Condition::SignInNeeded { error } = &account.condition {
            flow.wrapped(error, theme.tone(Tone::Bad), 2);
        }
        for note in &account.notes {
            if let Note::LastError { text } = note {
                flow.wrapped(&format!("Last error · {text}"), theme.tone(Tone::Warn), 2);
            }
        }
        flow.hit(
            Rect::new(flow.x, top, flow.width, flow.y - top),
            Hit::Row(i),
        );
        flow.gap();
    }
    // The two charts share a scale for quota, but each has its own horizon.
    if subscription && let Some(pool) = pool.filter(|p| !p.trends.is_empty()) {
        flow.section(
            "Forecast",
            Some(Line::from(Span::styled(
                "Quota left at recent pace",
                theme.muted(),
            ))),
        );
        let n = if flow.width >= TWO_COLUMNS && pool.trends.len() > 1 {
            2
        } else {
            1
        };
        let widths = flow.even(n, 5);
        for trends in pool.trends.chunks(n as usize) {
            flow.columns(&widths[..trends.len()], 5, |i, col| {
                forecast(col, &trends[i], report, now, single);
            });
            flow.gap();
        }
    } else if subscription {
        let (message, style) = if let Some(error) = readings.and_then(|s| s.error.as_deref()) {
            (
                format!("Could not load forecast · {error}"),
                theme.tone(Tone::Warn),
            )
        } else if readings.is_some_and(|s| s.loading) {
            ("Loading forecast…".to_owned(), theme.muted())
        } else {
            ("Waiting for quota readings".to_owned(), theme.muted())
        };
        flow.section("Forecast", None);
        flow.wrapped(&message, style, 0);
        flow.gap();
    }
    let month = app.data.history(HistoryRange::Month);
    if let Some(account) = app.selected_account() {
        activity(flow, account, pool, now);
    }
    if subscription {
        if let Some(history) = &month.value {
            month_activity(flow, provider, history);
        } else if month.error.is_some() || month.loading {
            flow.gap();
            flow.section("Last 30 days", None);
            flow.wrapped(
                if month.loading {
                    "Loading usage…"
                } else {
                    "Could not load usage"
                },
                theme.muted(),
                0,
            );
        }
    }
}

/// Totals have their own scale, above the individual resets. Never turn
/// a past pooled reset into an invented full allowance.
fn summary(
    flow: &mut Flow<'_>,
    totals: &[Window],
    accounts: &[&AccountView],
    report: &Report,
    provider: Provider,
    now: &Now,
    folded: bool,
) {
    let theme = flow.theme;
    let working = accounts.iter().filter(|a| serving(a)).count();
    let held = accounts
        .iter()
        .filter(|a| {
            serving(a)
                && matches!(
                    a.condition.at(now.at),
                    Condition::Limited { .. } | Condition::Throttled { .. }
                )
        })
        .count();
    let mut basis = Vec::new();
    if working > 1
        && let Some(pool) = report.pools.iter().find(|p| p.provider == provider)
    {
        basis.push(pool_basis(pool).to_owned());
    }
    if working < accounts.len() {
        basis.push(format!("{working} of {} included", accounts.len()));
    }
    if held > 0 && !folded {
        basis.push(format!("Includes {held} limited"));
    }
    flow.section(
        if folded { "Quota" } else { "Combined quota" },
        Some(Line::from(Span::styled(basis.join(" · "), theme.muted()))),
    );
    let gap = if flow.width >= 88 { 5 } else { 3 };
    let across = ((flow.width + gap) / (22 + gap)).clamp(1, 3) as usize;
    let credit = folded.then(|| credits::reading(accounts[0])).flatten();
    let count = totals.len() + usize::from(credit.is_some());
    for start in (0..count).step_by(across) {
        let widths = flow.even(across.min(count - start) as u16, gap);
        flow.columns(&widths, gap, |i, col| {
            let Some(window) = totals.get(start + i) else {
                if let Some(c) = credit {
                    credits::tile(col, accounts[0], c, report, now);
                }
                return;
            };
            let title = format::window_title(provider, window.span, window.model.as_deref());
            col.wrapped(&title, theme.strong(), 0);
            if window.resets_at.is_some_and(|at| at <= now.at) {
                col.line(Line::from(Span::styled("Awaiting update", theme.muted())));
                return;
            }
            let left = format::quota_left(window.used);
            col.line(Line::from(Span::styled(
                format!("{left} left"),
                theme.strong().patch(theme.tone(tone_of_use(window.used))),
            )));
            col.line(Line::from(remaining(theme, window.used, col.width, false)));
            if folded && let Some(at) = window.upcoming_reset(now.at) {
                col.wrapped(
                    &format!("Reset in {} · {}", now.countdown(at), now.clock(at)),
                    theme.muted(),
                    0,
                );
                if let Some((pace, tone)) = format::pace(window, now) {
                    col.wrapped(&pace, theme.tone(tone), 0);
                }
            }
        });
        flow.gap();
    }
}

/// A trend's figures, and its use as recorded and projected as a chart.
fn forecast(flow: &mut Flow<'_>, trend: &Trend, report: &Report, now: &Now, single: bool) {
    let theme = flow.theme;
    let name = |id: &str| {
        report
            .accounts
            .iter()
            .find(|a| a.id == id)
            .map_or(id.to_owned(), |a| a.name.clone())
    };
    let (outlook, tone) = match (trend.runs_out_at, trend.dry_until) {
        (Some(out), Some(back)) if out <= now.at => {
            (format!("Empty now · back {}", now.clock(back)), Tone::Warn)
        }
        (Some(out), Some(back)) => (
            format!("Empty ~{} · back {}", now.clock(out), now.clock(back)),
            Tone::Warn,
        ),
        (Some(out), None) => (format!("Empty ~{}", now.clock(out)), Tone::Warn),
        _ if trend.burn.is_none() => ("Measuring pace".into(), Tone::Muted),
        _ => (
            trend
                .projected
                .last()
                .map(|p| format!("Lasts to {}", now.clock(p.at)))
                .unwrap_or_default(),
            Tone::Good,
        ),
    };
    let title = format!(
        "{}   {} left",
        format::span_title(trend.span),
        format::quota_left(trend.used)
    );
    let heading = Line::from(Span::styled(title, theme.strong()));
    if heading.width() + outlook.len() + 2 > flow.width as usize {
        flow.line(heading);
        flow.wrapped(&outlook, theme.tone(tone), 0);
    } else {
        flow.split_line(heading, Line::from(Span::styled(outlook, theme.tone(tone))));
    }
    let mut rates = Vec::new();
    if let Some(burn) = trend.burn {
        rates.push(format!("Recent {}", format::rate(burn)));
    }
    if let Some(sustainable) = trend.sustainable {
        rates.push(format!("Sustainable {}", format::rate(sustainable)));
    }
    if !rates.is_empty() {
        flow.wrapped(&rates.join(" · "), theme.muted(), 0);
    }
    if trend.burn.is_some() || trend.recorded.len() >= 2 {
        projection(flow, trend, now);
    }
    if !single && let Some(first) = &trend.first_out {
        flow.wrapped(
            &format!(
                "First empty ~{} · {}",
                now.clock(first.at),
                name(&first.account)
            ),
            theme.tone(Tone::Warn),
            0,
        );
    }
    if !trend.resets.is_empty() {
        flow.gap();
        flow.line(Line::from(Span::styled("Upcoming resets", theme.muted())));
        for reset in &trend.resets {
            let at = now.clock(reset.at);
            let account = name(&reset.account);
            let points = format!("+{:.0} pts", reset.gives_back);
            if flow.width >= 34 {
                let space = (flow.width as usize).saturating_sub(16 + points.len());
                flow.split_line(
                    Line::from(vec![
                        Span::styled(format!("{at:<14}"), theme.muted()),
                        Span::raw(format::fit_name(&account, space)),
                    ]),
                    Line::from(Span::styled(points, theme.accent())),
                );
            } else {
                flow.wrapped(&format!("{at} · {account} · {points}"), theme.muted(), 0);
            }
        }
    }
}

/// The chart rises as resets restore quota, like the meters above it.
fn projection(flow: &mut Flow<'_>, trend: &Trend, now: &Now) {
    let theme = flow.theme;
    let chart_w = flow.width.saturating_sub(8);
    let area = flow.take(if flow.width >= TWO_COLUMNS { 6 } else { 4 });
    let area = Rect {
        x: area.x + 6,
        width: chart_w.min(area.width.saturating_sub(6)),
        ..area
    };
    // Past the canvas's end there is nothing to draw on.
    if area.height == 0 || area.width == 0 {
        flow.gap();
        return;
    }
    flow.buf
        .set_string(area.x - 6, area.y, "100%", theme.muted());
    flow.buf
        .set_string(area.x - 6, area.bottom() - 1, "  0%", theme.muted());
    let (from, to) = {
        let first = trend
            .recorded
            .first()
            .or(trend.projected.first())
            .map(|p| p.at);
        let last = trend
            .projected
            .last()
            .or(trend.recorded.last())
            .map(|p| p.at);
        (first, last)
    };
    let points = |list: &[Point], offset: usize, all: usize| -> Vec<(f64, f64)> {
        list.iter()
            .enumerate()
            .map(|(i, p)| {
                let x = match (from, to) {
                    (Some(a), Some(b)) if b > a => {
                        p.at.duration_since(a).as_secs() as f64
                            / b.duration_since(a).as_secs() as f64
                    }
                    _ => (i + offset) as f64 / all.saturating_sub(1).max(1) as f64,
                };
                (x, (1.0 - p.used / 100.0).clamp(0.0, 1.0))
            })
            .collect()
    };
    let all = trend.recorded.len() + trend.projected.len();
    let recorded = points(&trend.recorded, 0, all);
    let projected = points(
        &trend.projected,
        trend.recorded.len().saturating_sub(1),
        all,
    );
    // Where the pool runs dry, along the baseline.
    for x in area.x..area.right() {
        flow.buf[(x, area.bottom() - 1)]
            .set_symbol("┈")
            .set_style(theme.rule());
    }
    braille_lines(
        flow.buf,
        area,
        &[
            (projected.as_slice(), theme.accent()),
            (recorded.as_slice(), theme.ink()),
        ],
    );
    if let Some(last) = trend.projected.last() {
        let now_pos = recorded.last().map_or(0.0, |(x, _)| *x);
        let stamp = now.clock(last.at);
        let before = ((f64::from(area.width - 1) * now_pos).round() as usize)
            .min((area.width as usize).saturating_sub(stamp.len() + 5));
        let gap = (area.width as usize).saturating_sub(before + 3 + stamp.len());
        flow.line(Line::from(vec![
            Span::styled(format!("{}Now", " ".repeat(6 + before)), theme.accent()),
            Span::styled(format!("{}{stamp}", " ".repeat(gap)), theme.muted()),
        ]));
    }
}

/// Account identity stays in the same place as selection moves. Secondary
/// information never changes the height of the selected row.
fn identity(
    flow: &mut Flow<'_>,
    account: &AccountView,
    report: &Report,
    selected: bool,
    now: &Now,
    single: bool,
) {
    let theme = flow.theme;
    let condition = account.condition.at(now.at);
    let status = match &condition {
        Condition::Ready => "Ready".to_owned(),
        Condition::Active { sessions } => format::count(*sessions, "session"),
        Condition::Limited { until } => format!("Limited · back in {}", now.countdown(*until)),
        Condition::Throttled { until: Some(at) } => {
            format!("On hold · back in {}", now.countdown(*at))
        }
        Condition::Throttled { until: None } => "On hold".to_owned(),
        Condition::Disabled => "Off".to_owned(),
        Condition::SignInNeeded { .. } => "Sign in again".to_owned(),
    };
    let mut status = Line::from(vec![
        dot(theme, condition.tone()),
        Span::styled(
            format!(" {status}  "),
            if condition.tone() == Tone::Good {
                theme.ink()
            } else {
                theme.tone(condition.tone())
            },
        ),
    ]);
    let style = if selected {
        theme.strong().patch(theme.accent())
    } else if !serving(account) {
        theme.muted()
    } else {
        theme.strong()
    };
    let top = flow.y;
    let marker = Span::styled(if selected { "▌ " } else { "  " }, theme.accent());
    let mut title = Line::from(vec![marker.clone(), Span::styled(&account.name, style)]);
    let mut badges = Line::default();
    if let Some(plan) = &account.plan {
        badges.spans.push(Span::styled(
            format!("   {}", format::title_case(plan)),
            theme.muted(),
        ));
    }
    if let Some(share) = report
        .pools
        .iter()
        .find(|p| p.provider == account.provider && p.accounts > 1)
        .and_then(|p| p.shares.get(&account.id))
    {
        badges.spans.push(Span::styled(
            format!(" · {} of pool", format::percent(share * 100.0)),
            theme.muted(),
        ));
    }
    if account.pinned && !account.disabled {
        badges.spans.push(Span::styled("   Pinned", theme.accent()));
    }
    let width = flow.width as usize;
    let mut notes = Vec::new();
    if let Some(next) = report
        .next_for(account.provider)
        .filter(|n| n.account == account.id)
    {
        badges
            .spans
            .push(Span::styled("   → Next session", theme.accent()));
        if !single {
            let reason = format!(" · {}", next.why);
            if title.width()
                + badges.width()
                + status.width()
                + Line::from(reason.as_str()).width()
                + 3
                <= width
            {
                badges.spans.push(Span::styled(reason, theme.muted()));
            } else {
                notes.push(next.why.clone());
            }
        }
    }
    if let Some(at) = account.last_used {
        let age = format!("Used {}", now.ago(at));
        if title.width() + badges.width() + status.width() + age.len() + 6 <= width {
            status
                .spans
                .insert(0, Span::styled(format!("{age}   "), theme.muted()));
        } else {
            notes.push(age);
        }
    }
    if let Some(tool) = &account.follows {
        notes.push(format!("follows {tool}"));
    }
    for note in &account.notes {
        if let Note::Priority { .. } = note {
            notes.push(note.describe());
        }
    }
    if title.width() + badges.width() + status.width() + 2 <= width {
        title.spans.extend(badges.spans);
        flow.split_line(title, status);
    } else {
        for (i, part) in wrap_hard(&account.name, width.saturating_sub(2))
            .into_iter()
            .enumerate()
        {
            flow.line(Line::from(vec![
                if i == 0 {
                    marker.clone()
                } else {
                    Span::raw("  ")
                },
                Span::styled(part, style),
            ]));
        }
        if badges.width() + status.width() < width {
            flow.split_line(badges, status);
        } else {
            flow.wrapped(badges.to_string().trim(), theme.ink(), 2);
            flow.wrapped(&status.to_string(), theme.tone(condition.tone()), 2);
        }
    }
    if !notes.is_empty() {
        flow.wrapped(&notes.join(" · "), theme.muted(), 2);
    }
    if top < flow.buf.area.bottom() {
        flow.buf.set_style(
            Rect::new(flow.x, top, flow.width, 1),
            if selected {
                theme.raised()
            } else {
                theme.surface()
            },
        );
    }
}

fn account_extras(
    flow: &mut Flow<'_>,
    account: &AccountView,
    report: &Report,
    now: &Now,
    folded: bool,
) {
    let theme = flow.theme;
    if !folded {
        credits::account(flow, account, report, now);
    }
    let held = held_resets(account, now.at);
    if held > 0 {
        let expiry = account
            .unexpired_resets(now.at)
            .filter_map(|r| r.expires_at)
            .min()
            .map(|at| format!(" · next expires in {}", now.countdown(at)))
            .unwrap_or_default();
        flow.wrapped(
            &format!("{}{expiry}", format::count(held, "limit reset")),
            theme.muted(),
            2,
        );
    }
}

fn endpoint(flow: &mut Flow<'_>, account: &AccountView) {
    if let Some(url) = &account.endpoint {
        for part in wrap_hard(url, flow.width.saturating_sub(4) as usize) {
            flow.line(Line::from(Span::styled(
                format!("    {part}"),
                flow.theme.muted(),
            )));
        }
    }
    let models = if account.models.is_empty() {
        "Any model".to_owned()
    } else {
        account.models.join(", ")
    };
    flow.wrapped(&format!("Per token · {models}"), flow.theme.muted(), 4);
}

/// The columns compare the same units down every row. Use the spare width
/// for meters. Keep exact numbers and reset times when there isn't room.
fn allowances(
    flow: &mut Flow<'_>,
    account: &AccountView,
    slots: &[(WindowSpan, Option<String>)],
    now: &Now,
) {
    let theme = flow.theme;
    let width = flow.width;
    let windows: Vec<_> = slots
        .iter()
        .filter_map(|s| account.windows.iter().find(|w| holds(w, s)))
        .collect();
    if windows.is_empty() {
        flow.wrapped("No usage read yet", theme.muted(), 2);
        return;
    }
    let name_width = slots
        .iter()
        .map(|(span, model)| {
            Line::from(format::window_title(
                account.provider,
                *span,
                model.as_deref(),
            ))
            .width()
        })
        .max()
        .unwrap_or_default()
        .clamp(14, 22) as u16;
    let gap = if width >= 105 {
        3
    } else if width >= 76 {
        2
    } else {
        1
    };
    let fixed = name_width + 4 + 8 + 12 + 22 + 2 + 4 * gap;
    let meter = width.saturating_sub(fixed + gap);
    let bars = meter >= 9;
    let mut constraints = vec![Constraint::Length(name_width)];
    let mut labels = vec![Cell::from("Window")];
    if bars {
        constraints.push(Constraint::Length(meter));
        labels.push(Cell::from(""));
    }
    constraints.extend([4, 8, 12, 22].map(Constraint::Length));
    labels.extend(["Left", "Reset in"].map(|s| Cell::from(Line::from(s).right_aligned())));
    labels.extend([Cell::from("Local time"), Cell::from("Pace")]);
    let mut rows = Vec::new();
    for w in windows {
        let name = format::window_title(account.provider, w.span, w.model.as_deref());
        let used = w.used_at(now.at);
        let left = format::quota_left(used);
        let reset = w.upcoming_reset(now.at);
        let countdown = reset
            .map(|at| now.countdown(at))
            .unwrap_or_else(|| "—".into());
        let at = reset.map(|at| now.clock(at)).unwrap_or_else(|| "—".into());
        let (pace, tone) = format::pace(w, now).unwrap_or_else(|| ("—".into(), Tone::Muted));
        let faded = !serving(account)
            || (matches!(
                account.condition.at(now.at),
                Condition::Limited { .. } | Condition::Throttled { .. }
            ) && used < 100.0);
        let style = if faded {
            theme.muted()
        } else {
            theme.strong().patch(theme.tone(tone_of_use(used)))
        };
        if width < fixed {
            flow.wrapped(&format!("{name}   {left} left"), style, 2);
            if reset.is_some() {
                let pace = if pace == "—" {
                    String::new()
                } else {
                    format!(" · {pace}")
                };
                flow.wrapped(
                    &format!("Reset {countdown} · {at}{pace}"),
                    theme.tone(tone),
                    4,
                );
            }
            continue;
        }
        let lines = wrap_hard(&name, name_width as usize);
        let height = lines.len() as u16;
        let mut cells = vec![Cell::from(lines.join("\n"))];
        if bars {
            cells.push(Cell::from(Line::from(remaining(theme, used, meter, faded))));
        }
        cells.extend([
            Cell::from(Line::from(left).right_aligned()).style(style),
            Cell::from(Line::from(countdown).right_aligned()),
            Cell::from(at).style(theme.muted()),
            Cell::from(pace).style(theme.tone(tone)),
        ]);
        rows.push((Row::new(cells).height(height), height));
    }
    if !rows.is_empty() {
        let height = 1 + rows.iter().map(|(_, h)| h).sum::<u16>();
        let area = flow.take(height);
        let table = Table::new(rows.into_iter().map(|(row, _)| row), constraints)
            .column_spacing(gap)
            .header(Row::new(labels).style(theme.muted()));
        table.render(
            Rect::new(
                area.x + 2,
                area.y,
                area.width.saturating_sub(2),
                area.height,
            ),
            flow.buf,
        );
    }
}

/// Keep the latest day and current-window totals next to each other, with
/// the selected account named even when its row has scrolled off screen.
fn activity(flow: &mut Flow<'_>, account: &AccountView, pool: Option<&PoolDetail>, now: &Now) {
    let theme = flow.theme;
    let detail = pool.and_then(|p| p.accounts.iter().find(|d| d.id == account.id));
    let mut values = Vec::new();
    if let Some(detail) = detail {
        for s in &detail.windows {
            if s.requests == 0
                || !account.windows.iter().any(|w| {
                    w.model.is_none()
                        && w.span == s.span
                        && w.upcoming_reset(now.at) == Some(s.resets_at)
                })
            {
                continue;
            }
            let cost = if s.cost == 0.0 && s.tokens > 0 {
                "Unpriced".into()
            } else {
                format::dollars(s.cost)
            };
            let rate = s
                .per_percent
                .filter(|_| s.span != WindowSpan::Month && s.cost > 0.0)
                .map(format::dollars)
                .unwrap_or_else(|| "—".into());
            values.push([
                format::span_title(s.span).to_owned(),
                format::grouped(s.requests),
                format::compact(s.tokens),
                cost,
                rate,
            ]);
        }
    }
    if let Some((requests, tokens)) = account.notes.iter().find_map(|note| match note {
        Note::Served { requests, tokens } => Some((*requests, *tokens)),
        _ => None,
    }) {
        values.push([
            "All time".into(),
            format::grouped(requests),
            format::compact(tokens),
            "—".into(),
            "—".into(),
        ]);
    }
    let health = detail.filter(|d| !d.health.is_empty()).zip(pool);
    if values.is_empty() && health.is_none() {
        return;
    }
    flow.section(
        "Activity",
        Some(Line::from(Span::styled(
            format::fit_name(&account.name, flow.width.saturating_sub(12) as usize),
            theme.accent(),
        ))),
    );
    let wide = flow.width >= 105 && !values.is_empty() && health.is_some();
    let widths = if wide {
        vec![flow.width - 48, 43]
    } else {
        vec![flow.width]
    };
    flow.columns(&widths, 5, |i, col| {
        if i == 0 && !values.is_empty() {
            let headings = ["Observed", "Requests", "Tokens", "API value", "Per 1%"];
            let sizes = std::array::from_fn::<_, 5, _>(|i| {
                values
                    .iter()
                    .map(|r| r[i].len())
                    .max()
                    .unwrap_or(0)
                    .max(headings[i].len()) as u16
            });
            if sizes.iter().sum::<u16>() + 8 <= col.width {
                let row = |data: [&str; 5]| {
                    let mut cells = vec![Cell::from(data[0].to_owned())];
                    cells.extend(
                        data[1..]
                            .iter()
                            .map(|v| Cell::from(Line::from((*v).to_owned()).right_aligned())),
                    );
                    Row::new(cells)
                };
                let gap = ((col.width - sizes.iter().sum::<u16>()) / 4).min(6);
                let table = Table::new(
                    values.iter().map(|r| row(r.each_ref().map(String::as_str))),
                    sizes.map(Constraint::Length),
                )
                .column_spacing(gap)
                .header(row(headings).style(theme.muted()));
                let area = col.take(values.len() as u16 + 1);
                table.render(area, col.buf);
            } else {
                for [span, count, tokens, cost, rate] in &values {
                    col.wrapped(
                        &format!("{span} · {count} requests · {tokens} tokens"),
                        theme.ink(),
                        0,
                    );
                    if cost != "—" {
                        col.wrapped(
                            &format!("{cost} API value · {rate} per 1%"),
                            theme.muted(),
                            0,
                        );
                    }
                }
            }
            if !wide {
                col.gap();
            }
        }
        if (i == 1 || !wide)
            && let Some((detail, pool)) = health
        {
            recent(col, detail, pool, now);
        }
    });
}

fn recent(flow: &mut Flow<'_>, detail: &AccountDetail, pool: &PoolDetail, now: &Now) {
    let theme = flow.theme;
    let answered: u64 = detail.health.iter().map(|c| c.answered).sum();
    let failed: u64 = detail.health.iter().map(|c| c.failed).sum();
    flow.wrapped(
        &format!("Last day · {answered} answered · {failed} failed"),
        if failed > 0 {
            theme.tone(Tone::Warn)
        } else {
            theme.muted()
        },
        0,
    );
    if answered + failed == 0 {
        return;
    }
    // Bin all cells, including failures at the beginning of a narrow chart.
    let bins = detail.health.len().min(flow.width as usize);
    let mut counts = vec![(0_u64, 0_u64); bins];
    for (i, cell) in detail.health.iter().enumerate() {
        let bin = &mut counts[i * bins / detail.health.len()];
        bin.0 += cell.answered;
        bin.1 += cell.failed;
    }
    let peak = counts
        .iter()
        .map(|(ok, err)| ok + err)
        .max()
        .unwrap_or(1)
        .max(1);
    let bars = counts.into_iter().map(|(ok, err)| {
        let tone = if err == 0 {
            Tone::Good
        } else if ok == 0 {
            Tone::Bad
        } else {
            Tone::Warn
        };
        SparklineBar::from(((ok + err) * 8).div_ceil(peak)).style(theme.tone(tone))
    });
    let mut area = flow.take(1);
    area.width = bins as u16;
    Sparkline::default()
        .data(bars)
        .max(8)
        .render(area, flow.buf);
    let from = now.clock_back(pool.health_since);
    let gap = bins.saturating_sub(from.len() + 3);
    flow.line(Line::from(Span::styled(
        format!("{from}{}Now", " ".repeat(gap)),
        theme.muted(),
    )));
}

/// The ledger covers the whole provider, including accounts no longer in
/// the roster. Keep this distinct from the selected account's live window.
fn month_activity(flow: &mut Flow<'_>, provider: Provider, history: &History) {
    let theme = flow.theme;
    let Some(index) = history.providers.iter().position(|p| *p == provider) else {
        return;
    };
    let daily: Vec<_> = history
        .buckets
        .iter()
        .map(|b| b.tokens.get(index).copied().unwrap_or_default())
        .collect();
    let total = daily.iter().sum::<f64>();
    if total <= 0. {
        return;
    }
    let mut answered = 0;
    let mut unpriced = 0;
    let mut value = 0.;
    for a in history.accounts.iter().filter(|a| a.provider == provider) {
        answered += a.totals.requests;
        unpriced += a.totals.unpriced;
        value += a.totals.cost;
    }
    let ink = theme.series(index);
    flow.gap();
    flow.section(&format!("{} · Last 30 days", provider.title()), None);
    let mut metrics = vec![("Tokens", format::compact(total as u64))];
    if answered > 0 {
        metrics.push(("Answered", format::grouped(answered)));
        metrics.push(("API value", format::priced(value, unpriced, answered)));
    }
    metrics.push((
        "Active days",
        daily.iter().filter(|n| **n > 0.).count().to_string(),
    ));
    let across = if flow.width >= 66 { 4 } else { 2 };
    for chunk in metrics.chunks(across) {
        let widths = flow.even(chunk.len() as u16, 2);
        flow.columns(&widths, 2, |i, col| {
            col.line(Line::from(Span::styled(chunk[i].0, theme.muted())));
            col.line(Line::from(Span::styled(&chunk[i].1, theme.strong())));
        });
        flow.gap();
    }
    let models: Vec<_> = history
        .models
        .iter()
        .filter(|r| {
            r.provider
                .or_else(|| usage::model_provider(&history.providers, &r.name))
                == Some(provider)
        })
        .filter(|r| usage::tokens(&r.totals) > 0)
        .map(|r| {
            let count = usage::tokens(&r.totals);
            let fraction = count as f64 / total;
            BarRow {
                name: &r.name,
                fraction,
                values: [format::compact(count), format::percent(100. * fraction)],
                provider: None,
                ink,
            }
        })
        .collect();
    let wide = flow.width >= TWO_COLUMNS && !models.is_empty();
    let widths = flow.even(if wide { 2 } else { 1 }, 5);
    flow.columns(&widths, 5, |i, col| {
        if i == 0 {
            let peak = daily.iter().copied().fold(0., f64::max);
            col.split_line(
                Line::from(Span::styled("Daily tokens", theme.strong())),
                Line::from(Span::styled(
                    format!("Peak {}", format::compact(peak as u64)),
                    theme.muted(),
                )),
            );
            let area = col.take(5);
            column_chart(col.buf, area, &daily, |_| ink, true);
            let labels = history
                .buckets
                .iter()
                .map(|b| b.label.clone())
                .collect::<Vec<_>>();
            col.line(Line::from(Span::styled(
                axis_labels(&labels, col.width),
                theme.muted(),
            )));
            if !wide {
                col.gap();
            }
        }
        if !models.is_empty() && (!wide || i == 1) {
            col.split_line(
                Line::from(Span::styled("Models", theme.strong())),
                Line::from(Span::styled("Token share", theme.muted())),
            );
            bar_list(col, &models);
        }
    });
}
