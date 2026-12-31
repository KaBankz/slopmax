//! The requests the proxy answered, newest first, as they come in: what
//! each was, which account took it, what it cost and how long it took.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use slopmax_client::api::Tone;
use slopmax_client::api::ledger::{LedgerRecord, RequestEnd, RequestRow};

use super::widgets::{Flow, tabs};
use crate::app::{App, Hit, OUTCOMES, REQUEST_RANGES, outcome_title, range_title};
use crate::data;
use crate::format::{self, Now, agent_title};
use crate::theme::Theme;

pub fn end_words(end: RequestEnd) -> &'static str {
    match end {
        RequestEnd::UpstreamError => "the provider broke it off",
        RequestEnd::ClientGone => "the agent hung up first",
        RequestEnd::Stalled => "the provider went quiet",
        RequestEnd::Cut => "the proxy stopped while it streamed",
    }
}

/// Column widths of the feed at `width`: time, status, model, account,
/// agent, tokens, cost, time taken.
struct Columns {
    time: usize,
    model: usize,
    account: usize,
    agent: usize,
    first_byte: bool,
}

fn columns(width: u16, detailed: bool, now: &Now) -> Columns {
    let agent = if detailed && width >= 110 { 13 } else { 0 };
    let first_byte = detailed && width >= 96;
    // Room for the longest time and a space: `Wed 14:05` or `Wed 2:05 PM`.
    let time = now.stamp_width() + 1;
    let fixed = 1 + time + 7 + 8 + 9 + 8 + agent + if first_byte { 8 } else { 0 };
    let rest = (width as usize).saturating_sub(fixed).max(16);
    let model = rest * 11 / 20;
    Columns {
        time,
        model,
        account: rest - model,
        agent,
        first_byte,
    }
}

fn pad(text: &str, width: usize) -> String {
    let text = format::fit(text, width.saturating_sub(1));
    let w = Line::from(text.as_str()).width();
    format!("{text}{}", " ".repeat(width.saturating_sub(w)))
}

/// The feed's column titles.
pub(super) fn heading(width: u16, detailed: bool, now: &Now) -> String {
    if !detailed {
        let (time, model, account) = compact_columns(width, now);
        return format!(
            " {:<time$}  {}{}{:>7}{:>8}{:>7}",
            "Time",
            pad("Model", model),
            pad("Account", account),
            "Tokens",
            "Value",
            "Total"
        );
    }
    let c = columns(width, detailed, now);
    let mut out = format!(
        " {:<w$}{:<7}{}{}",
        "Time",
        "Status",
        pad("Model", c.model),
        pad("Account", c.account),
        w = c.time
    );
    if c.agent > 0 {
        out.push_str(&pad("Agent", c.agent));
    }
    out.push_str(&format!("{:>8}{:>9}{:>8}", "Tokens", "Value", "Total"));
    if c.first_byte {
        out.push_str(&format!("{:>8}", "First"));
    }
    out
}

/// Leave room for legible names before adding an account to the summary.
fn compact_columns(width: u16, now: &Now) -> (usize, usize, usize) {
    let time = now.clock.hm_width() + 1;
    let rest = (width as usize).saturating_sub(time + 25);
    let account = if rest >= 38 { rest / 2 } else { 0 };
    (time, rest - account, account)
}

