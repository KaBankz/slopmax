//! What pages are drawn with: a page laid out top to bottom, section
//! headings, bars for usage windows, and the charts, all from text cells.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Widget};
use slopmax_client::api::Tone;
use slopmax_client::api::report::tone_of_use;

use crate::app::Hit;
use crate::theme::Theme;

/// The narrowest a page is laid out in two columns: as wide as a page is
/// beside the sidebar at 120 columns.
pub const TWO_COLUMNS: u16 = 88;

/// A page laid out from the top down, a line at a time, over a canvas
/// taller than the screen that is scrolled into view.
pub struct Flow<'a> {
    pub buf: &'a mut Buffer,
    pub theme: &'a Theme,
    pub hits: &'a mut Vec<(Rect, Hit)>,
    pub x: u16,
    pub width: u16,
    pub y: u16,
}

impl<'a> Flow<'a> {
    /// The canvas's last row.
    fn bottom(&self) -> u16 {
        self.buf.area.bottom()
    }

    /// One line, cut to the width.
    pub fn line(&mut self, line: Line<'_>) {
        if self.y < self.bottom() {
            self.buf.set_line(self.x, self.y, &line, self.width);
        }
        self.y += 1;
    }

    /// One line with `right` set against the right edge.
    pub fn split_line(&mut self, left: Line<'_>, right: Line<'_>) {
        if self.y < self.bottom() {
            let rw = (right.width() as u16).min(self.width);
            let lw = self.width.saturating_sub(rw + 1);
            self.buf.set_line(self.x, self.y, &left, lw);
            self.buf
                .set_line(self.x + self.width - rw, self.y, &right, rw);
        }
        self.y += 1;
    }

    pub fn gap(&mut self) {
        self.y += 1;
    }

    /// The next `height` rows, for a widget; cut at the canvas's end.
    pub fn take(&mut self, height: u16) -> Rect {
        let height = height.min(self.bottom().saturating_sub(self.y));
        let rect = Rect::new(self.x, self.y.min(self.bottom()), self.width, height);
        self.y += height;
        rect
    }

    pub fn hit(&mut self, rect: Rect, hit: Hit) {
        self.hits.push((rect, hit));
    }

    /// A divider between regions, with optional controls on the right.
    pub fn section(&mut self, title: &str, trailing: Option<Line<'_>>) {
        let label = Line::from(Span::styled(title, self.theme.strong()));
        self.divider(label, trailing.unwrap_or_default());
        self.gap();
    }

    pub fn divider(&mut self, label: Line<'_>, right: Line<'_>) {
        let available = (self.width as usize).saturating_sub(label.width() + 1);
        if right.width() > available {
            self.line(label);
            self.line(right);
        } else {
            let len = available.saturating_sub(right.width() + usize::from(right.width() > 0));
            let mut line = label;
            line.spans.push(Span::styled(
                format!(" {}", "─".repeat(len)),
                self.theme.track(),
            ));
            if right.width() > 0 {
                line.spans.push(Span::raw(" "));
                line.spans.extend(right.spans);
            }
            self.line(line);
        }
    }

