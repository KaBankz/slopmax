//! Each share uses the whole range as its denominator. A token-heavy
//! model may be cheap, so keep volume and dollar shares side by side.
use super::*;
use crate::ui::widgets::bar;
use slopmax_client::api::ledger::PlanUsage;

pub(super) fn per_million(value: Option<f64>, count: u64, partial: bool) -> String {
    match value {
        Some(cost) if count > 0 && !partial => money(cost * 1e6 / count as f64),
        _ => "—".into(),
    }
}

fn money(value: f64) -> String {
    if value > 0. && value < 0.005 {
        "<$0.01".into()
    } else {
        format::dollars(value)
    }
}

pub(super) fn share(part: f64, total: f64) -> String {
    if total <= 0. {
        return "—".into();
    }
    let pct = part / total * 100.;
    if pct > 0. && pct < 0.1 {
        "<0.1%".into()
    } else if pct > 99.9 && pct < 99.999999 {
        ">99.9%".into()
    } else {
        format!("{pct:.1}%")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Models,
    Agents,
    Kinds,
    Accounts,
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Self::Models => "Models",
            Self::Agents => "Agents",
            Self::Kinds => "Token mix",
            Self::Accounts => "Accounts",
        }
    }
}

struct Row<'a> {
    name: &'a str,
    provider: Option<Provider>,
    count: u64,
    value: Option<f64>,
    partial: bool,
    answered: Option<u64>,
}

impl<'a> Row<'a> {
    fn new(name: &'a str, provider: Option<Provider>, t: &Totals) -> Self {
        Self {
            name,
            provider,
            count: tokens(t),
            value: (t.unpriced == 0 || t.unpriced < t.requests).then_some(t.cost),
            partial: t.unpriced > 0,
            answered: Some(t.requests),
        }
    }
}

/// A common numeric grid keeps percentages aligned across all four groups.
/// On small screens, shrink the meters first, then stack the labels.
struct Grid {
    name: usize,
    provider: usize,
    meter: usize,
    tokens: usize,
    dollars: usize,
    answers: bool,
    rate: bool,
    stacked: bool,
}

impl Grid {
    fn new(width: usize, h: &History) -> Self {
        let tokens = format::compact(tokens(&h.total)).len().max(6);
        let dollars = format::priced(h.total.cost, h.total.unpriced, h.total.requests)
            .len()
            .max(9);
        let provider = if width >= 90 {
            h.providers
                .iter()
                .map(|p| p.title().len())
                .max()
                .unwrap_or(0)
                .max(8)
                + 2
        } else {
            0
        };
        let answers = width >= 72;
        let rate = width >= 99;
        // Two numeric columns, two six-cell percentages and four gutters.
        let numeric = tokens + dollars + 20 + usize::from(answers) * 10 + usize::from(rate) * 11;
        let room = width.saturating_sub(numeric + provider);
        let longest = h
            .models
            .iter()
            .map(|m| m.name.as_str())
            .chain(h.accounts.iter().map(|a| a.name.as_str()))
            .map(|s| Line::from(s).width())
            .max()
            .unwrap_or(0)
            .clamp(18, 32);
        let meter = (room.saturating_sub(longest) / 2).min(24);
        let meter = if meter < 5 && room >= 28 {
            5
        } else if meter >= 5 {
            meter
        } else {
            0
        };
        let stacked = room < 14;
        let name = if stacked { width } else { room - 2 * meter };
        Self {
            name,
            provider,
            meter,
            tokens,
            dollars,
            answers,
            rate,
            stacked,
        }
    }

    fn header(&self, group: Group) -> String {
        let mut header = String::new();
        if !self.stacked {
            header.push_str(&" ".repeat(self.name));
        }
        if self.provider > 0 {
            let title = if matches!(group, Group::Models | Group::Accounts) {
                "Provider"
            } else {
                ""
            };
            header.push_str(&format!("  {title:<w$}", w = self.provider - 2));
        }
        if self.answers {
            header.push_str(if group == Group::Kinds {
                "          "
            } else {
                "  Answered"
            });
        }
        for (label, col) in [("Tokens", self.tokens), ("API value", self.dollars)] {
            header.push_str(&format!(
                "  {label:>col$}  {:>w$}",
                "Share",
                w = 6 + self.meter
            ));
        }
        if self.rate {
            header.push_str("     $ / 1M");
        }
        header
    }
}

