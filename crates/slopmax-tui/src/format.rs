//! The small words the pages are made of: times on the local clock, money,
//! counts, and the titles of usage windows, worded as the dashboard words
//! them.

use slopmax_client::api::ledger::Sender;
use slopmax_client::api::report::Window;
use slopmax_client::api::{Instant, Provider, Span, Tone};
use slopmax_common::clock::Clock;
use slopmax_common::human;
use slopmax_common::time::SignedDuration;

/// The moment a frame is drawn, the local clock's offset from UTC, and how
/// that clock writes times, so every time on screen agrees and tests can
/// fix all three.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now {
    pub at: Instant,
    pub offset: SignedDuration,
    pub clock: Clock,
    /// Whether each time is read at the machine's offset at that time,
    /// across a daylight saving change, rather than at `offset`, which
    /// tests fix.
    pub local: bool,
}

impl Now {
    pub fn local() -> Self {
        let at = Instant::now();
        Self {
            at,
            offset: at.local_offset(),
            clock: Clock::local(),
            local: true,
        }
    }

    /// The local clock's offset at `at`.
    fn offset_at(&self, at: Instant) -> SignedDuration {
        if self.local {
            at.local_offset()
        } else {
            self.offset
        }
    }

    /// The local day it is, as days since 1970-01-01.
    pub fn today(&self) -> i64 {
        self.day(self.at)
    }

    /// The local day `at` falls on, as days since 1970-01-01.
    fn day(&self, at: Instant) -> i64 {
        (at + self.offset_at(at)).as_second().div_euclid(86_400)
    }

    /// `14:05` (or `2:05 PM`) on the local clock.
    pub fn hm(&self, at: Instant) -> String {
        let (h, m) = at.time_of_day(self.offset_at(at));
        self.clock.hm(h, m)
    }

    /// `14:05:09` (or `2:05:09 PM`) on the local clock.
    pub fn hms(&self, at: Instant) -> String {
        let offset = self.offset_at(at);
        let (h, m) = at.time_of_day(offset);
        let s = (at + offset).as_second().rem_euclid(60) as u32;
        self.clock.hms(h, m, s)
    }

    /// The most columns [`Now::stamp`] takes: `Wed 2:05 PM` on a 12-hour
    /// clock.
    pub fn stamp_width(&self) -> usize {
        self.clock.hms_width().max(4 + self.clock.hm_width())
    }

    /// When `at` comes: `22:59` today, `Wed 20:27` within the next six
    /// days, `Nov 3` otherwise; on a 12-hour clock `10:59 PM`.
    pub fn clock(&self, at: Instant) -> String {
        let ahead = self.day(at) - self.day(self.at);
        match ahead {
            0 => self.hm(at),
            1..=6 => format!("{} {}", weekday(self.day(at)), self.hm(at)),
            _ => self.month_day(at),
        }
    }

    /// When `at` was: `14:05:09` today, `Wed 14:05` this week, `Nov 3`.
    pub fn stamp(&self, at: Instant) -> String {
        let back = self.day(self.at) - self.day(at);
        match back {
            0 => self.hms(at),
            1..=6 => format!("{} {}", weekday(self.day(at)), self.hm(at)),
            _ => self.month_day(at),
        }
    }

    /// When `at` was, to the minute: `14:05` today, `Wed 14:05` this week,
    /// `Nov 3` before.
    pub fn clock_back(&self, at: Instant) -> String {
        match self.day(self.at) - self.day(at) {
            0 => self.hm(at),
            1..=6 => format!("{} {}", weekday(self.day(at)), self.hm(at)),
            _ => self.month_day(at),
        }
    }

    /// `Nov 3`.
    pub fn month_day(&self, at: Instant) -> String {
        let (_, month, day) = at.date(self.offset_at(at));
        let name = MONTHS.get(month as usize - 1).copied().unwrap_or("?");
        format!("{name} {day}")
    }

    /// A daemon's message with the one time of day it gives, as `in 2h05m
    /// (14:00)` or `until 14:00` (`2:00 PM` on a 12-hour clock), as `until`
    /// on this clock: the daemon's can be in another zone, or write hours
    /// otherwise. Other times in the message, as in a name, stay.
    pub fn retimed(&self, message: &str, until: Option<Instant>) -> String {
        let Some(until) = until else {
            return message.to_owned();
        };
        // `in 2h05m `, or `in now `, just before `(`.
        let after_in = |before: &str| {
            let Some(rest) = before.strip_suffix(' ') else {
                return false;
            };
            let word = rest.rsplit(' ').next().unwrap_or_default();
            let duration = word == "now"
                || word.starts_with(|c: char| c.is_ascii_digit())
                    && word
                        .chars()
                        .all(|c| c.is_ascii_digit() || "dhms".contains(c));
            duration && rest[..rest.len() - word.len()].ends_with("in ")
        };
        let found = message.char_indices().find_map(|(i, c)| {
            let rest = &message[i..];
            match c {
                '(' if after_in(&message[..i]) => time_len(&rest[1..])
                    .filter(|&n| rest[1 + n..].starts_with(')'))
                    .map(|n| (i + 1, n)),
                'u' if rest.starts_with("until ") => time_len(&rest[6..])
                    .filter(|&n| {
                        !rest[6 + n..].starts_with(|c: char| c.is_ascii_digit() || c == ':')
                    })
                    .map(|n| (i + 6, n)),
                _ => None,
            }
        });
        match found {
            Some((at, len)) => format!(
                "{}{}{}",
                &message[..at],
                self.hm(until),
                &message[at + len..]
            ),
            None => message.to_owned(),
        }
    }