    /// Lays out side by side: each of `widths` (in columns) gets a flow of
    /// its own from the same row, `gap` apart; the page goes on below the
    /// tallest.
    pub fn columns(
        &mut self,
        widths: &[u16],
        gap: u16,
        mut draw: impl FnMut(usize, &mut Flow<'_>),
    ) {
        let top = self.y;
        let mut x = self.x;
        let mut lowest = top;
        for (i, width) in widths.iter().enumerate() {
            let mut column = Flow {
                buf: &mut *self.buf,
                theme: self.theme,
                hits: &mut *self.hits,
                x,
                width: *width,
                y: top,
            };
            draw(i, &mut column);
            lowest = lowest.max(column.y);
            x += width + gap;
        }
        self.y = lowest;
    }

    /// Splits the width into `n` columns `gap` apart, the last taking what
    /// is left over.
    pub fn even(&self, n: u16, gap: u16) -> Vec<u16> {
        let n = n.max(1);
        let each = (self.width.saturating_sub(gap * (n - 1))) / n;
        let mut widths = vec![each; n as usize];
        if let Some(last) = widths.last_mut() {
            *last = self.width.saturating_sub((each + gap) * (n - 1));
        }
        widths
    }

    /// A line of text in a style, wrapped at word boundaries to the width.
    pub fn wrapped(&mut self, text: &str, style: Style, indent: u16) {
        let width = self.width.saturating_sub(indent).max(8) as usize;
        for line in wrap(text, width) {
            self.line(Line::from(vec![
                Span::raw(" ".repeat(indent as usize)),
                Span::styled(line, style),
            ]));
        }
    }
}

/// `text` broken into lines of at most `width` columns, at spaces.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let fits = Line::from(format!("{current} {word}")).width() <= width;
        if current.is_empty() {
            current = word.to_owned();
        } else if fits {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(std::mem::take(&mut current));
            current = word.to_owned();
        }
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

/// `text` wrapped as [`wrap`] wraps it, with a word wider than `width`
/// (a path, an address) broken wherever it reaches the edge.
pub fn wrap_hard(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for line in wrap(text, width) {
        let mut current = String::new();
        for c in line.chars() {
            let mut next = current.clone();
            next.push(c);
            if !current.is_empty() && Line::from(next.as_str()).width() > width {
                lines.push(std::mem::take(&mut current));
            }
            current.push(c);
        }
        lines.push(current);
    }
    lines
}

/// A dot in a tone: what a condition or a finding leads with.
pub fn dot(theme: &Theme, tone: Tone) -> Span<'static> {
    Span::styled("●", theme.tone(tone))
}

/// A bar `width` columns wide: the measured part a heavy line in its
/// tone, the rest a light one, in half-column steps.
pub fn bar(
    theme: &Theme,
    fraction: f64,
    width: u16,
    tone: Tone,
    faded: bool,
) -> Vec<Span<'static>> {
    let width = width as usize;
    let mut halves = (fraction.clamp(0.0, 1.0) * width as f64 * 2.0).round() as usize;
    if width > 0 && fraction > 0.0 && fraction < 1.0 {
        halves = halves.clamp(1, width * 2 - 1);
    }
    let (full, half) = (halves / 2, halves % 2);
    let mut style = theme.tone(tone);
    if faded {
        style = style.add_modifier(Modifier::DIM);
    }
    let rest = width.saturating_sub(full + half);
    let mut spans = vec![Span::styled("━".repeat(full), style)];
    if half == 1 {
        spans.push(Span::styled("╸", style));
    }
    spans.push(Span::styled("─".repeat(rest), theme.track()));
    spans
}

/// Keep the fill and health colors consistent across all quota meters.
pub fn remaining(theme: &Theme, used: f64, width: u16, faded: bool) -> Vec<Span<'static>> {
    bar(
        theme,
        (100.0 - used) / 100.0,
        width,
        tone_of_use(used),
        faded,
    )
}

const EIGHTHS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

/// Columns, one per value, scaled to the largest and as tall as `area`,
/// in eighths of a row; `style` picks a style per column.
pub fn column_chart(
    buf: &mut Buffer,
    area: Rect,
    values: &[f64],
    style: impl Fn(usize) -> Style,
    gap: bool,
) {
    let most = values.iter().copied().fold(0.0, f64::max);
    scaled_columns(buf, area, values, most, style, gap);
}

