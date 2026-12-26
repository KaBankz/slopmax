//! Quota and readiness by provider, routing, alerts and recent activity.

use ratatui::layout::{Constraint, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Row, Table, Widget};
use slopmax_client::api::ledger::{History, HistoryRange, Totals};
use slopmax_client::api::report::{AccountView, Condition, Report, Window, tone_of_use};
use slopmax_client::api::{Instant, Span as WindowSpan, Tone};

use super::credits;
use super::provider::{next_line, pool_detail_width, pool_row, pool_window, slots};
use super::requests::feed_row;
use super::system::raise;
use super::usage::{cache_note, hourly};
use super::widgets::{
    Flow, Stat, TWO_COLUMNS, axis_labels, change, column_chart, dot, stats, wrap_hard,
};
use crate::app::{App, Hit, serving};
use crate::attention::{Remedy, attention};
use crate::data::Link;
use crate::format::{self, Now};

/// How the accounts stand: the headline, what keeps the rest, and its
/// tone. A limit that has passed counts as ready, as everywhere else.
pub fn standing(report: &Report, now: &Now) -> (String, Option<String>, Tone) {
    let enabled: Vec<_> = report.accounts.iter().filter(|a| !a.disabled).collect();
    let conditions: Vec<Condition> = enabled.iter().map(|a| a.condition.at(now.at)).collect();
    let ready = conditions
        .iter()
        .filter(|c| matches!(c, Condition::Ready | Condition::Active { .. }))
        .count();
    let limited = conditions
        .iter()
        .filter(|c| matches!(c, Condition::Limited { .. } | Condition::Throttled { .. }))
        .count();
    let signed_out = conditions
        .iter()
        .filter(|c| matches!(c, Condition::SignInNeeded { .. }))
        .count();
    let off = report.accounts.len() - enabled.len();
    let headline = match (enabled.len(), ready) {
        (0, _) if off == 0 => "No accounts yet".to_owned(),
        (0, _) => "Every account is turned off".to_owned(),
        (1, 1) => "Your account is ready".to_owned(),
        (n, r) if n == r => format!("All {n} accounts are ready"),
        (n, r) => format!("{r} of {n} accounts are ready"),
    };
    let mut parts = Vec::new();
    if limited > 0 {
        parts.push(format!("{limited} limited"));
    }
    match signed_out {
        0 => {}
        1 => parts.push("1 needs signing in".into()),
        n => parts.push(format!("{n} need signing in")),
    }
    if off > 0 {
        parts.push(format!("{off} turned off"));
    }
    let tone = if signed_out > 0 {
        Tone::Bad
    } else if limited > 0 {
        Tone::Warn
    } else {
        Tone::Good
    };
    let detail = (!parts.is_empty()).then(|| parts.join(" · "));
    (headline, detail, tone)
}

