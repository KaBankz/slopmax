//! Drawing the screen: the sidebar of pages, the page's header, the page
//! itself (laid out on a canvas taller than the screen and scrolled into
//! view), the key hints along the bottom, and dialogs, toasts and help
//! over all of it.

mod credits;
mod overview;
mod provider;
mod requests;
mod system;
mod usage;
pub mod widgets;

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Scrollbar, ScrollbarState, StatefulWidget, Widget};
use slopmax_client::api::report::{Condition, Level};
use slopmax_client::api::{Strategy, Tone};

use self::widgets::{Flow, panel, wrap, wrap_hard};
use crate::app::{App, DialogAreas, Hit, Modal, Page, held_resets};
use crate::attention::{Remedy, attention};
use crate::data::Link;
use crate::format::{self, Now};
use crate::fx::Effects;
use crate::theme::Theme;

/// How tall a page is laid out at first; a taller page is laid out again
/// on a canvas as tall as it is, up to `TALLEST`.
const CANVAS: u16 = 480;
/// The tallest a page is laid out: past it, a page says it was cut.
const TALLEST: u16 = 4096;
const SIDEBAR: u16 = 24;

/// Draws the screen. Effects are left out where `fx` is `None`, as in
/// tests.
pub fn draw(
    frame: &mut Frame<'_>,
    app: &mut App,
    theme: &Theme,
    now: &Now,
    fx: Option<&mut Effects>,
) {
    let area = frame.area();
    app.width = area.width;
    app.hits.clear();
    app.dialog_areas = None;
    let buf = frame.buffer_mut();
    if area.width < 48 || area.height < 12 {
        too_small(buf, area, theme);
        app.visible = Some(0..0);
        // What would have come in did so unseen.
        app.entered = false;
        app.arrived = 0;
        if let Some(fx) = fx {
            fx.still();
        }
        return;
    }
    let sidebar = app.sidebar_shown(area.width);
    let [side, main] = Layout::horizontal([
        Constraint::Length(if sidebar { SIDEBAR } else { 0 }),
        Constraint::Min(0),
    ])
    .areas(area);
    // The brand and title share a baseline, as do connection and shortcuts.
    // Keep all four extra rows for content on short terminals.
    let edge = u16::from(area.height >= 34);
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .vertical_margin(edge)
    .spacing(edge)
    .areas(main);
    if sidebar {
        buf.set_style(side, theme.surface());
        draw_sidebar(buf, side.inner(Margin::new(0, edge)), app, theme, now);
    }
    draw_header(buf, header, app, theme, now, sidebar);
    // Paint the gutter even for blank cells. A default space can otherwise
    // inherit the sidebar background when a terminal erases a line.
    if theme.surface.is_some() {
        buf.set_style(Rect { width: 2, ..main }, theme.track());
    }
    let body = body.inner(Margin::new(2, 0));
    let arrived = draw_body(buf, body, app, theme, now);
    let mut fx = fx;
    if let Some(fx) = fx.as_deref_mut() {
        if app.entered {
            fx.enter_page(body);
        }
        fx.arrive(&arrived, app.scroll);
        fx.process_page(buf, body);
    }
    app.entered = false;
    app.arrived = 0;
    if edge > 0 {
        buf.set_string(
            footer.x + 2,
            footer.y - 1,
            "─".repeat(footer.width.saturating_sub(5) as usize),
            theme.track(),
        );
    }
    draw_footer(buf, footer, app, theme);
    draw_toasts(
        buf,
        Rect {
            height: footer.y - main.y,
            ..main
        },
        app,
        theme,
    );
    let overlay = if app.help {
        Some(draw_help(buf, area, app, theme))
    } else if let Some(modal) = &mut app.modal {
        let areas = draw_modal(buf, area, modal, &app.data, theme, now);
        // Secret dialogs yield mouse capture to the terminal for text selection.
        if !matches!(modal, Modal::Secret { .. }) {
            app.dialog_areas = Some(areas);
        }
        Some(areas.outer)
    } else {
        None
    };
    if let Some(fx) = fx {
        fx.overlay(overlay, buf);
    }
}

fn too_small(buf: &mut Buffer, area: Rect, theme: &Theme) {
    let lines = [
        Line::from(Span::styled("slopmax", theme.strong())),
        Line::from(Span::styled("Make the terminal larger", theme.muted())),
    ];
    let y = area.y + area.height / 2;
    for (i, line) in lines.iter().enumerate() {
        let w = line.width() as u16;
        let x = area.x + area.width.saturating_sub(w) / 2;
        if y + (i as u16) < area.bottom() {
            buf.set_line(x, y + i as u16, line, area.width);
        }
    }
}