    /// Time left until `at`: `2h05m`, or `now` once it has passed.
    pub fn until(&self, at: Instant) -> String {
        human::until(at, self.at)
    }

    /// Keep dashboard countdowns stable until the final minute.
    pub fn countdown(&self, at: Instant) -> String {
        let seconds = at.duration_since(self.at).as_secs();
        if (60..3600).contains(&seconds) {
            format!("{}m", seconds / 60)
        } else {
            self.until(at)
        }
    }

    /// How long ago `at` was, coarsely: `just now`, `3m ago`, `2h ago`.
    pub fn ago(&self, at: Instant) -> String {
        let secs = self.at.duration_since(at).as_secs().max(0);
        match secs {
            s if s < 60 => "just now".into(),
            s if s < 3_600 => format!("{}m ago", s / 60),
            s if s < 86_400 => format!("{}h ago", s / 3_600),
            s => format!("{}d ago", s / 86_400),
        }
    }
}

/// The length of the `14:00` or `2:00 PM` that `text` starts with.
fn time_len(text: &str) -> Option<usize> {
    let b = text.as_bytes();
    let hours = b.iter().take(3).take_while(|c| c.is_ascii_digit()).count();
    let clock = (1..=2).contains(&hours)
        && b.get(hours) == Some(&b':')
        && b.get(hours + 1..hours + 3)
            .is_some_and(|m| m.iter().all(u8::is_ascii_digit));
    if !clock {
        return None;
    }
    let len = hours + 3;
    let half = [" AM", " PM"].iter().any(|h| text[len..].starts_with(h));
    Some(if half { len + 3 } else { len })
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The weekday of a day counted from 1970-01-01, a Thursday.
fn weekday(day: i64) -> &'static str {
    ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][(day + 3).rem_euclid(7) as usize]
}

/// `1,204`.
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `1.2M`.
pub fn compact(n: u64) -> String {
    human::compact(n)
}

/// `$1,204` from a thousand up, `$412.30` below.
pub fn dollars(amount: f64) -> String {
    if amount >= 1000.0 {
        format!("${}", grouped(amount.round() as u64))
    } else {
        format!("${amount:.2}")
    }
}

/// What some requests came to at API prices: `—` when none could be
/// priced, `$12.30+` when some could not.
pub fn priced(cost: f64, unpriced: u64, requests: u64) -> String {
    if unpriced > 0 && unpriced >= requests && requests > 0 {
        "—".into()
    } else if unpriced > 0 {
        format!("{}+", dollars(cost))
    } else {
        dollars(cost)
    }
}

/// `42%`.
pub fn percent(used: f64) -> String {
    if used > 0.0 && used < 1.0 {
        "<1%".into()
    } else if used > 99.0 && used < 100.0 {
        ">99%".into()
    } else {
        format!("{:.0}%", used.clamp(0.0, 100.0))
    }
}

/// Keep the same rounding as reported usage, including half points.
pub fn quota_left(used: f64) -> String {
    let displayed = if (1.0..=99.0).contains(&used) {
        used.round()
    } else {
        used
    };
    percent(100.0 - displayed)
}

/// `1 request`, `1,204 requests`.
pub fn count(n: u64, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{} {noun}s", grouped(n))
    }
}

/// `900 ms` below a second, `4.2 s` from one.
pub fn millis(ms: f64) -> String {
    if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.1} s", ms / 1000.0)
    }
}

/// `5-hour`, `Weekly` or `Monthly`.
pub fn span_title(span: Span) -> &'static str {
    match span {
        Span::FiveHours => "5-hour",
        Span::Week => "Weekly",
        Span::Month => "Monthly",
    }
}

/// `Weekly`, or `Weekly · Fable` for a window on one model.
pub fn window_title(provider: Provider, span: Span, model: Option<&str>) -> String {
    match model {
        None if provider == Provider::Claude && span == Span::FiveHours => "5-hour session".into(),
        Some(model) => format!("{} · {model}", span_title(span)),
        None => span_title(span).into(),
    }
}