pub fn draw(app: &App, flow: &mut Flow<'_>, now: &Now) {
    let theme = flow.theme;
    let Some(report) = &app.data.report else {
        flow.line(Line::from(Span::styled(
            "Looking for slopmax…",
            theme.strong(),
        )));
        let detail = match &app.data.link {
            Link::Lost(why) => format!("It didn't answer: {why}"),
            _ => "The accounts show as soon as it answers.".into(),
        };
        flow.wrapped(&detail, theme.muted(), 0);
        return;
    };
    if report.accounts.is_empty() {
        flow.line(Line::from(Span::styled("No accounts yet", theme.strong())));
        flow.gap();
        for (command, what) in [
            ("slopmax login claude", "sign in to a Claude account"),
            ("slopmax login codex", "sign in to a ChatGPT account"),
            ("slopmax login grok", "sign in to a SuperGrok account"),
            (
                "slopmax account import",
                "bring over the logins your agents hold",
            ),
        ] {
            flow.line(Line::from(vec![
                Span::styled(format!("  {command:<26}"), theme.accent()),
                Span::styled(what, theme.muted()),
            ]));
        }
        return;
    }
    let (headline, detail, tone) = standing(report, now);
    let mut line = Line::from(vec![
        dot(theme, tone),
        Span::raw(" "),
        Span::styled(headline, theme.strong()),
    ]);
    if let Some(detail) = detail {
        if line.width() + detail.len() + 3 <= flow.width as usize {
            line.spans
                .push(Span::styled(format!("   {detail}"), theme.muted()));
        } else {
            flow.line(line);
            line = Line::from(Span::styled(detail, theme.muted()));
        }
    }
    flow.line(line);
    flow.gap();

    let items = attention(report, now);
    if !items.is_empty() {
        flow.section("Needs attention", None);
        for (row, item) in items.iter().enumerate() {
            let top = flow.y;
            let selected = app.cursor == row;
            // Enter opens the account; show the direct remedy beside it.
            let remedy = match item.remedy {
                Remedy::Redeem => Line::from(vec![
                    Span::styled("R", theme.strong()),
                    Span::styled(" redeem", theme.muted()),
                ]),
                Remedy::Show => Line::default(),
                Remedy::SignIn => Line::from(Span::styled(
                    format!("slopmax login {}", item.provider.as_str()),
                    theme.accent(),
                )),
            };
            // Keep identities and actions in fixed columns. The explanation
            // can flow onto another line on small terminals.
            let available = (flow.width as usize).saturating_sub(remedy.width() + 5);
            let label = if available >= 58 {
                (flow.width as usize).saturating_sub(53).clamp(22, 32)
            } else {
                0
            };
            let name = format::fit_name(&item.account_name, label.saturating_sub(1));
            let pad = label.saturating_sub(Line::from(name.as_str()).width());
            let text = if label == 0 {
                format!("{} · {}", item.account_name, item.text)
            } else {
                item.text.clone()
            };
            for (i, text) in wrap_hard(&text, available - label).into_iter().enumerate() {
                let marker = if i > 0 {
                    Span::raw(" ")
                } else {
                    dot(theme, item.tone)
                };
                let selection = if selected && i == 0 {
                    Span::styled("▌", theme.accent())
                } else {
                    Span::raw(" ")
                };
                let mut line = Line::from(vec![selection, marker, Span::raw(" ")]);
                if i == 0 {
                    line.spans.push(Span::styled(
                        format!("{name}{}", " ".repeat(pad)),
                        theme.muted(),
                    ));
                } else {
                    line.spans.push(Span::raw(" ".repeat(label)));
                }
                line.spans.push(Span::styled(
                    text,
                    if selected {
                        theme.strong()
                    } else {
                        theme.ink()
                    },
                ));
                if i == 0 {
                    flow.split_line(line, remedy.clone());
                } else {
                    flow.line(line);
                }
            }
            raise(flow, top, selected);
            flow.hit(
                Rect::new(flow.x, top, flow.width, flow.y - top),
                Hit::Row(row),
            );
        }
        flow.gap();
    }

    let roster = app.roster();
    let mut first = items.len();
    for (index, group) in roster.chunk_by(|a, b| a.provider == b.provider).enumerate() {
        // Register the provider under its rows. Row hits take priority,
        // and this range keeps the provider visible on scroll.
        let top = flow.y;
        let hit = flow.hits.len();
        draw_group(flow, report, group, first, app.cursor, now);
        // Cover the whole group except its trailing gap.
        let area = Rect::new(flow.x, top, flow.width, flow.y - top - 1);
        flow.hits.insert(hit, (area, Hit::Page(index + 1)));
        first += group.len();
    }

    if let Some(update) = &report.update {
        flow.line(Line::from(vec![
            Span::styled("▲ ", theme.accent()),
            Span::styled(format!("slopmax {} is out", update.version), theme.strong()),
            Span::styled(format!("  this is {} · ", report.version), theme.muted()),
            Span::styled(update.command.clone(), theme.accent()),
        ]));
        flow.gap();
    }
    let today = app.data.history(HistoryRange::Today);
    let compare = flow.width >= 65
        && today
            .value
            .as_ref()
            .is_some_and(|h| h.previous.is_some() && h.total.requests > 0);
    flow.section(
        "Today",
        compare.then(|| Line::from(Span::styled("vs. yesterday at this time", theme.muted()))),
    );
    if let Some(history) = &today.value {
        if history.total.requests == 0 && history.total.failed == 0 {
            flow.line(Line::from(Span::styled(
                " Nothing yet today",
                theme.muted(),
            )));
        } else {
            stats(flow, &today_stats(history, compare));
        }
        flow.gap();
    }

    // The request feed loads independently of the hourly totals.
    let wide = flow.width >= TWO_COLUMNS;
    let widths = if wide {
        let left = (flow.width * 2 / 5).max(36);
        vec![left, flow.width - left - 3]
    } else {
        vec![flow.width]
    };
    flow.columns(&widths, 3, |i, column| {
        if i == 0 {
            if let Some(history) = &today.value {
                hours_chart(column, history, now);
            } else {
                column.line(Line::from(Span::styled("Tokens by hour", theme.strong())));
                if let Some(error) = &today.error {
                    column.wrapped(error, theme.tone(Tone::Bad), 0);
                } else {
                    column.line(Line::from(Span::styled(
                        "Reading today's ledger…",
                        theme.muted(),
                    )));
                }
            }
        }
        if i == 1 || !wide {
            if !wide {
                column.gap();
            }
            recent(app, column, now);
        }
    });
}