/// One request as a row of the feed.
pub fn feed_row(
    app: &App,
    theme: &Theme,
    row: &RequestRow,
    now: &Now,
    width: u16,
    selected: bool,
    detailed: bool,
) -> Line<'static> {
    let LedgerRecord::Request(r) = &row.record;
    let failed = data::failed(row);
    let (mark, tone) = if failed {
        ("✕", Tone::Bad)
    } else if data::rescued(row) {
        ("↻", Tone::Warn)
    } else {
        ("●", Tone::Good)
    };
    let marker = if selected {
        Span::styled("▌", theme.accent())
    } else {
        Span::raw(" ")
    };
    let model_style = if selected {
        theme.strong()
    } else {
        ratatui::style::Style::new()
    };
    let model = r.model.as_deref().unwrap_or("—");
    let tokens = r.usage.tokens();
    let tokens_text = if tokens == 0 {
        "—".to_owned()
    } else {
        format::compact(tokens)
    };
    let cost = |w: usize| match row.cost {
        Some(cost) => Span::raw(format!("{:>w$}", format::dollars(cost))),
        None if !failed && tokens > 0 => Span::styled(format!("{:>w$}", "…"), theme.muted()),
        None => Span::styled(format!("{:>w$}", "—"), theme.muted()),
    };
    let account = match r.account.as_deref() {
        Some("") | None => "—",
        Some(id) => app.data.account_name(id),
    };
    if !detailed {
        let (time_w, model_w, account_w) = compact_columns(width, now);
        return Line::from(vec![
            marker,
            Span::styled(format!("{:<time_w$}", now.hm(r.at)), theme.muted()),
            Span::styled(mark, theme.tone(tone)),
            Span::raw(" "),
            Span::styled(pad(model, model_w), model_style),
            Span::styled(pad(account, account_w), theme.muted()),
            Span::raw(format!("{tokens_text:>7}")),
            cost(8),
            Span::raw(format!("{:>7}", short_ms(r.ms))),
        ]);
    }
    let c = columns(width, detailed, now);
    let mut spans = vec![
        marker,
        Span::styled(
            format!("{:<w$}", now.stamp(r.at), w = c.time),
            theme.muted(),
        ),
        Span::styled(mark, theme.tone(tone)),
        Span::styled(
            format!(" {:<5}", r.status),
            if failed {
                theme.tone(Tone::Bad)
            } else {
                theme.muted()
            },
        ),
        Span::styled(pad(model, c.model), model_style),
        Span::raw(pad(account, c.account)),
    ];
    if c.agent > 0 {
        spans.push(Span::styled(
            pad(r.agent.map_or("—", agent_title), c.agent),
            theme.muted(),
        ));
    }
    spans.push(Span::raw(format!("{tokens_text:>8}")));
    spans.push(cost(9));
    spans.push(Span::raw(format!("{:>8}", short_ms(r.ms))));
    if c.first_byte {
        let first = r.first_byte_ms.map_or("—".into(), short_ms);
        spans.push(Span::styled(format!("{first:>8}"), theme.muted()));
    }
    Line::from(spans)
}

/// `840ms`, `4.2s`, `1m12s`.
fn short_ms(ms: u64) -> String {
    match ms {
        ms if ms < 1_000 => format!("{ms}ms"),
        ms if ms < 60_000 => format!("{:.1}s", ms as f64 / 1000.0),
        ms => format!("{}m{:02}s", ms / 60_000, ms / 1000 % 60),
    }
}

