//! Desktop notifications through the terminal: a notice from the daemon
//! is toasted on screen and, while the terminal doesn't have focus, posted
//! by the terminal with an OSC sequence. There is no single standard, so
//! the sequence is picked by what the terminal is:
//!
//! - OSC 99 (kitty's protocol, which foot also speaks): a title and a
//!   body, and kitty itself holds it back while the window has focus;
//! - OSC 777 `notify` (rxvt-unicode's, taken up by Ghostty, WezTerm, foot
//!   and VTE terminals such as GNOME Terminal): a title and a body;
//! - OSC 9 (iTerm2's, which Ghostty, WezTerm, kitty and others read too):
//!   one line of text. Terminals that don't know it drop it, so it is the
//!   guess for a terminal not recognized.
//!
//! Under tmux the sequence is passed through to the terminal outside,
//! which takes `set -g allow-passthrough on`. `SLOPMAX_TUI_NOTIFY` picks
//! the protocol (`osc9`, `osc777`, `osc99`, `bell`) or turns them `off`.

use slopmax_client::api::NoticeKind;

/// The variable that picks the protocol, or turns notifications off.
pub const VARIABLE: &str = "SLOPMAX_TUI_NOTIFY";

/// How a notification reaches the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// `ESC ] 9 ; text BEL`: one line, no title.
    Osc9,
    /// `ESC ] 777 ; notify ; title ; body BEL`.
    Osc777,
    /// `ESC ] 99 ; metadata ; payload ESC \`, the title and body sent as
    /// two parts of one notification.
    Osc99,
    /// The terminal bell, for a terminal whose bell is set to notify.
    Bell,
    Off,
}

/// A notification to post.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub body: String,
}

impl Notification {
    /// A daemon notice as a notification, titled as the dashboard titles
    /// it, with the backticks around commands dropped.
    pub fn of(kind: NoticeKind, message: &str) -> Self {
        Self {
            title: title(kind).to_owned(),
            body: message.replace('`', ""),
        }
    }
}

/// A notification's title for a kind of notice.
pub fn title(kind: NoticeKind) -> &'static str {
    match kind {
        NoticeKind::ResetExpiring => "Limit reset expiring",
        NoticeKind::QuotaUnused => "Quota going unused",
        NoticeKind::Exhausted => "Every account is limited",
        NoticeKind::Recovered => "Accounts are back",
        NoticeKind::SignedOut => "Sign in again",
        NoticeKind::Limited => "Account limited",
        NoticeKind::Available => "Account available",
        NoticeKind::Test => "slopmax",
    }
}

/// Posts notifications in the terminal's own way.
#[derive(Debug, Clone)]
pub struct Notifier {
    protocol: Protocol,
    /// Inside tmux, whose passthrough carries the sequence out.
    tmux: bool,
    /// Whether the terminal has focus, as it last reported; `None` until
    /// it reports, and for a terminal (or a tmux without `focus-events`)
    /// that never does, so notifications are posted rather than lost.
    focused: Option<bool>,
    /// Numbers OSC 99's notifications, whose parts are tied by it.
    sent: u64,
}

impl Notifier {
    /// The notifier for the terminal the environment describes.
    pub fn detect() -> Self {
        Self::from_env(|name| std::env::var(name).ok())
    }

    pub fn from_env(var: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            protocol: protocol(&var),
            tmux: var("TMUX").is_some_and(|v| !v.is_empty()),
            focused: None,
            sent: 0,
        }
    }

    /// Notes the terminal gaining or losing focus.
    pub fn focus(&mut self, focused: bool) {
        self.focused = Some(focused);
    }

    /// What to write to the terminal for `n`; nothing while it has focus,
    /// as the toast says it there.
    pub fn sequence(&mut self, n: &Notification) -> Option<String> {
        if self.focused == Some(true) {
            return None;
        }
        let title = clean(&n.title);
        let body = clean(&n.body);
        let out = match self.protocol {
            Protocol::Off => return None,
            Protocol::Bell => "\x07".to_owned(),
            Protocol::Osc9 => format!("\x1b]9;{}\x07", osc9_text(&title, &body)),
            // The title ends at the first `;`; the body may hold more.
            Protocol::Osc777 => format!("\x1b]777;notify;{};{body}\x07", title.replace(';', ",")),
            Protocol::Osc99 => {
                self.sent += 1;
                let id = format!("slopmax-{}", self.sent);
                // Base64 (e=1), so nothing in the text can end the
                // sequence early; d=0 says the body follows. Kitty shows
                // it only while its window doesn't have focus.
                format!(
                    "\x1b]99;i={id}:d=0:e=1:o=unfocused:p=title;{}\x1b\\\x1b]99;i={id}:d=1:e=1:p=body;{}\x1b\\",
                    crate::terminal::base64(title.as_bytes()),
                    crate::terminal::base64(body.as_bytes()),
                )
            }
        };
        Some(if self.tmux { tmux(&out) } else { out })
    }
}