/// The worst tone among what wants a look on a provider's accounts.
fn provider_tone(app: &App, page: Page, now: &Now) -> Option<Tone> {
    let Page::Provider(provider) = page else {
        return None;
    };
    let report = app.data.report.as_ref()?;
    let tones: Vec<Tone> = attention(report, now)
        .into_iter()
        .filter(|item| item.provider == provider)
        .map(|item| item.tone)
        .collect();
    if tones.contains(&Tone::Bad) {
        Some(Tone::Bad)
    } else if tones.contains(&Tone::Warn) {
        Some(Tone::Warn)
    } else {
        None
    }
}

fn draw_sidebar(buf: &mut Buffer, area: Rect, app: &mut App, theme: &Theme, now: &Now) {
    let x = area.x + 2;
    let width = area.width.saturating_sub(4);
    // The mark as an image beside the name and place, where the terminal
    // shows one; a diamond before the name otherwise.
    let (name_x, name_width, mut name) =
        if app.logo && area.height > 2 && width > crate::logo::COLUMNS + 1 {
            crate::logo::draw(buf, x, area.y);
            let beside = crate::logo::COLUMNS + 1;
            (x + beside, width - beside, Vec::new())
        } else {
            (x, width, vec![Span::styled("◆ ", theme.accent())])
        };
    name.push(Span::styled("slopmax", theme.strong()));
    buf.set_line(name_x, area.y, &Line::from(name), name_width);
    let place = match &app.hub {
        Some(hub) => format!("hub {hub}"),
        None => "this machine".into(),
    };
    buf.set_string(
        name_x,
        area.y + 1,
        format::fit(&place, name_width as usize),
        theme.muted(),
    );
    let mut y = area.y + 3;
    let pages = app.pages();
    let sections = area.height as usize >= pages.len() + 14;
    let spacious = area.height as usize >= pages.len() + 17;
    for (i, page) in pages.into_iter().enumerate() {
        if sections {
            let section = match page {
                Page::Provider(_) if i == 1 => Some("Accounts"),
                Page::Usage => Some("Activity"),
                Page::Connections => Some("Proxy"),
                _ => None,
            };
            if let Some(title) = section {
                y += 1;
                buf.set_string(x, y, title.to_uppercase(), theme.muted());
                y += if spacious { 2 } else { 1 };
            }
        }
        if y >= area.bottom().saturating_sub(2) {
            break;
        }
        let selected = page == app.page;
        let row = Rect::new(area.x, y, area.width, 1);
        if selected {
            buf.set_style(row, theme.raised());
            buf.set_string(area.x, y, "▌", theme.accent());
        }
        let style = if selected {
            theme.strong()
        } else {
            Style::new()
        };
        let indent = if !sections && matches!(page, Page::Provider(_)) {
            2
        } else {
            0
        };
        buf.set_string(x + indent, y, page.title(), style);
        if let Some(tone) = provider_tone(app, page, now) {
            buf.set_string(area.right().saturating_sub(3), y, "!", theme.tone(tone));
        }
        app.hits.push((row, Hit::Page(i)));
        if let Some(n) = page.number() {
            let right = area.right().saturating_sub(3);
            buf.set_string(right, y, n.to_string(), theme.muted());
        }
        y += 1;
        // The pages after the providers are the ledger's and the setup's.
        if !sections && (page == Page::Overview || page == Page::Requests) {
            y += 1;
        }
    }
    let bottom = area.bottom().saturating_sub(1);
    let (mark, tone, words) = link_words(&app.data.link);
    buf.set_line(
        x,
        bottom,
        &Line::from(vec![
            Span::styled(mark, theme.tone(tone)),
            Span::raw(" "),
            Span::styled(words, theme.muted()),
        ]),
        width,
    );
}

fn link_words(link: &Link) -> (&'static str, Tone, String) {
    match link {
        Link::Connecting => ("◌", Tone::Warn, "connecting…".into()),
        Link::Live(version) => ("●", Tone::Good, format!("live · v{version}")),
        Link::Lost(_) => ("●", Tone::Bad, "reconnecting…".into()),
    }
}

