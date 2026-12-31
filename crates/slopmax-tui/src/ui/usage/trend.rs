//! One timeline for token volume and its API equivalent. The readout
//! follows the peak until the user picks an hour or day.
use super::*;
use crate::ui::widgets::column_layout;
use slopmax_client::api::ledger::Grain;

pub(super) fn draw(app: &App, flow: &mut Flow<'_>, history: &History, now: &Now) {
    let wide = flow.width >= 90;
    if wide {
        flow.columns(&[flow.width - 37, 33], 4, |i, col| {
            if i == 0 {
                chart(app, col, history, now, 6);
            } else {
                economics(col, history);
            }
        });
    } else {
        chart(app, flow, history, now, 4);
    }
}

fn chart(app: &App, flow: &mut Flow<'_>, history: &History, now: &Now, height: u16) {
    let theme = flow.theme;
    let by_value = app.usage_metric == UsageMetric::Value;
    let by = match history.grain {
        Some(Grain::Hour) => "hour",
        Some(Grain::Week) => "week",
        Some(Grain::Month) => "month",
        Some(Grain::Day) => "day",
        None if history.range == HistoryRange::Today => "hour",
        None => "day",
    };
    let name = if by_value { "API value" } else { "Tokens" };
    let split = !by_value
        || history.buckets.iter().all(|b| {
            b.costs
                .as_ref()
                .is_some_and(|v| v.len() == history.providers.len())
        });
    let mut legend = Vec::new();
    let mut styles = Vec::new();
    if split {
        let total = if by_value {
            history.total.cost
        } else {
            tokens(&history.total) as f64
        };
        let show_shares = total > 0.
            && history.providers.len() > 1
            && (!by_value || history.total.unpriced == 0)
            && history
                .providers
                .iter()
                .map(|p| p.title().len() + 11)
                .sum::<usize>()
                + 18
                <= flow.width as usize;
        for (i, provider) in history.providers.iter().enumerate() {
            styles.push(theme.series(i));
            legend.push(Span::styled("█", theme.series(i)));
            let share = if show_shares {
                let part = history
                    .buckets
                    .iter()
                    .filter_map(|b| {
                        if by_value {
                            b.costs.as_ref()?.get(i)
                        } else {
                            b.tokens.get(i)
                        }
                    })
                    .sum::<f64>();
                format!(" {}", breakdown::share(part, total))
            } else {
                String::new()
            };
            legend.push(Span::styled(
                format!(" {}{share}  ", provider.title()),
                theme.muted(),
            ));
        }
    } else {
        styles.push(theme.series(0));
    }
    if by_value && history.total.unpriced > 0 {
        legend.push(Span::styled("priced only", theme.muted()));
    }
    flow.divider(
        Line::from(Span::styled(format!("{name} by {by}"), theme.strong())),
        Line::from(legend),
    );
    let Some(peak) = app.usage_metric.peak(history) else {
        if by_value && history.total.unpriced > 0 {
            flow.wrapped(
                "No prices for these models. Switch to Tokens to see volume.",
                theme.muted(),
                0,
            );
        }
        return;
    };
    let focus = app
        .usage_bucket
        .filter(|i| *i < history.buckets.len())
        .unwrap_or(peak);
    let b = &history.buckets[focus];
    let labels = bucket_labels(history, now);
    let label = if focus == peak && app.usage_bucket.is_none() {
        "Peak"
    } else {
        "At"
    };
    let cost = format::priced(b.cost, b.unpriced.unwrap_or(0), b.requests);
    let mut readout = vec![
        Span::styled(format!(" {label}  {}   ", labels[focus]), theme.accent()),
        Span::styled(
            format!(
                "{} tokens",
                format::compact(b.tokens.iter().sum::<f64>() as u64)
            ),
            theme.strong(),
        ),
        Span::raw(format!("   {cost}")),
    ];
    for text in [
        format!("   {} answered", format::grouped(b.requests)),
        format!("   {}", format::count(b.sessions, "session")),
    ] {
        if readout.iter().map(Span::width).sum::<usize>() + text.len() <= flow.width as usize {
            readout.push(Span::styled(text, theme.muted()));
        }
    }
    flow.line(Line::from(readout));
    let stacks: Vec<_> = history
        .buckets
        .iter()
        .map(|b| {
            if !by_value {
                b.tokens.clone()
            } else if split {
                b.costs.clone().unwrap_or_default()
            } else {
                vec![b.cost]
            }
        })
        .collect();
    let area = inset(flow.take(height));
    // Too many to have a column each share one, the busiest opening it.
    let per = per_column(stacks.len(), area.width);
    let busiest = |column: usize| {
        let weight = |i: usize| stacks[i].iter().sum::<f64>();
        (column * per..((column + 1) * per).min(stacks.len()))
            .max_by(|a, b| weight(*a).total_cmp(&weight(*b)))
            .unwrap_or(column)
    };
    let opens: Vec<usize> = (0..stacks.len().div_ceil(per)).map(busiest).collect();
    let labels: Vec<String> = labels.into_iter().step_by(per).collect();
    let stacks: Vec<Vec<f64>> = stacks
        .chunks(per)
        .map(|chunk| {
            (0..styles.len())
                .map(|k| chunk.iter().filter_map(|s| s.get(k)).sum())
                .collect()
        })
        .collect();
    stacked_columns(flow.buf, area, &stacks, &styles, true);
    let (left, step, width) = column_layout(area, stacks.len(), true);
    let axis = flow.y;
    flow.line(Line::from(Span::styled(
        format!(" {}", axis_labels(&labels, area.width)),
        theme.muted(),
    )));
    for (i, &opens) in opens.iter().enumerate() {
        let x = left + i as u16 * step;
        if x + width > area.right() {
            break;
        }
        let column = Rect::new(x, area.y, width, area.height);
        flow.hit(
            Rect {
                height: column.height + 1,
                width: step,
                ..column
            },
            Hit::Bucket(opens),
        );
        if focus / per == i && axis < flow.buf.area.bottom() {
            flow.buf.set_style(column, theme.raised());
            let marker = theme.accent().patch(theme.strong());
            if flow.buf[(x, axis)].symbol().trim().is_empty() {
                flow.buf[(x, axis)].set_symbol("▴").set_style(marker);
            } else {
                flow.buf.set_style(Rect::new(x, axis, step, 1), marker);
            }
        }
    }
}

