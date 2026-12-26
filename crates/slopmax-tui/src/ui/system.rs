//! The pages about slopmax itself: the agents it serves, who may reach it,
//! what `slopmax doctor` finds, and the settings it changes while it runs.

use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use slopmax_client::api::report::{AccountView, Condition, Level};
use slopmax_client::api::settings::{LIVE, LiveValue};
use slopmax_client::api::tailnet::{TailscaleState, Transport};
use slopmax_client::api::{Provider, Tone};

use super::widgets::{Flow, dot, wrap, wrap_hard};
use crate::app::{App, Hit, setting_group, setting_title};
use crate::data::Slot;
use crate::format::{self, Now};

/// What a page says while its answer is on its way, or why it didn't come.
fn waiting<T>(flow: &mut Flow<'_>, slot: &Slot<T>, what: &str) -> bool {
    if slot.value.is_some() {
        return false;
    }
    let theme = flow.theme;
    match &slot.error {
        Some(error) => {
            flow.line(Line::from(Span::styled(
                format!(" Could not read {what}"),
                theme.strong(),
            )));
            flow.wrapped(error, theme.tone(Tone::Bad), 1);
        }
        None => flow.line(Line::from(Span::styled(
            format!(" Reading {what}…"),
            theme.muted(),
        ))),
    }
    true
}