pub fn draw(app: &App, flow: &mut Flow<'_>, now: &Now) {
    let theme = flow.theme;
    let query = &app.data.query;
    let y = flow.y;
    if y < flow.buf.area.bottom() {
        let ranges: Vec<_> = REQUEST_RANGES
            .iter()
            .map(|r| (*r, range_title(*r)))
            .collect();
        let x = flow.x + 1;
        let end = tabs(flow, x, y, &ranges, query.range, Hit::Range);
        let outcomes: Vec<_> = OUTCOMES.iter().map(|o| (*o, outcome_title(*o))).collect();
        let size = outcomes
            .iter()
            .map(|(_, text)| text.len() as u16 + 3)
            .sum::<u16>()
            - 3;
        let x = flow.x + flow.width.saturating_sub(size);
        if x < end + 3 {
            flow.gap();
        }
        if flow.y < flow.buf.area.bottom() {
            tabs(
                flow,
                if flow.y == y { x } else { flow.x + 1 },
                flow.y,
                &outcomes,
                query.outcome,
                Hit::Outcome,
            );
        }
    }
    flow.gap();
    let filter = if app.filtering {
        Line::from(vec![
            Span::styled(" / ", theme.accent()),
            Span::raw(app.filter.clone()),
            Span::styled("▏", theme.accent()),
        ])
    } else if !app.filter.is_empty() {
        Line::from(vec![
            Span::styled(" / ", theme.muted()),
            Span::styled(app.filter.clone(), theme.accent()),
            Span::styled("  esc clears", theme.muted()),
        ])
    } else {
        Line::default()
    };
    let summary = app.data.requests.value.as_ref().map(|page| {
        let mut parts = Vec::new();
        // The totals are the whole range's; how many of its rows the
        // filter lets through comes first.
        if !app.filter.is_empty() {
            parts.push(format!(
                "{} shown",
                format::grouped(app.feed().len() as u64)
            ));
        }
        parts.push(format::count(page.matched, "request"));
        if page.failed > 0 {
            parts.push(format!("{} failed", format::grouped(page.failed)));
        }
        if page.rescued > 0 {
            parts.push(format!("{} rescued", format::grouped(page.rescued)));
        }
        parts.push(format!("{} tokens", format::compact(page.tokens)));
        parts.push(format::dollars(page.cost));
        Line::from(Span::styled(parts.join(" · "), theme.muted()))
    });
    if let Some(summary) = summary
        && filter.width() + summary.width() + 2 <= flow.width as usize
    {
        flow.split_line(filter, summary);
    } else {
        flow.line(filter);
    }
    flow.gap();
    let slot = &app.data.requests;
    if slot.value.is_none() {
        let text = match &slot.error {
            Some(error) => Span::styled(format!(" {error}"), theme.tone(Tone::Bad)),
            None => Span::styled(" Reading the ledger…", theme.muted()),
        };
        flow.line(Line::from(text));
        return;
    }
    // A page of rows still shows when asking for it again failed: the
    // failure is said above it.
    if let Some(error) = &slot.error {
        flow.line(Line::from(Span::styled(
            format!(" Couldn't read the ledger again: {error}"),
            theme.tone(Tone::Bad),
        )));
        flow.gap();
    }
    let rows = app.feed();
    flow.line(Line::from(Span::styled(
        heading(flow.width, true, now),
        theme.muted(),
    )));
    if rows.is_empty() {
        flow.gap();
        let words = if app.filter.is_empty() {
            " No requests in this range yet"
        } else {
            " No requests match the filter"
        };
        flow.line(Line::from(Span::styled(words, theme.muted())));
        return;
    }
    for (i, row) in rows.iter().enumerate() {
        let selected = i == app.cursor;
        let y = flow.y;
        flow.line(feed_row(app, theme, row, now, flow.width, selected, true));
        let rect = Rect::new(flow.x, y, flow.width, 1);
        if selected && y < flow.buf.area.bottom() {
            flow.buf.set_style(rect, theme.raised());
        }
        flow.hit(rect, Hit::Row(i));
    }
    if let Some(page) = &slot.value
        && page.matched > page.rows.len() as u64
    {
        flow.gap();
        flow.line(Line::from(Span::styled(
            format!(
                " The latest {} of {}",
                page.rows.len(),
                format::grouped(page.matched)
            ),
            theme.muted(),
        )));
    }
}