pub(super) fn economics(flow: &mut Flow<'_>, history: &History) {
    let theme = flow.theme;
    let t = &history.total;
    let mut direct = (0, 0);
    for a in &history.accounts {
        if !a.provider.is_subscription() {
            direct.0 += a.totals.requests;
            direct.1 += a.totals.unpriced;
        }
    }
    let subs = format::priced(
        (t.cost - history.billed).max(0.),
        t.unpriced.saturating_sub(direct.1),
        t.requests.saturating_sub(direct.0),
    );
    let billed = format::priced(history.billed, direct.1, direct.0);
    let rate = breakdown::per_million(Some(t.cost), tokens(t), t.unpriced > 0);
    let saved = format::priced(history.cache_saved, t.unpriced, t.requests);
    flow.section("At API prices", None);
    for (i, (label, value)) in [
        ("Subscription routes", subs),
        ("Direct API", billed),
        ("Per 1M tokens", rate),
        ("Cache read discount", saved),
    ]
    .into_iter()
    .enumerate()
    {
        if i == 2 {
            flow.gap();
        }
        flow.split_line(
            Line::from(Span::styled(format!(" {label}"), theme.muted())),
            Line::from(Span::styled(value, theme.strong())),
        );
    }
    if history.plans.is_empty() {
        flow.gap();
        let top = flow.y;
        flow.line(Line::from(Span::styled(
            " Compare plans  →  30 days",
            theme.accent(),
        )));
        flow.hit(
            Rect::new(flow.x, top, flow.width, 1),
            Hit::Range(HistoryRange::Month),
        );
    }
}