fn today_stats(history: &History, compare: bool) -> Vec<Stat> {
    let total = &history.total;
    let tokens = |t: &Totals| (t.input + t.output + t.cache_read + t.cache_write) as f64;
    let previous = history
        .previous
        .as_ref()
        .filter(|_| compare)
        .map(|p| &p.total);
    vec![
        Stat {
            title: "Answered".into(),
            value: format::grouped(total.requests),
            note: match total.failed {
                0 => "none failed".into(),
                n => format!("{} failed", format::grouped(n)),
            },
            note_tone: if total.failed > 0 {
                Tone::Bad
            } else {
                Tone::Good
            },
            change: previous.and_then(|p| change(total.requests as f64, p.requests as f64)),
        },
        Stat {
            title: "Tokens".into(),
            value: format::compact(tokens(total) as u64),
            note: cache_note(history.cached),
            note_tone: Tone::Muted,
            change: previous.and_then(|p| change(tokens(total), tokens(p))),
        },
        Stat {
            title: "API value".into(),
            value: format::priced(total.cost, total.unpriced, total.requests),
            note: if total.unpriced == 0 && total.requests > 0 {
                format!(
                    "{} / answer",
                    format::dollars(total.cost / total.requests as f64)
                )
            } else {
                "at API prices".into()
            },
            note_tone: Tone::Muted,
            change: previous
                .filter(|p| p.unpriced == 0 && total.unpriced == 0)
                .and_then(|p| change(total.cost, p.cost)),
        },
        Stat {
            title: "Saved by failover".into(),
            value: format::grouped(history.rescued),
            note: super::usage::rescue_share(history),
            note_tone: Tone::Muted,
            change: None,
        },
    ]
}

fn hours_chart(flow: &mut Flow<'_>, history: &History, now: &Now) {
    let theme = flow.theme;
    let values = hourly(history);
    let peak = values.iter().copied().fold(0.0, f64::max);
    flow.split_line(
        Line::from(Span::styled("Tokens by hour", theme.strong())),
        Line::from(Span::styled(
            format!("Peak {}", format::compact(peak as u64)),
            theme.muted(),
        )),
    );
    flow.gap();
    let area = flow.take(5);
    // Match the tokens series on Usage.
    let style = theme.spark(2);
    column_chart(flow.buf, area, &values, |_| style, false);
    // The daemon's hours, on this clock.
    let shift = super::usage::shift(history, now);
    let labels: Vec<String> = (0..24)
        .map(|h| {
            if h % 6 == 0 {
                let mins = (i64::from(h) * 60 + shift).rem_euclid(24 * 60);
                let (h, m) = ((mins / 60) as u32, (mins % 60) as u32);
                if m == 0 {
                    now.clock.axis_hour(h)
                } else {
                    now.clock.hm(h, m)
                }
            } else {
                String::new()
            }
        })
        .collect();
    let axis = axis_labels(&labels, area.width);
    flow.line(Line::from(Span::styled(axis, theme.muted())));
}