pub(super) fn draw(metric: UsageMetric, flow: &mut Flow<'_>, h: &History) {
    if h.total.unpriced > 0 {
        flow.wrapped(
            &format!(
                "{} unpriced · + marks partial estimates · value shares use known prices",
                format::count(h.total.unpriced, "answer")
            ),
            flow.theme.muted(),
            0,
        );
        flow.gap();
    }
    if !h.plans.is_empty() {
        plans(flow, h);
    }
    let grid = Grid::new(flow.width as usize, h);
    let models = h
        .models
        .iter()
        .map(|m| {
            Row::new(
                &m.name,
                m.provider.or_else(|| model_provider(&h.providers, &m.name)),
                &m.totals,
            )
        })
        .collect();
    distribution(flow, h, &grid, metric, Group::Models, models);
    if flow.width < 90 {
        trend::economics(flow, h);
        flow.gap();
    }
    let agents = h
        .agents
        .iter()
        .map(|a| Row::new(&a.name, agent_provider(&a.name), &a.totals))
        .collect();
    distribution(flow, h, &grid, metric, Group::Agents, agents);
    let total = &h.total;
    let costs = h
        .token_costs
        .filter(|_| total.unpriced == 0 || total.unpriced < total.requests);
    let parts = [
        ("Fresh input", total.input, costs.map(|c| c.input)),
        ("Cache read", total.cache_read, costs.map(|c| c.cache_read)),
        (
            "Cache write",
            total.cache_write,
            costs.map(|c| c.cache_write),
        ),
        ("Output", total.output, costs.map(|c| c.output)),
    ];
    let rows = parts
        .into_iter()
        .map(|(name, count, value)| Row {
            name,
            provider: None,
            count,
            value,
            partial: total.unpriced > 0,
            answered: None,
        })
        .collect();
    distribution(flow, h, &grid, metric, Group::Kinds, rows);
    let accounts = h
        .accounts
        .iter()
        .map(|a| Row::new(&a.name, Some(a.provider), &a.totals))
        .collect();
    distribution(flow, h, &grid, metric, Group::Accounts, accounts);
}

fn distribution(
    flow: &mut Flow<'_>,
    h: &History,
    grid: &Grid,
    metric: UsageMetric,
    group: Group,
    mut rows: Vec<Row<'_>>,
) {
    if rows.is_empty() {
        return;
    }
    let theme = flow.theme;
    let by_value = metric == UsageMetric::Value;
    let mut legend = Line::default();
    if group != Group::Kinds {
        rows.sort_by(|a, b| {
            if by_value {
                b.value
                    .partial_cmp(&a.value)
                    .unwrap_or(std::cmp::Ordering::Equal)
            } else {
                b.count.cmp(&a.count)
            }
        });
        legend = Line::from(Span::styled(
            if by_value {
                "by API value"
            } else {
                "by tokens"
            },
            theme.muted(),
        ));
    }
    flow.divider(
        Line::from(Span::styled(group.title(), theme.strong())),
        legend,
    );
    flow.line(Line::from(Span::styled(grid.header(group), theme.muted())));
    let mut names = std::collections::HashSet::new();
    let mut duplicates = std::collections::HashSet::new();
    if grid.provider == 0 {
        for row in &rows {
            if !names.insert(row.name) {
                duplicates.insert(row.name);
            }
        }
    }
    for row in rows {
        let ink = provider_ink(flow, &h.providers, row.provider);
        let provider = row
            .provider
            .filter(|_| matches!(group, Group::Models | Group::Accounts))
            .map_or("", Provider::title);
        let ambiguous = duplicates.contains(row.name);
        let label = if ambiguous && !provider.is_empty() {
            format!("{} · {}", provider, row.name)
        } else if grid.stacked && !provider.is_empty() {
            format!("{} · {}", row.name, provider)
        } else {
            row.name.to_owned()
        };
        let label = format::fit_name(&label, grid.name);
        let pad = grid.name.saturating_sub(Line::from(label.as_str()).width());
        let mut line = vec![Span::raw(label), Span::raw(" ".repeat(pad))];
        if grid.stacked {
            flow.line(Line::from(std::mem::take(&mut line)));
        }
        if grid.provider > 0 {
            line.push(Span::styled(
                format!("  {provider:<w$}", w = grid.provider - 2),
                theme.muted(),
            ));
        }
        if grid.answers {
            let count = row
                .answered
                .map(|n| {
                    if n > 9_999_999 {
                        format::compact(n)
                    } else {
                        format::grouped(n)
                    }
                })
                .unwrap_or_default();
            line.push(Span::styled(format!("  {count:>8}"), theme.muted()));
        }
        let value = row.value.map_or_else(
            || "—".into(),
            |v| format!("{}{}", money(v), if row.partial { "+" } else { "" }),
        );
        for (is_value, amount, col, part, total) in [
            (
                false,
                format::compact(row.count),
                grid.tokens,
                Some(row.count as f64),
                tokens(&h.total) as f64,
            ),
            (true, value, grid.dollars, row.value, h.total.cost),
        ] {
            let style = if is_value == by_value {
                theme.strong()
            } else {
                theme.ink()
            };
            line.push(Span::styled(format!("  {amount:>col$}  "), style));
            if let Some(part) = part.filter(|_| total > 0.) {
                if grid.meter > 0 {
                    let mut meter = bar(
                        theme,
                        part / total,
                        (grid.meter - 1) as u16,
                        Tone::Muted,
                        false,
                    );
                    for span in meter.iter_mut().rev().skip(1) {
                        span.style = ink;
                    }
                    line.extend(meter);
                    line.push(Span::raw(" "));
                }
                line.push(Span::styled(
                    format!("{:>6}", share(part, total)),
                    theme.muted(),
                ));
            } else {
                line.push(Span::styled(
                    format!("{:>w$}", "—", w = grid.meter + 6),
                    theme.muted(),
                ));
            }
        }
        if grid.rate {
            let rate = per_million(row.value, row.count, row.partial);
            line.push(Span::styled(format!("  {rate:>9}"), theme.muted()));
        }
        flow.line(Line::from(line));
    }
    flow.gap();
}