/// Every word capitalized: `max 20x` → `Max 20x`.
pub fn title_case(text: &str) -> String {
    text.split(' ')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `a`, `a and b`, or `a, b, and c`.
pub fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

fn span_seconds(span: Span) -> i64 {
    match span {
        Span::FiveHours => 5 * 3_600,
        Span::Week => 7 * 86_400,
        Span::Month => 30 * 86_400,
    }
}

/// A window's use against spending it evenly until it resets: `Runs out
/// ~Wed 14:20` when ahead of an even spend, else how
/// much is in reserve. The pool's forecast measures the recent pace instead.
pub fn pace(window: &Window, now: &Now) -> Option<(String, Tone)> {
    let used = window.used_at(now.at);
    let resets = window.upcoming_reset(now.at)?;
    let length = span_seconds(window.span);
    let passed = length - resets.duration_since(now.at).as_secs();
    let elapsed = passed as f64 / length as f64;
    if !(0.03..1.0).contains(&elapsed) || used >= 100.0 {
        return None;
    }
    let ahead = used - elapsed * 100.0;
    if ahead.abs() < 5.0 {
        return Some(("On pace".into(), Tone::Muted));
    }
    if ahead > 0.0 {
        let rate = used / passed as f64;
        let out = now.at + SignedDuration::from_secs(((100.0 - used) / rate) as i64);
        return Some((format!("Runs out ~{}", now.clock(out)), Tone::Warn));
    }
    Some((format!("{:.0}% in reserve", -ahead), Tone::Muted))
}

/// The agent that sent a request, by name.
pub fn agent_title(agent: Sender) -> &'static str {
    match agent {
        Sender::ClaudeCode => "Claude Code",
        Sender::Codex => "Codex",
        Sender::GrokBuild => "Grok Build",
        Sender::Slopmax => "slopmax",
    }
}