/// Today's latest requests, whatever the Requests page is filtered to.
fn recent(app: &App, flow: &mut Flow<'_>, now: &Now) {
    let theme = flow.theme;
    flow.split_line(
        Line::from(Span::styled("Latest requests", theme.strong())),
        Line::from(Span::styled("4  View all", theme.accent())),
    );
    flow.hit(
        Rect::new(flow.x, flow.y - 1, flow.width, 1),
        Hit::Key(crossterm::event::KeyCode::Char('4')),
    );
    let rows = app
        .data
        .latest
        .value
        .as_ref()
        .map(|p| p.rows.iter().collect::<Vec<_>>())
        .unwrap_or_default();
    if rows.is_empty() {
        let slot = &app.data.latest;
        let text = if slot.loading {
            "Loading…"
        } else {
            slot.error.as_deref().unwrap_or("None yet")
        };
        flow.line(Line::from(Span::styled(text, theme.muted())));
        if slot.loading {
            // The first fetch must not move the bottom out of view.
            flow.y += crate::data::LATEST as u16;
        }
        return;
    }
    flow.line(Line::from(Span::styled(
        super::requests::heading(flow.width, false, now),
        theme.muted(),
    )));
    for (i, row) in rows.into_iter().enumerate() {
        let line = feed_row(app, theme, row, now, flow.width, false, false);
        flow.hit(Rect::new(flow.x, flow.y, flow.width, 1), Hit::Latest(i));
        flow.line(line);
    }
}

/// Full-width provider limits followed by a compact, selectable account list.
fn draw_group(
    flow: &mut Flow<'_>,
    report: &Report,
    accounts: &[&AccountView],
    first: usize,
    cursor: usize,
    now: &Now,
) {
    let theme = flow.theme;
    let provider = accounts[0].provider;
    let subscription = provider.is_subscription();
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
    let ready = working.saturating_sub(held);
    let enabled = accounts.iter().filter(|a| !a.disabled).count();
    let windows = if subscription {
        slots(accounts)
    } else {
        vec![]
    };
    let shared: Vec<_> = windows
        .iter()
        .filter_map(|(span, model)| model.is_none().then_some(*span))
        .collect();
    let totals: Vec<_> = windows
        .iter()
        .filter_map(|(span, model)| pool_window(report, provider, *span, model.as_deref()))
        .collect();
    let ready_text = if enabled == 0 {
        "All off".to_owned()
    } else {
        format!("{ready} of {enabled} ready")
    };
    let readiness = if ready == enabled && ready > 0 {
        theme.muted()
    } else {
        theme.tone(Tone::Warn)
    };
    let title = Line::from(vec![
        Span::styled(format!("  {}   ", provider.title()), theme.strong()),
        Span::styled(&ready_text, readiness),
    ]);
    // On true-color terminals a single quiet band anchors each group.
    // The rule keeps the same landmarks in monochrome terminals.
    let title_width = title.width() as u16;
    let has_reset = totals.iter().any(|w| w.upcoming_reset(now.at).is_some());
    let detail_width = pool_detail_width(flow.width);
    let right = if has_reset && detail_width > 0 {
        Line::from(Span::styled(
            format!("{:<detail_width$}", "Next reset"),
            theme.muted(),
        ))
    } else {
        Line::default()
    };
    if theme.surface.is_some() {
        let y = flow.y;
        flow.split_line(title, right);
        if y < flow.buf.area.bottom() {
            flow.buf
                .set_style(Rect::new(flow.x, y, flow.width, 1), theme.surface());
        }
    } else {
        flow.divider(title, right);
    }
    let (routing, tone, next) = next_line(report, provider, now);
    if flow.width >= TWO_COLUMNS && !windows.is_empty() {
        flow.gap();
    }
    for window in &totals {
        pool_row(flow, provider, window, now);
    }
    if subscription && windows.is_empty() {
        flow.wrapped("No usage read yet", theme.muted(), 2);
    }
    let credits = subscription && credits::pool(flow, accounts);
    if (!totals.is_empty() || credits) && (flow.width >= TWO_COLUMNS || accounts.len() > 1) {
        flow.gap();
    }
    // A single login already has the provider's readings, except if blocked
    // by the proxy or waiting for a fresh report.
    let breakdown = accounts.len() > 1
        || shared.iter().any(|span| {
            let total = totals.iter().find(|w| w.span == *span && w.model.is_none());
            total != shared_window(accounts[0], *span)
                || total.is_some_and(|w| w.resets_at.is_some_and(|at| at <= now.at))
        });
    let show_wallet = accounts.len() > 1;
    let table = if subscription && (breakdown || show_wallet) {
        account_table(
            flow,
            accounts,
            if breakdown { &windows } else { &[] },
            first,
            cursor,
            next,
            now,
        )
    } else {
        None
    };
    if let Some(labels) = table {
        flow.hit(
            labels,
            Hit::AccountHeader {
                provider,
                title_width,
            },
        );
    } else {
        let spans = if breakdown { &shared[..] } else { &[] };
        for (index, account) in accounts.iter().enumerate() {
            let top = flow.y;
            let selected = first + index == cursor;
            let chosen = next.is_some_and(|a| a.id == account.id);
            account_row(flow, account, spans, selected, chosen, now);
            if !subscription {
                endpoint(flow, account);
            }
            let credit_top = flow.y;
            if show_wallet && let Some(reading) = credits::reading(account) {
                flow.wrapped(
                    &format!("Balance  {}", credits::wallet(reading)),
                    theme.muted(),
                    2,
                );
            }
            raise(flow, top, selected);
            flow.hit(
                Rect::new(flow.x, top, flow.width, flow.y - top),
                Hit::Row(first + index),
            );
            if flow.y > credit_top {
                flow.hit(
                    Rect::new(flow.x, credit_top, flow.width, flow.y - credit_top),
                    Hit::CreditAccount(first + index),
                );
            }
        }
    }
    if next
        .and_then(|a| a.credit_summary(now.at, None))
        .is_some_and(|c| c.paid)
    {
        flow.wrapped(
            "Using paid credits",
            theme.strong().patch(theme.tone(Tone::Warn)),
            2,
        );
    }
    if subscription && next.is_none() {
        for line in wrap_hard(&routing, flow.width.saturating_sub(2) as usize) {
            flow.line(Line::from(Span::styled(
                format!("  {line}"),
                theme.tone(tone),
            )));
        }
    }
    flow.gap();
}