/// Columns as [`column_chart`] draws them, with `most` filling `area`, so
/// charts side by side can share a scale.
pub fn scaled_columns(
    buf: &mut Buffer,
    area: Rect,
    values: &[f64],
    most: f64,
    style: impl Fn(usize) -> Style,
    gap: bool,
) {
    if values.is_empty() || area.width == 0 || area.height == 0 {
        return;
    }
    let (left, step, bar_w) = column_layout(area, values.len(), gap);
    for (i, value) in values.iter().enumerate() {
        let x = left + i as u16 * step;
        if x + bar_w > area.right() {
            break;
        }
        let eighths = if most > 0.0 {
            ((value / most).min(1.0) * f64::from(area.height) * 8.0).round() as u16
        } else {
            0
        };
        // A sliver for any value at all, so a quiet hour shows.
        let eighths = if *value > 0.0 { eighths.max(1) } else { 0 };
        for row in 0..area.height {
            let from_bottom = row * 8;
            let fill = eighths.saturating_sub(from_bottom).min(8);
            let y = area.bottom() - 1 - row;
            let symbol = if fill == 0 && row == 0 {
                "▁"
            } else {
                EIGHTHS[fill as usize]
            };
            let cell_style = if fill == 0 && row == 0 {
                Style::new().add_modifier(Modifier::DIM)
            } else {
                style(i)
            };
            for dx in 0..bar_w {
                buf[(x + dx, y)].set_symbol(symbol).set_style(cell_style);
            }
        }
    }
}

/// The left edge, stride and painted width shared by bars and their hit areas.
pub fn column_layout(area: Rect, count: usize, gap: bool) -> (u16, u16, u16) {
    let n = (count as u16).max(1);
    let step = (area.width / n).max(1);
    let width = if gap && step >= 3 { step - 1 } else { step };
    (
        area.x + area.width.saturating_sub(step * n) / 2,
        step,
        width,
    )
}

/// Columns of parts stacked bottom up, one style per part, scaled to the
/// tallest stack: each cell takes the style of the part that fills most
/// of it, so a part too thin for a cell of its own folds into its
/// neighbour rather than vanishing the stack's height.
pub fn stacked_columns(
    buf: &mut Buffer,
    area: Rect,
    stacks: &[Vec<f64>],
    styles: &[Style],
    gap: bool,
) {
    if stacks.is_empty() || area.width == 0 || area.height == 0 {
        return;
    }
    let totals: Vec<f64> = stacks.iter().map(|s| s.iter().sum()).collect();
    let most = totals.iter().copied().fold(0.0, f64::max);
    let (left, step, bar_w) = column_layout(area, stacks.len(), gap);
    let per = |v: f64| {
        if most > 0.0 {
            v / most * f64::from(area.height) * 8.0
        } else {
            0.0
        }
    };
    for (i, (parts, total)) in stacks.iter().zip(&totals).enumerate() {
        let x = left + i as u16 * step;
        if x + bar_w > area.right() {
            break;
        }
        let eighths = (per(*total).round() as u16).max(u16::from(*total > 0.0));
        // Where each part ends, in eighths from the bottom.
        let mut ends = Vec::with_capacity(parts.len());
        let mut sum = 0.0;
        for part in parts {
            sum += part;
            ends.push(per(sum));
        }
        for row in 0..area.height {
            let from = f64::from(row * 8);
            let fill = eighths.saturating_sub(row * 8).min(8);
            let y = area.bottom() - 1 - row;
            let (symbol, style) = if fill == 0 {
                if row == 0 {
                    ("▁", Style::new().add_modifier(Modifier::DIM))
                } else {
                    (" ", Style::new())
                }
            } else {
                let top = from + f64::from(fill);
                let mut best = (0.0, 0usize);
                let mut start: f64 = 0.0;
                for (k, end) in ends.iter().enumerate() {
                    let covered = end.min(top) - start.max(from);
                    if covered > best.0 {
                        best = (covered, k);
                    }
                    start = *end;
                }
                (
                    EIGHTHS[fill as usize],
                    styles.get(best.1).copied().unwrap_or_default(),
                )
            };
            for dx in 0..bar_w {
                buf[(x + dx, y)].set_symbol(symbol).set_style(style);
            }
        }
    }
}