/// The protocol `SLOPMAX_TUI_NOTIFY` names, or else the one the terminal
/// is known to speak, from the variables it sets. Many survive into tmux
/// and over SSH (`LC_TERMINAL`), so they are read before `TERM`, which
/// tmux and SSH replace.
fn protocol(var: &impl Fn(&str) -> Option<String>) -> Protocol {
    let set = |name: &str| var(name).is_some_and(|v| !v.is_empty());
    let is = |name: &str, value: &str| var(name).is_some_and(|v| v.eq_ignore_ascii_case(value));
    let term = var("TERM").unwrap_or_default();
    match var(VARIABLE)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "off" | "none" | "0" | "false" | "no" => return Protocol::Off,
        "osc9" | "9" => return Protocol::Osc9,
        "osc777" | "777" => return Protocol::Osc777,
        "osc99" | "99" | "kitty" => return Protocol::Osc99,
        "bell" => return Protocol::Bell,
        _ => {}
    }
    if set("KITTY_WINDOW_ID") || term == "xterm-kitty" {
        Protocol::Osc99
    } else if set("GHOSTTY_RESOURCES_DIR")
        || is("TERM_PROGRAM", "ghostty")
        || term == "xterm-ghostty"
        || set("WEZTERM_PANE")
        || is("TERM_PROGRAM", "WezTerm")
        || term.starts_with("foot")
        || term.starts_with("rxvt-unicode")
        || set("VTE_VERSION")
    {
        Protocol::Osc777
    } else if is("LC_TERMINAL", "iTerm2") || is("TERM_PROGRAM", "iTerm.app") {
        Protocol::Osc9
    } else if is("TERM_PROGRAM", "Apple_Terminal") {
        // Terminal.app posts none of them.
        Protocol::Off
    } else {
        Protocol::Osc9
    }
}

/// OSC 9's one line: the title, then the body. ConEmu and Windows
/// Terminal read `9;<number>;` as a command of their own, which a title
/// never starts with, but a number is kept from leading all the same.
fn osc9_text(title: &str, body: &str) -> String {
    let text = if title.is_empty() {
        body.to_owned()
    } else {
        format!("{title}: {body}")
    };
    if text.starts_with(|c: char| c.is_ascii_digit()) {
        format!("slopmax: {text}")
    } else {
        text
    }
}

/// `text` on one line with no control characters, any of which could end
/// the sequence early or be taken as one of the terminal's own.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_owned()
}