fn marker(flow: &Flow<'_>, selected: bool) -> Span<'static> {
    if selected {
        Span::styled("▌", flow.theme.accent())
    } else {
        Span::raw(" ")
    }
}

/// Puts the selected row on the raised surface.
pub(super) fn raise(flow: &mut Flow<'_>, top: u16, selected: bool) {
    if selected && top < flow.buf.area.bottom() {
        let height = (flow.y - top).min(flow.buf.area.bottom() - top);
        let rect = Rect::new(flow.x, top, flow.width, height);
        flow.buf.set_style(rect, flow.theme.raised());
    }
}

pub fn draw_connections(app: &App, flow: &mut Flow<'_>, now: &Now) {
    let theme = flow.theme;
    let count = |text| Line::from(Span::styled(text, theme.muted()));
    let accounts = app
        .data
        .report
        .as_ref()
        .map(|r| count(format!("{} configured", r.accounts.len())));
    flow.section("Provider accounts", accounts);
    draw_accounts(app, flow, now);
    flow.gap();
    let agents = app.data.agents.value.as_ref().map(|agents| {
        let connected = agents.iter().filter(|a| a.wired).count();
        count(format!("{connected} of {} connected", agents.len()))
    });
    flow.section("Agents", agents);
    draw_agents(app, flow);
    flow.gap();
    let keys = app
        .data
        .keys
        .value
        .as_ref()
        .filter(|keys| !keys.is_empty())
        .map(|keys| count(format::count(keys.len() as u64, "key")));
    flow.section("Client keys", keys);
    draw_keys(app, flow);
    flow.gap();

    if flow.width >= 110 {
        flow.columns(&[flow.width - 58, 54], 4, |i, col| {
            if i == 0 {
                draw_machines(app, col);
            } else {
                draw_login(col);
            }
        });
    } else {
        draw_machines(app, flow);
        flow.gap();
        draw_login(flow);
    }
}

fn connection_row(flow: &mut Flow<'_>, top: u16, index: usize, selected: bool) {
    raise(flow, top, selected);
    flow.hit(
        Rect::new(flow.x, top, flow.width, flow.y - top),
        Hit::Row(index),
    );
}

/// Stored credentials, availability and agent routing are independent.
/// An account can still be signed in when its allowance has run out.
fn account_fields(account: &AccountView, now: &Now) -> ([String; 6], Tone) {
    let condition = account.condition.at(now.at);
    let access = match &condition {
        Condition::SignInNeeded { .. } => "Sign in again".into(),
        _ if account.provider == Provider::Compat => "Endpoint".into(),
        _ if !account.provider.is_subscription() => "API key".into(),
        _ => account
            .follows
            .as_ref()
            .map_or_else(|| "Signed in".into(), |tool| format!("Via {tool}")),
    };
    let status = match &condition {
        Condition::Ready => "Ready".to_owned(),
        Condition::Active { sessions } => format::count(*sessions, "session"),
        Condition::Limited { until } => format!("Limited · {}", now.countdown(*until)),
        Condition::Throttled { until: Some(at) } => format!("On hold · {}", now.countdown(*at)),
        Condition::Throttled { until: None } => "On hold".into(),
        Condition::Disabled => "Disabled".into(),
        Condition::SignInNeeded { .. } => "Blocked".into(),
    };
    let name = match &account.email {
        Some(email) if !email.is_empty() && !account.name.contains(email) => {
            format!("{} ({email})", account.name)
        }
        _ => account.name.clone(),
    };
    (
        [
            name,
            account.provider.title().to_owned(),
            account
                .plan
                .as_deref()
                .map(format::title_case)
                .unwrap_or_else(|| "—".into()),
            access,
            status,
            account
                .last_used
                .map(|at| now.ago(at))
                .unwrap_or_else(|| "—".into()),
        ],
        condition.tone(),
    )
}

fn draw_accounts(app: &App, flow: &mut Flow<'_>, now: &Now) {
    let theme = flow.theme;
    let accounts: Vec<_> = app
        .roster()
        .into_iter()
        .map(|a| account_fields(a, now))
        .collect();
    if accounts.is_empty() {
        let message = if app.data.report.is_some() {
            " No accounts yet"
        } else {
            " Reading accounts…"
        };
        flow.line(Line::from(Span::styled(message, theme.muted())));
        return;
    }

    let headings = [
        "Account",
        "Provider",
        "Plan",
        "Access",
        "Status",
        "Last used",
    ];
    let mut sizes = headings.map(str::len);
    for (values, _) in &accounts {
        for (size, value) in sizes.iter_mut().zip(values) {
            *size = (*size).max(Line::from(value.as_str()).width());
        }
    }
    let width = flow.width.saturating_sub(1) as usize;
    let rest: usize = sizes[1..].iter().sum();
    let inline = width >= rest + 10 + sizes[0].min(19);
    let gap = (width.saturating_sub(sizes.iter().sum::<usize>()) / 5).clamp(2, 8);
    if inline {
        sizes[0] = width - rest - gap * 5;
        let mut header = vec![Span::raw(" ")];
        for (label, size) in headings.iter().zip(sizes) {
            header.push(Span::styled(
                format!("{label:<w$}", w = size + gap),
                theme.muted(),
            ));
        }
        flow.line(Line::from(header));
    }
    for (i, (values, tone)) in accounts.iter().enumerate() {
        let selected = app.cursor == i;
        let top = flow.y;
        let name_style = if selected {
            theme.strong().patch(theme.accent())
        } else {
            theme.strong()
        };
        if inline {
            let mut cells = vec![marker(flow, selected)];
            for (col, (value, size)) in values.iter().zip(sizes).enumerate() {
                let style = match col {
                    0 => name_style,
                    3 if *tone == Tone::Bad => theme.tone(*tone),
                    4 => theme.tone(*tone),
                    1 => theme.ink(),
                    _ => theme.muted(),
                };
                let value = format::fit_name(value, size);
                let pad = (size + gap).saturating_sub(Line::from(value.as_str()).width());
                cells.push(Span::styled(value, style));
                cells.push(Span::raw(" ".repeat(pad)));
            }
            flow.line(Line::from(cells));
        } else {
            let [name, provider, plan, access, status, used] = values;
            for (n, line) in wrap_hard(name, width).into_iter().enumerate() {
                flow.line(Line::from(vec![
                    marker(flow, selected && n == 0),
                    Span::styled(line, name_style),
                ]));
            }
            let mut labels = vec![provider.clone()];
            if plan != "—" {
                labels.push(plan.clone());
            }
            labels.push(access.clone());
            if used != "—" {
                labels.push(format!("Used {used}"));
            }
            let note = labels.join(" · ");
            if Line::from(note.as_str()).width() + status.len() + 4 <= width {
                flow.split_line(
                    Line::from(Span::styled(format!(" {note}"), theme.muted())),
                    Line::from(Span::styled(status, theme.tone(*tone))),
                );
            } else {
                flow.wrapped(&note, theme.muted(), 1);
                flow.wrapped(status, theme.tone(*tone), 1);
            }
        }
        connection_row(flow, top, i, selected);
    }
}

fn draw_agents(app: &App, flow: &mut Flow<'_>) {
    let theme = flow.theme;
    let first = app.first_agent();
    let slot = &app.data.agents;
    let agents = slot.value.as_deref().unwrap_or_default();
    let top = flow.y;
    if agents.is_empty() {
        if !waiting(flow, slot, "the agents") {
            flow.line(Line::from(Span::styled(" No agents found", theme.muted())));
        }
        connection_row(flow, top, first, app.cursor == first);
        return;
    }
    let details: Vec<_> = agents
        .iter()
        .map(|agent| {
            let mut text = agent.config_path.clone();
            if let Some(to) = &agent.wired_to {
                text.push_str(&format!(" → {to}"));
            }
            if agent.backed_up {
                text.push_str(" · backed up");
            }
            text
        })
        .collect();
    let inline = details
        .iter()
        .all(|text| Line::from(text.as_str()).width() + 31 <= flow.width as usize);
    for (i, (agent, detail)) in agents.iter().zip(details).enumerate() {
        if i > 0 && !inline {
            flow.gap();
        }
        let selected = first + i == app.cursor;
        let top = flow.y;
        let (tone, state) = match (agent.installed, agent.wired) {
            (_, true) => (Tone::Good, "connected"),
            (true, false) if agent.wired_to.is_some() => (Tone::Warn, "other target"),
            (true, false) => (Tone::Muted, "not connected"),
            (false, false) => (Tone::Muted, "not installed"),
        };
        let style = if selected {
            theme.strong().patch(theme.accent())
        } else {
            theme.strong()
        };
        let mut row = vec![
            marker(flow, selected),
            Span::styled(format!("{:<13}", agent.title), style),
            dot(theme, tone),
            Span::styled(format!(" {state:<15}"), theme.tone(tone)),
        ];
        if inline {
            row.push(Span::styled(detail, theme.muted()));
            flow.line(Line::from(row));
        } else {
            flow.line(Line::from(row));
            for line in wrap_hard(&detail, flow.width.saturating_sub(2) as usize) {
                flow.line(Line::from(Span::styled(format!("  {line}"), theme.muted())));
            }
        }
        connection_row(flow, top, first + i, selected);
    }
    flow.gap();
    flow.line(Line::from(vec![
        Span::styled(" Run once  ", theme.muted()),
        Span::styled("slopmax run claude", theme.accent()),
    ]));
}

fn draw_keys(app: &App, flow: &mut Flow<'_>) {
    let theme = flow.theme;
    let keys = app.data.keys.value.as_deref().unwrap_or_default();
    let first = app.first_key();
    if keys.is_empty() {
        let top = flow.y;
        if !waiting(flow, &app.data.keys, "the keys") {
            flow.line(Line::from(vec![
                marker(flow, app.cursor == first),
                Span::styled("No keys yet", theme.muted()),
                Span::styled("   a", theme.accent()),
                Span::raw(" add key"),
            ]));
        }
        connection_row(flow, top, first, app.cursor == first);
    }
    for (i, key) in keys.iter().enumerate() {
        let selected = first + i == app.cursor;
        let top = flow.y;
        let models = if key.models.is_empty() {
            "Any model".to_owned()
        } else {
            key.models.join(", ")
        };
        let name_width = Line::from(key.name.as_str()).width();
        let inline = name_width <= 14 && flow.width >= 36;
        if inline {
            flow.columns(&[17, flow.width - 17], 0, |column, col| {
                if column == 0 {
                    col.line(Line::from(vec![
                        marker(col, selected),
                        Span::styled(key.name.as_str(), theme.strong()),
                    ]));
                } else {
                    for line in wrap_hard(&models, col.width as usize) {
                        col.line(Line::from(Span::styled(line, theme.muted())));
                    }
                }
            });
        } else {
            for (n, line) in wrap_hard(&key.name, flow.width.saturating_sub(1) as usize)
                .into_iter()
                .enumerate()
            {
                flow.line(Line::from(vec![
                    marker(flow, selected && n == 0),
                    Span::styled(line, theme.strong()),
                ]));
            }
            for line in wrap_hard(&models, flow.width.saturating_sub(2) as usize) {
                flow.line(Line::from(Span::styled(format!("  {line}"), theme.muted())));
            }
        }
        connection_row(flow, top, first + i, selected);
    }
}

fn draw_login(flow: &mut Flow<'_>) {
    let theme = flow.theme;
    flow.section("Add an account", None);
    for (command, what) in [
        ("slopmax login claude", "Claude subscription"),
        ("slopmax login codex", "ChatGPT subscription"),
        ("slopmax login grok", "Grok subscription"),
        ("slopmax account import", "Import agent logins"),
        ("slopmax login anthropic --key", "API key · per token"),
    ] {
        if flow.width >= 54 {
            flow.line(Line::from(vec![
                Span::styled(format!("  {command:<32}"), theme.accent()),
                Span::styled(what, theme.muted()),
            ]));
        } else {
            flow.wrapped(command, theme.accent(), 1);
            flow.wrapped(what, theme.muted(), 3);
        }
    }
}

fn draw_machines(app: &App, flow: &mut Flow<'_>) {
    let theme = flow.theme;
    flow.section("Other machines", None);
    if waiting(flow, &app.data.tailnet, "the tailnet") {
        return;
    }
    let Some(tailnet) = &app.data.tailnet.value else {
        return;
    };
    let (tone, state) = match tailnet.tailscale {
        TailscaleState::Running => (Tone::Good, "running"),
        TailscaleState::Missing => (Tone::Muted, "not installed"),
        TailscaleState::Down => (Tone::Bad, "not answering"),
        TailscaleState::SignedOut => (Tone::Warn, "signed out"),
        TailscaleState::Off => (Tone::Muted, "off"),
        TailscaleState::NeedsApproval => (Tone::Warn, "waiting for the tailnet's approval"),
        TailscaleState::Unknown => (Tone::Warn, "in a state slopmax doesn't know"),
    };
    let mut row = |name: &str, value: &str, style: Style| {
        for (i, text) in wrap_hard(value, flow.width.saturating_sub(16) as usize)
            .into_iter()
            .enumerate()
        {
            let label = if i == 0 { name } else { "" };
            flow.line(Line::from(vec![
                Span::styled(format!("  {label:<14}"), theme.muted()),
                Span::styled(text, style),
            ]));
        }
    };
    row("Tailscale", &format!("● {state}"), theme.tone(tone));
    match &tailnet.url {
        Some(url) => {
            row("Published at", url, theme.accent());
            if let Some(transport) = tailnet.transport {
                let how = match transport {
                    Transport::Socket => "Slopmax socket",
                    Transport::Private => "Private path",
                    Transport::Loopback => "Keys only",
                };
                row("Transport", how, theme.muted());
            }
        }
        None => row(
            "Published",
            "No · slopmax tailscale on to share",
            theme.muted(),
        ),
    }
    let names = |list: &[String]| {
        if list.is_empty() {
            "none".into()
        } else {
            list.join(", ")
        }
    };
    row("Users", &names(&tailnet.users), theme.ink());
    let admins: Vec<_> = tailnet.admins.iter().map(|a| a.machine.clone()).collect();
    row("Admins", &names(&admins), theme.ink());
    if tailnet.funnel {
        row(
            "Funnel",
            "Public port open · slopmax refuses it",
            theme.tone(Tone::Bad),
        );
    }
    if let Some(problem) = &tailnet.problem {
        flow.gap();
        flow.wrapped(&format!("● {}", problem.text), theme.tone(Tone::Warn), 2);
        if let Some(fix) = &problem.fix {
            for line in wrap_hard(&format!("→ {fix}"), flow.width.saturating_sub(4) as usize) {
                flow.line(Line::from(Span::styled(
                    format!("    {line}"),
                    theme.accent(),
                )));
            }
        }
    }
}

fn level_mark(level: Level) -> (&'static str, Tone) {
    match level {
        Level::Ok => ("✓", Tone::Good),
        Level::Info => ("i", Tone::Accent),
        Level::Warn => ("▲", Tone::Warn),
        Level::Fail => ("✕", Tone::Bad),
    }
}

pub fn draw_settings(app: &App, flow: &mut Flow<'_>) {
    settings(app, flow);
    flow.gap();
    diagnostics(app, flow);
}

fn diagnostics(app: &App, flow: &mut Flow<'_>) {
    let theme = flow.theme;
    let slot = &app.data.doctor;
    let top = flow.y;
    let label = if slot.loading {
        "Checking…"
    } else {
        "F5  Check again"
    };
    let button = Line::from(Span::styled(label, theme.accent()));
    let w = button.width() as u16;
    let title = if app.on_diagnostics() {
        Line::from(vec![
            marker(flow, true),
            Span::styled("Diagnostics", theme.strong()),
        ])
    } else {
        Line::from(Span::styled("Diagnostics", theme.strong()))
    };
    flow.divider(title, button);
    flow.gap();
    let heading = Rect::new(flow.x, top, flow.width, 1);
    if app.on_diagnostics() && top < flow.buf.area.bottom() {
        flow.buf.set_style(heading, theme.raised());
    }
    flow.hit(heading, Hit::Row(LIVE.len()));
    if !slot.loading && flow.width >= w {
        flow.hit(
            Rect::new(flow.x + flow.width - w, flow.y - 2, w, 1),
            Hit::Key(KeyCode::F(5)),
        );
    }
    if waiting(flow, slot, "the setup") {
        return;
    }
    let sections = slot.value.as_deref().unwrap_or_default();
    let findings = || sections.iter().flat_map(|s| &s.findings);
    let tally = |level: Level| findings().filter(|f| f.level == level).count();
    let mut summary = Line::from(" ");
    for (level, words) in [
        (Level::Ok, "passed"),
        (Level::Info, "info"),
        (Level::Warn, "warnings"),
        (Level::Fail, "failed"),
    ] {
        let n = tally(level);
        if n == 0 && level != Level::Ok {
            continue;
        }
        let (mark, tone) = level_mark(level);
        let words = if level == Level::Warn && n == 1 {
            "warning"
        } else {
            words
        };
        let description = format!(" {n} {words}");
        if summary.width() > 1 {
            if summary.width() + 4 + description.len() > flow.width as usize {
                flow.line(std::mem::replace(&mut summary, Line::from(" ")));
            } else {
                summary.spans.push(Span::raw("   "));
            }
        }
        summary.spans.push(Span::styled(mark, theme.tone(tone)));
        summary.spans.push(Span::styled(description, theme.muted()));
    }
    flow.line(summary);
    flow.gap();
    for section in sections {
        let worst = section.findings.iter().map(|f| f.level).max();
        let trailing = worst.filter(|l| *l >= Level::Warn).map(|l| {
            let (mark, tone) = level_mark(l);
            Line::from(Span::styled(mark, theme.tone(tone)))
        });
        let mut group = Line::from(Span::styled(format!(" {}", section.title), theme.strong()));
        if let Some(mark) = trailing {
            group.spans.push(Span::raw("  "));
            group.spans.extend(mark.spans);
        }
        flow.line(group);
        for finding in &section.findings {
            let (mark, tone) = level_mark(finding.level);
            let width = flow.width.saturating_sub(5) as usize;
            for (i, line) in wrap_hard(&finding.text, width).into_iter().enumerate() {
                let lead = if i == 0 {
                    Span::styled(format!(" {mark} "), theme.tone(tone))
                } else {
                    Span::raw("   ")
                };
                flow.line(Line::from(vec![lead, Span::raw(line)]));
            }
            if let Some(fix) = &finding.fix {
                for line in wrap_hard(fix, width.saturating_sub(2)) {
                    flow.line(Line::from(vec![
                        Span::styled("   → ", theme.muted()),
                        Span::styled(line, theme.accent()),
                    ]));
                }
            }
        }
        flow.gap();
    }
}

fn settings(app: &App, flow: &mut Flow<'_>) {
    let theme = flow.theme;
    let slot = &app.data.settings;
    if waiting(flow, slot, "the settings") {
        return;
    }
    let Some(view) = &slot.value else {
        return;
    };
    let live = &view.settings.live;
    let mut group = "";
    let value_w = 16usize;
    let title_w = 30usize.min((flow.width as usize).saturating_sub(value_w + 1));
    for (i, setting) in LIVE.iter().enumerate() {
        let this = setting_group(setting.name);
        if this != group {
            if !group.is_empty() {
                flow.gap();
            }
            flow.section(this, None);
            group = this;
        }
        let selected = i == app.cursor;
        let top = flow.y;
        let value = match live.get(setting.name) {
            Some(LiveValue::Switch(true)) => Span::styled("● on", theme.tone(Tone::Good)),
            Some(LiveValue::Switch(false)) => Span::styled("○ off", theme.muted()),
            Some(LiveValue::Minutes(0)) if setting.name == "pollMinutes" => {
                Span::styled("off", theme.muted())
            }
            Some(LiveValue::Minutes(m)) => Span::raw(format!("{m} min")),
            Some(LiveValue::Strategy(s)) => Span::styled(s.as_str(), theme.accent()),
            None => Span::styled("—", theme.muted()),
        };
        let pad = value_w.saturating_sub(value.width());
        let title_style = if selected {
            theme.strong().patch(theme.accent())
        } else {
            Style::new()
        };
        let summary_w = (flow.width as usize).saturating_sub(title_w + value_w + 2);
        let summary = if setting.name == "strategy" {
            "How new sessions choose an account"
        } else {
            setting.summary
        };
        flow.line(Line::from(vec![
            marker(flow, selected),
            Span::styled(
                format!("{:<w$}", setting_title(setting.name), w = title_w),
                title_style,
            ),
            value,
            Span::raw(" ".repeat(pad)),
            Span::styled(
                if selected && summary_w >= summary.len() {
                    summary
                } else {
                    ""
                },
                theme.muted(),
            ),
        ]));
        if selected && summary_w < summary.len() {
            flow.wrapped(summary, theme.muted(), 2);
        }
        raise(flow, top, selected);
        flow.hit(
            Rect::new(flow.x, top, flow.width, flow.y - top),
            Hit::Row(i),
        );
    }
    flow.gap();
    if !view.restart_needed.is_empty() {
        let notice = format!(
            "{} changed in config.toml and apply after a restart: `slopmax proxy restart`",
            format::listed(&view.restart_needed)
        );
        let width = flow.width.saturating_sub(3).max(8) as usize;
        for (i, line) in wrap(&notice, width).into_iter().enumerate() {
            let lead = if i == 0 {
                dot(theme, Tone::Warn)
            } else {
                Span::raw(" ")
            };
            flow.line(Line::from(vec![
                Span::raw(" "),
                lead,
                Span::raw(" "),
                Span::styled(line, theme.tone(Tone::Warn)),
            ]));
        }
        flow.gap();
    }
    flow.section(
        "Proxy",
        Some(Line::from(Span::styled(
            "set in config.toml",
            theme.muted(),
        ))),
    );
    let s = &view.settings;
    let row = |name: &str, value: String| {
        Line::from(vec![
            Span::styled(format!("  {name:<w$}", w = title_w - 1), theme.muted()),
            Span::raw(value),
        ])
    };
    flow.line(row("Listens on", s.listen.clone()));
    if let Some(upstream) = &s.upstream_proxy {
        flow.line(row("Upstream proxy", upstream.clone()));
    }
    let notify = match (&s.notify.webhook, &s.notify.command) {
        (Some(hook), _) => format!("webhook {hook}"),
        (None, Some(command)) => format!("command {command}"),
        (None, None) => "off".into(),
    };
    flow.line(row("Notifications", notify));
    if !s.aliases.is_empty() {
        flow.line(row("Model aliases", s.aliases.len().to_string()));
    }
    if !s.fallbacks.is_empty() {
        flow.line(row(
            "Fallbacks",
            format::count(s.fallbacks.len() as u64, "model"),
        ));
    }
    flow.line(row(
        "Client keys",
        format::count(s.keys.len() as u64, "key"),
    ));
}