/// Labels under a column chart: as many as fit, spread evenly. Where only
/// some columns have one (every sixth hour), those are what is thinned.
pub fn axis_labels(labels: &[String], width: u16) -> String {
    let n = labels.len();
    if n == 0 || width == 0 {
        return String::new();
    }
    let step = (width as usize / n).max(1);
    let longest = labels.iter().map(|l| l.chars().count()).max().unwrap_or(1) + 1;
    let labeled: Vec<usize> = (0..n).filter(|&i| !labels[i].is_empty()).collect();
    let gap = labeled.windows(2).map(|w| w[1] - w[0]).min().unwrap_or(1);
    let every = longest.div_ceil(step * gap).max(1) * gap;
    let left = (width as usize).saturating_sub(step * n) / 2;
    let mut out = vec![' '; width as usize];
    for (i, label) in labels.iter().enumerate() {
        if i % every != 0 {
            continue;
        }
        let at = left + i * step;
        for (j, c) in label.chars().enumerate() {
            if let Some(slot) = out.get_mut(at + j) {
                *slot = c;
            }
        }
    }
    out.into_iter().collect::<String>().trim_end().to_owned()
}

/// Lines through points (x and y from 0 to 1) in Braille dots, two across
/// and four down a cell, each line in its own style.
pub fn braille_lines(buf: &mut Buffer, area: Rect, series: &[(&[(f64, f64)], Style)]) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let (w, h) = (area.width as usize * 2, area.height as usize * 4);
    for (points, style) in series {
        let mut dots = vec![0u8; area.width as usize * area.height as usize];
        let to_dot = |(x, y): (f64, f64)| -> (i64, i64) {
            let px = (x.clamp(0.0, 1.0) * (w - 1) as f64).round() as i64;
            let py = ((1.0 - y.clamp(0.0, 1.0)) * (h - 1) as f64).round() as i64;
            (px, py)
        };
        let mut plot = |px: i64, py: i64| {
            if px < 0 || py < 0 || px as usize >= w || py as usize >= h {
                return;
            }
            let (cx, cy) = (px as usize / 2, py as usize / 4);
            let bit = match (px % 2, py % 4) {
                (0, 0) => 0x01,
                (0, 1) => 0x02,
                (0, 2) => 0x04,
                (0, _) => 0x40,
                (_, 0) => 0x08,
                (_, 1) => 0x10,
                (_, 2) => 0x20,
                _ => 0x80,
            };
            dots[cy * area.width as usize + cx] |= bit;
        };
        for pair in points.windows(2) {
            let (a, b) = (to_dot(pair[0]), to_dot(pair[1]));
            let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).max(1);
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                plot(
                    (a.0 as f64 + (b.0 - a.0) as f64 * t).round() as i64,
                    (a.1 as f64 + (b.1 - a.1) as f64 * t).round() as i64,
                );
            }
        }
        if let [only] = points {
            let (px, py) = to_dot(*only);
            plot(px, py);
        }
        for (i, bits) in dots.iter().enumerate() {
            if *bits == 0 {
                continue;
            }
            let x = area.x + (i % area.width as usize) as u16;
            let y = area.y + (i / area.width as usize) as u16;
            let cell = &mut buf[(x, y)];
            // Dots already there from another line are kept.
            let had = cell
                .symbol()
                .chars()
                .next()
                .map(|c| c as u32)
                .filter(|c| (0x2800..=0x28FF).contains(c))
                .map_or(0, |c| (c - 0x2800) as u8);
            let symbol = char::from_u32(0x2800 + u32::from(had | bits)).unwrap_or(' ');
            cell.set_char(symbol).set_style(*style);
        }
    }
}

/// Counts as shades, darkest for the most: for a week by hour.
pub fn shade(level: u8) -> &'static str {
    match level {
        0 => "·",
        1 => "░",
        2 => "▒",
        3 => "▓",
        _ => "█",
    }
}