/// Text cut to `width` columns, with an ellipsis when cut.
pub fn fit(text: &str, width: usize) -> String {
    use ratatui::text::Line;
    if Line::from(text).width() <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = Line::from(c.to_string()).width();
        if used + w + 1 > width {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

/// A name cut to `width` columns as [`fit`] cuts text, but keeping a
/// trailing `(label)` whole where it fits, so `a@b.dev (Work)` loses its
/// address first: `a@b… (Work)`.
pub fn fit_name(name: &str, width: usize) -> String {
    use ratatui::text::Line;
    if Line::from(name).width() <= width {
        return name.to_owned();
    }
    match name.strip_suffix(')').and_then(|n| n.rsplit_once(" (")) {
        Some((base, label)) if !base.is_empty() => {
            let label = format!(" ({label})");
            let room = width.saturating_sub(Line::from(label.as_str()).width());
            // At least a few letters of the address, else plain cutting.
            if room >= 4 {
                format!("{}{label}", fit(base, room))
            } else {
                fit(name, width)
            }
        }
        _ => fit(name, width),
    }
}

/// Burn as `0.9%/h`, finer below a tenth, and `0%/h` for none.
pub fn rate(per_hour: f64) -> String {
    let text = if per_hour < 0.1 {
        format!("{per_hour:.2}")
    } else {
        format!("{per_hour:.1}")
    };
    if text.parse::<f64>().is_ok_and(|v| v == 0.0) {
        "0%/h".into()
    } else {
        format!("{text}%/h")
    }
}

/// The end of `text` that fits in `width` columns, after an ellipsis when
/// the start is cut: where a cursor typing at the end stays in view.
pub fn tail(text: &str, width: usize) -> String {
    use ratatui::text::Line;
    if Line::from(text).width() <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut kept = Vec::new();
    let mut used = 0;
    for c in text.chars().rev() {
        let w = Line::from(c.to_string()).width();
        if used + w + 1 > width {
            break;
        }
        kept.push(c);
        used += w;
    }
    std::iter::once('…').chain(kept.into_iter().rev()).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn quota_balances_keep_the_last_fraction_visible() {
        assert_eq!(quota_left(62.5), "37%");
        assert_eq!(quota_left(99.9), "<1%");
        assert_eq!(quota_left(0.1), ">99%");
        assert_eq!(quota_left(100.0), "0%");
    }

    #[test]
    fn a_name_keeps_its_label_as_it_is_cut() {
        assert_eq!(fit_name("a@b.dev (Work)", 20), "a@b.dev (Work)");
        assert_eq!(
            fit_name("someone@example.dev (Work)", 16),
            "someone@… (Work)"
        );
        assert_eq!(fit_name("someone@example.dev", 10), "someone@e…");
    }

    #[test]
    fn a_rate_of_nothing_reads_as_zero() {
        assert_eq!(rate(0.004), "0%/h");
        assert_eq!(rate(0.05), "0.05%/h");
        assert_eq!(rate(1.26), "1.3%/h");
    }

    use super::*;

    fn at(secs: i64) -> Instant {
        Instant::from_second(secs).unwrap()
    }

    /// Sunday 2026-11-01 12:00 UTC.
    fn now() -> Now {
        Now {
            at: "2026-11-01T12:00:00Z".parse().unwrap(),
            offset: SignedDuration::ZERO,
            clock: Clock::H24,
            local: false,
        }
    }

    #[test]
    fn times_read_as_the_clock_on_the_wall() {
        let now = now();
        let base = now.at.as_second();
        assert_eq!(now.clock(at(base + 3_600)), "13:00");
        assert_eq!(now.clock(at(base + 86_400)), "Mon 12:00");
        assert_eq!(now.clock(at(base + 10 * 86_400)), "Nov 11");
        assert_eq!(now.stamp(at(base - 5)), "11:59:55");
        assert_eq!(now.stamp(at(base - 86_400)), "Sat 12:00");
        assert_eq!(now.ago(at(base - 125)), "2m ago");
        assert_eq!(now.until(at(base + 7_500)), "2h05m");
        let east = Now {
            offset: SignedDuration::from_hours(13),
            ..now
        };
        assert_eq!(east.clock(at(base)), "01:00");
        let twelve = Now {
            clock: Clock::H12,
            ..now
        };
        assert_eq!(twelve.clock(at(base + 3_600)), "1:00 PM");
        assert_eq!(twelve.clock(at(base + 86_400)), "Mon 12:00 PM");
        assert_eq!(twelve.stamp(at(base - 5)), "11:59:55 AM");
        assert_eq!(twelve.stamp(at(base - 86_400 - 3_600)), "Sat 11:00 AM");
        assert_eq!(twelve.stamp_width(), "Sat 11:00 AM".len());
        assert_eq!(now.stamp_width(), "11:59:55".len().max("Sat 12:00".len()));
    }

    #[test]
    fn a_daemons_time_reads_on_this_clock() {
        let now = Now {
            clock: Clock::H12,
            offset: SignedDuration::from_hours(-5),
            ..now()
        };
        let at = Some(now.at + SignedDuration::from_hours(2));
        assert_eq!(
            now.retimed("a hit a usage limit; back in 2h00m (14:00).", at),
            "a hit a usage limit; back in 2h00m (9:00 AM)."
        );
        assert_eq!(
            now.retimed("the provider held a back until 2:00 PM.", at),
            "the provider held a back until 9:00 AM."
        );
        assert_eq!(
            now.retimed("as it was (14:00).", None),
            "as it was (14:00)."
        );
        assert_eq!(
            now.retimed("a failed (127.0.0.1:11434 refused) until 12:00:01", at),
            "a failed (127.0.0.1:11434 refused) until 12:00:01"
        );
        // A name with a time in it stays as it is.
        assert_eq!(
            now.retimed("Work (08:00) hit a usage limit; back in 2h00m (14:00).", at),
            "Work (08:00) hit a usage limit; back in 2h00m (9:00 AM)."
        );
    }

    #[test]
    fn money_and_counts_read_as_on_the_dashboard() {
        assert_eq!(grouped(1_204_000), "1,204,000");
        assert_eq!(grouped(12), "12");
        assert_eq!(dollars(412.3), "$412.30");
        assert_eq!(dollars(1204.4), "$1,204");
        assert_eq!(priced(1.0, 2, 2), "—");
        assert_eq!(priced(1.0, 1, 2), "$1.00+");
        assert_eq!(count(1, "request"), "1 request");
        assert_eq!(count(3, "request"), "3 requests");
        assert_eq!(millis(900.0), "900 ms");
        assert_eq!(millis(4_200.0), "4.2 s");
        assert_eq!(title_case("max 20x"), "Max 20x");
        assert_eq!(listed(&["a".into(), "b".into(), "c".into()]), "a, b, and c");
        assert_eq!(fit("claude@example.com", 8), "claude@…");
        assert_eq!(fit("short", 8), "short");
        assert_eq!(tail("claude@example.com", 8), "…ple.com");
        assert_eq!(tail("short", 8), "short");
    }

    #[test]
    fn a_window_ahead_of_an_even_spend_runs_out_before_it_resets() {
        let now = now();
        // Half the 5 hours gone, 80% used: out in 37.5 minutes.
        let window = Window {
            span: Span::FiveHours,
            model: None,
            used: 80.0,
            resets_at: Some(now.at + SignedDuration::from_secs(9_000)),
        };
        assert_eq!(
            pace(&window, &now),
            Some(("Runs out ~12:37".into(), Tone::Warn))
        );
        let easy = Window {
            used: 20.0,
            ..window.clone()
        };
        assert_eq!(
            pace(&easy, &now),
            Some(("30% in reserve".into(), Tone::Muted))
        );
    }
}