/// One hit target per login, in the same order as ↑/↓. Share the widths
/// across all rows so the numbers stay under their own limit names.
fn account_table(
    flow: &mut Flow<'_>,
    accounts: &[&AccountView],
    slots: &[(WindowSpan, Option<String>)],
    first: usize,
    cursor: usize,
    next: Option<&AccountView>,
    now: &Now,
) -> Option<Rect> {
    let theme = flow.theme;
    let wide = flow.width >= 105;
    let gap = if flow.width >= 132 {
        4
    } else if wide {
        3
    } else {
        2
    };
    let wallets: Vec<_> = accounts
        .iter()
        .map(|a| credits::reading(a).map(credits::wallet))
        .collect();
    let wallet = wallets
        .iter()
        .flatten()
        .map(|v| Line::from(v.as_str()).width())
        .max()
        .map(|n| n.max(if wide { 14 } else { 7 }) as u16);
    let plans: Vec<_> = accounts
        .iter()
        .map(|a| {
            a.plan
                .as_deref()
                .map(format::title_case)
                .unwrap_or_default()
        })
        .collect();
    let plan = plans
        .iter()
        .map(|plan| Line::from(plan.as_str()).width())
        .max()
        .unwrap_or_default()
        .clamp(if wide { 9 } else { 4 }, 14) as u16;
    let state = if wide { 15 } else { 7 };
    let labels: Vec<_> = slots
        .iter()
        .map(|(span, model)| {
            let label = model.as_deref().unwrap_or_else(|| {
                if wide {
                    format::span_title(*span)
                } else {
                    span.as_str()
                }
            });
            format!("{label} left")
        })
        .collect();
    let mut widths = vec![0, plan, state];
    widths.extend(labels.iter().map(|s| {
        Line::from(s.as_str())
            .width()
            .max(if wide { 11 } else { 7 }) as u16
    }));
    widths.extend(wallet);
    let fixed =
        widths.iter().map(|n| usize::from(*n)).sum::<usize>() + (widths.len() - 1) * gap + 2;
    let mut room = (flow.width as usize).saturating_sub(fixed);
    let show_plan = room >= 16;
    if !show_plan {
        widths.remove(1);
        room = (flow.width as usize).saturating_sub(fixed - plan as usize - gap);
    }
    if room < 13 {
        return None;
    }
    // Reserve the same space for the account across providers. Unused
    // model columns become whitespace to the left of the balance.
    if wide && wallet.is_some() {
        let extra = room.saturating_sub(usize::from(flow.width).saturating_sub(97).clamp(24, 42));
        room -= extra;
        *widths.last_mut().unwrap() += extra as u16;
    }
    widths[0] = room as u16;
    let mut headers = vec![Cell::from("  Account")];
    if show_plan {
        headers.push(Cell::from("Plan"));
    }
    headers.push(Cell::from("Status"));
    for label in labels {
        headers.push(Cell::from(Line::from(label).right_aligned()));
    }
    if wallet.is_some() {
        headers.push(Cell::from(
            Line::from(if wide { "Credit balance" } else { "Balance" }).right_aligned(),
        ));
    }
    let header = Row::new(headers).style(theme.muted());
    let rows = accounts.iter().enumerate().map(|(i, account)| {
        let selected = first + i == cursor;
        let chosen = next.is_some_and(|a| a.id == account.id);
        let condition = account.condition.at(now.at);
        let (status, until) = status(&condition);
        let name_style = if selected {
            theme.strong().patch(theme.accent())
        } else if !serving(account) {
            theme.muted()
        } else {
            theme.ink()
        };
        let name = Line::from(vec![
            Span::styled(if selected { "▌ " } else { "  " }, theme.accent()),
            Span::styled(format::fit_name(&account.name, room - 2), name_style),
        ]);
        let mut state = Line::from(Span::styled(status, theme.tone(condition.tone())));
        if chosen {
            if wide {
                state.spans.push(Span::styled("  → Next", theme.accent()));
            } else {
                state = Line::from(Span::styled("→ Next", theme.accent()));
            }
        } else if wide && let Some(until) = until {
            state.spans.push(Span::styled(
                format!("  {}", now.countdown(until)),
                theme.muted(),
            ));
        }
        let mut cells = vec![Cell::from(name)];
        if show_plan {
            cells.push(Cell::from(format::fit(&plans[i], plan as usize)).style(theme.muted()));
        }
        cells.push(Cell::from(state));
        for (span, model) in slots {
            let window = account
                .windows
                .iter()
                .find(|w| w.span == *span && w.model == *model)
                .filter(|_| serving(account));
            let (value, style) = if let Some(window) = window {
                let used = window.used_at(now.at);
                let left = format::quota_left(used);
                let style = match tone_of_use(used) {
                    Tone::Good => theme.ink(),
                    tone => theme.tone(tone).patch(theme.strong()),
                };
                (left, style)
            } else {
                ("—".to_owned(), theme.muted())
            };
            cells.push(Cell::from(Line::from(value).right_aligned()).style(style));
        }
        if wallet.is_some() {
            cells.push(Cell::from(
                Line::from(wallets[i].as_deref().unwrap_or("—")).right_aligned(),
            ));
        }
        Row::new(cells)
    });
    // Keep the numeric headings alongside the provider when scrolled.
    let start =
        (room + gap + if show_plan { plan as usize + gap } else { 0 } + state as usize) as u16;
    let labels = Rect::new(flow.x + start, flow.y, flow.width - start, 1);
    let table = Table::new(rows, widths.into_iter().map(Constraint::Length))
        .header(header)
        .column_spacing(gap as u16);
    let top = flow.y;
    let height = (accounts.len() + 1).min(usize::from(u16::MAX - top)) as u16;
    let area = flow.take(height);
    if !area.is_empty() {
        table.render(area, flow.buf);
    }
    flow.y = top + height;
    for (i, amount) in wallets
        .iter()
        .take(height.saturating_sub(1) as usize)
        .enumerate()
    {
        let rect = Rect::new(flow.x, top + 1 + i as u16, flow.width, 1);
        if first + i == cursor && rect.y < flow.buf.area.bottom() {
            flow.buf.set_style(rect, theme.raised());
        }
        flow.hit(rect, Hit::Row(first + i));
        if amount.is_some()
            && let Some(w) = wallet
        {
            flow.hit(
                Rect::new(rect.right() - w - 2, rect.y, w, 1),
                Hit::CreditAccount(first + i),
            );
        }
    }
    Some(labels)
}

