//! What a long range adds: averages and estimates by the day, week, month
//! and year, records, and what the subscriptions gave for their fees so
//! far, drawn from the history's days.
use super::*;
use slopmax_client::api::ledger::{Daily, DailyRate};
use slopmax_common::time::Timestamp;

/// The spans the averages and estimates are given for, in days.
const SPANS: [(&str, f64); 4] = [
    ("Day", 1.),
    ("Week", 7.),
    ("30 days", 30.),
    ("365 days", 365.),
];

pub(super) fn draw(flow: &mut Flow<'_>, h: &History) {
    let Some(daily) = &h.daily else { return };
    rates(flow, daily);
    records(flow, daily);
    value_and_fees(flow, daily);
}

/// `2026-11-15` and `n` days on, as `Nov 15`.
fn day_name(since: &str, n: usize) -> String {
    let mut parts = since.split('-').map(str::parse::<i64>);
    let (Some(Ok(y)), Some(Ok(m)), Some(Ok(d))) = (parts.next(), parts.next(), parts.next()) else {
        return String::new();
    };
    let (_, m, d) = Timestamp::add_days((y, m as u32, d as u32), n as i64);
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!("{} {d}", MONTHS[(m as usize).clamp(1, 12) - 1])
}

/// Known dollars, marked when some answers had no price.
fn worth(cost: f64, unpriced: u64) -> String {
    format!(
        "{}{}",
        format::dollars(cost),
        if unpriced > 0 { "+" } else { "" }
    )
}

/// The average over every whole day, and over the recent ones when that is
/// another figure, each times the days in a span.
fn rates(flow: &mut Flow<'_>, daily: &Daily) {
    let theme = flow.theme;
    let (Some(average), Some(pace)) = (daily.average, daily.pace) else {
        return;
    };
    let mut columns: Vec<(String, DailyRate)> =
        vec![(format!("Last {}", format::count(pace.days, "day")), pace)];
    if average.days > pace.days && flow.width >= 72 {
        columns.insert(0, ("Since the first day".into(), average));
    }
    flow.section("Averages and estimates", None);
    let mut titles = format!("{:<10}", "");
    let mut heads = format!("{:<10}", " Per");
    for (title, _) in &columns {
        titles.push_str(&format!("{title:>28}"));
        heads.push_str(&format!("{:>14}{:>14}", "Tokens", "API value"));
    }
    flow.line(Line::from(Span::styled(titles, theme.muted())));
    flow.line(Line::from(Span::styled(heads, theme.muted())));
    for (name, days) in SPANS {
        let mut line = vec![Span::raw(format!(" {name:<9}"))];
        for (_, rate) in &columns {
            line.push(Span::styled(
                format!("{:>14}", format::compact((rate.tokens * days) as u64)),
                theme.strong(),
            ));
            line.push(Span::raw(format!(
                "{:>14}",
                worth(rate.cost * days, rate.unpriced)
            )));
        }
        flow.line(Line::from(line));
    }
    flow.gap();
}

fn records(flow: &mut Flow<'_>, daily: &Daily) {
    let stat = |title: String, value: String, note: String| Stat {
        title,
        value,
        note,
        note_tone: Tone::Muted,
        change: None,
    };
    let mut figures = Vec::new();
    if let Some(year) = &daily.year {
        figures.push(stat(
            format!("{} by Dec 31", year.year),
            worth(year.projected_cost, year.unpriced),
            format!("{} so far", worth(year.cost, year.unpriced)),
        ));
    }
    let best = daily
        .days
        .iter()
        .enumerate()
        .max_by_key(|(i, d)| (d.tokens, std::cmp::Reverse(*i)));
    if let Some((i, best)) = best.filter(|(_, d)| d.tokens > 0) {
        figures.push(stat(
            "Biggest day".into(),
            format::compact(best.tokens),
            format!(
                "{} · {}",
                day_name(&daily.since, i),
                worth(best.cost, best.unpriced)
            ),
        ));
    }
    figures.push(stat(
        "Active days".into(),
        format::grouped(daily.active_days),
        format!("of {}", format::grouped(daily.days.len() as u64)),
    ));
    figures.push(stat(
        "Longest streak".into(),
        format::count(daily.longest_streak, "day"),
        format!("{} now", format::count(daily.streak, "day")),
    ));
    stats(flow, &figures);
    flow.gap();
}

/// What the current subscriptions answered at API prices, adding up, over
/// what their plans cost, on one scale.
fn value_and_fees(flow: &mut Flow<'_>, daily: &Daily) {
    let theme = flow.theme;
    let sum = |pick: fn(&slopmax_client::api::ledger::DayTotals) -> f64| -> Vec<Option<f64>> {
        daily
            .days
            .iter()
            .scan(0.0, |total, day| {
                *total += pick(day);
                Some(Some(*total))
            })
            .collect()
    };
    let (value, fees) = (sum(|d| d.covered), sum(|d| d.fees));
    let last = |v: &[Option<f64>]| v.last().copied().flatten().unwrap_or(0.0);
    let (total, paid) = (last(&value), last(&fees));
    if daily.days.len() < 2 || total <= 0.0 || paid <= 0.0 {
        return;
    }
    flow.section(
        "Subscription value vs. fees",
        Some(Line::from(vec![
            Span::styled("━", theme.series(0)),
            Span::styled(
                format!(" API value {}  ", format::dollars(total)),
                theme.muted(),
            ),
            Span::styled("━", theme.tone(Tone::Warn)),
            Span::styled(format!(" fees {}", format::dollars(paid)), theme.muted()),
        ])),
    );
    let labels: Vec<String> = (0..daily.days.len())
        .map(|i| day_name(&daily.since, i))
        .collect();
    let top = total.max(paid);
    line_chart(
        flow,
        5,
        &[(value, theme.series(0)), (fees, theme.tone(Tone::Warn))],
        (0.0, top),
        (format::dollars(top), "$0".into()),
        &labels,
    );
    flow.gap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_named_from_the_first() {
        assert_eq!(day_name("2026-11-15", 0), "Nov 15");
        assert_eq!(day_name("2026-11-15", 47), "Jan 1");
        assert_eq!(day_name("", 1), "");
    }
}