fn draw_header(
    buf: &mut Buffer,
    area: Rect,
    app: &mut App,
    theme: &Theme,
    now: &Now,
    sidebar: bool,
) {
    let x = area.x + 2;
    let width = area.width.saturating_sub(3);
    let mut left = Vec::new();
    buf.set_string(
        x,
        area.y + 1,
        "─".repeat(width.saturating_sub(2) as usize),
        theme.track(),
    );
    if !sidebar {
        if let Some(n) = app.page.number() {
            left.push(Span::styled(format!("{n}  "), theme.accent()));
        } else {
            left.push(Span::styled("‹ ", theme.accent()));
            app.hits
                .push((Rect::new(x, area.y, 2, 1), Hit::Key(KeyCode::Esc)));
        }
    }
    left.push(Span::styled(app.page.title(), theme.strong()));
    if let Some(sub) = subtitle(app, now) {
        left.push(Span::raw("  "));
        left.push(Span::styled(sub, theme.muted()));
    }
    let mut right = Vec::new();
    let alerts = if app.page == Page::Overview {
        app.attention().len()
    } else {
        0
    };
    let alert = format!("{}  [!]   ", format::count(alerts as u64, "alert"));
    if alerts > 0 {
        right.push(Span::styled(alert.clone(), theme.tone(Tone::Warn)));
    }
    if !sidebar {
        let (mark, tone, words) = link_words(&app.data.link);
        right.push(Span::styled(mark, theme.tone(tone)));
        let state = if matches!(app.data.link, Link::Live(_)) {
            "live"
        } else if width < 58 {
            "offline"
        } else {
            &words
        };
        right.push(Span::styled(format!(" {state}"), theme.muted()));
        right.push(Span::raw(" "));
    }
    if app.data.any_loading() {
        right.push(Span::styled("↻ ", theme.muted()));
    }
    right.push(Span::styled(now.hm(now.at), theme.muted()));
    let right = Line::from(right);
    let rw = right.width() as u16;
    if alerts > 0 {
        app.hits.push((
            Rect::new(
                x + width.saturating_sub(rw),
                area.y,
                alert.len() as u16 - 3,
                1,
            ),
            Hit::Key(KeyCode::Char('!')),
        ));
    }
    buf.set_line(x, area.y, &Line::from(left), width.saturating_sub(rw + 2));
    buf.set_line(x + width.saturating_sub(rw), area.y, &right, rw);
}

/// What the header says beside the page's title.
fn subtitle(app: &App, now: &Now) -> Option<String> {
    let report = app.data.report.as_ref();
    match app.page {
        Page::Overview => None,
        Page::Provider(p) => {
            let accounts = app.accounts();
            let ready = accounts
                .iter()
                .filter(|a| {
                    !a.disabled
                        && matches!(
                            a.condition.at(now.at),
                            Condition::Ready | Condition::Active { .. }
                        )
                })
                .count();
            let words = if p.is_subscription() {
                format!("{ready} of {} ready", accounts.len())
            } else {
                format::count(accounts.len() as u64, "key")
            };
            Some(words)
        }
        Page::Usage | Page::Performance => None,
        Page::Requests => app
            .data
            .requests
            .value
            .as_ref()
            .map(|p| format::count(p.matched, "request")),
        Page::Connections => None,
        Page::Settings => {
            let mut notes = Vec::new();
            if let Some(report) = report {
                notes.push(format!("routing {}", report.strategy.as_str()));
            }
            if let Some(sections) = &app.data.doctor.value {
                let issues = sections
                    .iter()
                    .flat_map(|s| &s.findings)
                    .filter(|f| f.level >= Level::Warn)
                    .count();
                if issues > 0 {
                    notes.push(format::count(issues as u64, "issue"));
                }
            }
            Some(notes.join(" · "))
        }
    }
}