pub(super) fn plans(flow: &mut Flow<'_>, history: &History) {
    let theme = flow.theme;
    // A month against the monthly fee; longer, against the fees so far.
    let long = history.daily.is_some();
    let fee_of = |p: &PlanUsage| if long { p.fees } else { p.monthly_fee };
    let fees: Option<f64> = history.plans.iter().map(fee_of).sum();
    let value: f64 = history.plans.iter().map(|p| p.totals.cost).sum();
    let unpriced = history.plans.iter().map(|p| p.totals.unpriced).sum::<u64>();
    let requests = history.plans.iter().map(|p| p.totals.requests).sum::<u64>();
    let multiple = |cost: f64, fee: Option<f64>, unknown: bool| match fee {
        Some(f) if f > 0. && !unknown => format!("{:.2}×", cost / f),
        _ => "—".into(),
    };
    let ratio = multiple(value, fees, unpriced > 0);
    let summary = format!(
        "{} API value / {} fees   {ratio}",
        format::priced(value, unpriced, requests),
        fees.map_or_else(|| "—".into(), money)
    );
    flow.section(
        match history.range {
            HistoryRange::Quarter => "90 days vs. plan fees",
            HistoryRange::All => "All time vs. plan fees",
            _ => "30 days vs. current plans",
        },
        Some(Line::from(Span::styled(summary, theme.strong()))),
    );
    let width = flow.width as usize;
    let stacked = width < 60;
    let show_tokens = width >= 90;
    let plan_w = if width >= 73 {
        (width - 36 - usize::from(show_tokens) * 10 - 21).min(24)
    } else {
        0
    };
    let name_w = width.saturating_sub(36 + plan_w + usize::from(show_tokens) * 10);
    let line = |name: &str,
                plan: &str,
                volume: &str,
                fee: &str,
                price: &str,
                ratio: &str,
                header: bool| {
        let name = if stacked {
            String::new()
        } else {
            format::fit_name(name, name_w)
        };
        let pad = name_w.saturating_sub(Line::from(name.as_str()).width());
        let style = if header { theme.muted() } else { theme.ink() };
        let mut spans = vec![Span::styled(name, style), Span::raw(" ".repeat(pad))];
        if plan_w > 0 {
            let plan = format::fit(plan, plan_w - 2);
            let pad = (plan_w - 2).saturating_sub(Line::from(plan.as_str()).width());
            spans.push(Span::styled(
                format!("  {plan}{}", " ".repeat(pad)),
                theme.muted(),
            ));
        }
        if show_tokens {
            spans.push(Span::styled(format!("  {volume:>8}"), style));
        }
        spans.push(Span::styled(format!("  {fee:>10}  {price:>11}"), style));
        spans.push(Span::styled(
            format!("  {ratio:>9}"),
            if header { style } else { theme.strong() },
        ));
        Line::from(spans)
    };
    flow.line(line(
        "Account",
        "Plan",
        "Tokens",
        if long { "Fees" } else { "Fee / mo" },
        "API value",
        "Value/fee",
        true,
    ));
    for p in &history.plans {
        let t = &p.totals;
        let plan = format!(
            "{} {}",
            p.provider.title(),
            p.plan
                .as_deref()
                .map(format::title_case)
                .unwrap_or_default()
        );
        if stacked {
            flow.split_line(
                Line::from(Span::styled(
                    format::fit_name(
                        &p.name,
                        (flow.width as usize).saturating_sub(plan.len() + 1),
                    ),
                    theme.ink(),
                )),
                Line::from(Span::styled(plan.clone(), theme.muted())),
            );
        }
        let fee = fee_of(p).map(money).unwrap_or_else(|| "—".into());
        let ratio = multiple(t.cost, fee_of(p), t.unpriced > 0);
        flow.line(line(
            &p.name,
            &plan,
            &format::compact(tokens(t)),
            &fee,
            &format::priced(t.cost, t.unpriced, t.requests),
            &ratio,
            false,
        ));
    }
    flow.wrapped(
        if long {
            "Fees run by the day since each account joined, at today's plan prices. They exclude paid extras and past plan changes."
        } else {
            "Current fees exclude paid extras and past plan changes."
        },
        theme.muted(),
        0,
    );
    flow.gap();
}