/// A panel: a rounded, dim border with a title, around `area`; gives back
/// what is inside.
pub fn panel(buf: &mut Buffer, theme: &Theme, area: Rect, title: Option<Line<'_>>) -> Rect {
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme.rule());
    if let Some(title) = title {
        block = block.title(title);
    }
    let inner = block.inner(area);
    block.render(area, buf);
    inner
}

/// A figure: its title, the figure in bold, and a note under it.
pub struct Stat {
    pub title: String,
    pub value: String,
    pub note: String,
    pub note_tone: Tone,
    /// Activity can move in either direction on a healthy system.
    pub change: Option<String>,
}

/// Give each figure its own panel when all four can fit comfortably.
pub fn stats(flow: &mut Flow<'_>, stats: &[Stat]) {
    let n = stats.len() as u16;
    if n == 0 {
        return;
    }
    let across = if flow.width + 2 >= 19 * n {
        n
    } else {
        n.min(2)
    };
    let framed = flow.width + 2 >= 23 * n;
    for (row, chunk) in stats.chunks(across as usize).enumerate() {
        if row > 0 {
            flow.gap();
        }
        let widths = flow.even(across, 2);
        let theme = flow.theme;
        flow.columns(&widths, 2, |i, column| {
            let Some(stat) = chunk.get(i) else { return };
            let room = if framed {
                column.width - 4
            } else {
                column.width
            } as usize;
            let fit = |text: &str| crate::format::fit(text, room);
            let value = {
                let mut spans = vec![Span::styled(fit(&stat.value), theme.strong())];
                // The change goes where it fits beside the figure.
                if let Some(change) = &stat.change
                    && Line::from(format!("{}  {change}", stat.value)).width() <= room
                {
                    spans.push(Span::raw("  "));
                    spans.push(Span::styled(change.as_str(), theme.muted()));
                }
                Line::from(spans)
            };
            let rows = [
                Line::from(Span::styled(fit(&stat.title), theme.muted())),
                value,
                Line::from(Span::styled(fit(&stat.note), theme.tone(stat.note_tone))),
            ];
            if framed {
                let area = column.take(5);
                if i > 0 && theme.surface.is_some() {
                    column
                        .buf
                        .set_style(Rect::new(area.x - 2, area.y, 2, area.height), theme.track());
                }
                let inner = if theme.surface.is_some() {
                    column.buf.set_style(area, theme.surface());
                    area.inner(ratatui::layout::Margin::new(1, 1))
                } else {
                    panel(column.buf, theme, area, None)
                };
                for (line, y) in rows.iter().zip(inner.y..inner.bottom()) {
                    column.buf.set_line(inner.x + 1, y, line, room as u16);
                }
            } else {
                for line in rows {
                    column.line(line);
                }
            }
        });
    }
}

/// `▲ 12%` or `▼ 4%` against the span before; nothing without one.
pub fn change(now: f64, then: f64) -> Option<String> {
    if then <= 0.0 || !then.is_finite() || !now.is_finite() {
        return None;
    }
    let by = (now - then) / then * 100.0;
    if by.abs() < 0.5 {
        return Some("±0%".into());
    }
    let arrow = if by > 0.0 { "▲" } else { "▼" };
    Some(format!("{arrow} {:.0}%", by.abs()))
}

/// Values share a right edge within each column. A provider name, when
/// present, starts at a common left edge after the last number.
pub struct BarRow<'a, const N: usize> {
    pub name: &'a str,
    pub fraction: f64,
    pub values: [String; N],
    pub provider: Option<&'a str>,
    pub ink: Style,
}