/// Lays the page out on a canvas and copies the part scrolled to into
/// view; gives back the rows of requests that just arrived, on screen.
fn draw_body(buf: &mut Buffer, area: Rect, app: &mut App, theme: &Theme, now: &Now) -> Vec<Rect> {
    if area.width == 0 || area.height == 0 {
        return Vec::new();
    }
    // Laid out first as tall as the page was last frame, so a page taller
    // than the first canvas isn't laid out twice on every frame.
    let first = app.tall.clamp(CANVAS, TALLEST);
    let (canvas, hits, used) = {
        let (canvas, hits, height) = lay_out(app, area.width, first, theme, now);
        if height > first && first < TALLEST {
            lay_out(app, area.width, height.min(TALLEST), theme, now)
        } else {
            (canvas, hits, height)
        }
    };
    app.tall = used;
    let used = used.min(canvas.area.height);
    let deepest = used.saturating_sub(area.height);
    // The view is kept on the page first: End asks for the very bottom,
    // and a terminal grown taller has less to scroll.
    app.scroll = app.scroll.min(deepest);
    // A selection that just moved is scrolled into view, the first row
    // with the page's top; otherwise the view stays where it was put.
    if std::mem::take(&mut app.follow)
        && let Some((rect, _)) = hits.iter().find(|(_, h)| *h == Hit::Row(app.cursor))
    {
        if app.on_diagnostics() {
            // Jump to the report itself, including its heading on short screens.
            app.scroll = rect.y;
        } else if app.cursor == 0 && rect.bottom() <= area.height {
            app.scroll = 0;
        } else if rect.y < app.scroll || rect.height >= area.height {
            app.scroll = rect.y.saturating_sub(1);
        } else if rect.bottom() > app.scroll.saturating_add(area.height) {
            app.scroll = rect.bottom().saturating_sub(area.height);
        }
    }
    app.scroll = app.scroll.min(deepest);
    let scroll = app.scroll;
    let view_end = scroll.saturating_add(area.height);
    // Keep the provider and its readiness above a scrolled list.
    if app.page == Page::Overview
        && let Some((group, page)) = hits
            .iter()
            .find(|(r, h)| matches!(h, Hit::Page(_)) && r.y < scroll && scroll < r.bottom())
    {
        let y = area.y - 1;
        let labels = hits.iter().find_map(|(r, h)| match h {
            Hit::AccountHeader { title_width, .. } if group.y < r.y && r.y < scroll => {
                Some((r, *title_width))
            }
            _ => None,
        });
        for dx in 0..group.width {
            let cell = &mut buf[(area.x + dx, y)];
            match labels {
                Some((r, _)) if dx >= r.x => {
                    *cell = canvas[(dx, r.y)].clone();
                    cell.set_style(theme.surface());
                }
                Some((_, end)) if dx >= end => {
                    cell.set_style(theme.surface());
                }
                _ => *cell = canvas[(dx, group.y)].clone(),
            }
        }
        app.hits.push((Rect::new(area.x, y, group.width, 1), *page));
    }
    // The rows whose first line is in view, for the keys that act on one.
    let shown = hits.iter().filter_map(|(rect, hit)| match hit {
        Hit::Row(i) if rect.y >= scroll && rect.y < view_end => Some(*i),
        _ => None,
    });
    app.visible = Some(match (shown.clone().min(), shown.max()) {
        (Some(first), Some(last)) => first..last + 1,
        _ => 0..0,
    });
    for dy in 0..area.height {
        let cy = scroll + dy;
        if cy >= used {
            break;
        }
        for dx in 0..area.width {
            buf[(area.x + dx, area.y + dy)] = canvas[(dx, cy)].clone();
        }
    }
    for (rect, hit) in hits {
        if rect.bottom() <= scroll || rect.y >= view_end {
            continue;
        }
        let y = rect.y.max(scroll);
        let bottom = rect.bottom().min(view_end);
        app.hits.push((
            Rect::new(area.x + rect.x, area.y + y - scroll, rect.width, bottom - y),
            hit,
        ));
    }
    if used > area.height {
        let track = Rect::new(area.right(), area.y, 1, area.height);
        scrollbar(buf, track, scroll, used, theme);
        app.hits.push((track, Hit::Scroll(deepest)));
    }
    // Rows of requests that just came in, at the top of the feed.
    let mut arrived = Vec::new();
    if app.page == Page::Requests {
        for i in 0..app.arrived {
            if let Some((rect, _)) = app.hits.iter().find(|(_, h)| *h == Hit::Row(i)) {
                arrived.push(*rect);
            }
        }
    }
    arrived
}

/// Lays the open page out on a canvas `height` rows tall; gives back the
/// canvas, where its rows can be clicked, and how tall the page is, which
/// may be taller than the canvas.
fn lay_out(
    app: &App,
    width: u16,
    height: u16,
    theme: &Theme,
    now: &Now,
) -> (Buffer, Vec<(Rect, Hit)>, u16) {
    let mut canvas = Buffer::empty(Rect::new(0, 0, width, height));
    let mut hits = Vec::new();
    let mut flow = Flow {
        buf: &mut canvas,
        theme,
        hits: &mut hits,
        x: 0,
        width: width.saturating_sub(1),
        y: 0,
    };
    match app.page {
        Page::Overview => overview::draw(app, &mut flow, now),
        Page::Provider(p) => provider::draw(app, p, &mut flow, now),
        Page::Usage => usage::draw_usage(app, &mut flow, now),
        Page::Performance => usage::draw_performance(app, &mut flow, now),
        Page::Requests => requests::draw(app, &mut flow, now),
        Page::Connections => system::draw_connections(app, &mut flow, now),
        Page::Settings => system::draw_settings(app, &mut flow),
    }
    let used = flow.y;
    if used > height && height >= TALLEST {
        // Too tall to lay out whole: its last line says so.
        let y = height - 1;
        let line = Line::from(Span::styled(
            " … the rest of this page is cut off here",
            theme.muted(),
        ));
        for x in 0..width {
            canvas[(x, y)].reset();
        }
        canvas.set_line(0, y, &line, width);
    }
    (canvas, hits, used)
}