/// Compact measurements share column starts. When values outgrow a cell,
/// use labelled rows so even an unusually large count remains exact.
fn measures(
    lines: &mut Vec<Line<'static>>,
    theme: &Theme,
    width: usize,
    items: &[(&'static str, String)],
) {
    // Missing timing samples leave their columns empty instead of moving
    // the remaining values away from the token rows below.
    let step = width / 4;
    if step < 16
        || items
            .iter()
            .any(|(key, value)| key.len().max(value.len()) + 2 > step)
    {
        for (name, value) in items {
            field(lines, theme, width, name, value);
        }
        return;
    }
    let mut labels = Line::default();
    let mut values = Line::default();
    for (label, value) in items {
        labels
            .spans
            .push(Span::styled(format!("{label:<step$}"), theme.muted()));
        values
            .spans
            .push(Span::styled(format!("{value:<step$}"), theme.strong()));
    }
    lines.extend([labels, values]);
}

fn field(lines: &mut Vec<Line<'static>>, theme: &Theme, width: usize, key: &str, text: &str) {
    let indent = (width / 4).max(16);
    for (i, part) in super::widgets::wrap_hard(text, width.saturating_sub(indent))
        .into_iter()
        .enumerate()
    {
        let label = if i == 0 { key } else { "" };
        lines.push(Line::from(vec![
            Span::styled(format!("{label:<indent$}"), theme.muted()),
            Span::raw(part),
        ]));
    }
}

/// Only quantities measured by the ledger or derived from the same
/// request. In particular, total latency isn't the output interval.
pub(super) fn details(
    data: &data::Data,
    row: &RequestRow,
    now: &Now,
    theme: &Theme,
    width: usize,
) -> Vec<Line<'static>> {
    let LedgerRecord::Request(r) = &row.record;
    let (result, tone) = if data::failed(row) {
        ("Failed", Tone::Bad)
    } else if row.end == Some(RequestEnd::ClientGone) {
        ("Interrupted", Tone::Warn)
    } else if data::rescued(row) {
        ("Rescued", Tone::Warn)
    } else {
        ("Answered", Tone::Good)
    };
    let mut status = Line::from(vec![
        Span::styled(
            format!("● {}  {result}", r.status),
            theme.strong().patch(theme.tone(tone)),
        ),
        Span::styled(
            format!("  ·  {}", format::count(r.attempts.into(), "attempt")),
            theme.muted(),
        ),
    ]);
    let stamp = format!(
        "{} {} · {}",
        now.month_day(r.at),
        now.hms(r.at),
        now.ago(r.at)
    );
    let mut lines = Vec::new();
    if status.width() + stamp.len() + 2 > width {
        lines.push(std::mem::take(&mut status));
    } else {
        status
            .spans
            .push(Span::raw(" ".repeat(width - status.width() - stamp.len())));
    }
    status.spans.push(Span::styled(stamp, theme.muted()));
    lines.push(status);
    if let Some(end) = row.end {
        field(&mut lines, theme, width, "Ended", end_words(end));
    }
    lines.push(Line::default());
    field(
        &mut lines,
        theme,
        width,
        "Model",
        r.model.as_deref().unwrap_or("—"),
    );
    let account = r
        .account
        .as_deref()
        .filter(|id| !id.is_empty())
        .map_or("No account", |id| data.account_name(id));
    field(
        &mut lines,
        theme,
        width,
        "Account",
        &format!("{account} · {}", r.provider.title()),
    );

    lines.push(Line::default());
    let mut timing = vec![("Total time", format::millis(r.ms as f64))];
    if let Some(first) = r.first_byte_ms {
        timing.push(("First byte", format::millis(first as f64)));
        if let Some(ms) = r.ms.checked_sub(first) {
            timing.push(("After 1st byte", format::millis(ms as f64)));
            // Match the minimum sample in slopmax_core::history::speed.
            if ms > 0 && r.usage.output >= 64 && !data::failed(row) && row.end.is_none() {
                let rate = r.usage.output as f64 * 1000.0 / ms as f64;
                timing.push(("Output speed", format!("{rate:.1} tok/s")));
            }
        }
    }
    measures(&mut lines, theme, width, &timing);

    lines.push(Line::default());
    let usage = r.usage;
    let input = usage
        .input
        .saturating_add(usage.cache_read)
        .saturating_add(usage.cache_write);
    let cached = if input == 0 {
        "—".to_owned()
    } else {
        format::percent(100.0 * usage.cache_read as f64 / input as f64)
    };
    let price = row.cost.map_or_else(|| "—".to_owned(), format::dollars);
    measures(
        &mut lines,
        theme,
        width,
        &[
            ("Total tokens", format::grouped(usage.tokens())),
            ("Total input", format::grouped(input)),
            ("Input cached", cached),
            ("API value", price),
        ],
    );
    if usage.tokens() > 0 {
        lines.push(Line::default());
        measures(
            &mut lines,
            theme,
            width,
            &[
                ("Fresh input", format::grouped(usage.input)),
                ("Cache read", format::grouped(usage.cache_read)),
                ("Cache write", format::grouped(usage.cache_write)),
                ("Output", format::grouped(usage.output)),
            ],
        );
    }
    if r.agent.is_some() || r.machine.is_some() || r.session.is_some() {
        lines.push(Line::default());
    }
    if let Some(agent) = r.agent {
        field(&mut lines, theme, width, "Agent", agent_title(agent));
    }
    if let Some(machine) = &r.machine {
        field(&mut lines, theme, width, "Machine", machine);
    }
    if let Some(session) = &r.session {
        field(&mut lines, theme, width, "Session", session);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::app::Page;
    use crate::ui::tests::{app, now};

    #[test]
    fn request_details_keep_the_same_columns_with_or_without_speed() {
        let app = app(Page::Requests);
        let mut row = app.feed()[0].clone();
        row.cost = Some(0.06);
        for width in [40, 64, 72, 74] {
            for output in [640, 10] {
                let LedgerRecord::Request(r) = &mut row.record;
                r.usage.output = output;
                let lines = details(&app.data, &row, &now(), &Theme::plain(), width);
                assert!(lines.iter().all(|line| line.width() <= width));
                let column = |text: &str| {
                    lines
                        .iter()
                        .find_map(|line| {
                            let s = line.to_string();
                            s.find(text).map(|i| Line::from(&s[..i]).width())
                        })
                        .unwrap_or_else(|| panic!("missing {text}"))
                };
                if width < 64 {
                    assert_eq!(column("$0.06"), column("96%"));
                    assert_eq!(column("$0.06"), column("3.3 s"));
                } else {
                    assert_eq!(column("API value"), column("$0.06"));
                    assert_eq!(column("API value"), 3 * (width / 4));
                    assert_eq!(column("Input cached"), column("After 1st byte"));
                    assert_eq!(column("First byte"), column("Cache read"));
                    assert_eq!(column("Total input"), column("First byte"));
                }
            }
        }
    }

    #[test]
    fn detail_uses_cache_reads_over_all_input_and_time_after_first_byte() {
        let app = app(Page::Requests);
        let mut row = app.feed()[0].clone();
        let read = |row: &RequestRow| {
            details(&app.data, row, &now(), &Theme::plain(), 72)
                .iter()
                .map(Line::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        };
        let text = read(&row);
        assert!(
            text.contains("50,740") && text.contains("50,100") && text.contains("96%"),
            "{text}"
        );
        assert!(
            text.contains("3.3 s") && text.contains("193.9 tok/s"),
            "{text}"
        );
        row.end = Some(RequestEnd::Stalled);
        let text = read(&row);
        assert!(text.contains("Failed") && text.contains("went quiet") && !text.contains("tok/s"));
        row.end = None;
        for (first, output) in [
            (None, 640),
            (Some(4200), 640),
            (Some(4300), 640),
            (Some(10), 12),
        ] {
            let LedgerRecord::Request(r) = &mut row.record;
            r.first_byte_ms = first;
            r.usage.output = output;
            assert!(!read(&row).contains("tok/s"));
        }
    }

    /// The mark a row of the feed leads with.
    fn mark(row: &RequestRow) -> String {
        let app = app(Page::Requests);
        let line = feed_row(&app, &Theme::plain(), row, &now(), 120, false, true);
        line.spans[2].content.to_string()
    }

    #[test]
    fn a_stream_the_provider_broke_off_is_a_failure_not_a_rescue() {
        let app = app(Page::Requests);
        let mut row = app.feed()[0].clone();
        let LedgerRecord::Request(r) = &mut row.record;
        r.status = 200;
        r.attempts = 2;
        assert_eq!(mark(&row), "↻");
        for end in [
            RequestEnd::UpstreamError,
            RequestEnd::Stalled,
            RequestEnd::Cut,
        ] {
            row.end = Some(end);
            assert!(data::failed(&row) && !data::rescued(&row));
            assert_eq!(mark(&row), "✕", "{end:?}");
        }
        // An agent that hung up first didn't make it fail.
        row.end = Some(RequestEnd::ClientGone);
        assert_eq!(mark(&row), "↻");
    }

    #[test]
    fn a_narrow_row_keeps_its_figures() {
        let app = app(Page::Overview);
        let row = app.feed()[0].clone();
        let line = feed_row(&app, &Theme::plain(), &row, &now(), 47, false, false);
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(line.width() <= 47, "{text:?}");
        assert!(text.trim_end().ends_with("4.2s"), "{text:?}");
    }

    #[test]
    fn durations_are_short() {
        assert_eq!(short_ms(840), "840ms");
        assert_eq!(short_ms(4_200), "4.2s");
        assert_eq!(short_ms(72_000), "1m12s");
    }
}