/// Measure the whole list first so equal values always draw equal bars.
/// Use terminal cells throughout, including for double-width names.
pub fn bar_list<const N: usize>(flow: &mut Flow<'_>, rows: &[BarRow<'_, N>]) {
    let theme = flow.theme;
    let width = flow.width as usize;
    let cells = |s: &str| Line::from(s).width();
    let mut columns = [0; N];
    let mut provider = 0;
    let mut longest = 0;
    for row in rows {
        longest = longest.max(cells(row.name));
        provider = provider.max(cells(row.provider.unwrap_or_default()));
        for (slot, value) in columns.iter_mut().zip(&row.values) {
            *slot = (*slot).max(cells(value));
        }
    }
    let figures =
        columns.iter().sum::<usize>() + 2 * N + if provider > 0 { provider + 2 } else { 0 };
    let cap = (width / 4).max((width * 2 / 5).min(18)).max(8);
    let stacked = figures + 8 + 2 + 5 > width;
    let room = if stacked { width } else { width - figures };
    let name = longest.clamp(8, cap).min(room.saturating_sub(7));
    let bar_width = room.saturating_sub(name + 2) as u16;
    for row in rows {
        let label = crate::format::fit_name(row.name, name);
        let mut line = Line::from(vec![
            Span::raw(label.as_str()),
            Span::raw(" ".repeat(name + 2 - cells(&label))),
        ]);
        let mut meter = bar(theme, row.fraction, bar_width, Tone::Muted, false);
        // The last span is always the unfilled track.
        for span in meter.iter_mut().rev().skip(1) {
            span.style = row.ink;
        }
        line.spans.extend(meter);
        if stacked {
            flow.line(std::mem::take(&mut line));
        }
        for (i, (value, col)) in row.values.iter().zip(columns).enumerate() {
            if stacked && line.width() + 2 + col > width && !line.spans.is_empty() {
                flow.line(std::mem::take(&mut line));
            }
            line.spans
                .push(Span::raw(" ".repeat(2 + col - cells(value))));
            let style = if i == 0 {
                theme.strong()
            } else {
                theme.muted()
            };
            line.spans.push(Span::styled(value.as_str(), style));
        }
        if let Some(label) = row.provider {
            if stacked && line.width() + 2 + provider > width {
                flow.line(std::mem::take(&mut line));
            }
            line.spans
                .push(Span::styled(format!("  {label}"), theme.muted()));
        }
        flow.line(line);
    }
}