fn scrollbar(buf: &mut Buffer, area: Rect, scroll: u16, used: u16, theme: &Theme) {
    // State counts legal top-row positions, including the final one.
    let mut state = ScrollbarState::new(usize::from(used.saturating_sub(area.height)) + 1)
        .viewport_content_length(usize::from(area.height))
        .position(usize::from(scroll));
    Scrollbar::default()
        .begin_symbol(None)
        .end_symbol(None)
        .track_symbol(Some("│"))
        .track_style(theme.track())
        .thumb_symbol("┃")
        .thumb_style(theme.muted())
        .render(area, buf, &mut state);
}

/// The keys the page takes, as they apply to what is selected.
fn page_hints(app: &App) -> Vec<(&'static str, &'static str)> {
    match app.page {
        Page::Overview => {
            let mut keys = vec![("↑↓", "select"), ("⏎", "details")];
            if !app.attention().is_empty() {
                keys.push(("!", "alerts"));
            }
            if app
                .selected_attention()
                .is_some_and(|item| item.remedy == Remedy::Redeem)
            {
                keys.push(("R", "redeem"));
            }
            keys
        }
        Page::Provider(_) => {
            let mut keys = vec![("↑↓", "select")];
            if let Some(account) = app.selected_account() {
                if held_resets(account, app.now()) > 0 {
                    keys.push(("R", "redeem"));
                }
                keys.extend([("␣", "on/off"), ("p", "prefer"), ("c", "check")]);
            }
            if app.accounts().iter().any(|a| a.pinned) {
                keys.push(("a", "auto"));
            }
            keys
        }
        Page::Usage => vec![
            ("r", "range"),
            ("m", "metric"),
            ("[]", "inspect"),
            ("↑↓", "scroll"),
        ],
        Page::Performance => vec![("r", "range"), ("↑↓", "scroll")],
        Page::Requests if app.filtering => vec![("⏎", "done"), ("esc", "clear")],
        Page::Requests => {
            let mut keys = vec![("/", "filter"), ("o", "outcome"), ("r", "range")];
            if !app.feed().is_empty() {
                keys.push(("⏎", "details"));
            }
            keys
        }
        Page::Connections => {
            let mut keys = vec![("↑↓", "select")];
            if let Some(i) = app.key_index() {
                if app
                    .data
                    .keys
                    .value
                    .as_ref()
                    .is_some_and(|keys| i < keys.len())
                {
                    keys.push(("x", "revoke"));
                }
            } else if app.cursor < app.first_agent() {
                keys.push(("⏎", "details"));
            } else if let Some(agent) = app.connection_agent() {
                keys.push(if agent.wired {
                    ("x", "disconnect")
                } else {
                    ("c", "connect")
                });
            }
            keys.push(("a", "add key"));
            keys
        }
        Page::Settings if app.on_diagnostics() => {
            vec![("↑↓", "scroll"), ("F5", "check again"), ("g", "top")]
        }
        Page::Settings => vec![("↑↓", "select"), ("⏎", "change"), ("d", "diagnostics")],
    }
}

/// The keys every page takes, as the footer lists them.
const GLOBAL_HINTS: [(&str, &str); 3] = [("⇥", "pages"), ("?", "help"), ("q", "quit")];

/// The hints that fit in `width` columns, whole: the page's last ones are
/// left out first, then the ones every page takes, from the right.
fn hints(app: &App, width: u16) -> Vec<(&'static str, &'static str)> {
    let wide = |keys: &[(&str, &str)]| -> usize {
        keys.iter()
            .map(|(key, what)| Line::from(format!("{key} {what}")).width() + 3)
            .sum::<usize>()
            .saturating_sub(3)
    };
    let mut page = page_hints(app);
    let mut global = if app.filtering {
        Vec::new()
    } else {
        GLOBAL_HINTS.to_vec()
    };
    let fits = |page: &[(&str, &str)], global: &[(&str, &str)]| {
        let all: Vec<_> = page.iter().chain(global).copied().collect();
        wide(&all) <= width as usize
    };
    while !fits(&page, &global) && page.pop().is_some() {}
    while !fits(&page, &global) && global.pop().is_some() {}
    page.extend(global);
    page
}