fn status(condition: &Condition) -> (&'static str, Option<Instant>) {
    match *condition {
        Condition::Ready => ("Ready", None),
        Condition::Active { .. } => ("Active", None),
        Condition::Limited { until } => ("Limited", Some(until)),
        Condition::Throttled { until } => ("On hold", until),
        Condition::SignInNeeded { .. } => ("Sign in", None),
        Condition::Disabled => ("Off", None),
    }
}

fn account_row(
    flow: &mut Flow<'_>,
    account: &AccountView,
    spans: &[WindowSpan],
    selected: bool,
    chosen: bool,
    now: &Now,
) {
    let theme = flow.theme;
    let condition = account.condition.at(now.at);
    let (status, until) = status(&condition);
    let width = flow.width as usize;
    let wide = width >= 105;
    let suffix = if wide { 23 } else { 14 };
    let per_slot = if wide { 17 } else { 14 };
    let inline = width >= 30 + suffix + per_slot * spans.len();
    let cells = if inline { spans } else { &[] };
    let identity = width.saturating_sub(suffix + per_slot * cells.len());
    // Keep a short roster together even on an ultrawide screen.
    let indent = identity.saturating_sub(62);
    let plan = account
        .plan
        .as_deref()
        .map(format::title_case)
        .unwrap_or_default();
    let style = if selected {
        theme.strong().patch(theme.accent())
    } else if !serving(account) {
        theme.muted()
    } else {
        Default::default()
    };
    let mut right = Vec::new();
    if identity >= 45 {
        right.push(Span::styled(
            format!("{:<14}", format::fit(&plan, 12)),
            theme.muted(),
        ));
    }
    right.push(Span::styled(
        format!("{status:<9}"),
        theme.tone(condition.tone()),
    ));
    for span in cells {
        if let Some(w) = shared_window(account, *span).filter(|_| serving(account)) {
            let unit = span.as_str();
            right.push(Span::styled(format!("{unit} "), theme.muted()));
            let room = per_slot - unit.len() - 1;
            let used = w.used_at(now.at);
            let left = format::quota_left(used);
            let style = match tone_of_use(used) {
                Tone::Good => theme.ink(),
                tone => theme.tone(tone).patch(theme.strong()),
            };
            let tail = room.saturating_sub(left.len());
            right.push(Span::styled(left, style));
            right.push(Span::styled(format!("{:<tail$}", " left"), theme.muted()));
        } else {
            right.push(Span::raw(" ".repeat(per_slot)));
        }
    }
    let route = if chosen {
        if wide { "→ Next session" } else { "→ Next" }.to_owned()
    } else if let Some(at) = until {
        if wide {
            format!("Back {}", now.clock(at))
        } else {
            format!("Back in {}", now.countdown(at))
        }
    } else {
        String::new()
    };
    right.push(Span::styled(
        format!("{route:<suffix$}"),
        if chosen {
            theme.accent()
        } else {
            theme.muted()
        },
    ));
    right.push(Span::raw(" ".repeat(indent)));
    let right = Line::from(right);
    let room = width.saturating_sub(right.width() + 3);
    flow.split_line(
        Line::from(vec![
            Span::styled(if selected { "▌ " } else { "  " }, theme.accent()),
            Span::styled(format::fit_name(&account.name, room), style),
        ]),
        right,
    );
    if !inline && serving(account) {
        stacked_windows(flow, account, spans, now);
    }
}