/// Tabs to pick from, the current one bold and marked; each clickable.
pub fn tabs<T: Copy + PartialEq>(
    flow: &mut Flow<'_>,
    x: u16,
    y: u16,
    items: &[(T, &str)],
    current: T,
    hit: impl Fn(T) -> Hit,
) -> u16 {
    let theme = flow.theme;
    let mut at = x;
    for (i, (item, title)) in items.iter().enumerate() {
        let style = if *item == current {
            theme
                .accent()
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            theme.muted()
        };
        let w = title.chars().count() as u16;
        let sep = if i > 0 { 3 } else { 0 };
        // Leave out a title that doesn't fit in full.
        if at + sep + w > flow.x + flow.width {
            break;
        }
        if i > 0 {
            flow.buf.set_string(at, y, "   ", theme.muted());
            at += 3;
        }
        if *item == current && theme.surface.is_some() && at > flow.x {
            let start = at - 1;
            let room = (flow.x + flow.width).saturating_sub(start);
            flow.buf
                .set_style(Rect::new(start, y, (w + 2).min(room), 1), theme.raised());
        }
        flow.buf.set_string(at, y, *title, style);
        flow.hits.push((Rect::new(at, y, w, 1), hit(*item)));
        at += w;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(spans: &[Span<'_>]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn bar_lists_align_meters_numbers_and_provider_names_across_rows() {
        let theme = Theme::plain();
        let mut buf = Buffer::empty(Rect::new(0, 0, 92, 2));
        let rows = [
            BarRow {
                name: "短",
                fraction: 0.5,
                values: ["140".into(), "18".into(), "$0.00".into()],
                provider: Some("Claude"),
                ink: theme.ink(),
            },
            BarRow {
                name: "longer label",
                fraction: 0.5,
                values: ["76.8M".into(), "1,234".into(), "$415.21".into()],
                provider: Some("ChatGPT"),
                ink: theme.ink(),
            },
        ];
        let mut hits = Vec::new();
        let mut flow = Flow {
            buf: &mut buf,
            theme: &theme,
            hits: &mut hits,
            x: 0,
            width: 92,
            y: 0,
        };
        bar_list(&mut flow, &rows);
        let cells = |y: u16| {
            (0..92)
                .map(|x| buf[(x, y)].symbol().chars().next().unwrap())
                .collect::<Vec<_>>()
        };
        let a = cells(0);
        let b = cells(1);
        for marker in ['━', '─', 'C'] {
            assert_eq!(
                a.iter().position(|c| *c == marker).unwrap(),
                b.iter().position(|c| *c == marker).unwrap()
            );
        }
        for value in ['0', '8'] {
            let i = a.iter().position(|c| *c == value).unwrap();
            assert_eq!(a[i + 1], ' ');
            assert_eq!(b[i + 1], ' ');
            assert!(b[i].is_ascii_alphanumeric());
        }
        assert_eq!(
            a.iter().rposition(|c| *c == '.'),
            b.iter().rposition(|c| *c == '.')
        );
    }

    #[test]
    fn bars_fill_in_half_columns() {
        let theme = Theme::plain();
        assert_eq!(text(&bar(&theme, 0.5, 10, Tone::Good, false)), "━━━━━─────");
        assert_eq!(
            text(&bar(&theme, 0.55, 10, Tone::Good, false)),
            "━━━━━╸────"
        );
        assert_eq!(text(&bar(&theme, 1.2, 4, Tone::Good, false)), "━━━━");
        assert_eq!(text(&bar(&theme, 0.0, 4, Tone::Good, false)), "────");
    }

    #[test]
    fn only_the_endpoints_look_empty_or_full() {
        let theme = Theme::plain();
        for w in 1..40 {
            let meter = |used| text(&remaining(&theme, used, w, false));
            assert_eq!(meter(100.0), "─".repeat(w as usize));
            assert_eq!(meter(0.0), "━".repeat(w as usize));
            for used in [0.01, 50.0, 99.99] {
                assert_eq!(meter(used).chars().count(), w as usize);
                assert_ne!(meter(used), meter(0.0));
                assert_ne!(meter(used), meter(100.0));
            }
        }
    }

    #[test]
    fn tabs_leave_out_whole_what_does_not_fit() {
        let theme = Theme::plain();
        let mut buf = Buffer::empty(Rect::new(0, 0, 12, 1));
        let mut hits = Vec::new();
        let mut flow = Flow {
            buf: &mut buf,
            theme: &theme,
            hits: &mut hits,
            x: 0,
            width: 12,
            y: 0,
        };
        let items = [(0u8, "Today"), (1, "7 days")];
        let end = tabs(&mut flow, 0, 0, &items, 0, |_| Hit::Row(0));
        assert_eq!(end, 5);
        let row: String = (0..12).map(|x| buf[(x, 0)].symbol().to_owned()).collect();
        assert_eq!(row.trim_end(), "Today");
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn text_wraps_at_spaces() {
        assert_eq!(
            wrap("the quick brown fox jumps", 10),
            ["the quick", "brown fox", "jumps"]
        );
        assert_eq!(wrap("", 10), [""]);
    }

    #[test]
    fn labels_space_out_to_fit() {
        let labels: Vec<String> = (0..24).map(|h| format!("{h:02}")).collect();
        assert_eq!(
            axis_labels(&labels, 48),
            "00  02  04  06  08  10  12  14  16  18  20  22"
        );
        // Every sixth hour labeled, longer than a column pair: all four fit.
        let sparse: Vec<String> = (0..24)
            .map(|h| match h {
                0 => "5:30 AM".into(),
                6 => "11:30 AM".into(),
                12 => "5:30 PM".into(),
                18 => "11:30 PM".into(),
                _ => String::new(),
            })
            .collect();
        assert_eq!(
            axis_labels(&sparse, 52),
            "  5:30 AM     11:30 AM    5:30 PM     11:30 PM"
        );
    }
}