fn draw_footer(buf: &mut Buffer, area: Rect, app: &mut App, theme: &Theme) {
    let width = area.width.saturating_sub(3);
    let mut spans = Vec::new();
    let mut x = area.x + 2;
    for (i, (key, what)) in hints(app, width).into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("   "));
            x += 3;
        }
        let len = Line::from(format!("{key} {what}")).width() as u16;
        if key == "↑↓" || key == "[]" {
            let codes = if key == "[]" {
                [KeyCode::Char('['), KeyCode::Char(']')]
            } else {
                [KeyCode::Up, KeyCode::Down]
            };
            for (offset, code) in codes.into_iter().enumerate() {
                app.hits
                    .push((Rect::new(x + offset as u16, area.y, 1, 1), Hit::Key(code)));
            }
        } else {
            let code = match key {
                "⏎" => KeyCode::Enter,
                "⇥" => KeyCode::Tab,
                "esc" => KeyCode::Esc,
                "F5" => KeyCode::F(5),
                "␣" => KeyCode::Char(' '),
                _ => KeyCode::Char(key.chars().next().expect("nonempty shortcut")),
            };
            if !app.filtering || matches!(code, KeyCode::Enter | KeyCode::Esc) {
                app.hits
                    .push((Rect::new(x, area.y, len, 1), Hit::Key(code)));
            }
        }
        x += len;
        spans.push(Span::styled(key, theme.strong().patch(theme.accent())));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(what, theme.muted()));
    }
    // Keep the selected account's plan visible when there is no room
    // for its own column in the roster.
    if app.page == Page::Overview
        && !app.sidebar_shown(app.width)
        && let Some(account) = app.roster_account()
        && let Some(plan) = &account.plan
    {
        let plan = Line::from(Span::styled(
            format!("Plan · {}", format::title_case(plan)),
            theme.muted(),
        ));
        let start = area.right().saturating_sub(plan.width() as u16 + 2);
        if start >= x + 2 {
            buf.set_line(start, area.y, &plan, plan.width() as u16);
        }
    }
    buf.set_line(area.x + 2, area.y, &Line::from(spans), width);
}

fn draw_toasts(buf: &mut Buffer, area: Rect, app: &App, theme: &Theme) {
    let width = 44.min(area.width.saturating_sub(4));
    let mut bottom = area.bottom().saturating_sub(1);
    for toast in app.toasts.iter().rev() {
        let room = width.saturating_sub(4);
        let lines = wrap_hard(&toast.text, room as usize);
        let height = lines.len() as u16 + 2;
        if bottom < area.y + height {
            break;
        }
        let rect = Rect::new(
            area.right().saturating_sub(width + 2),
            bottom - height,
            width,
            height,
        );
        Clear.render(rect, buf);
        buf.set_style(rect, theme.raised());
        for dy in 0..height {
            buf[(rect.x, rect.y + dy)]
                .set_symbol("▌")
                .set_style(theme.tone(toast.tone));
        }
        for (i, line) in lines.iter().enumerate() {
            let y = rect.y + 1 + i as u16;
            buf.set_stringn(rect.x + 2, y, line, room as usize, Style::new());
        }
        bottom = rect.y;
    }
}

/// A box centered over `area`, cleared and on the raised surface; gives
/// back the box and the room inside it.
fn dialog(
    buf: &mut Buffer,
    area: Rect,
    width: u16,
    height: u16,
    theme: &Theme,
    title: &str,
) -> (Rect, Rect) {
    let width = dialog_width(area, width);
    let height = height.min(area.height.saturating_sub(2));
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    Clear.render(rect, buf);
    buf.set_style(rect, theme.raised());
    let title = Line::from(vec![
        Span::raw(" "),
        Span::styled(title.to_owned(), theme.strong()),
        Span::raw(" "),
    ]);
    let inner = panel(buf, theme, rect, Some(title));
    (rect, inner.inner(Margin::new(1, 0)))
}

/// How wide a dialog asked to be `width` columns is over `area`.
fn dialog_width(area: Rect, width: u16) -> u16 {
    width.min(area.width.saturating_sub(4))
}