/// `sequence` wrapped for tmux to pass through to the terminal outside:
/// in a DCS, with each escape doubled.
fn tmux(sequence: &str) -> String {
    format!("\x1bPtmux;{}\x1b\\", sequence.replace('\x1b', "\x1b\x1b"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notifier(vars: &[(&str, &str)]) -> Notifier {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Notifier::from_env(move |name| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()))
    }

    fn note(title: &str, body: &str) -> Notification {
        Notification {
            title: title.into(),
            body: body.into(),
        }
    }

    #[test]
    fn each_terminal_gets_the_protocol_it_speaks() {
        let cases: &[(&[(&str, &str)], Protocol)] = &[
            (&[("TERM", "xterm-kitty")], Protocol::Osc99),
            (
                &[("KITTY_WINDOW_ID", "1"), ("TERM", "tmux-256color")],
                Protocol::Osc99,
            ),
            (&[("TERM_PROGRAM", "ghostty")], Protocol::Osc777),
            (&[("TERM", "xterm-ghostty")], Protocol::Osc777),
            (
                &[("GHOSTTY_RESOURCES_DIR", "/x"), ("TERM_PROGRAM", "tmux")],
                Protocol::Osc777,
            ),
            (&[("TERM_PROGRAM", "WezTerm")], Protocol::Osc777),
            (&[("TERM", "foot")], Protocol::Osc777),
            (&[("TERM", "rxvt-unicode-256color")], Protocol::Osc777),
            (&[("VTE_VERSION", "7600")], Protocol::Osc777),
            (&[("TERM_PROGRAM", "iTerm.app")], Protocol::Osc9),
            (&[("LC_TERMINAL", "iTerm2")], Protocol::Osc9),
            (&[("TERM_PROGRAM", "Apple_Terminal")], Protocol::Off),
            (&[("TERM", "xterm-256color")], Protocol::Osc9),
            (&[], Protocol::Osc9),
        ];
        for (vars, want) in cases {
            assert_eq!(notifier(vars).protocol, *want, "{vars:?}");
        }
    }

    #[test]
    fn the_variable_picks_the_protocol_over_the_terminal() {
        let pick = |value| notifier(&[("TERM", "xterm-kitty"), (VARIABLE, value)]).protocol;
        assert_eq!(pick("off"), Protocol::Off);
        assert_eq!(pick("OSC9"), Protocol::Osc9);
        assert_eq!(pick("osc777"), Protocol::Osc777);
        assert_eq!(pick("bell"), Protocol::Bell);
        assert_eq!(pick(" auto "), Protocol::Osc99);
        assert_eq!(pick("nonsense"), Protocol::Osc99);
    }

    #[test]
    fn each_protocol_writes_its_sequence() {
        let n = note(
            "Every account is limited",
            "Claude's accounts are all limited; back in 2h.",
        );
        let mut osc9 = notifier(&[(VARIABLE, "osc9")]);
        assert_eq!(
            osc9.sequence(&n).unwrap(),
            "\x1b]9;Every account is limited: Claude's accounts are all limited; back in 2h.\x07"
        );
        let mut osc777 = notifier(&[(VARIABLE, "osc777")]);
        assert_eq!(
            osc777.sequence(&note("a;b", "c;d")).unwrap(),
            "\x1b]777;notify;a,b;c;d\x07"
        );
        let mut osc99 = notifier(&[(VARIABLE, "osc99")]);
        assert_eq!(
            osc99.sequence(&note("Hi", "there")).unwrap(),
            "\x1b]99;i=slopmax-1:d=0:e=1:o=unfocused:p=title;SGk=\x1b\\\x1b]99;i=slopmax-1:d=1:e=1:p=body;dGhlcmU=\x1b\\"
        );
        // The next one is another notification, not more of the first.
        assert!(
            osc99
                .sequence(&n)
                .unwrap()
                .starts_with("\x1b]99;i=slopmax-2:")
        );
        let mut bell = notifier(&[(VARIABLE, "bell")]);
        assert_eq!(bell.sequence(&n).unwrap(), "\x07");
        assert_eq!(notifier(&[(VARIABLE, "off")]).sequence(&n), None);
    }

    #[test]
    fn control_characters_cannot_end_the_sequence_early() {
        let mut osc9 = notifier(&[(VARIABLE, "osc9")]);
        let sent = osc9
            .sequence(&note("T", "a\x07b\x1b]52;c;x\x1b\\\nc\u{9c}d"))
            .unwrap();
        assert_eq!(sent, "\x1b]9;T: a b ]52;c;x \\ c d\x07");
        // One BEL, the terminator; one ESC, the introducer.
        assert_eq!(sent.matches('\x07').count(), 1);
        assert_eq!(sent.matches('\x1b').count(), 1);
    }

    #[test]
    fn osc9_text_never_starts_with_a_number() {
        let mut osc9 = notifier(&[(VARIABLE, "osc9")]);
        assert_eq!(
            osc9.sequence(&note("", "4;1;50")).unwrap(),
            "\x1b]9;slopmax: 4;1;50\x07"
        );
    }

    #[test]
    fn tmux_passes_it_through_with_escapes_doubled() {
        let mut n = notifier(&[("TMUX", "/tmp/tmux-1/default,1,0"), (VARIABLE, "osc777")]);
        assert_eq!(
            n.sequence(&note("T", "b")).unwrap(),
            "\x1bPtmux;\x1b\x1b]777;notify;T;b\x07\x1b\\"
        );
    }

    #[test]
    fn nothing_is_posted_while_the_terminal_has_focus() {
        let mut n = notifier(&[(VARIABLE, "osc9")]);
        let it = note("T", "b");
        // Before the terminal says, it is posted.
        assert!(n.sequence(&it).is_some());
        n.focus(true);
        assert_eq!(n.sequence(&it), None);
        n.focus(false);
        assert!(n.sequence(&it).is_some());
    }

    #[test]
    fn a_notice_is_titled_as_the_dashboard_titles_it() {
        let n = Notification::of(
            NoticeKind::ResetExpiring,
            "Redeem it with `slopmax account redeem a`.",
        );
        assert_eq!(n.title, "Limit reset expiring");
        assert_eq!(n.body, "Redeem it with slopmax account redeem a.");
    }
}