fn stacked_windows(flow: &mut Flow<'_>, account: &AccountView, shared: &[WindowSpan], now: &Now) {
    let theme = flow.theme;
    for span in shared {
        if let Some(w) = shared_window(account, *span) {
            let used = w.used_at(now.at);
            let reset = w
                .upcoming_reset(now.at)
                .map(|at| format!("reset in {}", now.until(at)))
                .unwrap_or_else(|| "reset —".into());
            let left = format::quota_left(used);
            let label = format!("{}  {left} left", span.as_str());
            if label.len() + reset.len() + 4 <= flow.width as usize {
                flow.split_line(
                    Line::from(Span::styled(format!("  {label}"), theme.strong())),
                    Line::from(Span::styled(reset, theme.muted())),
                );
            } else {
                flow.wrapped(&label, theme.strong(), 2);
                flow.wrapped(&reset, theme.muted(), 2);
            }
        }
    }
}

fn endpoint(flow: &mut Flow<'_>, account: &AccountView) {
    let theme = flow.theme;
    let models = if account.models.is_empty() {
        "Any model".into()
    } else {
        account.models.join(", ")
    };
    flow.wrapped(
        &format!(
            "{} · {models}",
            if account.provider.as_str() == "compat" {
                "Endpoint"
            } else {
                "Per token"
            }
        ),
        theme.muted(),
        3,
    );
}

fn shared_window(account: &AccountView, span: WindowSpan) -> Option<&Window> {
    account
        .windows
        .iter()
        .find(|w| w.model.is_none() && w.span == span)
}