/// How wide the text in a dialog `width` columns wide may run.
fn text_width(area: Rect, width: u16) -> u16 {
    dialog_width(area, width).saturating_sub(4).max(1)
}

/// Lines of a dialog's text from row `top` of `inner`, as many as fit
/// above its keys.
fn dialog_lines(buf: &mut Buffer, inner: Rect, top: u16, lines: &[String], style: Style) -> u16 {
    let last = inner.bottom().saturating_sub(2);
    let mut y = inner.y + top;
    for line in lines {
        if y >= last {
            break;
        }
        buf.set_stringn(inner.x, y, line, inner.width as usize, style);
        y += 1;
    }
    y - inner.y
}

fn draw_help(buf: &mut Buffer, area: Rect, app: &App, theme: &Theme) -> Rect {
    let mut global = vec![
        ("⇥ / →", "next page"),
        ("⇧⇥ / ←", "previous page"),
        ("1–6", "go to a numbered page"),
        ("↑ ↓ / j k", "select or scroll"),
        ("PgUp PgDn", "ten rows at a time"),
        ("g / G", "top / bottom"),
        ("b", "show or hide the sidebar"),
        ("F5", "fetch the page again"),
        ("ctrl-r", "read every account's usage"),
        ("esc", "back to the overview"),
        ("?", "this help"),
        ("q / ctrl-c", "quit"),
    ];
    // Only a Unix shell's job control takes slopmax back after a suspend.
    if cfg!(unix) {
        global.push(("ctrl-z", "suspend"));
    }
    let page = page_hints(app);
    let height = (global.len().max(page.len()) as u16) + 6;
    let (outer, inner) = dialog(buf, area, 76, height, theme, "Keys");
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)]).areas(inner);
    let mut write = |column: Rect, heading: &str, rows: &[(&str, &str)]| {
        if column.height < 2 {
            return;
        }
        buf.set_stringn(
            column.x,
            column.y + 1,
            heading,
            column.width as usize,
            theme.muted(),
        );
        for (i, (key, what)) in rows.iter().enumerate() {
            let y = column.y + 3 + i as u16;
            if y >= column.bottom() {
                break;
            }
            buf.set_stringn(column.x, y, *key, column.width as usize, theme.accent());
            if column.width > 12 {
                buf.set_stringn(
                    column.x + 12,
                    y,
                    *what,
                    (column.width - 12) as usize,
                    Style::new(),
                );
            }
        }
    };
    write(left, "Everywhere", &global);
    write(right, app.page.title(), &page);
    outer
}

fn draw_modal(
    buf: &mut Buffer,
    area: Rect,
    modal: &mut Modal,
    data: &crate::data::Data,
    theme: &Theme,
    now: &Now,
) -> DialogAreas {
    let (outer, inner, keys) = match modal {
        Modal::Confirm {
            title, body, yes, ..
        } => {
            let lines = wrap(body, text_width(area, 60) as usize);
            let (outer, inner) = dialog(buf, area, 60, lines.len() as u16 + 6, theme, title);
            dialog_lines(buf, inner, 1, &lines, Style::new());
            (
                outer,
                inner,
                vec![
                    Span::styled("y", theme.tone(Tone::Bad).add_modifier(Modifier::BOLD)),
                    Span::styled(format!(" {yes}   "), Style::new()),
                ],
            )
        }
        Modal::Input {
            title, hint, value, ..
        } => {
            let hint = wrap(hint, text_width(area, 60) as usize);
            let (outer, inner) = dialog(buf, area, 60, hint.len() as u16 + 7, theme, title);
            // The hint in full where there is room; the field comes first
            // where there isn't.
            let shown = hint.len().min(inner.height.saturating_sub(5) as usize);
            dialog_lines(buf, inner, 1, &hint[..shown], theme.muted());
            // The end of a long value shows, where the cursor is.
            let room = inner.width.saturating_sub(3) as usize;
            let field = Line::from(vec![
                Span::styled("› ", theme.accent()),
                Span::raw(format::tail(value, room)),
                Span::styled("▏", theme.accent()),
            ]);
            let y = inner.y + shown as u16 + 2;
            if y < inner.bottom().saturating_sub(1) {
                buf.set_line(inner.x, y, &field, inner.width);
            }
            (
                outer,
                inner,
                vec![
                    Span::styled("⏎", theme.strong()),
                    Span::styled(" save   ", theme.muted()),
                ],
            )
        }
        Modal::Strategy { selected } => {
            let strategies = Strategy::ALL;
            let n = strategies.len() as u16;
            let (outer, inner) = dialog(
                buf,
                area,
                64,
                n * 2 + 5,
                theme,
                "How new sessions pick an account",
            );
            // Each with its summary beneath where there is room, else
            // alone; below them a blank row and the keys.
            let room = inner.height.saturating_sub(3);
            let step = if room >= n * 2 { 2 } else { 1 };
            let end = inner.y + 1 + room;
            let current = data.report.as_ref().map(|r| r.strategy);
            for (i, strategy) in strategies.iter().enumerate() {
                let y = inner.y + 1 + i as u16 * step;
                if y >= end {
                    break;
                }
                let chosen = i == *selected;
                let mark = if chosen { "› " } else { "  " };
                let mut line = vec![
                    Span::styled(mark, theme.accent()),
                    Span::styled(
                        strategy.as_str(),
                        if chosen { theme.strong() } else { Style::new() },
                    ),
                ];
                if current == Some(*strategy) {
                    line.push(Span::styled("  current", theme.tone(Tone::Accent)));
                }
                buf.set_line(inner.x, y, &Line::from(line), inner.width);
                if step == 2 && y + 1 < end {
                    buf.set_stringn(
                        inner.x + 2,
                        y + 1,
                        strategy.summary(),
                        inner.width.saturating_sub(2) as usize,
                        theme.muted(),
                    );
                }
            }
            (
                outer,
                inner,
                vec![
                    Span::styled("↑↓", theme.strong()),
                    Span::styled(" choose   ", theme.muted()),
                    Span::styled("⏎", theme.strong()),
                    Span::styled(" apply   ", theme.muted()),
                ],
            )
        }
        Modal::Secret { title, text, note } => {
            // The key in full, broken anywhere, so none of it is ever cut.
            let width = text_width(area, 70) as usize;
            let chars: Vec<char> = text.chars().collect();
            let key: Vec<String> = chars
                .chunks(width)
                .map(|chunk| chunk.iter().collect())
                .collect();
            let note = wrap(note, width);
            let height = (key.len() + note.len()) as u16 + 7;
            let (outer, inner) = dialog(buf, area, 70, height, theme, title);
            let strong = theme.accent().add_modifier(Modifier::BOLD);
            let below = dialog_lines(buf, inner, 1, &key, strong);
            dialog_lines(buf, inner, below + 1, &note, theme.muted());
            (
                outer,
                inner,
                vec![
                    Span::styled("c", theme.strong()),
                    Span::styled(" copy   ", theme.muted()),
                ],
            )
        }
        Modal::Request { row, scroll } => {
            let width = 78;
            let fields = requests::details(data, row, now, theme, text_width(area, width) as usize);
            let (outer, inner) = dialog(
                buf,
                area,
                width,
                (fields.len() as u16).saturating_add(5),
                theme,
                "Request",
            );
            let room = inner.height.saturating_sub(3) as usize;
            *scroll = (*scroll).min(fields.len().saturating_sub(room) as u16);
            for (i, line) in fields.iter().skip(*scroll as usize).take(room).enumerate() {
                buf.set_line(inner.x, inner.y + 1 + i as u16, line, inner.width);
            }
            let mut keys = Vec::new();
            if fields.len() > room {
                keys.extend([
                    Span::styled("↑↓", theme.strong()),
                    Span::styled(" scroll   ", theme.muted()),
                ]);
            }
            (outer, inner, keys)
        }
    };
    // Measure the rendered prefix, including the optional request scroll hint.
    // The shortcut and its label are a single target, even after a resize.
    let (key, action) = match modal {
        Modal::Confirm { .. } => ("n / esc", " cancel"),
        Modal::Input { .. } | Modal::Strategy { .. } => ("esc", " cancel"),
        Modal::Request { .. } | Modal::Secret { .. } => ("esc", " close"),
    };
    let prefix = Line::from(keys);
    let mut style = theme.strong();
    if !matches!(modal, Modal::Secret { .. }) {
        style = style.patch(theme.accent());
    }
    let close = Line::from(vec![
        Span::styled(key, style),
        Span::styled(action, theme.muted()),
    ]);
    let y = inner.bottom() - 1;
    let x = inner.x + (prefix.width() as u16).min(inner.width);
    let dismiss = Rect::new(x, y, (close.width() as u16).min(inner.right() - x), 1);
    buf.set_line(inner.x, y, &prefix, inner.width);
    buf.set_line(x, y, &close, dismiss.width);
    DialogAreas { outer, dismiss }
}

#[cfg(test)]
pub(crate) mod tests;
